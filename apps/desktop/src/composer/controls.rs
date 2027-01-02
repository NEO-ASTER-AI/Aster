use super::*;
use aster_protocol::{ContextUsage, PermissionMode, TurnModel};
use cpui::Key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendMode {
    Send,
    Stop,
}

fn send_mode(busy: bool, paused: bool, draft_empty: bool, has_current_task: bool) -> SendMode {
    if (busy || paused) && draft_empty && has_current_task {
        SendMode::Stop
    } else {
        SendMode::Send
    }
}

fn can_escape_stop(role: Role, card: Option<&Card>) -> bool {
    role.can_run()
        && card.is_some_and(|card| card.state == "running" && card.current_task.is_some())
}

fn running_placeholder(can_escape_stop: bool) -> &'static str {
    if can_escape_stop {
        "排队一条消息，或补充到当前轮…（Esc 停止）"
    } else {
        "排队一条消息，或补充到当前轮…"
    }
}

fn enter_sends(send_on_enter: bool, focused: bool, shift: bool, preedit: &str) -> bool {
    send_on_enter && focused && !shift && preedit.is_empty()
}

fn send_requested(command: bool, plain_enter: bool, blocked: bool) -> bool {
    !blocked && (command || plain_enter)
}

fn permission_mode_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Default => "默认",
        PermissionMode::AcceptEdits => "接受编辑",
        PermissionMode::Auto => "自动",
        PermissionMode::Plan => "计划",
        PermissionMode::FullAccess => "完全访问",
    }
}

fn permission_mode_icon(mode: PermissionMode) -> I {
    match mode {
        PermissionMode::Default => I::Shield,
        PermissionMode::AcceptEdits => I::Edit,
        PermissionMode::Auto => I::ShieldCheck,
        PermissionMode::Plan => I::Eye,
        PermissionMode::FullAccess => I::Warning,
    }
}

/// Kettu's Shift+Tab cycle: full access is skipped unless it is already active
/// (from which cycling wraps back to the first non-full mode).
fn next_permission_mode(modes: &[PermissionMode], current: PermissionMode) -> PermissionMode {
    let enabled: Vec<PermissionMode> = modes
        .iter()
        .copied()
        .filter(|mode| *mode != PermissionMode::FullAccess || *mode == current)
        .collect();
    if enabled.is_empty() {
        return current;
    }
    let next = enabled
        .iter()
        .position(|mode| *mode == current)
        .map_or(0, |at| (at + 1) % enabled.len());
    enabled[next]
}

/// Context-window occupancy is distinct from turn usage. Both values must come
/// from the host; a recent turn's token total is not silently reused as occupancy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextWindow {
    pub limit: i64,
    pub used: Option<i64>,
}

impl ContextWindow {
    fn valid_used(&self) -> Option<i64> {
        (self.limit > 0)
            .then_some(self.used)
            .flatten()
            .filter(|used| *used >= 0)
    }

    fn remaining(&self) -> Option<i64> {
        self.valid_used()
            .map(|used| self.limit.saturating_sub(used).max(0))
    }

    fn fraction(&self) -> Option<f64> {
        self.valid_used()
            .map(|used| (used as f64 / self.limit as f64).clamp(0.0, 1.0))
    }
}

/// Resolve the context window only when the event's model still matches the
/// currently selected model. Switching models must not reuse an old window.
fn context_window(
    selected_model: Option<&TurnModel>,
    latest_usage: Option<&Usage>,
    latest_context: Option<&ContextUsage>,
    current_model_name: &str,
) -> Option<ContextWindow> {
    let context = latest_context?;
    if context.limit <= 0 {
        return None;
    }
    if !context.model.is_empty() {
        if context.model != current_model_name {
            return None;
        }
        if selected_model.is_some_and(|model| model.model != context.model) {
            return None;
        }
        if latest_usage.is_some_and(|usage| !usage.model.is_empty() && usage.model != context.model)
        {
            return None;
        }
    }
    Some(ContextWindow {
        limit: context.limit,
        used: context.used.filter(|used| *used >= 0),
    })
}

#[derive(Clone, Debug)]
pub(crate) struct ContextDetails {
    pub provider: String,
    pub model: String,
    pub window: Option<ContextWindow>,
    pub latest_turn: Option<Usage>,
    pub session: Option<crate::thread::usage::UsageTotals>,
    pub recent: Option<i64>,
}

fn usage_breakdown(ui: &mut Ui<'_>, title: String, input: i64, cached: i64, output: i64) {
    ui.text(format!("{title} {} tokens", input.saturating_add(output)))
        .font_semibold()
        .text_sm();
    ui.description_list().children(|list| {
        list.item("输入（含缓存）").text(input);
        list.item("输出").text(output);
        list.item("缓存读取").text(cached);
        // Neither turn nor aggregate Usage exposes cache-write tokens.
        list.item("缓存写入").text("未知");
        list.item("缓存命中率").text(if input > 0 {
            format!(
                "{:.0}%",
                (cached.max(0) as f64 / input as f64).clamp(0.0, 1.0) * 100.0
            )
        } else {
            "未知".into()
        });
    });
}

/// Presentational adapter for the composer. `latest_turn` and `session` have
/// deliberately separate inputs so session totals cannot stand in for a turn.
pub(crate) fn context_button(ui: &mut Ui<'_>, details: &ContextDetails) -> bool {
    let label = match details.window.as_ref() {
        Some(window) if window.fraction().is_some() => format!(
            "上下文已使用 {:.0}%",
            window.fraction().unwrap_or_default() * 100.0
        ),
        Some(_) => "上下文已用未知".to_owned(),
        None => "上下文窗口未知".to_owned(),
    };
    let mut open_usage = false;
    let trigger = ui
        .button(label)
        .icon(I::Cpu)
        .small()
        .ghost()
        .tooltip("查看当前模型的上下文窗口与真实 Token 用量")
        .response();
    ui.popover(&trigger)
        .side(cpui::Side::Top)
        .align(cpui::Align::End)
        .w(390.)
        .children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.text("上下文").font_semibold();
            ui.text(if details.provider.is_empty() {
                details.model.clone()
            } else {
                format!("{}/{}", details.provider, details.model)
            })
            .muted()
            .text_sm()
            .w_fill();
            if let Some(fraction) = details.window.as_ref().and_then(ContextWindow::fraction) {
                ui.progress(fraction);
            }
            ui.description_list().children(|list| {
                list.item("窗口上限").text(
                    details
                        .window
                        .as_ref()
                        .filter(|window| window.limit > 0)
                        .map_or_else(
                            || "未知".into(),
                            |window| crate::metrics::tokens(window.limit),
                        ),
                );
                list.item("已用").text(
                    details
                        .window
                        .as_ref()
                        .and_then(ContextWindow::valid_used)
                        .map_or_else(|| "未知".into(), crate::metrics::tokens),
                );
                list.item("剩余").text(
                    details
                        .window
                        .as_ref()
                        .and_then(ContextWindow::remaining)
                        .map_or_else(|| "未知".into(), crate::metrics::tokens),
                );
            });
            if details
                .window
                .as_ref()
                .and_then(ContextWindow::remaining)
                .is_none()
            {
                ui.text("当前协议未提供完整的真实窗口上限与已用量；未知不按 0 计算。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            if let Some(usage) = &details.latest_turn {
                usage_breakdown(
                    ui,
                    "最近回合".into(),
                    usage.input,
                    usage.cached,
                    usage.output,
                );
            } else {
                ui.text("最近回合用量未知").muted().text_sm();
            }
            if let Some(usage) = &details.session {
                usage_breakdown(
                    ui,
                    format!("本会话（{} 轮）", usage.turns),
                    usage.input,
                    usage.cached,
                    usage.output,
                );
            } else {
                ui.text("本会话用量未知").muted().text_sm();
            }
            if let Some(count) = details.recent {
                ui.text(format!(
                    "近 5 小时 {} tokens",
                    crate::metrics::tokens(count)
                ))
                .muted()
                .text_sm();
            }
            ui.menu_separator();
            if ui
                .button("查看完整用量")
                .small()
                .ghost()
                .icon(I::History)
                .clicked()
            {
                open_usage = true;
                ui.close_popover();
            }
        });
    open_usage
}

const SEND_GUARD_DIALOGS: &[&str] = &[
    "memories",
    "context-tray",
    "reviews",
    "file-changes",
    "progress",
    "new",
    "commands",
    "edit-queued",
    "rename",
    "branch",
    "session-actions",
    "questions",
    "send-model",
    "register-project",
    "project-access",
    "local-provider",
    "overview-delete",
];

impl Desktop {
    pub(crate) fn request_composer_focus(&mut self, key: &str) {
        self.composer_focus_target = Some(key.to_owned());
    }

    fn take_composer_focus_request(&mut self, key: &str) -> bool {
        if self.composer_focus_target.as_deref() != Some(key) {
            return false;
        }
        self.composer_focus_target = None;
        true
    }

    fn send_on_enter(&self) -> bool {
        self.changes
            .as_ref()
            .map(|s| s.last.send_on_enter)
            .unwrap_or(false)
    }

    fn send_blocked(&self, ui: &Ui<'_>) -> bool {
        SEND_GUARD_DIALOGS
            .iter()
            .any(|id| (0..9u8).any(|pane| ui.is_dialog_open((*id, pane))))
            || ui.is_dialog_open("nav")
            || ui.is_dialog_open("tree-rename")
    }

    fn send_shortcut(&self, ui: &mut Ui<'_>) -> bool {
        // CPUI text areas reserve Enter. Consume the command chord, or plain Enter
        // when the user opted in, before the editor handles it; leave Shift+Enter
        // and IME composition alone.
        let command = Shortcut::command(Key::Enter);
        let focused = self
            .composer
            .input
            .as_ref()
            .is_some_and(|r| ui.key_pressed_on(r, Key::Enter));
        let command_pressed = (focused && ui.input().shortcuts.contains(&command))
            || (!self.split_active
                && self.panel.chat()
                && !self.browser.side
                && ui.shortcut_pressed(command));
        let plain = enter_sends(
            self.send_on_enter(),
            focused,
            ui.input().shift,
            &ui.input().preedit,
        );
        if !send_requested(command_pressed, plain, self.send_blocked(ui)) {
            return false;
        }
        ui.take_key(Key::Enter)
    }

    fn set_compose_workflow(&mut self, workflow: bool) {
        if workflow == self.composer.compose_workflow {
            return;
        }
        self.composer.compose_workflow = workflow;
        if workflow {
            self.run(Call::Workflow {
                action: aster_protocol::FlowAction::List,
            });
        } else {
            self.composer.selected_workflow = None;
        }
    }

    fn workflow_picker(&mut self, ui: &mut Ui<'_>) {
        let catalog = self.studio.workflow_catalog();
        if let Some(id) = &self.composer.selected_workflow
            && !catalog.is_empty()
            && !catalog.iter().any(|(cid, _)| cid == id)
        {
            self.composer.selected_workflow = None;
        }
        let selected = self.composer.selected_workflow.clone();
        let selected_name = selected
            .as_ref()
            .and_then(|id| catalog.iter().find(|(cid, _)| cid == id))
            .map(|(_, name)| name.clone());
        let label = selected_name.unwrap_or_else(|| "选择工作流".to_owned());
        let dark = ui.theme().is_dark();
        ui.row().w_fill().items_center().gap(6.).children(|ui| {
            ui.icon(I::Diagram)
                .size(15.)
                .text_color(design::blue_ink(dark));
            ui.text("工作流").text_sm().muted();
            let trigger = ui
                .button(&label)
                .icon_end(I::ChevronDown)
                .small()
                .ghost()
                .tooltip("选择要运行的工作流")
                .response();
            if trigger.clicked() && catalog.is_empty() {
                self.run(Call::Workflow {
                    action: aster_protocol::FlowAction::List,
                });
            }
            let mut pick = None;
            let mut manage = false;
            ui.popover(&trigger)
                .side(cpui::Side::Top)
                .w(280.)
                .children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    if catalog.is_empty() {
                        ui.text("还没有可用的工作流。在工作室中创建后即可在这里选择。")
                            .text_sm()
                            .muted()
                            .w_fill();
                        if ui.button("去管理工作流").small().outline().clicked() {
                            manage = true;
                            ui.close_popover();
                        }
                    } else {
                        ui.menu_label("选择工作流");
                        for (id, name) in &catalog {
                            if ui
                                .menu_item(name)
                                .icon(if selected.as_ref() == Some(id) {
                                    I::Check
                                } else {
                                    I::Diagram
                                })
                                .clicked()
                            {
                                pick = Some(id.clone());
                                ui.close_popover();
                            }
                        }
                    }
                });
            if let Some(id) = pick {
                self.composer.selected_workflow = Some(id);
            }
            if manage {
                self.open_studio(studio::Destination::Workflows);
            }
        });
    }

    fn permission_details(&mut self, ui: &mut Ui<'_>, key: &str, agent: &str) {
        let protocol = self
            .view
            .agent_details
            .iter()
            .find(|info| info.name == agent)
            .map(|info| info.protocol.as_str());
        let Some((current, modes)) = self.composer.permission_mode_state(key, agent, protocol)
        else {
            // Like Kettu, agents without a supported permission option hide
            // the control rather than showing a cosmetic mode picker.
            return;
        };
        let label = permission_mode_label(current);
        let base_theme = ui.theme();
        let dark = base_theme.is_dark();
        let mut button_theme = base_theme;
        button_theme.radius = 999.;
        button_theme.radius_sm = 999.;
        button_theme.control_height_sm = 28.;
        if current == PermissionMode::FullAccess {
            button_theme.foreground = base_theme.danger;
            button_theme.muted = base_theme.danger.alpha(if dark { 0.16 } else { 0.10 });
        } else {
            button_theme.foreground = base_theme.muted_foreground;
        }
        let trigger = ui.with_theme(button_theme, |ui| {
            ui.button(label)
                .icon(permission_mode_icon(current))
                .small()
                .ghost()
                .tooltip("权限模式（Shift+Tab 切换）")
                .response()
        });

        let shift_tab = Shortcut::new(Key::Tab).shift();
        let mut picked = None;
        let mut handled_shift_tab = false;
        let mut menu_open = false;
        let mut menu_theme = base_theme;
        menu_theme.spacing = 4.;
        menu_theme.row_height = 30.;
        menu_theme.font_size = 13.;

        ui.with_theme(menu_theme, |ui| {
            ui.popover(&trigger)
                .side(cpui::Side::Top)
                .align(cpui::Align::Start)
                .w(240.)
                .children(|ui| {
                    menu_open = true;
                    crate::navigation::PopupScope::open(ui);
                    ui.row()
                        .w_fill()
                        .h(24.)
                        .items_center()
                        .px(4)
                        .gap(8)
                        .children(|ui| {
                            ui.text("权限模式")
                                .text_sm()
                                .text_color(base_theme.muted_foreground);
                            ui.spacer();
                            ui.text("Shift Tab 切换模式")
                                .text_size(11.)
                                .text_color(base_theme.muted_foreground);
                        });
                    let mut number_pick = None;
                    ui.column().w_fill().gap(1).children(|ui| {
                        for (index, mode) in modes.iter().copied().enumerate() {
                            if mode == PermissionMode::FullAccess {
                                ui.menu_separator();
                            }
                            let selected = mode == current;
                            let mut row_theme = menu_theme;
                            row_theme.accent = base_theme.foreground;
                            let clicked = ui.with_theme(row_theme, |ui| {
                                let item = ui
                                    .menu_item(permission_mode_label(mode))
                                    .icon(permission_mode_icon(mode));
                                let item = if mode == PermissionMode::FullAccess {
                                    item.danger()
                                } else {
                                    item
                                };
                                let item = if selected {
                                    item.checked(true)
                                } else if index < 9 {
                                    item.shortcut(Shortcut::new(char::from(b'1' + index as u8)))
                                } else {
                                    item
                                };
                                item.clicked()
                            });
                            if clicked {
                                picked = Some(mode);
                            }
                            if index < 9
                                && ui
                                    .shortcut_pressed(Shortcut::new(char::from(b'1' + index as u8)))
                            {
                                number_pick = Some(mode);
                            }
                        }
                    });
                    let shift_pressed = ui.input().keys.contains(&Key::Tab)
                        && ui.input().shortcuts.contains(&shift_tab);
                    if shift_pressed {
                        ui.take_key(Key::Tab);
                        handled_shift_tab = true;
                        // Shift+Tab cycles in place and keeps the menu open.
                        picked = Some(next_permission_mode(modes, current));
                    } else if let Some(mode) = number_pick.or(picked) {
                        picked = Some(mode);
                        ui.close_popover();
                    }
                });
        });

        if !handled_shift_tab
            && !menu_open
            && ui.input().shortcuts.contains(&shift_tab)
            && (trigger.focused()
                || self
                    .composer
                    .input
                    .as_ref()
                    .is_some_and(|input| input.focused()))
        {
            ui.take_key(Key::Tab);
            picked = Some(next_permission_mode(modes, current));
        }
        if let Some(mode) = picked {
            self.composer.choose_permission_mode(key, agent, mode);
        }
    }

    fn recent_prompt_menu(&mut self, ui: &mut Ui<'_>, session: Option<&Session>) {
        if session.is_none() {
            return;
        }
        let mut prompts = Vec::new();
        for task in self.view.history.iter().rev() {
            let prompt = task.prompt.trim();
            if prompt.is_empty() || prompts.iter().any(|seen: &String| seen == prompt) {
                continue;
            }
            prompts.push(prompt.to_owned());
            if prompts.len() == 6 {
                break;
            }
        }
        if prompts.is_empty() {
            return;
        }

        let trigger = ui
            .button("历史提示词")
            .icon(I::History)
            .small()
            .ghost()
            .icon_only()
            .tooltip("重用本会话的历史提示词")
            .response();
        let mut picked = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .w(330.)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.menu_label("本会话最近的提示词");
                for prompt in &prompts {
                    let title: String = prompt
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(48)
                        .collect();
                    let title = if title.is_empty() {
                        "（空行开头的提示词）".to_owned()
                    } else {
                        title
                    };
                    if ui
                        .menu_item(title)
                        .icon(I::History)
                        .tooltip(prompt)
                        .clicked()
                    {
                        picked = Some(prompt.clone());
                        ui.close_popover();
                    }
                }
            });
        if let Some(prompt) = picked {
            if self.draft.trim().is_empty() {
                self.draft = prompt;
            } else {
                if !self.draft.ends_with('\n') {
                    self.draft.push_str("\n\n");
                }
                self.draft.push_str(&prompt);
            }
        }
    }

    fn local_host(&self) -> bool {
        self.current.kind() == HostType::Local
            || self.local_agents.is_some()
            || self.managed_address.as_deref() == Some(self.address.as_str())
            || self.address.contains("127.0.0.1")
            || self.address.contains("localhost")
    }

    fn location_strip(&mut self, ui: &mut Ui<'_>, session: Option<&Session>, narrow: bool) {
        let t = ui.theme();
        let dark = t.is_dark();
        let id = session.map_or_else(
            || self.new_project.clone(),
            |s| s.project.clone().unwrap_or_default(),
        );
        let title = self
            .view
            .project(&id)
            .map_or("Agent 默认目录", |p| &p.title)
            .to_owned();
        let display: String = if session.is_none() && id.is_empty() {
            "选择项目".to_owned()
        } else {
            title.chars().take(if narrow { 10 } else { 25 }).collect()
        };
        let agent = session.map_or_else(|| self.agent.clone(), |s| s.agent.clone());
        let session_key = session.map_or(NEW_SESSION, |session| session.id.as_str());
        let worktree = session.and_then(|s| s.worktree.clone());
        let is_session = session.is_some();
        let projects: Vec<(String, String)> = self
            .view
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.title.clone()))
            .collect();
        let can_register = self.can_register();
        let host_label = if self.local_host() {
            "本机".to_owned()
        } else {
            self.host_name().chars().take(16).collect()
        };
        let host_icon = self.host_icon();
        let host_display = self.host_name().to_owned();
        let online = !self.view.version.is_empty() && !self.offline;
        let address = self.address.clone();
        let compact = narrow && ui.available_width() < 420.;
        let mut usage = false;
        let mut open_registration = false;
        let mut open_github_registration = false;
        let mut set_project = None;
        let mut new_draft = false;
        let mut switch_mode = None;
        ui.row()
            .w_fill()
            .items_center()
            .h(if self.dense { 30. } else { 36. })
            .bg(design::composer_tray(dark))
            .rounded_b(15.)
            .px(8.)
            .gap(4.)
            .children(|ui| {
                let mut muted = t;
                muted.foreground = t.muted_foreground;
                // The tray only reports the host: opening the host page here would drop the
                // session the user is composing in.
                let host_trigger = ui.with_theme(muted, |ui| {
                    let button = ui
                        .button(&host_label)
                        .icon(host_icon)
                        .small()
                        .ghost()
                        .tooltip(&address);
                    (if compact { button.icon_only() } else { button }).response()
                });
                ui.popover(&host_trigger)
                    .side(cpui::Side::Top)
                    .w(240.)
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        ui.menu_label("当前主机");
                        ui.text(&host_display).font_semibold().w_fill().truncate();
                        ui.text(&address).text_sm().muted().w_fill().truncate();
                        ui.text(if online { "已连接" } else { "未连接" })
                            .text_sm()
                            .muted()
                            .w_fill();
                        ui.text("可在「设置 → 电脑」中切换电脑。")
                            .text_sm()
                            .muted()
                            .w_fill();
                    });
                let mut project_theme = t;
                project_theme.foreground = if id.is_empty() {
                    t.muted_foreground
                } else {
                    design::blue_ink(dark)
                };
                let trigger = ui.with_theme(project_theme, |ui| {
                    ui.button(&display)
                        .icon(if worktree.is_some() {
                            I::Worktree
                        } else {
                            I::Folder
                        })
                        .small()
                        .ghost()
                        .tooltip(&title)
                        .response()
                });
                if is_session {
                    ui.popover(&trigger)
                        .side(cpui::Side::Top)
                        .w(260.)
                        .children(|ui| {
                            crate::navigation::PopupScope::open(ui);
                            ui.menu_label(format!("当前项目 · {title}"));
                            if let Some(tree) = &worktree {
                                ui.text(format!("工作树 · {tree}"))
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            }
                            ui.menu_separator();
                            if ui.menu_item("为此项目新建草稿会话").icon(I::Plus).clicked()
                            {
                                new_draft = true;
                                ui.close_popover();
                            }
                            if can_register
                                && ui
                                    .menu_item("打开项目目录")
                                    .icon(I::FolderPlus)
                                    .shortcut(Shortcut::command('o'))
                                    .clicked()
                            {
                                open_registration = true;
                                ui.close_popover();
                            }
                            if can_register
                                && ui
                                    .menu_item("从 GitHub 拉取...")
                                    .icon(I::GitBranch)
                                    .clicked()
                            {
                                open_github_registration = true;
                                ui.close_popover();
                            }
                        });
                } else {
                    let filter_ui = &mut self.composer.project_filter;
                    ui.popover(&trigger)
                        .side(cpui::Side::Bottom)
                        .w(280.)
                        .children(|ui| {
                            crate::navigation::PopupScope::open(ui);
                            ui.text_input(filter_ui)
                                .icon(I::Search)
                                .small()
                                .autofocus()
                                .placeholder("搜索项目…")
                                .clearable()
                                .w_fill();
                            if ui
                                .menu_item("无项目")
                                .icon(if id.is_empty() { I::Check } else { I::Folder })
                                .clicked()
                            {
                                set_project = Some(String::new());
                                ui.close_popover();
                            }
                            let query = filter_ui.trim().to_lowercase();
                            for (pid, ptitle) in &projects {
                                if !query.is_empty()
                                    && !ptitle.to_lowercase().contains(&query)
                                    && !pid.to_lowercase().contains(&query)
                                {
                                    continue;
                                }
                                if ui
                                    .menu_item(ptitle)
                                    .icon(if &id == pid { I::Check } else { I::Folder })
                                    .clicked()
                                {
                                    set_project = Some(pid.clone());
                                    ui.close_popover();
                                }
                            }
                            ui.menu_separator();
                            if can_register
                                && ui
                                    .menu_item("打开项目目录")
                                    .icon(I::FolderPlus)
                                    .shortcut(Shortcut::command('o'))
                                    .clicked()
                            {
                                open_registration = true;
                                ui.close_popover();
                            }
                            if can_register
                                && ui
                                    .menu_item("从 GitHub 拉取...")
                                    .icon(I::GitBranch)
                                    .clicked()
                            {
                                open_github_registration = true;
                                ui.close_popover();
                            }
                        });
                }
                let work_tip = "会话在哪里工作";
                let work_icon = if worktree.is_some() {
                    I::Worktree
                } else {
                    I::GitBranch
                };
                if is_session {
                    // An existing session cannot change where it works: this is information,
                    // so it stays a tooltip instead of a button that opens a popover.
                    ui.with_theme(muted, |ui| {
                        ui.icon(work_icon)
                            .size(15.)
                            .tooltip(work_tip)
                            .aria_label(work_tip)
                            .response();
                    });
                } else {
                    let work_trigger = ui.with_theme(muted, |ui| {
                        ui.button(work_tip)
                            .icon(work_icon)
                            .small()
                            .ghost()
                            .icon_only()
                            .tooltip(work_tip)
                            .response()
                    });
                    let work_title = title.clone();
                    let work_id = id.clone();
                    let work_tree = worktree.clone();
                    ui.popover(&work_trigger)
                        .side(cpui::Side::Top)
                        .w(260.)
                        .children(|ui| {
                            crate::navigation::PopupScope::open(ui);
                            ui.menu_label("会话工作位置");
                            ui.text(if work_id.is_empty() {
                                "Agent 默认目录".to_owned()
                            } else {
                                format!("项目目录 · {work_title}")
                            })
                            .text_sm()
                            .w_fill();
                            if let Some(tree) = &work_tree {
                                ui.text(format!("工作树 · {tree}"))
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            }
                            ui.text("新会话会在所选项目目录中运行；可在左侧切换项目。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        });
                }
                ui.spacer();
                if is_session {
                    let selected = self.composer.models.current_model(session_key, &agent);
                    let latest = self
                        .view
                        .turn_usage
                        .as_ref()
                        .and_then(|usage| usage.latest());
                    let latest_context = self
                        .view
                        .turn_usage
                        .as_ref()
                        .and_then(|usage| usage.latest_context(&self.view.history));
                    let model = selected
                        .map(|model| model.model.clone())
                        .or_else(|| latest.map(|usage| usage.model.clone()))
                        .filter(|model| !model.is_empty())
                        .unwrap_or_else(|| agent.clone());
                    let window = context_window(selected, latest, latest_context, &model);
                    let details = ContextDetails {
                        provider: self
                            .view
                            .agent_details
                            .iter()
                            .find(|info| info.name == agent)
                            .map(|info| info.provider.clone())
                            .or_else(|| latest.map(|usage| usage.provider.clone()))
                            .unwrap_or_default(),
                        model,
                        window,
                        latest_turn: latest.cloned(),
                        session: self
                            .view
                            .turn_usage
                            .as_ref()
                            .and_then(|usage| usage.total()),
                        recent: self.metrics.recent,
                    };
                    if context_button(ui, &details) {
                        usage = true;
                    }
                    if let Some(clicked) = self.quota(ui, &agent, true) {
                        usage |= clicked;
                    }
                } else {
                    ui.row()
                        .bg(t.muted)
                        .rounded(999.)
                        .p(2.)
                        .gap(2.)
                        .children(|ui| {
                            let active = !self.composer.compose_workflow;
                            let mut active_theme = t;
                            active_theme.radius = 999.;
                            active_theme.control_height_sm = 22.;
                            active_theme.accent = design::composer_card(dark);
                            active_theme.accent_hover = design::composer_card(dark);
                            active_theme.accent_active = design::composer_card(dark);
                            active_theme.accent_foreground = t.foreground;
                            let mut idle_theme = t;
                            idle_theme.radius = 999.;
                            idle_theme.control_height_sm = 22.;
                            idle_theme.foreground = t.muted_foreground;
                            idle_theme.muted = t.surface.mix(t.muted_foreground, 0.14);
                            let chat = if active {
                                ui.with_theme(active_theme, |ui| {
                                    let button = ui
                                        .button("对话")
                                        .icon(I::MessageSquare)
                                        .small()
                                        .primary()
                                        .tooltip("对话");
                                    (if compact { button.icon_only() } else { button }).clicked()
                                })
                            } else {
                                ui.with_theme(idle_theme, |ui| {
                                    let button = ui
                                        .button("对话")
                                        .icon(I::MessageSquare)
                                        .small()
                                        .ghost()
                                        .tooltip("对话");
                                    (if compact { button.icon_only() } else { button }).clicked()
                                })
                            };
                            if chat && self.composer.compose_workflow {
                                switch_mode = Some(false);
                            }
                            let workflow = if active {
                                ui.with_theme(idle_theme, |ui| {
                                    let button = ui
                                        .button("工作流")
                                        .icon(I::Diagram)
                                        .small()
                                        .ghost()
                                        .tooltip("工作流");
                                    (if compact { button.icon_only() } else { button }).clicked()
                                })
                            } else {
                                ui.with_theme(active_theme, |ui| {
                                    let button = ui
                                        .button("工作流")
                                        .icon(I::Diagram)
                                        .small()
                                        .primary()
                                        .tooltip("工作流");
                                    (if compact { button.icon_only() } else { button }).clicked()
                                })
                            };
                            if workflow && !self.composer.compose_workflow {
                                switch_mode = Some(true);
                            }
                        });
                }
            });
        if open_registration {
            self.open_registration(ui);
        }
        if open_github_registration {
            self.open_github_registration(ui);
        }
        if usage {
            self.open(Page::Usage);
        }
        if let Some(project) = set_project {
            self.composer.project_filter.clear();
            self.new_project = project;
            let agents: Vec<String> = self.view.project_agents(&self.new_project).to_vec();
            if !agents.contains(&self.agent) {
                self.agent = agents
                    .iter()
                    .find(|name| *name == "codex-app")
                    .or_else(|| agents.first())
                    .cloned()
                    .unwrap_or_default();
            }
            self.composer.bind_agent(composer::NEW_SESSION, &self.agent);
            if self.launch_prompt.is_none() {
                self.composer.launch_workflow = None;
            }
            self.sync_draft_memory();
        }
        if new_draft {
            self.new_project = id;
            if !self.new_project.is_empty() {
                let agents: Vec<String> = self.view.project_agents(&self.new_project).to_vec();
                if !agents.contains(&self.agent) {
                    self.agent = agents
                        .iter()
                        .find(|name| *name == "codex-app")
                        .or_else(|| agents.first())
                        .cloned()
                        .unwrap_or_default();
                }
            }
            if self.launch_prompt.is_none() {
                self.composer.launch_workflow = None;
            }
            self.select(composer::NEW_SESSION.into());
        }
        if let Some(workflow) = switch_mode {
            self.set_compose_workflow(workflow);
        }
    }

    pub(crate) fn compose(&mut self, ui: &mut Ui<'_>, session: Option<&Session>, narrow: bool) {
        if session.is_none() {
            self.sync_draft_memory();
        }
        let t = ui.theme();
        let dark = t.is_dark();
        let key = session.map_or(NEW_SESSION, |s| s.id.as_str());
        let agent = session.map_or_else(|| self.agent.clone(), |s| s.agent.clone());
        let incompatible_image = self
            .composer
            .drafts
            .get(key)
            .is_some_and(|basket| basket.files.iter().any(|f| f.image.is_some()))
            && self
                .view
                .agent_details
                .iter()
                .any(|info| info.name == agent && info.protocol == "text");
        let card = self.view.cards.iter().find(|c| c.session.id == key);
        let paused = card.is_some_and(|c| c.paused);
        let busy = card.is_some_and(|c| matches!(c.state.as_str(), "running" | "cancelling"));
        let current_task = card.and_then(|c| c.current_task.clone());
        let escape_stop = can_escape_stop(self.view.role, card);
        let pending_approval = card.is_some_and(|c| c.pending > 0)
            || session.is_some_and(|s| {
                self.view
                    .approvals
                    .iter()
                    .any(|a| a.state == "pending" && a.session == s.id)
            });
        let shortcut = self.send_shortcut(ui);
        let thin = self.dense || ui.window_size().1 < 640.;
        let mut footer = t;
        footer.font_size_sm = 12.;
        ui.column()
            .w_fill()
            .rounded(16.)
            .bg(design::composer_card(dark))
            .border(1., t.border)
            .focus_within(|style| style.ring(2., t.ring))
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .disabled(self.launch_prompt.is_some())
                    .px(if narrow { 10. } else { 14. })
                    .pt(if thin { 6. } else { 10. })
                    .pb(if thin { 4. } else { 8. })
                    .gap(if thin { 4. } else { 7. })
                    .children(|ui| {
                        if session.is_some() {
                            self.rewind_bar(ui);
                            if let Some(task) = self.view.history.iter().find(|t| {
                                t.steerable && t.approval.is_none() && t.state == "running"
                            }) && !self
                                .view
                                .approvals
                                .iter()
                                .any(|a| a.state == "pending" && a.kind == "file_write")
                                && let Some(call) =
                                    self.composer
                                        .steering_bar(ui, task, &self.draft, self.offline)
                            {
                                self.run(call);
                            }
                        }
                        self.composer.chips(ui, key, narrow);
                        if session.is_none() && self.composer.compose_workflow {
                            self.workflow_picker(ui);
                        }
                        if incompatible_image {
                            ui.text("当前 Agent 只接受文本。请移除图片，或选择支持图片的 Agent。")
                                .text_sm()
                                .w_fill()
                                .text_color(t.warning);
                        }
                        let editor = ui.key(key, |ui| {
                            let hovering = ui.files_hovering() && self.pointer_in_pane(ui);
                            let placeholder = if hovering {
                                "松开以添加文件".to_owned()
                            } else if pending_approval {
                                "等待你的授权".to_owned()
                            } else if session.is_none() {
                                "描述一个任务…".to_owned()
                            } else if busy || paused {
                                running_placeholder(escape_stop).to_owned()
                            } else {
                                format!("给 {} 发送消息…", Self::agent_name(&agent))
                            };
                            ui.textarea(&mut self.draft)
                                .multiline(if thin { 2 } else { 3 })
                                .max_rows(if self.dense {
                                    2
                                } else if thin {
                                    5
                                } else {
                                    9
                                })
                                .unframed()
                                .w_fill()
                                .placeholder(placeholder)
                                .when(session.is_none(), |input| input.autofocus())
                                .response()
                        });
                        self.composer.input = Some(editor);
                        if self.launch_prompt.is_none() && self.take_composer_focus_request(key) {
                            ui.focus(&editor);
                        }
                        if self.draft.len() > 65536 {
                            ui.text("任务内容超过 64 KiB，请缩短后发送。")
                                .text_sm()
                                .text_color(t.danger);
                        }
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(if narrow { 2. } else { 5. })
                            .children(|ui| {
                                self.context_menu(ui, key);
                                self.permission_details(ui, key, &agent);
                                self.recent_prompt_menu(ui, session);
                                ui.spacer();
                                self.stash_menu(ui, key, &agent);
                                self.model_menu(ui, session, narrow);
                                let empty = self.draft.trim().is_empty();
                                match send_mode(busy, paused, empty, current_task.is_some()) {
                                    SendMode::Stop => {
                                        if let Some(task_id) = current_task.clone() {
                                            let mut stop_theme = t;
                                            stop_theme.accent = t.foreground;
                                            stop_theme.accent_hover = t.foreground;
                                            stop_theme.accent_active = t.foreground;
                                            stop_theme.accent_foreground =
                                                design::composer_card(dark);
                                            stop_theme.radius = 999.;
                                            stop_theme.control_height = 28.;
                                            let clicked = ui.with_theme(stop_theme, |ui| {
                                                ui.button("停止当前任务")
                                                    .primary()
                                                    .icon(I::Stop)
                                                    .icon_only()
                                                    .tooltip(if escape_stop {
                                                        "停止当前任务（Esc）"
                                                    } else {
                                                        "停止当前任务"
                                                    })
                                                    .clicked()
                                            });
                                            if clicked {
                                                self.run(Call::Cancel { id: task_id });
                                            }
                                        }
                                    }
                                    SendMode::Send => {
                                        let ready = !self.offline
                                            && !incompatible_image
                                            && !self.draft.trim().is_empty()
                                            && self.draft.len() <= 65536
                                            && !agent.is_empty()
                                            && self.launch_prompt.is_none();
                                        let theme = design::soft_primary_theme(t, ready, dark);
                                        let tooltip = if self.launch_prompt.is_some() {
                                            "正在创建会话…"
                                        } else if escape_stop {
                                            "加入队列（Esc 停止当前任务）"
                                        } else if busy || paused {
                                            "加入队列"
                                        } else if self.send_on_enter() {
                                            "发送（Enter，Shift+Enter 换行）"
                                        } else if cfg!(target_os = "macos") {
                                            "发送（⌘Enter）"
                                        } else {
                                            "发送（Ctrl+Enter）"
                                        };
                                        let clicked = ui.with_theme(theme, |ui| {
                                            ui.button("发送")
                                                .primary()
                                                .icon(I::ArrowUp)
                                                .icon_only()
                                                .disabled(!ready)
                                                .tooltip(tooltip)
                                                .clicked()
                                        });
                                        if (clicked || shortcut) && ready {
                                            if let Some(s) = session {
                                                if !self.handle_side_slash(s) {
                                                    let call = self.composer.submission(
                                                        s.id.clone(),
                                                        &self.draft,
                                                        self.pending.as_ref(),
                                                    );
                                                    self.pending = Some(call.clone());
                                                    self.run(call);
                                                }
                                            } else {
                                                self.start_first_task();
                                            }
                                        }
                                    }
                                }
                            });
                    });
                ui.with_theme(footer, |ui| self.location_strip(ui, session, narrow));
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Event;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn home_desktop() -> (Desktop, mpsc::Receiver<Action>, mpsc::Sender<Update>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, receiver) = mpsc::channel(8);
        app.actions = actions;
        let (updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        (app, receiver, updates)
    }

    fn session(id: &str, project: Option<&str>) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: "cli".into(),
            archived: false,
            project: project.map(str::to_owned),
            worktree: None,
        }
    }

    fn card(session: &Session, state: &str, paused: bool, current_task: Option<&str>) -> Card {
        Card {
            session: session.clone(),
            parent: None,
            origin: "chat".into(),
            state: state.into(),
            queued: 0,
            pending: 0,
            turns: 0,
            paused,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: false,
            current_task: current_task.map(str::to_owned),
            updated: 1,
            preview: String::new(),
        }
    }

    struct ComposeOnly(Desktop, Session);

    impl cpui::App for ComposeOnly {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let session = self.1.clone();
            self.0.compose(ui, Some(&session), false);
        }
    }

    #[test]
    fn send_mode_switches_to_stop_only_for_an_empty_running_session() {
        assert_eq!(send_mode(true, false, true, true), SendMode::Stop);
        assert_eq!(send_mode(false, true, true, true), SendMode::Stop);
        assert_eq!(send_mode(true, false, false, true), SendMode::Send);
        assert_eq!(send_mode(true, false, true, false), SendMode::Send);
        assert_eq!(send_mode(false, false, true, true), SendMode::Send);
    }

    #[test]
    fn running_hint_advertises_escape_only_for_a_stoppable_current_task() {
        let target = session("s1", None);
        let running = card(&target, "running", false, Some("task-1"));
        assert!(can_escape_stop(Role::Operator, Some(&running)));
        assert!(running_placeholder(true).contains("Esc 停止"));

        let cancelling = card(&target, "cancelling", false, Some("task-1"));
        assert!(!can_escape_stop(Role::Operator, Some(&cancelling)));
        assert!(!can_escape_stop(Role::Viewer, Some(&running)));
        assert!(running_placeholder(false).contains("排队一条消息"));
        assert!(!running_placeholder(false).contains("Esc 停止"));
    }

    #[test]
    fn send_on_enter_and_ime_composition_guard() {
        assert!(!enter_sends(false, true, false, ""));
        assert!(enter_sends(true, true, false, ""));
        assert!(!enter_sends(true, true, true, ""));
        assert!(!enter_sends(true, true, false, "ni"));
        assert!(!enter_sends(true, false, false, ""));
        assert!(send_requested(true, false, false));
        assert!(send_requested(false, true, false));
        assert!(!send_requested(true, false, true));

        let (mut app, _actions, _updates) = home_desktop();
        assert!(!app.send_on_enter());
        app.changes = Some(Saver::new(Preferences {
            send_on_enter: true,
            ..Default::default()
        }));
        assert!(app.send_on_enter());
    }

    #[test]
    fn enter_key_sends_when_enabled_and_preserves_newline_and_ime_guards() {
        let target = session("s1", None);
        let (mut app, mut actions, _updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        app.changes = Some(Saver::detached(Preferences {
            send_on_enter: true,
            ..Default::default()
        }));
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.frame();

        let editor = window.only(TestRole::MultilineTextInput).center();
        window.click_at(editor);
        while actions.try_recv().is_ok() {}

        window.type_text("第一行");
        window.shortcut(Shortcut::new(Key::Enter).shift());
        window.type_text("第二行");
        assert_eq!(window.app.draft, "第一行\n第二行");
        assert!(
            actions.try_recv().is_err(),
            "Shift+Enter must only insert a newline"
        );

        window.compose("ni");
        window.key(Key::Enter);
        window.frame();
        assert!(
            actions.try_recv().is_err(),
            "IME preedit Enter must not send"
        );

        window.click_at(editor);
        window.key(Key::Enter);
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::Submit { .. }))),
            "plain Enter should submit when send_on_enter is enabled"
        );
    }

    #[test]
    fn permission_modes_match_kettu_labels_and_cycling() {
        let modes = PermissionMode::modes_for_protocol("pi-rpc");
        assert_eq!(
            modes,
            &[
                PermissionMode::Default,
                PermissionMode::AcceptEdits,
                PermissionMode::Auto,
                PermissionMode::Plan,
                PermissionMode::FullAccess,
            ]
        );
        assert_eq!(
            modes
                .iter()
                .copied()
                .map(permission_mode_label)
                .collect::<Vec<_>>(),
            ["默认", "接受编辑", "自动", "计划", "完全访问"]
        );
        assert_eq!(
            modes
                .iter()
                .copied()
                .map(permission_mode_icon)
                .collect::<Vec<_>>(),
            [I::Shield, I::Edit, I::ShieldCheck, I::Eye, I::Warning]
        );
        assert_eq!(
            next_permission_mode(modes, PermissionMode::Default),
            PermissionMode::AcceptEdits
        );
        assert_eq!(
            next_permission_mode(modes, PermissionMode::AcceptEdits),
            PermissionMode::Auto
        );
        assert_eq!(
            next_permission_mode(modes, PermissionMode::Auto),
            PermissionMode::Plan
        );
        assert_eq!(
            next_permission_mode(modes, PermissionMode::Plan),
            PermissionMode::Default
        );
        assert_eq!(
            next_permission_mode(modes, PermissionMode::FullAccess),
            PermissionMode::Default
        );
        assert!(PermissionMode::modes_for_protocol("openai-chat").is_empty());
    }

    #[test]
    fn permission_menu_supports_click_digits_and_shift_tab() {
        use aster_protocol::{AgentInfo, TurnOptions};

        let (mut app, _actions, _updates) = home_desktop();
        app.view.agents = vec!["pi".into()];
        app.agent = "pi".into();
        app.view.agent_details.push(AgentInfo {
            name: "pi".into(),
            protocol: "pi-rpc".into(),
            discovered: true,
            runtime: None,
            model: "kimi".into(),
            provider: "gateway/auto".into(),
        });
        let mut window = Harness::with(Setup::new().size(1000, 780), app);
        window.frame();

        assert!(window.find(TestRole::Button, "自动").is_some());
        assert!(window.find(TestRole::Button, "未授权").is_none());
        window.click(TestRole::Button, "自动");
        window.frame();
        assert!(window.find(TestRole::Label, "权限模式").is_some());
        assert!(window.find(TestRole::Label, "Shift Tab 切换模式").is_some());
        assert!(window.find(TestRole::MenuItem, "默认").is_some());
        assert!(window.find(TestRole::MenuItemCheckBox, "自动").is_some());

        window.click(TestRole::MenuItem, "完全访问");
        window.frame();
        assert!(window.find(TestRole::Label, "Shift Tab 切换模式").is_none());
        assert!(window.find(TestRole::Button, "完全访问").is_some());
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .permission_mode,
            Some(PermissionMode::FullAccess)
        );

        window.click(TestRole::Button, "完全访问");
        window.frame();
        assert!(
            window
                .find(TestRole::MenuItemCheckBox, "完全访问")
                .is_some()
        );
        window.shortcut(Shortcut::new(Key::Tab).shift());
        window.frame();
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .permission_mode,
            Some(PermissionMode::Default)
        );
        assert!(
            window.find(TestRole::Label, "Shift Tab 切换模式").is_some(),
            "Shift+Tab keeps the mode menu open"
        );

        window.shortcut(Shortcut::new('4'));
        window.frame();
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .permission_mode,
            Some(PermissionMode::Plan)
        );
        assert!(window.find(TestRole::Button, "计划").is_some());
        assert!(window.find(TestRole::Label, "Shift Tab 切换模式").is_none());
        assert!(
            window.app.draft.is_empty(),
            "number shortcut must not type into draft"
        );

        let editor = window.only(TestRole::MultilineTextInput).center();
        window.click_at(editor);
        window.shortcut(Shortcut::new(Key::Tab).shift());
        window.frame();
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .permission_mode,
            Some(PermissionMode::Default)
        );
        assert_eq!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::MultilineTextInput),
            "composer Shift+Tab keeps focus in the editor"
        );
        assert!(window.app.draft.is_empty());

        let call = window
            .app
            .composer
            .submission(NEW_SESSION.into(), "inspect", None);
        assert!(matches!(
            call,
            aster_protocol::Call::SubmitWithOptions { options, .. }
                if options == TurnOptions {
                    permission_mode: Some(PermissionMode::Default),
                    ..TurnOptions::default()
                }
        ));
    }

    #[test]
    fn untouched_pi_draft_submits_kettu_default_auto_without_dirtying_picker() {
        use aster_protocol::{AgentInfo, PermissionMode};
        let (mut app, _actions, _updates) = home_desktop();
        app.view.agents = vec!["pi".into()];
        app.agent = "pi".into();
        app.view.agent_details.push(AgentInfo {
            name: "pi".into(),
            protocol: "pi-rpc".into(),
            discovered: true,
            runtime: None,
            model: "kimi".into(),
            provider: String::new(),
        });
        let mut window = Harness::with(Setup::new().size(1000, 780), app);
        window.frame();
        assert_eq!(
            window.app.composer.selected_options(NEW_SESSION),
            aster_protocol::TurnOptions::default(),
            "default display must not pollute raw chosen options"
        );
        let call = window
            .app
            .composer
            .submission(NEW_SESSION.into(), "hello", None);
        assert!(matches!(
            call,
            aster_protocol::Call::SubmitWithOptions { options, .. }
                if options.permission_mode == Some(PermissionMode::Auto)
        ));
    }

    #[test]
    fn switching_workflow_mode_loads_catalog_and_dialogue_clears_selection() {
        let (mut app, mut actions, _updates) = home_desktop();
        app.composer.selected_workflow = Some("flow-1".into());
        app.composer.launch_workflow = Some("flow-1".into());
        app.composer.compose_workflow = true;
        app.set_compose_workflow(false);
        assert!(!app.composer.compose_workflow);
        assert!(app.composer.selected_workflow.is_none());
        assert_eq!(app.composer.launch_workflow.as_deref(), Some("flow-1"));
        app.set_compose_workflow(true);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workflow {
                action: aster_protocol::FlowAction::List
            }))
        ));
    }

    #[test]
    fn running_empty_draft_shows_stop_and_cancels_current_task() {
        let target = session("s1", None);
        let (mut app, mut actions, _updates) = home_desktop();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        app.view.cards = vec![card(&target, "running", false, Some("task-1"))];
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        assert!(window.find(TestRole::Button, "发送").is_none());
        window.click(TestRole::Button, "停止当前任务");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Cancel { id })) if id == "task-1"
        ));
    }

    #[test]
    fn running_session_with_draft_queues_the_message() {
        let target = session("s1", None);
        let (mut app, mut actions, _updates) = home_desktop();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        app.view.cards = vec![card(&target, "running", false, Some("task-1"))];
        app.draft = "queue this".into();
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        assert!(window.find(TestRole::Button, "停止当前任务").is_none());
        window.click(TestRole::Button, "发送");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Submit { session, prompt, .. }))
                if session == "s1" && prompt == "queue this"
        ));
    }

    #[test]
    fn choosing_a_recent_prompt_preserves_the_existing_draft() {
        let target = session("s1", None);
        let (mut app, _actions, _updates) = home_desktop();
        app.view.active = Some(target.clone());
        app.view.history = vec![Task {
            id: "t1".into(),
            steerable: false,
            steering: vec![],
            questions: vec![],
            progress: Default::default(),
            session: target.id.clone(),
            prompt: "review the latest change".into(),
            output: String::new(),
            state: "completed".into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: vec![],
            memories: vec![],
        }];
        app.draft = "Keep my current work".into();
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        window.click(TestRole::Button, "历史提示词");
        window.click(TestRole::MenuItem, "review the latest change");
        assert_eq!(
            window.app.0.draft,
            "Keep my current work\n\nreview the latest change"
        );
    }

    fn task(id: &str, session: &str, prompt: &str) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: vec![],
            questions: vec![],
            progress: Default::default(),
            session: session.into(),
            prompt: prompt.into(),
            output: String::new(),
            state: "completed".into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: vec![],
            memories: vec![],
        }
    }

    fn assert_composer_focused(window: &Harness<Desktop>) {
        let focused = window.focused().expect("focused widget");
        assert_eq!(focused.node.role(), TestRole::MultilineTextInput);
    }

    #[test]
    fn ctrl_n_focuses_draft_once_without_clicking_the_editor() {
        let target = session("s1", None);
        let (mut app, mut actions, _updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.frame();

        window.shortcut(Shortcut::command('n'));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == composer::NEW_SESSION
        ));
        window.app.pick(View {
            role: aster_protocol::Role::Admin,
            version: "test".into(),
            agents: vec!["cli".into()],
            active: None,
            ..View::default()
        });
        window.frame();
        assert_composer_focused(&window);

        window.type_text("直接输入草稿");
        assert_eq!(window.app.draft, "直接输入草稿");

        window.click(TestRole::Button, "对话");
        window.frame();
        assert_ne!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::MultilineTextInput),
            "one-shot focus must not pull the caret back from another control"
        );
    }

    #[test]
    fn ctrl_n_on_existing_blank_draft_still_focuses_composer() {
        let (app, mut actions, _updates) = home_desktop();
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.frame();
        window.click(TestRole::Button, "对话");
        assert_ne!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::MultilineTextInput)
        );

        window.shortcut(Shortcut::command('n'));
        assert_composer_focused(&window);
        assert!(actions.try_recv().is_err());
        window.type_text("no click needed");
        assert_eq!(window.app.draft, "no click needed");
    }

    #[test]
    fn explicit_draft_return_and_send_success_restore_focus_once() {
        let target = session("s1", None);
        let (mut app, mut actions, updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.frame();

        window.app.open(Page::Overview);
        window.frame();
        window.click(TestRole::Link, "新建会话");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == composer::NEW_SESSION
        ));
        window.app.pick(View {
            role: aster_protocol::Role::Admin,
            version: "test".into(),
            agents: vec!["cli".into()],
            active: None,
            ..View::default()
        });
        window.frame();
        assert_composer_focused(&window);

        window.app.select(target.id.clone());
        window.app.pick(View {
            role: aster_protocol::Role::Admin,
            version: "test".into(),
            agents: vec!["cli".into()],
            active: Some(target.clone()),
            sessions: vec![target.clone()],
            ..View::default()
        });
        window.frame();

        while actions.try_recv().is_ok() {}
        window.app.draft = "send me".into();
        window.frame();
        window.click(TestRole::Button, "发送");
        let call_id = match actions.try_recv() {
            Ok(Action::Run(Call::Submit { id, .. })) => id,
            _ => panic!("expected submit call"),
        };
        updates
            .try_send(Update::Sent(Box::new(task(
                &call_id, &target.id, "send me",
            ))))
            .unwrap();
        window.frame();
        assert_eq!(window.app.draft, "");
        assert_composer_focused(&window);

        window.key(cpui::Key::Tab);
        window.frame();
        assert_ne!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::MultilineTextInput),
            "focus should only be restored once for a sent message"
        );
    }

    #[test]
    fn new_session_migration_focuses_the_real_session_composer() {
        let (mut app, mut actions, updates) = home_desktop();
        app.view.version = "test".into();
        let mut window = Harness::with(Setup::new().size(900, 700), app);
        window.frame();

        let editor = window.only(TestRole::MultilineTextInput).center();
        window.click_at(editor);
        window.type_text("launch and migrate");
        window.click(TestRole::Button, "发送");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Create { .. }))
        ));
        updates.try_send(Update::Created("created".into())).unwrap();
        window.frame();

        let created = session("created", None);
        window.app.pick(View {
            role: aster_protocol::Role::Admin,
            version: "test".into(),
            agents: vec!["cli".into()],
            active: Some(created.clone()),
            sessions: vec![created],
            ..View::default()
        });
        window.frame();
        assert_composer_focused(&window);

        window.click(TestRole::Button, "cli");
        window.frame();
        assert_ne!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::MultilineTextInput)
        );
    }

    #[test]
    fn project_and_model_search_popovers_accept_immediate_typing() {
        use aster_protocol::{TurnChoices, TurnModel};

        let (mut app, _actions, _updates) = home_desktop();
        app.view.projects = vec![
            Project {
                id: "north".into(),
                title: "North".into(),
                agents: vec!["cli".into()],
            },
            Project {
                id: "south".into(),
                title: "South".into(),
                agents: vec!["cli".into()],
            },
        ];
        app.composer.discovered(
            "cli".into(),
            Discovery::Models(Some(TurnChoices {
                agent: "cli".into(),
                provider: "fixture".into(),
                protocol: "text".into(),
                models: vec![
                    TurnModel {
                        model: "alpha-model".into(),
                        display_name: "Alpha Model".into(),
                        is_default: true,
                        default_reasoning_effort: None,
                        reasoning_efforts: vec![],
                    },
                    TurnModel {
                        model: "beta-model".into(),
                        display_name: "Beta Model".into(),
                        is_default: false,
                        default_reasoning_effort: None,
                        reasoning_efforts: vec![],
                    },
                ],
            })),
        );
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.click(TestRole::Button, "选择项目");
        window.type_text("south");
        assert_eq!(window.app.composer.project_filter, "south");
        assert_eq!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::TextInput)
        );
        assert!(window.find(TestRole::MenuItem, "North").is_none());
        window.click(TestRole::MenuItem, "South");
        assert!(window.app.composer.project_filter.is_empty());

        window.click(TestRole::Button, "Alpha Model · 默认");
        window.type_text("alpha");
        assert_eq!(window.app.composer.model_filter, "alpha");
        assert_eq!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::TextInput)
        );
        assert!(
            window
                .find(TestRole::MenuItemCheckBox, "Alpha Model")
                .is_some()
        );
        assert!(
            window
                .find(TestRole::MenuItemCheckBox, "Beta Model")
                .is_none()
        );
        window.click(TestRole::MenuItemCheckBox, "Alpha Model");
        assert!(window.app.composer.model_filter.is_empty());

        window.click(TestRole::Button, "Alpha Model · 默认");
        window.type_text("beta");
        assert_eq!(window.app.composer.model_filter, "beta");
        assert_eq!(
            window.focused().map(|element| element.node.role()),
            Some(TestRole::TextInput)
        );
        assert!(
            window
                .find(TestRole::MenuItemCheckBox, "Alpha Model")
                .is_none()
        );
        assert!(
            window
                .find(TestRole::MenuItemCheckBox, "Beta Model")
                .is_some()
        );
        window.key(cpui::Key::Down);
        window.key(cpui::Key::Enter);
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .model
                .as_deref(),
            Some("beta-model")
        );
    }

    #[test]
    fn switching_to_pi_requests_models_and_selects_a_nested_route() {
        use aster_protocol::{TurnChoices, TurnModel};

        let (mut app, mut actions, updates) = home_desktop();
        app.view.agents.push("pi".into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "cli · 默认");
        window.click(TestRole::Button, "切换到 pi");
        assert!(
            std::iter::from_fn(|| actions.try_recv().ok()).any(|action| {
                matches!(action, Action::Discover { agent, limits: false } if agent == "pi")
            })
        );

        let choices = TurnChoices {
            agent: "pi".into(),
            provider: "Pi".into(),
            protocol: "pi-rpc".into(),
            models: (1..=26)
                .map(|i| TurnModel {
                    model: format!("local/gateway/auto/model-{i}"),
                    display_name: format!("Model {i}"),
                    is_default: i == 1,
                    default_reasoning_effort: None,
                    reasoning_efforts: vec![],
                })
                .collect(),
        };
        updates
            .try_send(Update::Discovery(
                "pi".into(),
                Discovery::Models(Some(choices)),
            ))
            .unwrap();
        window.frame();
        if window.find(TestRole::MenuItemCheckBox, "Model 1").is_none() {
            window.click(TestRole::Button, "Model 1 · 默认");
        }
        window.type_text("auto/model-26");
        window.click(TestRole::MenuItemCheckBox, "Model 26");
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .model
                .as_deref(),
            Some("local/gateway/auto/model-26")
        );
    }

    #[test]
    fn agent_rail_and_model_options_follow_the_draft() {
        use aster_protocol::{TurnChoices, TurnModel};

        let (mut app, _actions, _updates) = home_desktop();
        app.view.agents = vec!["cli".into(), "pi".into()];
        app.agent = "pi".into();
        app.composer.discovered(
            "pi".into(),
            Discovery::Models(Some(TurnChoices {
                agent: "pi".into(),
                provider: "fixture".into(),
                protocol: "text".into(),
                models: (1..=8)
                    .map(|i| TurnModel {
                        model: format!("gateway/auto/model-{i}"),
                        display_name: format!("Model {i}"),
                        is_default: i == 1,
                        default_reasoning_effort: None,
                        reasoning_efforts: vec!["low".into(), "high".into()],
                    })
                    .collect(),
            })),
        );
        let mut window = Harness::with(Setup::new().size(1000, 780), app);
        window.frame();
        window.click(TestRole::Button, "Model 1 · 默认");
        assert!(window.find(TestRole::MenuItemCheckBox, "Model 7").is_none());
        let more = window
            .all(TestRole::Button)
            .into_iter()
            .find(|button| {
                button
                    .name()
                    .is_some_and(|label| label.starts_with("更多模型"))
            })
            .expect("a collapsed list offers the remaining models");
        window.click_at(more.center());
        assert!(window.find(TestRole::MenuItemCheckBox, "Model 7").is_some());
        assert!(window.all(TestRole::ComboBox).is_empty());
        let low_thumb = window.snapshot().pixels.clone();
        window.click(TestRole::RadioButton, "高");
        // Clicking an effort segment keeps the model popover open and slides its thumb.
        assert!(window.find(TestRole::RadioGroup, "思考强度").is_some());
        assert!(window.find(TestRole::MenuItemCheckBox, "Model 7").is_some());
        window.advance(std::time::Duration::from_millis(80));
        let moving_thumb = window.snapshot().pixels.clone();
        assert_ne!(low_thumb, moving_thumb, "thumb moves after changing effort");
        window.advance(std::time::Duration::from_millis(400));
        let settled_thumb = window.snapshot().pixels.clone();
        assert_ne!(
            moving_thumb, settled_thumb,
            "thumb settles at the new segment"
        );
        window.advance(std::time::Duration::from_millis(100));
        assert_eq!(window.snapshot().pixels, settled_thumb, "thumb is at rest");
        assert_eq!(
            window
                .app
                .composer
                .selected_options(NEW_SESSION)
                .reasoning_effort
                .as_deref(),
            Some("high")
        );
        window.click(TestRole::Button, "切换到 cli");
        assert_eq!(window.app.agent, "cli");
        assert_eq!(
            window.app.composer.selected_options(NEW_SESSION),
            aster_protocol::TurnOptions::default()
        );
        window.app.composer.discovered(
            "cli".into(),
            Discovery::Models(Some(TurnChoices {
                agent: "cli".into(),
                provider: "fixture".into(),
                protocol: "text".into(),
                models: vec![],
            })),
        );
        window.click(TestRole::Button, "cli · 默认");
        let default_row = window.find(TestRole::MenuItem, "使用主机默认设置").unwrap();
        assert_eq!(default_row.node.description(), Some("主机未开放其他模型"));
        assert!(window.all(TestRole::ComboBox).is_empty());
    }

    #[test]
    fn project_menu_selection_updates_draft_target_without_a_dialog() {
        let (mut app, _actions, _updates) = home_desktop();
        app.view.agents = vec!["cli".into(), "other".into()];
        app.agent = "cli".into();
        app.draft = "keep this draft".into();
        app.view.projects = vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["other".into()],
        }];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "选择项目");
        window.click(TestRole::MenuItem, "North");
        window.frame();
        assert_eq!(window.app.new_project, "north");
        assert_eq!(window.app.agent, "other");
        assert_eq!(window.app.draft, "keep this draft");
        assert!(window.find(TestRole::Dialog, "新建会话").is_none());
    }

    struct ContextOnly(ContextDetails);

    impl cpui::App for ContextOnly {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            context_button(ui, &self.0);
        }
    }

    fn context_usage(model: &str, window: Option<ContextWindow>) -> ContextOnly {
        ContextOnly(ContextDetails {
            provider: "fixture".into(),
            model: model.into(),
            window,
            latest_turn: Some(Usage {
                provider: "fixture".into(),
                model: model.into(),
                turns: 1,
                input: 20,
                cached: 5,
                output: 6,
                cost_usd: None,
                ..Default::default()
            }),
            session: Some(crate::thread::usage::UsageTotals {
                turns: 2,
                input: 52,
                cached: 9,
                output: 16,
                cost_usd: None,
            }),
            recent: None,
        })
    }

    fn context_labels(window: &Harness<ContextOnly>) -> Vec<String> {
        window
            .all(TestRole::Label)
            .into_iter()
            .filter_map(|element| element.name().map(str::to_owned))
            .collect()
    }

    #[test]
    fn unknown_context_window_stays_unknown_while_real_usage_remains_visible() {
        let mut window = Harness::with(Setup::new().size(900, 700), context_usage("model-a", None));
        window.click(TestRole::Button, "上下文窗口未知");
        let text = context_labels(&window);
        assert!(text.iter().any(|value| value == "fixture/model-a"));
        assert!(text.iter().any(|value| value == "最近回合 26 tokens"));
        assert!(text.iter().any(|value| value == "本会话（2 轮） 68 tokens"));
        assert!(text.iter().filter(|value| value.as_str() == "未知").count() >= 5);
        assert!(!text.iter().any(|value| value == "0"));
    }

    #[test]
    fn context_popover_keeps_full_usage_action_inside_a_narrow_window() {
        let mut window = Harness::with(Setup::new().size(560, 700), context_usage("model-a", None));
        window.click(TestRole::Button, "上下文窗口未知");
        let action = window.get(TestRole::Button, "查看完整用量").rect();
        assert!(action.x >= 0. && action.y >= 0.);
        assert!(action.right() <= 560. && action.bottom() <= 700.);
    }

    #[test]
    fn changing_models_recomputes_context_and_does_not_reuse_the_old_window() {
        let mut window = Harness::with(
            Setup::new().size(900, 700),
            context_usage(
                "model-a",
                Some(ContextWindow {
                    limit: 128_000,
                    used: Some(26_000),
                }),
            ),
        );
        window.click(TestRole::Button, "上下文已使用 20%");
        let text = context_labels(&window);
        assert!(text.iter().any(|value| value == "fixture/model-a"));
        assert!(text.iter().any(|value| value == "12.8万"));
        assert!(text.iter().any(|value| value == "10.2万"));

        window.app.0.model = "model-b".into();
        window.app.0.window = None;
        window.frame();
        let text = context_labels(&window);
        assert!(text.iter().any(|value| value == "fixture/model-b"));
        assert!(!text.iter().any(|value| value == "fixture/model-a"));
        assert!(!text.iter().any(|value| value == "10.2万"));
        assert!(text.iter().filter(|value| value.as_str() == "未知").count() >= 5);
        assert!(window.find(TestRole::Button, "上下文窗口未知").is_some());
    }

    struct ComposeDraft(Desktop);

    impl cpui::App for ComposeDraft {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.compose(ui, None, false);
        }
    }

    #[test]
    fn tray_host_button_reports_the_host_without_leaving_the_session() {
        let target = session("s1", None);
        let (mut app, _actions, _updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        window.frame();

        window.click(TestRole::Button, "本机");
        window.frame();
        assert_eq!(window.app.0.page, Page::Thread);
        assert!(window.find(TestRole::Label, "当前主机").is_some());
        assert!(window.find(TestRole::Button, "管理主机").is_none());
    }

    #[test]
    fn work_location_is_information_for_a_session_and_an_entry_for_a_draft() {
        let target = session("s1", None);
        let (mut app, _actions, _updates) = home_desktop();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        window.frame();
        assert!(window.find(TestRole::Button, "会话在哪里工作").is_none());

        let (app, _actions, _updates) = home_desktop();
        let mut window = Harness::with(Setup::new().size(900, 700), ComposeDraft(app));
        window.frame();
        assert!(window.find(TestRole::Button, "会话在哪里工作").is_some());
        window.click(TestRole::Button, "会话在哪里工作");
        assert!(window.find(TestRole::Label, "会话工作位置").is_some());
    }

    fn model(name: &str) -> TurnModel {
        TurnModel {
            model: name.into(),
            display_name: name.into(),
            is_default: true,
            default_reasoning_effort: None,
            reasoning_efforts: Vec::new(),
        }
    }

    fn usage(model: &str) -> Usage {
        Usage {
            provider: "fixture".into(),
            model: model.into(),
            turns: 1,
            input: 20,
            cached: 5,
            output: 6,
            cost_usd: None,
            ..Default::default()
        }
    }

    fn context(model: &str, limit: i64, used: Option<i64>) -> ContextUsage {
        ContextUsage {
            limit,
            used,
            provider: "fixture".into(),
            model: model.into(),
        }
    }

    #[test]
    fn context_window_requires_the_event_model_to_match_the_current_model() {
        let selected = model("model-a");
        let current = usage("model-a");
        let matching = context("model-a", 128_000, Some(26_000));
        assert_eq!(
            context_window(Some(&selected), Some(&current), Some(&matching), "model-a"),
            Some(ContextWindow {
                limit: 128_000,
                used: Some(26_000),
            })
        );
        let unknown_used = context("model-a", 128_000, None);
        assert_eq!(
            context_window(
                Some(&selected),
                Some(&current),
                Some(&unknown_used),
                "model-a"
            ),
            Some(ContextWindow {
                limit: 128_000,
                used: None,
            })
        );
        let switched = model("model-b");
        let switched_usage = usage("model-b");
        assert_eq!(
            context_window(
                Some(&switched),
                Some(&switched_usage),
                Some(&matching),
                "model-b"
            ),
            None
        );
        assert_eq!(
            context_window(None, Some(&switched_usage), Some(&matching), "model-b"),
            None
        );
        assert_eq!(
            context_window(
                Some(&selected),
                Some(&switched_usage),
                Some(&matching),
                "model-a"
            ),
            None
        );
        assert_eq!(
            context_window(Some(&selected), Some(&current), None, "model-a"),
            None
        );
        assert_eq!(
            context_window(
                Some(&selected),
                Some(&current),
                Some(&context("model-a", 0, Some(1))),
                "model-a"
            ),
            None
        );
        assert_eq!(
            context_window(
                Some(&selected),
                Some(&current),
                Some(&context("model-a", 128_000, Some(-1))),
                "model-a"
            ),
            Some(ContextWindow {
                limit: 128_000,
                used: None,
            })
        );
    }

    fn usage_events(used: Option<i64>, context_task: &str) -> crate::thread::usage::TurnUsage {
        let mut turns = crate::thread::usage::TurnUsage::new("s1");
        turns.apply(&Event {
            seq: 1,
            session: "s1".into(),
            task: Some("t1".into()),
            kind: "UsageUpdated".into(),
            text: serde_json::to_string(&usage("model-a")).unwrap(),
        });
        turns.apply(&Event {
            seq: 2,
            session: "s1".into(),
            task: Some(context_task.into()),
            kind: "ContextUpdated".into(),
            text: serde_json::to_string(&context("model-a", 128_000, used)).unwrap(),
        });
        turns
    }

    #[test]
    fn composer_shows_real_context_percentage_from_the_event_stream() {
        let target = session("s1", None);
        let (mut app, _actions, _updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        app.view.history = vec![task("t1", "s1", "hello")];
        app.view.turn_usage = Some(usage_events(Some(26_000), "t1"));
        let window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        assert!(window.find(TestRole::Button, "上下文已使用 20%").is_some());
    }

    #[test]
    fn context_window_used_unknown_does_not_render_a_fake_zero() {
        let window = ContextWindow {
            limit: 128_000,
            used: None,
        };
        let mut window = Harness::with(
            Setup::new().size(900, 700),
            context_usage("model-a", Some(window)),
        );
        assert!(window.find(TestRole::Button, "上下文已用未知").is_some());
        window.click(TestRole::Button, "上下文已用未知");
        let text = context_labels(&window);
        assert!(text.iter().any(|value| value == "fixture/model-a"));
        assert!(text.iter().any(|value| value == "12.8万"));
        assert!(text.iter().filter(|value| value.as_str() == "未知").count() >= 4);
        assert!(!text.iter().any(|value| value == "0"));
    }

    #[test]
    fn missing_or_hidden_context_events_keep_the_unknown_context_label() {
        for (turns, history) in [
            (
                usage_events(Some(26_000), "t2"),
                vec![task("t1", "s1", "hello")],
            ),
            (
                usage_events(Some(26_000), "t1"),
                vec![task("t2", "s1", "hello")],
            ),
        ] {
            let target = session("s1", None);
            let (mut app, _actions, _updates) = home_desktop();
            app.view.version = "test".into();
            app.view.active = Some(target.clone());
            app.view.sessions = vec![target.clone()];
            app.view.history = history;
            app.view.turn_usage = Some(turns);
            let window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
            assert!(window.find(TestRole::Button, "上下文窗口未知").is_some());
        }
        let target = session("s1", None);
        let (mut app, _actions, _updates) = home_desktop();
        app.view.version = "test".into();
        app.view.active = Some(target.clone());
        app.view.sessions = vec![target.clone()];
        app.view.history = vec![task("t1", "s1", "hello")];
        let mut turns = crate::thread::usage::TurnUsage::new("s1");
        turns.apply(&Event {
            seq: 1,
            session: "s1".into(),
            task: Some("t1".into()),
            kind: "UsageUpdated".into(),
            text: serde_json::to_string(&usage("model-a")).unwrap(),
        });
        app.view.turn_usage = Some(turns);
        let window = Harness::with(Setup::new().size(900, 700), ComposeOnly(app, target));
        assert!(window.find(TestRole::Button, "上下文窗口未知").is_some());
    }
}
