//! Model and rate-limit reads run outside the conversation queue. A choice
//! belongs to a draft on a particular host and agent, never to the global UI.
use super::*;
use aster_protocol::{PermissionMode, RateLimitWindow, TurnChoices, TurnModel, TurnOptions};
use std::time::{Duration, Instant};

pub enum Discovery {
    Models(Option<TurnChoices>),
    Limits(Vec<RateLimitWindow>),
    LimitsUnavailable,
}

impl Discovery {
    pub async fn query(host: &Host, name: &str, limits: bool) -> Self {
        let agent = name.to_owned();
        let call = if limits {
            Call::RateLimits { agent }
        } else {
            Call::TurnChoices { agent }
        };
        // Old servers may not support introspection. Their default model
        // remains fully usable even if a provider hasn't been signed into.
        let result = tokio::time::timeout(Duration::from_secs(15), host.call(call)).await;
        match result {
            Ok(Ok(Reply::TurnChoices(info))) if !limits && info.agent == name => {
                Self::Models(Some(info))
            }
            Ok(Ok(Reply::RateLimits(info))) if limits && info.agent == name => {
                Self::Limits(info.windows)
            }
            _ if limits => Self::LimitsUnavailable,
            _ => Self::Models(None),
        }
    }
}

#[derive(Default)]
pub(super) struct Picker {
    expanded: bool,
    chosen: BTreeMap<String, (String, TurnOptions)>,
    models: BTreeMap<String, Option<TurnChoices>>,
    limits: BTreeMap<String, Vec<RateLimitWindow>>,
    models_at: BTreeMap<String, Instant>,
    limits_at: BTreeMap<String, Instant>,
    /// Per-key Kettu default used by interactive composer submission only;
    /// kept out of `chosen` so untouched drafts stay `TurnOptions::default()`.
    permission_defaults: BTreeMap<String, (String, PermissionMode)>,
}

impl Picker {
    pub(super) fn move_new_draft(&mut self, session: &str) {
        if let Some(choice) = self.chosen.remove(NEW_SESSION) {
            self.chosen.insert(session.to_owned(), choice);
        }
        if let Some(default) = self.permission_defaults.remove(NEW_SESSION) {
            self.permission_defaults.insert(session.to_owned(), default);
        }
    }
    pub(super) fn selected(&self, key: &str) -> TurnOptions {
        self.chosen
            .get(key)
            .map(|(_, choice)| choice.clone())
            .unwrap_or_default()
    }
    fn bind(&mut self, key: &str, agent: &str) {
        if self
            .chosen
            .get(key)
            .is_some_and(|(owner, _)| owner != agent)
        {
            self.chosen.remove(key);
            self.permission_defaults.remove(key);
        }
    }
    pub(super) fn choose(
        &mut self,
        key: &str,
        agent: &str,
        model: Option<String>,
        reasoning_effort: Option<String>,
    ) {
        // Permission mode is a session-level choice, not a model preset: model
        // resets and stash restore must not silently change its authority.
        let permission_mode = self
            .chosen
            .get(key)
            .filter(|(owner, _)| owner == agent)
            .and_then(|(_, choice)| choice.permission_mode);
        let options = TurnOptions {
            model,
            reasoning_effort,
            permission_mode,
        };
        if options != TurnOptions::default() {
            self.chosen
                .insert(key.to_owned(), (agent.to_owned(), options));
        } else {
            self.chosen.remove(key);
        }
    }
    fn choose_permission_mode(&mut self, key: &str, agent: &str, permission_mode: PermissionMode) {
        let (model, reasoning_effort) = self
            .chosen
            .get(key)
            .filter(|(owner, _)| owner == agent)
            .map(|(_, choice)| (choice.model.clone(), choice.reasoning_effort.clone()))
            .unwrap_or((None, None));
        self.chosen.insert(
            key.to_owned(),
            (
                agent.to_owned(),
                TurnOptions {
                    model,
                    reasoning_effort,
                    permission_mode: Some(permission_mode),
                },
            ),
        );
    }
    fn permission_mode(&self, key: &str, default: PermissionMode) -> PermissionMode {
        self.chosen
            .get(key)
            .and_then(|(_, choice)| choice.permission_mode)
            .unwrap_or(default)
    }
    fn register_permission_default(
        &mut self,
        key: &str,
        agent: &str,
        default: Option<PermissionMode>,
    ) {
        match default {
            Some(default) => {
                self.permission_defaults
                    .insert(key.to_owned(), (agent.to_owned(), default));
            }
            None => {
                self.permission_defaults.remove(key);
            }
        }
    }
    pub(super) fn submission_options(&self, key: &str) -> TurnOptions {
        let mut options = self.selected(key);
        if options.permission_mode.is_none()
            && let Some((owner, default)) = self.permission_defaults.get(key)
            && self
                .chosen
                .get(key)
                .is_none_or(|(chosen_owner, _)| chosen_owner == owner)
        {
            options.permission_mode = Some(*default);
        }
        options
    }
    fn current(&self, key: &str, agent: &str) -> Option<&TurnModel> {
        let items = &self.models.get(agent)?.as_ref()?.models;
        match self
            .chosen
            .get(key)
            .and_then(|(_, choice)| choice.model.as_deref())
        {
            Some(model) => items.iter().find(|item| item.model == model),
            None => items.iter().find(|item| item.is_default),
        }
    }
    pub(super) fn current_model(&self, key: &str, agent: &str) -> Option<&TurnModel> {
        self.current(key, agent)
    }
    fn invalidate(&mut self, agent: &str) {
        self.models.remove(agent);
        self.limits.remove(agent);
        self.models_at.remove(agent);
        self.limits_at.remove(agent);
        self.chosen.retain(|_, (owner, _)| owner != agent);
        self.permission_defaults
            .retain(|_, (owner, _)| owner != agent);
    }
    #[cfg(test)]
    pub(crate) fn cache_state_for_test(&self, agent: &str) -> (bool, bool, bool) {
        (
            self.models.contains_key(agent),
            self.limits.contains_key(agent),
            self.chosen.values().any(|(owner, _)| owner == agent),
        )
    }
}

impl Composer {
    #[cfg(test)]
    pub(crate) fn selected_options(&self, key: &str) -> TurnOptions {
        self.models.selected(key)
    }
    pub(crate) fn bind_agent(&mut self, key: &str, agent: &str) {
        self.models.bind(key, agent);
    }
    pub(crate) fn selected_options_for(&mut self, key: &str, agent: &str) -> TurnOptions {
        self.models.bind(key, agent);
        self.models.selected(key)
    }
    pub(crate) fn model_choices_for(&self, agent: &str) -> Option<Vec<TurnModel>> {
        self.models
            .models
            .get(agent)
            .and_then(Option::as_ref)
            .map(|info| info.models.clone())
    }
    pub(crate) fn clear_options(&mut self, key: &str) {
        self.models.chosen.remove(key);
        self.models.permission_defaults.remove(key);
    }
    pub(super) fn permission_mode_state(
        &mut self,
        key: &str,
        agent: &str,
        protocol: Option<&str>,
    ) -> Option<(PermissionMode, &'static [PermissionMode])> {
        let modes: &'static [PermissionMode] =
            protocol.map_or(&[], PermissionMode::modes_for_protocol);
        if modes.is_empty() {
            self.models.register_permission_default(key, agent, None);
            return None;
        }
        let default = protocol
            .and_then(PermissionMode::default_for_protocol)
            .unwrap_or(modes[0]);
        self.models.bind(key, agent);
        self.models
            .register_permission_default(key, agent, Some(default));
        Some((self.models.permission_mode(key, default), modes))
    }
    pub(super) fn choose_permission_mode(&mut self, key: &str, agent: &str, mode: PermissionMode) {
        self.models.bind(key, agent);
        self.models.choose_permission_mode(key, agent, mode);
    }
    #[cfg(test)]
    pub(crate) fn choose_for_test(&mut self, key: &str, agent: &str, model: &str) {
        self.models
            .choose(key, agent, Some(model.to_owned()), Some("high".into()));
    }
    #[cfg(test)]
    pub(crate) fn cache_state_for_test(&self, agent: &str) -> (bool, bool, bool) {
        self.models.cache_state_for_test(agent)
    }
    pub fn discovered(&mut self, agent: String, data: Discovery) {
        match data {
            Discovery::Models(info) => {
                let failed = info.is_none();
                self.models.models.insert(agent.clone(), info);
                if failed {
                    // A failed query has no cache to reuse; allow the next
                    // natural request instead of waiting for the 5-minute throttle.
                    self.models.models_at.remove(&agent);
                }
            }
            Discovery::Limits(items) => {
                self.models.limits.insert(agent, items);
            }
            Discovery::LimitsUnavailable => {
                self.models.limits.insert(agent.clone(), Vec::new());
                self.models.limits_at.remove(&agent);
            }
        }
    }
}

fn model_title(model: &TurnModel) -> &str {
    if model.display_name.is_empty() {
        &model.model
    } else {
        &model.display_name
    }
}

fn agent_title(agent: &str) -> &str {
    if agent == "pi" {
        "Pi"
    } else {
        Desktop::agent_name(agent)
    }
}

fn agent_symbol(agent: &str) -> cpui::IconSource {
    match agent {
        "pi" => {
            static PI: std::sync::OnceLock<cpui::Bitmap> = std::sync::OnceLock::new();
            PI.get_or_init(|| {
                // Four square cells per side, scaled for high-density displays.
                let pixels: Vec<u8> = (0..32 * 32)
                    .flat_map(|i| match (i % 32 / 8, i / 256) {
                        (0..=2, 0) | (2, 1) => [250, 138, 121, 255],
                        (0, 1..=3) | (1, 2) => [64, 157, 189, 255],
                        (3, 2..=3) => [244, 185, 79, 255],
                        _ => [0, 0, 0, 0],
                    })
                    .collect();
                cpui::Bitmap::from_rgba(32, 32, pixels).expect("32×32 Pi icon")
            })
            .into()
        }
        "codex" | "codex-cli" | "codex-app" | "cli" => I::Terminal.into(),
        "claude" | "claude-cli" => I::Sparkle.into(),
        _ => I::Cpu.into(),
    }
}

enum RailAction {
    Agents,
    Providers,
    Switch(String),
}

fn agent_rail(
    ui: &mut Ui<'_>,
    project_agents: &[String],
    current: &str,
    handoff: bool,
    can_manage_provider: bool,
    list_height: f32,
) -> Option<RailAction> {
    let theme = ui.theme();
    let dark = theme.is_dark();
    let mut action = None;
    ui.column().w(36).items_center().gap(4).children(|ui| {
        if icon(ui, "管理 Agent", I::Users) {
            action = Some(RailAction::Agents);
        }
        ui.menu_separator();
        ui.scroll().w_fill().max_h(list_height).children(|ui| {
            for name in project_agents {
                let active = name == current;
                let tip = if active {
                    format!("当前 Agent · {name}")
                } else if handoff {
                    format!("交接给 {name}")
                } else {
                    format!("切换到 {name}")
                };
                let mut tab = design::soft_primary_theme(theme, active, dark);
                tab.radius = 8.;
                tab.control_height = 34.;
                let clicked = ui.with_theme(tab, |ui| {
                    let button = ui
                        .button(&tip)
                        .icon(agent_symbol(name))
                        .icon_only()
                        .tooltip(&tip);
                    if active {
                        button.primary().clicked()
                    } else {
                        button.ghost().clicked()
                    }
                });
                if clicked && !active {
                    action = Some(RailAction::Switch(name.clone()));
                }
            }
        });
        ui.column().h_fill().children(|_| {});
        if can_manage_provider && icon(ui, "管理模型与服务商", I::Settings) {
            action = Some(RailAction::Providers);
        }
    });
    action
}

struct ModelList<'a> {
    models_state: Option<&'a Option<TurnChoices>>,
    provider: &'a str,
    selected: Option<&'a str>,
    footer: &'a str,
    list_height: f32,
    dark: bool,
}

impl<'a> ModelList<'a> {
    fn show(
        self,
        ui: &mut Ui<'_>,
        filter_ui: &mut String,
        expanded: &mut bool,
    ) -> (Option<Option<String>>, &'a str) {
        let Self {
            models_state,
            provider,
            selected,
            list_height,
            dark,
            ..
        } = self;
        let items = models_state
            .and_then(Option::as_ref)
            .map_or(&[][..], |c| c.models.as_slice());
        if !items.is_empty() {
            ui.text_input(filter_ui)
                .icon(I::Search)
                .small()
                .autofocus()
                .placeholder("搜索模型…")
                .clearable()
                .w_fill();
        }
        let query = if items.is_empty() {
            String::new()
        } else {
            filter_ui.trim().to_lowercase()
        };
        let mut preview = self.footer;
        let mut model = None;
        // A single-line default row and up to six two-line model rows.
        let limit = (((list_height - 28.) / 44.) as usize).clamp(1, 6);
        let limited = !*expanded && query.is_empty() && items.len() > limit;
        ui.scroll().w_fill().max_h(list_height).children(|ui| {
            if query.is_empty() {
                let row = ui
                    .menu_item("使用主机默认设置")
                    .icon(if selected.is_none() { I::Check } else { I::Cpu });
                let row = if items.is_empty() {
                    row.description(match models_state {
                        None => "正在读取可用模型…",
                        Some(None) => "未能读取模型，可刷新重试",
                        Some(Some(_)) => "主机未开放其他模型",
                    })
                } else {
                    row
                };
                if row.clicked() {
                    model = Some(None);
                }
            }
            let mut found = false;
            // Keep a selection outside the short list visible when reopening.
            let pinned = selected
                .filter(|_| limited)
                .and_then(|id| items.iter().skip(limit).find(|m| m.model == id));
            for item in pinned
                .into_iter()
                .chain(items.iter())
                .filter(|m| {
                    query.is_empty()
                        || model_title(m).to_lowercase().contains(&query)
                        || m.model.to_lowercase().contains(&query)
                })
                .take(if limited { limit } else { usize::MAX })
            {
                found = true;
                let subtitle = if provider.is_empty() {
                    item.model.clone()
                } else {
                    format!("{provider} · {}", item.model)
                };
                let row = ui
                    .menu_item(model_title(item))
                    .description(subtitle)
                    .icon(super::model_icons::icon(
                        &item.model,
                        &item.display_name,
                        dark,
                    ))
                    .icon_size(18)
                    .checked(selected == Some(item.model.as_str()))
                    .keep_open(false)
                    .response();
                if row.hovered() || row.focused() {
                    preview = &item.model;
                }
                if row.clicked() {
                    model = Some(Some(item.model.clone()));
                }
            }
            if !found && !query.is_empty() {
                ui.text("没有匹配的模型").muted().text_sm();
            }
        });
        if limited
            && ui
                .button(format!("更多模型  {}", items.len() - limit))
                .ghost()
                .small()
                .w_fill()
                .icon_end(I::ChevronRight)
                .clicked()
        {
            *expanded = true;
        }

        (model, preview)
    }
}

fn effort_select(
    ui: &mut Ui<'_>,
    efforts: &[String],
    selected: Option<&str>,
) -> Option<Option<String>> {
    let mut value = selected;
    ui.menu_separator();
    let theme = ui.theme();
    let muted = theme.muted_foreground;
    // Kettu slides its thumb over 0.28s. CPUI's segmented card runs for
    // `theme.motion * 5 / 3`, so 0.168s matches Kettu's duration while keeping
    // CPUI's keyboard navigation and reduced-motion handling.
    let mut motion_theme = theme;
    motion_theme.motion = 0.168;
    let changed = ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.icon(I::Lightbulb)
            .size(14)
            .text_color(muted)
            .tooltip("思考强度");
        ui.with_theme(motion_theme, |ui| {
            ui.segmented(&mut value)
                .small()
                .w_fill()
                .aria_label("思考强度")
                .children(|group| {
                    group.item(None, "默认");
                    for effort in efforts {
                        group.item(Some(effort.as_str()), effort_label(effort));
                    }
                })
        })
    });
    ui.text("强度越高，思考越久，消耗的套餐额度也越多")
        .muted()
        .text_size(11)
        .w_fill();
    changed.then(|| value.map(str::to_owned))
}

fn effort_label(effort: &str) -> &str {
    match effort {
        "none" => "关闭",
        "minimal" => "最少",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        "max" => "最高",
        "" => "默认",
        _ => effort,
    }
}

fn quota_label(window: &RateLimitWindow, now: i64, compact: bool) -> Option<String> {
    if window.resets_at.is_some_and(|end| end <= now) {
        return None;
    }
    let duration = match window.window_duration_mins {
        Some(n) if n > 0 && n.is_multiple_of(1440) => format!("{} 天", n / 1440),
        Some(n) if n > 0 && n.is_multiple_of(60) => format!("{} 小时", n / 60),
        Some(n) if n > 0 => format!("{n} 分钟"),
        _ => "额度".into(),
    };
    let remaining = 100u32.saturating_sub(window.used_percent);
    let reset = match window.resets_at {
        Some(at) if !compact => {
            let mins = (at.saturating_sub(now).saturating_add(59)) / 60;
            if mins >= 1440 {
                format!("  {} 天 {} 小时后重置", mins / 1440, (mins / 60) % 24)
            } else if mins >= 60 {
                format!("  {} 小时 {} 分后重置", mins / 60, mins % 60)
            } else {
                format!("  {mins} 分钟后重置")
            }
        }
        _ => String::new(),
    };
    Some(format!("{duration}  剩余 {remaining}%{reset}"))
}

impl Desktop {
    fn query_agent(&mut self, agent: &str, limits: bool, force: bool) {
        if agent.is_empty() || self.offline || !self.view.role.can_run() {
            return;
        }
        let list = if limits {
            &mut self.composer.models.limits_at
        } else {
            &mut self.composer.models.models_at
        };
        let seconds = if force {
            3
        } else if limits {
            90
        } else {
            300
        };
        if list
            .get(agent)
            .is_some_and(|at| at.elapsed().as_secs() < seconds)
        {
            return;
        }
        if self
            .actions
            .try_send(Action::Discover {
                agent: agent.to_owned(),
                limits,
            })
            .is_ok()
        {
            list.insert(agent.to_owned(), Instant::now());
        }
    }

    pub(crate) fn rebind_models(&mut self, session: &str, agent: &str) {
        self.composer.clear_options(session);
        self.query_agent(agent, false, false);
        self.query_agent(agent, true, false);
    }

    pub(crate) fn query_bot_models(&mut self, agent: &str) {
        self.query_agent(agent, false, false);
    }

    pub(crate) fn reset_agent_models(&mut self, agent: &str) {
        self.composer.models.invalidate(agent);
        self.query_agent(agent, false, true);
        self.query_agent(agent, true, true);
        for pane in &mut self.companions {
            pane.reset_agent_models(agent);
        }
    }

    pub(super) fn quota(&mut self, ui: &mut Ui<'_>, agent: &str, narrow: bool) -> Option<bool> {
        if !self
            .view
            .agent_details
            .iter()
            .any(|info| info.name == agent && info.protocol == "codex-app-server")
        {
            return None;
        }
        self.query_agent(agent, true, false);
        let windows = self.composer.models.limits.get(agent)?;
        let now = metrics::now();
        let active = windows
            .iter()
            .find(|item| item.resets_at.is_none_or(|end| end > now))?;
        let text = quota_label(active, now, narrow)?;
        let mut theme = ui.theme();
        if active.used_percent >= 90 {
            theme.foreground = theme.danger;
        }
        let tooltip = windows
            .iter()
            .filter_map(|w| quota_label(w, now, false))
            .collect::<Vec<_>>()
            .join("\n");
        Some(ui.with_theme(theme, |ui| {
            ui.button(text).small().ghost().tooltip(tooltip).clicked()
        }))
    }

    fn set_reasoning_effort(&mut self, key: &str, agent: &str, effort: Option<String>) {
        let choice = self.composer.models.selected(key);
        let model = match &effort {
            Some(_) => choice.model.clone().or_else(|| {
                self.composer
                    .models
                    .current(key, agent)
                    .map(|model| model.model.clone())
            }),
            None => choice.model.clone(),
        };
        self.composer.models.choose(key, agent, model, effort);
    }

    fn effort_options(&self, key: &str, agent: &str) -> Vec<String> {
        self.composer
            .models
            .current(key, agent)
            .filter(|model| !model.reasoning_efforts.is_empty())
            .map(|model| model.reasoning_efforts.clone())
            .unwrap_or_default()
    }

    pub(crate) fn effort_menu(&mut self, ui: &mut Ui<'_>, key: &str, agent: &str, narrow: bool) {
        self.composer.models.bind(key, agent);
        let choice = self.composer.models.selected(key);
        let short = effort_label(choice.reasoning_effort.as_deref().unwrap_or(""));
        let title = if choice.reasoning_effort.is_some() {
            format!("推理 · {short}")
        } else {
            short.to_owned()
        };
        let button = ui
            .button(title)
            .small()
            .ghost()
            .icon_end(I::ChevronDown)
            .tooltip("选择推理强度");
        let trigger = if narrow {
            button.icon(I::Settings).icon_only()
        } else {
            button
        }
        .response();
        if trigger.clicked() {
            self.query_agent(agent, false, false);
        }
        let mut selection = None;
        let efforts = self.effort_options(key, agent);
        let loaded = self.composer.models.models.contains_key(agent);
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .w(224)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("推理强度").font_semibold().text_sm();
                let tick = |active| if active { I::Check } else { I::Minus };
                if ui
                    .menu_item("默认")
                    .icon(tick(choice.reasoning_effort.is_none()))
                    .clicked()
                {
                    selection = Some(None);
                }
                if !efforts.is_empty() {
                    for effort in &efforts {
                        if ui
                            .menu_item(effort_label(effort))
                            .icon(tick(choice.reasoning_effort.as_ref() == Some(effort)))
                            .clicked()
                        {
                            selection = Some(Some(effort.clone()));
                        }
                    }
                } else if loaded {
                    ui.text("当前模型没有提供可调的推理级别。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    ui.text("正在读取模型能力…").text_sm().muted();
                }
            });
        if let Some(effort) = selection {
            self.set_reasoning_effort(key, agent, effort);
        }
    }

    pub(crate) fn side_model_menu(&mut self, ui: &mut Ui<'_>, session: &Session, narrow: bool) {
        self.model_menu_inner(ui, Some(session), narrow, false);
    }

    pub(super) fn model_menu(&mut self, ui: &mut Ui<'_>, session: Option<&Session>, narrow: bool) {
        self.model_menu_inner(ui, session, narrow, true);
    }

    fn model_menu_inner(
        &mut self,
        ui: &mut Ui<'_>,
        session: Option<&Session>,
        narrow: bool,
        handoff: bool,
    ) {
        let current = session.map_or_else(|| self.agent.clone(), |s| s.agent.clone());
        let key = session.map_or(NEW_SESSION, |s| &s.id).to_owned();
        self.composer.models.bind(&key, &current);
        let selected = self.composer.models.selected(&key);
        let info = self.view.agent_details.iter().find(|a| a.name == current);
        let active = self.composer.models.current(&key, &current);
        let displayed = active
            .map(model_title)
            .or(selected.model.as_deref())
            .or_else(|| info.map(|a| a.model.as_str()).filter(|m| !m.is_empty()))
            .unwrap_or_else(|| agent_title(&current));
        let effort_short = effort_label(
            selected
                .reasoning_effort
                .as_deref()
                .or_else(|| active?.default_reasoning_effort.as_deref())
                .unwrap_or(""),
        );
        let max_len = if narrow { 11 } else { 28 };
        let mut title: String = displayed.chars().take(max_len).collect();
        if displayed.chars().count() > max_len {
            title.push('…');
        }
        let label = if narrow || !handoff {
            title
        } else {
            format!("{title} · {effort_short}")
        };
        let mut link = ui.theme();
        let dark = link.is_dark();
        link.accent = design::blue_ink(dark);
        link.accent_hover = design::blue(dark);
        link.accent_active = design::blue_ink(dark);
        let trigger = ui.with_theme(link, |ui| {
            let button = ui
                .button(&label)
                .icon(agent_symbol(&current))
                .small()
                .link()
                .tooltip(if handoff {
                    "选择模型或切换 Agent"
                } else {
                    "选择模型；切换模型可能影响提示缓存"
                });
            let button = if narrow {
                button
            } else {
                button.icon_end(I::ChevronUp)
            };
            button.response()
        });
        let footer = active
            .map(|m| m.model.clone())
            .or_else(|| selected.model.clone())
            .unwrap_or_else(|| displayed.to_owned());
        let fallback_provider = info.map(|a| a.provider.clone()).unwrap_or_default();
        if trigger.clicked() {
            self.composer.model_filter.clear();
            self.composer.models.expanded = false;
            self.query_agent(&current, false, false);
        }
        let project = session
            .map_or(self.new_project.as_str(), |s| {
                s.project.as_deref().unwrap_or_default()
            })
            .to_owned();
        let mut project_agents = if handoff {
            self.view.project_agents(&project).to_vec()
        } else {
            vec![]
        };
        if !project_agents.contains(&current) {
            project_agents.insert(0, current.clone());
        }
        let models_state = self.composer.models.models.get(&current);
        let choices = models_state.and_then(Option::as_ref);
        let provider = choices
            .map(|c| c.provider.as_str())
            .filter(|p| !p.is_empty())
            .unwrap_or(&fallback_provider);
        let efforts = self.effort_options(&key, &current);
        let can_manage_provider = self.provider_access().is_some();
        let provider_profile = self
            .provider_access()
            .filter(|local| local.contains(&current))
            .map(|_| current.clone());
        let filter_ui = &mut self.composer.model_filter;
        let mut rail = None;
        let mut model = None;
        let mut effort = None;
        let mut reload = false;
        let expanded = &mut self.composer.models.expanded;
        let (width, height) = ui.window_size();
        // Keep the footer reachable on the centered welcome composer as well
        // as the bottom-aligned conversation composer.
        let anchor = trigger.rect();
        let room = if anchor.y >= 300. {
            anchor.y
        } else {
            anchor.y.max(height - anchor.y - anchor.h)
        };
        let list_height = (room - 200.).clamp(90., 310.);
        let theme = ui.theme();
        let mut panel = theme;
        panel.spacing = 3.;
        ui.with_theme(panel, |ui| {
            ui.popover(&trigger)
                .side(cpui::Side::Top)
                .align(cpui::Align::End)
                .w((width - 16.).clamp(300., 420.))
                .children(|ui| {
                    ui.with_theme(theme, |ui| {
                        crate::navigation::PopupScope::open(ui);
                        ui.row().w_fill().items_stretch().gap(6).children(|ui| {
                            rail = agent_rail(
                                ui,
                                &project_agents,
                                &current,
                                session.is_some(),
                                can_manage_provider,
                                list_height,
                            );
                            ui.column().w(1).bg(theme.border).children(|_| {});
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().w_fill().items_center().gap(6).children(|ui| {
                                    ui.text(agent_title(&current))
                                        .font_semibold()
                                        .text_sm()
                                        .w_fill()
                                        .truncate();
                                    if !provider.is_empty()
                                        && !provider.eq_ignore_ascii_case(&current)
                                    {
                                        ui.text(provider).muted().text_size(11).w_fill().truncate();
                                    }
                                    reload = icon(ui, "刷新模型和额度", I::Refresh);
                                });
                                let (choice, preview) = ModelList {
                                    models_state,
                                    provider,
                                    selected: selected.model.as_deref(),
                                    footer: &footer,
                                    list_height,
                                    dark: theme.is_dark(),
                                }
                                .show(ui, filter_ui, expanded);
                                model = choice;
                                if !efforts.is_empty() {
                                    effort = effort_select(
                                        ui,
                                        &efforts,
                                        selected.reasoning_effort.as_deref(),
                                    );
                                }
                                if !handoff {
                                    ui.text("切换模型可能影响提示缓存。")
                                        .muted()
                                        .text_sm()
                                        .w_fill();
                                }
                                if choices.is_some_and(|c| !c.models.is_empty()) {
                                    ui.menu_separator();
                                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                                        ui.text(preview)
                                            .muted()
                                            .text_size(11)
                                            .w_fill()
                                            .truncate()
                                            .tooltip(preview);
                                        ui.text("↑↓   ↵").muted().text_size(11);
                                    });
                                }
                            });
                        });
                        if rail.is_some() {
                            ui.close_popover();
                        }
                    })
                })
        });
        if reload {
            self.query_agent(&current, false, true);
            self.query_agent(&current, true, true);
        }
        if let Some(model) = model {
            self.composer.models.choose(&key, &current, model, None);
            self.composer.model_filter.clear();
        }
        if let Some(effort) = effort {
            self.set_reasoning_effort(&key, &current, effort);
            self.composer.model_filter.clear();
        }
        if let Some(RailAction::Providers) = rail {
            self.provider_settings(ui, provider_profile.as_deref());
        }
        if let Some(RailAction::Agents) = rail {
            self.open_fleet_view(crate::agents::FleetView::Agents);
        }
        if let Some(RailAction::Switch(name)) = rail {
            if let Some(session) = session {
                self.branch = 2;
                self.branch_agent.clone_from(&name);
                self.editing = format!("{} · {}", session.title, name);
                self.branch_prompt.clear();
                ui.open_dialog(("branch", self.pane));
            } else {
                self.composer.models.bind(&key, &name);
                self.composer.model_filter.clear();
                self.composer.models.expanded = false;
                self.query_agent(&name, false, false);
                self.agent = name;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_follow_the_first_prompt_and_retries_without_crossing_agents() {
        let mut composer = Composer::default();
        composer.models.choose(
            NEW_SESSION,
            "codex",
            Some("demo".into()),
            Some("high".into()),
        );
        composer.move_new_draft("a");
        let call = composer.submission("a".into(), "hello", None);
        let retry = composer.submission("a".into(), "hello", Some(&call));
        let (Call::SubmitWithOptions { id, options, .. }, Call::SubmitWithOptions { id: id2, .. }) =
            (&call, retry)
        else {
            panic!("expected options");
        };
        assert_eq!(id, &id2);
        assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
        assert!(matches!(
            composer.submission("b".into(), "hello", None),
            Call::Submit { .. }
        ));
        assert!(matches!(
            composer.submission(NEW_SESSION.into(), "hello", None),
            Call::Submit { .. }
        ));
        composer.models.bind("a", "other");
        assert!(matches!(
            composer.submission("a".into(), "hello", None),
            Call::Submit { .. }
        ));
    }

    #[test]
    fn draft_memories_follow_first_prompt_with_turn_options() {
        use aster_protocol::{Memory, MemoryScope};
        let note = Memory {
            scope: MemoryScope::Host,
            id: "host-note".into(),
            revision: 2,
            title: "Host note".into(),
            text: "shared".into(),
            deleted: false,
            updated: 1,
        };
        let mut composer = Composer::default();
        composer
            .drafts
            .entry(NEW_SESSION.into())
            .or_default()
            .notes
            .push(note.clone());
        composer.models.choose(
            NEW_SESSION,
            "codex",
            Some("demo".into()),
            Some("high".into()),
        );
        composer.move_new_draft("a");
        let call = composer.submission("a".into(), "hello", None);
        let Call::SubmitWithOptions {
            session,
            memories,
            options,
            ..
        } = call
        else {
            panic!("expected options");
        };
        assert_eq!(session, "a");
        assert_eq!(memories, vec![note.reference()]);
        assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
    }

    #[test]
    fn provider_windows_show_remaining_and_expire() {
        let row = RateLimitWindow {
            window_duration_mins: Some(300),
            used_percent: 95,
            resets_at: Some(4300),
        };
        assert_eq!(
            quota_label(&row, 220, false).as_deref(),
            Some("5 小时  剩余 5%  1 小时 8 分后重置")
        );
        assert_eq!(quota_label(&row, 4300, false), None);
    }
}
