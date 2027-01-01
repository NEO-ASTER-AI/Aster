use super::*;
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

fn enter_sends(send_on_enter: bool, focused: bool, shift: bool, preedit: &str) -> bool {
    send_on_enter && focused && !shift && preedit.is_empty()
}

fn send_requested(command: bool, plain_enter: bool, blocked: bool) -> bool {
    !blocked && (command || plain_enter)
}

fn permission_label(role: Role, access: Capabilities) -> &'static str {
    if role == Role::Viewer {
        "只读"
    } else if role == Role::Admin
        && access.files
        && access.write_files
        && access.git
        && access.git_write
        && access.terminal
    {
        "完全访问"
    } else if access.write_files || access.git_write {
        "写入需审批"
    } else if access.files || access.git || access.terminal {
        "只读"
    } else {
        "未授权"
    }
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
];

impl Desktop {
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

    fn permission_details(&mut self, ui: &mut Ui<'_>, agent: &str) {
        let project = self
            .view
            .active
            .as_ref()
            .map_or(self.new_project.as_str(), |s| {
                s.project.as_deref().unwrap_or_default()
            })
            .to_owned();
        let access = if self.view.active.is_some() {
            self.view.access
        } else {
            self.view.project_capabilities(&project, agent)
        };
        let role_label = match self.view.role {
            Role::Viewer => "只读",
            Role::Operator => "操作权限",
            Role::Reviewer => "审批权限",
            Role::Maintainer => "维护权限",
            Role::Admin => "管理员",
        };
        let label = permission_label(self.view.role, access);
        let button = ui
            .button(label)
            .small()
            .ghost()
            .icon(I::Shield)
            .tooltip("查看主机授权与当前 Agent 的工作区权限");
        let anchor = button.response();
        ui.popover(&anchor)
            .side(cpui::Side::Top)
            .w(278.)
            .children(|ui| {
                ui.column().w_fill().p(7.).gap(8.).children(|ui| {
                    ui.text(format!("主机权限 · {role_label}")).font_semibold();
                    for (name, allowed) in [
                        ("读取项目文件", access.files),
                        ("申请写入文件", access.write_files),
                        ("查看 Git", access.git),
                        ("申请 Git 变更", access.git_write),
                        ("交互式终端", access.terminal),
                    ] {
                        ui.row().w_fill().items_center().gap(6.).children(|ui| {
                            ui.text(name).text_sm().w_fill();
                            ui.text(if allowed { "允许" } else { "未授权" })
                                .muted()
                                .text_sm();
                        });
                    }
                    ui.text("文件和 Git 写入仍需审批。模型自身的工具权限由主机配置。")
                        .muted()
                        .text_sm()
                        .w_fill();
                    if self.can_edit_access(&project)
                        && ui
                            .button("管理项目权限")
                            .small()
                            .outline()
                            .w_fill()
                            .clicked()
                    {
                        ui.close_popover();
                        self.edit_access(ui, project.clone(), false);
                    }
                    if ui.button("设备与授权").small().outline().w_fill().clicked() {
                        self.open(Page::Devices);
                        ui.close_popover();
                    }
                });
            });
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
        let address = self.address.clone();
        let compact = narrow && ui.available_width() < 420.;
        let mut home = false;
        let mut usage = false;
        let mut open_registration = false;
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
                if ui.with_theme(muted, |ui| {
                    let button = ui
                        .button(&host_label)
                        .icon(host_icon)
                        .small()
                        .ghost()
                        .tooltip(&address);
                    (if compact { button.icon_only() } else { button }).clicked()
                }) {
                    home = true;
                }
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
                        });
                } else {
                    let filter_ui = &mut self.composer.project_filter;
                    ui.popover(&trigger)
                        .side(cpui::Side::Bottom)
                        .w(280.)
                        .children(|ui| {
                            ui.text_input(filter_ui)
                                .icon(I::Search)
                                .small()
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
                        });
                }
                let work_tip = "会话在哪里工作";
                let work_icon = if worktree.is_some() {
                    I::Worktree
                } else {
                    I::GitBranch
                };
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
                        ui.text(if is_session {
                            "会话的工作目录在创建时由主机确定，运行中不能切换到其他项目或工作树。"
                        } else {
                            "新会话会在所选项目目录中运行；可在左侧切换项目。"
                        })
                        .text_sm()
                        .muted()
                        .w_fill();
                    });
                ui.spacer();
                if is_session {
                    if let Some(clicked) = self.quota(ui, &agent, true) {
                        usage = clicked;
                    } else {
                        let tooltip = if let Some(count) = self
                            .metrics
                            .recent
                            .filter(|_| self.metrics.total.is_some_and(|n| n > 0))
                        {
                            format!("模型用量 · 近 5 小时 {} tokens", metrics::tokens(count))
                        } else {
                            "查看模型用量".to_owned()
                        };
                        if ui
                            .button("用量")
                            .icon(I::History)
                            .small()
                            .ghost()
                            .icon_only()
                            .tooltip(tooltip)
                            .clicked()
                        {
                            usage = true;
                        }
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
        if home {
            self.open(Page::Hosts);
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
            .focus_within(|style| style.ring(1., t.border_strong))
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
                                "排队一条消息，或补充到当前轮…".to_owned()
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
                                .response()
                        });
                        self.composer.input = Some(editor);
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
                                self.permission_details(ui, &agent);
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
                                                    .tooltip("停止当前任务")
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
                                        } else if busy || paused {
                                            "加入队列"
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
    fn permission_labels_reflect_real_capabilities() {
        use aster_protocol::{Capabilities, Role};
        let none = Capabilities::default();
        assert_eq!(permission_label(Role::Viewer, none), "只读");
        assert_eq!(permission_label(Role::Admin, none), "未授权");
        assert_eq!(
            permission_label(
                Role::Admin,
                Capabilities {
                    files: true,
                    write_files: true,
                    ..Default::default()
                }
            ),
            "写入需审批"
        );
        assert_eq!(
            permission_label(
                Role::Admin,
                Capabilities {
                    files: true,
                    write_files: true,
                    git: true,
                    git_write: true,
                    terminal: true,
                    ..Default::default()
                }
            ),
            "完全访问"
        );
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
}
