//! Model and rate-limit reads run outside the conversation queue. A choice
//! belongs to a draft on a particular host and agent, never to the global UI.
use super::*;
use aster_protocol::{RateLimitWindow, TurnChoices, TurnModel, TurnOptions};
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
    chosen: BTreeMap<String, (String, TurnOptions)>,
    models: BTreeMap<String, Option<TurnChoices>>,
    limits: BTreeMap<String, Vec<RateLimitWindow>>,
    models_at: BTreeMap<String, Instant>,
    limits_at: BTreeMap<String, Instant>,
}

impl Picker {
    pub(super) fn move_new_draft(&mut self, session: &str) {
        if let Some(choice) = self.chosen.remove(NEW_SESSION) {
            self.chosen.insert(session.to_owned(), choice);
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
        }
    }
    pub(super) fn choose(
        &mut self,
        key: &str,
        agent: &str,
        model: Option<String>,
        reasoning_effort: Option<String>,
    ) {
        if model.is_some() || reasoning_effort.is_some() {
            self.chosen.insert(
                key.to_owned(),
                (
                    agent.to_owned(),
                    TurnOptions {
                        model,
                        reasoning_effort,
                    },
                ),
            );
        } else {
            self.chosen.remove(key);
        }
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
    fn invalidate(&mut self, agent: &str) {
        self.models.remove(agent);
        self.limits.remove(agent);
        self.models_at.remove(agent);
        self.limits_at.remove(agent);
        self.chosen.retain(|_, (owner, _)| owner != agent);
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
    pub(crate) fn clear_options(&mut self, key: &str) {
        self.models.chosen.remove(key);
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
        let picker = &mut self.composer.models;
        let mut selection = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .w(224)
            .children(|ui| {
                ui.text("推理强度").font_semibold().text_sm();
                let tick = |active| if active { I::Check } else { I::Minus };
                if ui
                    .menu_item("默认")
                    .icon(tick(choice.reasoning_effort.is_none()))
                    .clicked()
                {
                    selection = Some((choice.model.clone(), None));
                }
                if let Some(model) = picker
                    .current(key, agent)
                    .filter(|m| !m.reasoning_efforts.is_empty())
                {
                    for effort in &model.reasoning_efforts {
                        if ui
                            .menu_item(effort_label(effort))
                            .icon(tick(choice.reasoning_effort.as_ref() == Some(effort)))
                            .clicked()
                        {
                            selection = Some((Some(model.model.clone()), Some(effort.clone())));
                        }
                    }
                } else if picker.models.contains_key(agent) {
                    ui.text("当前模型没有提供可调的推理级别。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    ui.text("正在读取模型能力…").text_sm().muted();
                }
            });
        if let Some((model, effort)) = selection {
            picker.choose(key, agent, model, effort);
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
        let key = session.map_or(NEW_SESSION, |s| &s.id);
        self.composer.models.bind(key, &current);
        let selected = self.composer.models.selected(key);
        let fallback = self
            .view
            .agent_details
            .iter()
            .find(|a| a.name == current && !a.model.is_empty())
            .map_or_else(|| Self::agent_name(&current), |a| a.model.as_str());
        let displayed = selected.model.as_deref().unwrap_or(fallback);
        let max_len = if narrow { 11 } else { 28 };
        let mut title: String = displayed.chars().take(max_len).collect();
        if displayed.chars().count() > max_len {
            title.push('…');
        }
        let button = ui
            .button(&title)
            .icon(I::Cpu)
            .icon_end(I::ChevronDown)
            .small()
            .link()
            .tooltip(if handoff {
                "选择模型或切换 Agent"
            } else {
                "选择模型；切换模型可能影响提示缓存"
            });
        let trigger = if narrow && (self.pane != 0 || self.dense) {
            button.icon_only()
        } else {
            button
        }
        .response();
        if trigger.clicked() {
            self.query_agent(&current, false, false);
        }
        let info = self.view.agent_details.iter().find(|a| a.name == current);
        let project = session.map_or(self.new_project.as_str(), |s| {
            s.project.as_deref().unwrap_or_default()
        });
        let mut choice = None;
        let mut model = None;
        let mut manage = false;
        let mut reload = false;
        let height = (ui.window_size().1 * 0.45).clamp(120., 360.);
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(292)
            .children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    let provider = info
                        .map(|a| {
                            if a.provider.is_empty() {
                                &a.name
                            } else {
                                &a.provider
                            }
                        })
                        .unwrap_or(&current);
                    ui.text(format!("{provider} · 模型"))
                        .font_semibold()
                        .text_sm()
                        .w_fill()
                        .truncate();
                    if icon(ui, "刷新模型和额度", I::Refresh) {
                        reload = true;
                    }
                });
                ui.scroll().w_fill().max_h(height).children(|ui| {
                    if ui
                        .menu_item("使用主机默认设置")
                        .icon(if selected.model.is_none() {
                            I::Check
                        } else {
                            I::Cpu
                        })
                        .clicked()
                    {
                        model = Some(None);
                    }
                    match self.composer.models.models.get(&current) {
                        None => {
                            ui.text("正在读取可用模型…").text_sm().muted();
                        }
                        Some(None) => {
                            ui.text("未能读取模型，可继续使用主机默认设置。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                        Some(Some(items)) if items.models.is_empty() => {
                            ui.text("主机未开放其他模型").text_sm().muted();
                        }
                        Some(Some(items)) => {
                            for item in &items.models {
                                let label = if item.display_name.is_empty() {
                                    &item.model
                                } else {
                                    &item.display_name
                                };
                                if ui
                                    .menu_item(label)
                                    .icon(if selected.model.as_ref() == Some(&item.model) {
                                        I::Check
                                    } else {
                                        I::Cpu
                                    })
                                    .clicked()
                                {
                                    model = Some(Some(item.model.clone()));
                                }
                            }
                        }
                    }
                    ui.menu_separator();
                    if handoff {
                        ui.text(if session.is_some() {
                            "交接给其他 Agent"
                        } else {
                            "切换 Agent"
                        })
                        .muted()
                        .text_sm();
                        for name in self.view.project_agents(project) {
                            if ui
                                .menu_item(name)
                                .icon(if name == &current { I::Check } else { I::Cpu })
                                .clicked()
                                && name != &current
                            {
                                choice = Some(name.clone());
                            }
                        }
                    } else {
                        ui.text("切换模型可能影响提示缓存。")
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                });
                ui.menu_separator();
                if ui.menu_item("管理 Agent").icon(I::Settings).clicked() {
                    manage = true;
                }
            });
        if reload {
            self.query_agent(&current, false, true);
            self.query_agent(&current, true, true);
        }
        if let Some(model) = model {
            self.composer.models.choose(key, &current, model, None);
        }
        if manage {
            self.open(Page::Agents);
        }
        if let Some(name) = choice {
            if let Some(session) = session {
                self.branch = 2;
                self.branch_agent.clone_from(&name);
                self.editing = format!("{} · {}", session.title, name);
                self.branch_prompt.clear();
                ui.open_dialog(("branch", self.pane));
            } else {
                self.composer.models.bind(key, &name);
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
