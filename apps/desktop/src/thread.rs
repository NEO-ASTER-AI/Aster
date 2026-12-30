use super::*;
use crate::design::{empty, state};
use aster_protocol::BranchKind;
use cpui::Key;

impl Desktop {
    pub fn thread_header(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let Some(session) = self.view.active.clone() else {
            ui.text("会话").font_semibold().w_fill();
            if icon(ui, "命令面板", I::Keyboard) {
                ui.open_dialog(("commands", self.focused));
            }
            return;
        };
        let narrow = self.focused || ui.available_width() < 590.;
        ui.column().gap(2).w_fill().children(|ui| {
            ui.text(&session.title)
                .text_size(16)
                .font_semibold()
                .truncate()
                .w_fill()
                .tooltip(&session.title);
            ui.row().gap(6).items_center().children(|ui| {
                if let Some(id) = session.project.as_deref() {
                    let title = self.view.project(id).map_or(id, |p| p.title.as_str());
                    ui.icon(I::Folder).size(13).text_color(t.muted_foreground);
                    ui.text(title)
                        .text_size(12)
                        .muted()
                        .truncate()
                        .tooltip(title);
                    ui.text("·").text_size(12).muted();
                }
                ui.icon(I::Cpu).size(13).text_color(t.muted_foreground);
                ui.text(&session.agent).text_size(12).muted().truncate();
                if let Some(card) = self.view.cards.iter().find(|c| c.session.id == session.id) {
                    let status = if card.paused {
                        "暂停排队".into()
                    } else if card.queued > 0 {
                        format!("排队 {}", card.queued)
                    } else {
                        format!("{} 轮", card.turns)
                    };
                    ui.text(format!("·  {status}")).text_size(12).muted();
                }
            });
        });
        if self.view.role.can_run() && !session.archived && !narrow {
            if icon(ui, "重命名", I::Edit) {
                self.editing = session.title.clone();
                ui.open_dialog(("rename", self.focused));
            }
            if self.view.workspace_available(&session) && icon(ui, "复制会话", I::GitFork) {
                self.run(Call::Fork {
                    session: session.id.clone(),
                    title: format!("{} · 分支", session.title),
                });
            }
            if self.view.workspace_available(&session) && icon(ui, "分支与交接", I::Users) {
                self.editing.clear();
                self.branch_prompt.clear();
                ui.open_dialog(("branch", self.focused));
            }
        }
        if !self.focused
            && !self.split_active
            && ui.window_size().0 >= 1060.
            && icon(ui, "分屏", I::SplitView)
        {
            let mut desk = Desktop::new(self.current.clone(), self.address.clone());
            desk.focused = true;
            desk.initial = self
                .view
                .sessions
                .iter()
                .find(|s| !s.archived && s.id != session.id)
                .map(|s| s.id.clone())
                .or(Some(session.id.clone()));
            self.split = Some(Box::new(desk));
        }
        if icon(ui, "更多操作", I::More) {
            ui.open_dialog(("session-actions", self.focused));
        }
    }

    pub fn thread(&mut self, ui: &mut Ui<'_>) {
        let Some(session) = self.view.active.clone() else {
            if self.view.agents.is_empty() {
                if !self.view.version.is_empty() {
                    empty(
                        ui,
                        I::Prompt,
                        "未检测到可用 Agent",
                        "请先安装并登录支持的 CLI 或 ACP Agent，再重启 Aster。也可以在主机页连接已有工作区。",
                    );
                    if ui.button("管理主机").primary().clicked() {
                        self.open(Page::Hosts);
                    }
                } else if self.offline {
                    empty(ui, I::WifiOff, "主机未连接", "请检查服务地址和凭据。");
                } else if self.host.is_none() && self.actions.is_closed() {
                    empty(
                        ui,
                        I::Server,
                        "连接 Aster 主机",
                        "连接这台电脑或其他 Aster 主机。",
                    );
                    if ui.button("连接主机").primary().clicked() {
                        self.open(Page::Hosts);
                    }
                } else {
                    empty(ui, I::Sync, "正在连接主机", "正在获取 Agent 和会话状态。");
                }
                return;
            }
            ui.column()
                .fill()
                .items_center()
                .justify_center()
                .gap(16)
                .p(28)
                .children(|ui| {
                    ui.image(logo()).size(66, 66).alt("Aster");
                    ui.text("开始新的工作").font_bold().text_size(28);
                    ui.text(format!(
                        "当前主机有 {} 个可用 Agent",
                        self.view.agents.len()
                    ))
                    .muted();
                    if self.view.role.can_run()
                        && ui
                            .button("新建会话")
                            .large()
                            .primary()
                            .icon(I::Plus)
                            .clicked()
                    {
                        self.open_new_session(ui, None);
                    }
                    if ui
                        .button("浏览已配置的 Agent")
                        .ghost()
                        .icon(I::Cpu)
                        .clicked()
                    {
                        self.open(Page::Agents);
                    }
                });
            return;
        };
        let narrow = self.focused || ui.available_width() < 650.;
        let available = self.view.workspace_available(&session);
        if self
            .reveal_turn
            .as_ref()
            .is_some_and(|(id, _)| id == &session.id)
        {
            self.panel.activate_chat();
        }
        ui.column()
            .fill()
            .px(if narrow { 12 } else { 24 })
            .py(14)
            .gap(12)
            .children(|ui| {
                if session.archived {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.icon(I::Archive).size(16);
                        ui.text("已归档 · 只读").muted().w_fill();
                        if self.view.role.can_run() && ui.button("恢复会话").clicked() {
                            self.run(Call::Archive {
                                session: session.id.clone(),
                                archived: false,
                            });
                        }
                    });
                } else if !available {
                    ui.text("此会话的项目或 Agent 当前不可用。")
                        .muted()
                        .text_sm();
                }
                self.approvals(ui);
                let (chat, action) = self.panel.show(
                    ui,
                    &session.id,
                    self.view.access,
                    self.view.role.can_run() && !session.archived,
                );
                if let Some(action) = action {
                    self.dispatch(action);
                }
                if !chat {
                    return;
                }
                ui.column().fill().items_center().children(|ui| {
                    ui.column()
                        .fill()
                        .max_w(860)
                        .gap(12)
                        .children(|ui| self.conversation(ui, &session, narrow));
                });
            });
    }
    fn conversation(&mut self, ui: &mut Ui<'_>, session: &Session, narrow: bool) {
        let can_compose =
            self.view.role.can_run() && !session.archived && self.view.workspace_available(session);
        if can_compose {
            let (opened, action) = self.composer.review(ui, &self.view, session, self.offline);
            if let Some(call) = action {
                self.run(call)
            }
            if opened {
                return;
            }
        }
        if self.view.history.is_empty() {
            empty(
                ui,
                I::Sparkle,
                "想让 Agent 做什么？",
                "描述目标、相关文件与验收条件。",
            );
        } else {
            ui.key(&session.id, |ui| {
                let list = ui
                    .list(self.view.history.len())
                    .estimated_row_height(200)
                    .stick_to_end()
                    .fill()
                    .show(|ui, i| {
                        self.turn(ui, session, i, narrow);
                    });
                if let Some((id, task)) = &self.reveal_turn
                    && id == &session.id
                    && let Some(row) = self.view.history.iter().position(|t| &t.id == task)
                {
                    ui.set_top_row(&list, row, 0);
                    self.reveal_turn = None;
                }
            });
        }
        if can_compose {
            self.compose(ui, session, narrow);
        } else if !self.view.role.can_run() {
            label(ui, "当前设备仅有查看权限");
        }
    }
    fn turn(&mut self, ui: &mut Ui<'_>, session: &Session, i: usize, narrow: bool) {
        let t = ui.theme();
        let mut command = None;
        let mut edit = None;
        let task = &self.view.history[i];
        let formatted = self.view.formatted.get(i);
        ui.key(&task.id, |ui| {
            ui.column()
                .w_fill()
                .gap(22)
                .py(12)
                .px(if narrow { 3 } else { 10 })
                .children(|ui| {
                    let max_w = (ui.available_width() * 0.79).clamp(310., 680.);
                    ui.row().w_fill().justify_end().children(|ui| {
                        ui.column()
                            .w_fill()
                            .max_w(max_w)
                            .px(17)
                            .py(12)
                            .gap(5)
                            .bg(t.surface.mix(t.accent, 0.082))
                            .rounded(17)
                            .children(|ui| {
                                ui.row().w_fill().gap(7).items_center().children(|ui| {
                                    ui.icon(I::User).size(15).text_color(t.secondary_foreground);
                                    ui.text("你")
                                        .text_color(t.secondary_foreground)
                                        .text_size(13)
                                        .font_semibold();
                                    ui.spacer();
                                    if self.view.role.can_run() && task.state == "queued" {
                                        if icon(ui, "修改排队内容", I::Edit) {
                                            edit = Some((task.id.clone(), task.prompt.clone()));
                                        }
                                        if icon(ui, "排到最前", I::ArrowUp) {
                                            command = Some(Call::Prioritize {
                                                id: task.id.clone(),
                                                interrupt: false,
                                            });
                                        }
                                        if icon(ui, "停止当前轮并立即发送", I::FastForward)
                                        {
                                            command = Some(Call::Prioritize {
                                                id: task.id.clone(),
                                                interrupt: true,
                                            });
                                        }
                                    }
                                    if icon(ui, "复制问题", I::Copy) {
                                        ui.copy_text(&task.prompt);
                                    }
                                });
                                self.composer.history(ui, task);
                                ui.text(&task.prompt).line_height(22).selectable().w_fill();
                            });
                    });
                    crate::composer::receipts(ui, task);
                    ui.column().w_fill().gap(12).px(3).children(|ui| {
                        ui.row().w_fill().gap(9).items_center().children(|ui| {
                            ui.image(logo()).size(27, 27).alt("Agent");
                            ui.text(&session.agent).font_semibold().truncate().w_fill();
                            state(ui, crate::design::turn_state(task));
                            if self.view.role.can_run()
                                && matches!(task.state.as_str(), "running" | "queued")
                                && icon(ui, "停止任务", I::Stop)
                            {
                                command = Some(Call::Cancel {
                                    id: task.id.clone(),
                                });
                            }
                            if !task.output.is_empty() && icon(ui, "复制回复", I::Copy) {
                                ui.copy_text(&task.output);
                            }
                        });
                        self.composer.progress(ui, task);
                        crate::composer::question_receipts(ui, task);
                        if let Some(doc) = formatted {
                            doc.show(ui);
                        } else {
                            ui.text(&task.output).w_fill().selectable();
                        }
                        if let Some(err) = &task.error {
                            ui.text(err).w_fill().text_color(t.danger).selectable();
                        }
                        if let (Some(id), Some(details)) = (&task.approval, &task.approval_details)
                            && self.view.role.can_review()
                        {
                            ui.column()
                                .w_fill()
                                .p(12)
                                .gap(10)
                                .bg(t.surface)
                                .border(1, t.warning)
                                .rounded(10)
                                .children(|ui| {
                                    label(ui, "Agent 请求授权");
                                    ui.text(details).w_fill().selectable();
                                    ui.row().gap(8).children(|ui| {
                                        for (name, allow) in [("拒绝", false), ("允许一次", true)]
                                        {
                                            let button = ui.button(name);
                                            if (if allow {
                                                button.primary()
                                            } else {
                                                button.outline()
                                            })
                                            .clicked()
                                            {
                                                command = Some(Call::Decide {
                                                    id: id.clone(),
                                                    allow,
                                                });
                                            }
                                        }
                                    });
                                });
                        }
                    });
                });
        });
        if let Some(call) = command {
            self.run(call);
        }
        if let Some((id, body)) = edit {
            self.edit_id = id;
            self.editing = body;
            ui.open_dialog(("edit-queued", self.focused));
        }
    }
    fn compose(&mut self, ui: &mut Ui<'_>, session: &Session, narrow: bool) {
        let t = ui.theme();
        let card = self.view.cards.iter().find(|c| c.session.id == session.id);
        let paused = card.is_some_and(|c| c.paused);
        let busy = card.is_some_and(|c| matches!(c.state.as_str(), "running" | "cancelling"));
        // A focused CPUI textarea claims Enter even with the command modifier.
        // Match its previous response against the current focus, then consume only
        // this shortcut before the editor can insert a newline.
        let command = Shortcut::command(Key::Enter);
        let in_editor = self
            .composer
            .input
            .as_ref()
            .is_some_and(|r| ui.key_pressed_on(r, Key::Enter));
        let shortcut = ((in_editor && ui.input().shortcuts.contains(&command))
            || (!self.split_active && ui.shortcut_pressed(command)))
            && ![
                "memories",
                "context-tray",
                "reviews",
                "progress",
                "new",
                "commands",
                "edit-queued",
                "rename",
                "branch",
                "session-actions",
            ]
            .iter()
            .any(|id| ui.is_dialog_open((*id, false)) || ui.is_dialog_open((*id, true)))
            && !ui.is_dialog_open("nav");
        let send = shortcut && ui.take_key(Key::Enter);
        ui.column()
            .w_fill()
            .bg(t.surface)
            .rounded(19)
            .shadow(20, 4, t.shadow)
            .border(1, t.border_strong)
            .px(15)
            .py(12)
            .gap(10)
            .focus_within(|style| style.border(1, t.accent))
            .children(|ui| {
                if let Some(task) = self
                    .view
                    .history
                    .iter()
                    .find(|t| t.steerable && t.approval.is_none() && t.state == "running")
                    && !self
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
                self.composer.chips(ui, &session.id, narrow);
                let editor = ui.key(&session.id, |ui| {
                    let hovering = ui.files_hovering();
                    ui.textarea(&mut self.draft)
                        .multiline(2)
                        .max_rows(7)
                        .unframed()
                        .w_fill()
                        .placeholder(if hovering && !self.split_active {
                            "松开以添加文件".to_string()
                        } else if narrow {
                            format!("给 {} 发送任务…", session.agent)
                        } else {
                            format!("给 {} 发送任务，或拖入文件…", session.agent)
                        })
                        .response()
                });
                self.composer.input = Some(editor);
                ui.row().w_fill().items_center().gap(7).children(|ui| {
                    self.context_actions(ui, &session.id, narrow);
                    if icon(
                        ui,
                        if paused {
                            "继续执行队列"
                        } else {
                            "暂停队列"
                        },
                        if paused { I::Play } else { I::Pause },
                    ) {
                        self.run(Call::PauseQueue {
                            session: session.id.clone(),
                            paused: !paused,
                        });
                    }
                    if icon(ui, "审批历史", I::ShieldCheck) {
                        ui.open_dialog(("reviews", self.focused));
                    }
                    if !narrow
                        && let Some(agent) = self
                            .view
                            .agent_details
                            .iter()
                            .find(|a| a.name == session.agent)
                    {
                        let text = if agent.model.is_empty() {
                            agent.protocol.to_uppercase()
                        } else {
                            agent.model.clone()
                        };
                        ui.text(text).muted().text_size(12).truncate();
                    }
                    ui.spacer();
                    if !narrow {
                        ui.text(if cfg!(target_os = "macos") {
                            "⌘ Enter"
                        } else {
                            "Ctrl + Enter"
                        })
                        .text_size(12)
                        .muted();
                    }
                    let ready = !self.draft.trim().is_empty() && self.draft.len() <= 65536;
                    let button = ui
                        .button(if paused || busy {
                            "加入队列"
                        } else {
                            "发送"
                        })
                        .icon(I::Send)
                        .primary()
                        .disabled(!ready || self.offline);
                    if (button.clicked() || send) && ready && !self.offline {
                        let call = self.composer.submission(
                            session.id.clone(),
                            &self.draft,
                            self.pending.as_ref(),
                        );
                        self.pending = Some(call.clone());
                        self.run(call);
                    }
                });
            });
    }

    fn approvals(&mut self, ui: &mut Ui<'_>) {
        let pending: Vec<_> = self
            .view
            .approvals
            .iter()
            .filter(|a| a.state == "pending")
            .collect();
        if pending.is_empty() {
            return;
        }
        let t = ui.theme();
        self.review_index = self.review_index.min(pending.len() - 1);
        let item = pending[self.review_index];
        let mut action = None;
        ui.column()
            .w_fill()
            .border(1, t.surface.mix(t.warning, 0.50))
            .bg(t.surface.mix(t.warning, 0.055))
            .rounded(11)
            .p(10)
            .gap(6)
            .children(|ui| {
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.icon(I::ShieldCheck).size(18).text_color(t.warning);
                    ui.text(format!(
                        "{}  ·  待审批 {} / {}",
                        match item.kind.as_str() {
                            "git" => "Git 操作",
                            "command" => "命令",
                            "workflow" => "工作流",
                            "mcp" => "MCP 工具调用",
                            _ => "文件变更",
                        },
                        self.review_index + 1,
                        pending.len()
                    ))
                    .font_semibold()
                    .text_color(t.warning)
                    .w_fill();
                    if pending.len() > 1 && icon(ui, "下一项", I::ChevronRight) {
                        self.review_index = (self.review_index + 1) % pending.len();
                    }
                    if self.view.role.can_review()
                        && icon(
                            ui,
                            "切换审批详情",
                            if self.review_open {
                                I::ChevronUp
                            } else {
                                I::ChevronDown
                            },
                        )
                    {
                        self.review_open = !self.review_open;
                    }
                });
                if self.view.role.can_review() && self.review_open {
                    let details = self.view.reviews.get(&item.id).unwrap_or(&item.details);
                    let height = (ui.window_size().1 * 0.20).clamp(76., 200.);
                    ui.key(&item.id, |ui| {
                        ui.scroll()
                            .h(height)
                            .w_fill()
                            .bg(t.surface)
                            .rounded(7)
                            .children(|ui| {
                                if matches!(item.kind.as_str(), "workflow" | "command" | "mcp") {
                                    ui.text(details).w_fill().selectable();
                                } else {
                                    for line in details.lines() {
                                        content::diff_line(ui, line);
                                    }
                                }
                            });
                    });
                    ui.row().w_fill().gap(8).children(|ui| {
                        if icon(ui, "复制完整请求", I::Copy) {
                            ui.copy_text(&item.details);
                        }
                        ui.spacer();
                        if ui
                            .button(if item.kind == "workflow" {
                                "拒绝继续"
                            } else {
                                "拒绝变更"
                            })
                            .small()
                            .outline()
                            .clicked()
                        {
                            action = Some(Call::Decide {
                                id: item.id.clone(),
                                allow: false,
                            });
                        }
                        if ui.button("批准一次").small().primary().clicked() {
                            action = Some(Call::Decide {
                                id: item.id.clone(),
                                allow: true,
                            });
                        }
                    });
                }
            });
        if let Some(call) = action {
            self.run(call);
        }
    }

    pub fn dialogs(&mut self, ui: &mut Ui<'_>) {
        self.composer.progress_details(ui, &self.view);
        ui.dialog(("new", self.focused))
            .title("新建会话")
            .children(|ui| {
                if self.view.agents.is_empty() {
                    ui.text("请先连接已配置 Agent 的服务器。");
                    return;
                }
                if !self.view.projects.is_empty() {
                    let mut projects = vec![(String::new(), "Agent 默认目录")];
                    projects.extend(
                        self.view
                            .projects
                            .iter()
                            .map(|p| (p.id.clone(), p.title.as_str())),
                    );
                    label(ui, "项目");
                    ui.select(&mut self.new_project, &projects).w_fill();
                }
                let agents = self.view.project_agents(&self.new_project);
                let Some(first) = agents.first() else {
                    ui.text("此项目暂无可用 Agent。").muted();
                    return;
                };
                if !agents.contains(&self.agent) {
                    self.agent.clone_from(first);
                }
                let options: Vec<_> = agents
                    .iter()
                    .map(|agent| (agent.clone(), agent.as_str()))
                    .collect();
                label(ui, "选择 Agent");
                ui.select(&mut self.agent, &options).w_fill();
                if self
                    .view
                    .agent_details
                    .iter()
                    .find(|a| a.name == self.agent)
                    .and_then(|a| a.runtime.as_ref())
                    .is_some_and(|s| !s.enabled)
                {
                    let warning = ui.theme().warning;
                    ui.text("此 Agent 已暂停。发送的消息将排队，恢复后开始执行。")
                        .text_sm()
                        .w_fill()
                        .text_color(warning);
                }
                label(ui, "会话标题");
                let enter = ui
                    .text_input(&mut self.title)
                    .autofocus()
                    .placeholder("例如，检查待提交的变更")
                    .w_fill()
                    .submitted();
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        ui.close_dialog(("new", self.focused));
                    }
                    let ready = !self.title.trim().is_empty() && self.title.len() <= 512;
                    if (ui.button("创建会话").primary().disabled(!ready).clicked() || enter)
                        && ready
                    {
                        self.run(Call::Create {
                            agent: self.agent.clone(),
                            title: self.title.trim().into(),
                            project: (!self.new_project.is_empty())
                                .then(|| self.new_project.clone()),
                        });
                        ui.close_dialog(("new", self.focused));
                    }
                });
            });
        self.command_palette(ui);
        let Some(s) = self.view.active.clone() else {
            return;
        };
        ui.dialog(("session-actions", self.focused))
            .title("会话操作")
            .children(|ui| {
                if self.view.role.can_run() {
                    if ui.button("重命名").icon(I::Edit).w_fill().clicked() {
                        self.editing = s.title.clone();
                        ui.close_dialog(("session-actions", self.focused));
                        ui.open_dialog(("rename", self.focused));
                    }
                    if !s.archived
                        && self.view.workspace_available(&s)
                        && ui.button("分支与交接").icon(I::GitFork).w_fill().clicked()
                    {
                        self.editing.clear();
                        self.branch_prompt.clear();
                        ui.close_dialog(("session-actions", self.focused));
                        ui.open_dialog(("branch", self.focused));
                    }
                    if ui
                        .button(if s.archived {
                            "恢复会话"
                        } else {
                            "归档会话"
                        })
                        .icon(I::Archive)
                        .w_fill()
                        .clicked()
                    {
                        self.run(Call::Archive {
                            session: s.id.clone(),
                            archived: !s.archived,
                        });
                        ui.close_dialog(("session-actions", self.focused));
                    }
                }
                if ui.button("复制会话 ID").icon(I::Copy).w_fill().clicked() {
                    ui.copy_text(&s.id);
                    ui.close_dialog(("session-actions", self.focused));
                }
                if !self.focused
                    && ui
                        .button("在新窗口中打开")
                        .icon(I::FloatingWindow)
                        .w_fill()
                        .clicked()
                {
                    self.detached = true;
                    ui.close_dialog(("session-actions", self.focused));
                }
            });
        ui.dialog(("rename", self.focused))
            .title("重命名会话")
            .children(|ui| {
                let submit = ui
                    .text_input(&mut self.editing)
                    .autofocus()
                    .w_fill()
                    .submitted();
                if (ui.button("保存名称").primary().clicked() || submit)
                    && !self.editing.trim().is_empty()
                {
                    self.run(Call::Rename {
                        session: s.id.clone(),
                        title: self.editing.clone(),
                    });
                    ui.close_dialog(("rename", self.focused));
                }
            });
        ui.dialog(("edit-queued", self.focused))
            .title("编辑排队任务")
            .children(|ui| {
                ui.textarea(&mut self.editing).multiline(5).w_fill();
                if ui.button("更新任务").primary().clicked() {
                    self.run(Call::EditQueued {
                        id: self.edit_id.clone(),
                        prompt: self.editing.clone(),
                    });
                    ui.close_dialog(("edit-queued", self.focused));
                }
            });
        ui.dialog(("branch", self.focused))
            .title("分支与交接")
            .children(|ui| {
                ui.select(
                    &mut self.branch,
                    &[
                        (0, "子任务 · 独立上下文"),
                        (1, "侧聊 · 复制已完成轮次"),
                        (2, "交接 · 复制给另一个 Agent"),
                    ],
                )
                .w_fill();
                let agents = self
                    .view
                    .project_agents(s.project.as_deref().unwrap_or_default());
                let Some(first) = agents.first() else {
                    return;
                };
                if !agents.contains(&self.branch_agent) {
                    self.branch_agent.clone_from(first);
                }
                let options: Vec<_> = agents
                    .iter()
                    .map(|agent| (agent.clone(), agent.as_str()))
                    .collect();
                ui.select(&mut self.branch_agent, &options).w_fill();
                ui.text_input(&mut self.editing)
                    .placeholder("新会话标题")
                    .w_fill();
                ui.textarea(&mut self.branch_prompt)
                    .multiline(3)
                    .placeholder("首条任务，可选")
                    .w_fill();
                if ui
                    .button("创建分支")
                    .primary()
                    .disabled(self.editing.trim().is_empty())
                    .clicked()
                {
                    self.run(Call::Branch {
                        session: s.id.clone(),
                        title: self.editing.clone(),
                        agent: self.branch_agent.clone(),
                        kind: match self.branch {
                            0 => BranchKind::Subagent,
                            1 => BranchKind::Side,
                            _ => BranchKind::Handoff,
                        },
                        prompt: (!self.branch_prompt.trim().is_empty())
                            .then(|| self.branch_prompt.clone()),
                    });
                    ui.close_dialog(("branch", self.focused));
                }
            });
        ui.sheet(("reviews", self.focused))
            .size(480)
            .title("审批历史")
            .children(|ui| {
                if self.view.approvals.is_empty() {
                    empty(
                        ui,
                        I::ShieldCheck,
                        "暂无变更请求",
                        "文件和 Git 审批会出现在这里。",
                    );
                }
                ui.scroll().fill().gap(12).children(|ui| {
                    for a in &self.view.approvals {
                        ui.row().gap(8).children(|ui| {
                            ui.text(&a.kind);
                            state(ui, &a.state);
                        });
                        ui.text(&a.details)
                            .text_sm()
                            .line_clamp(8)
                            .w_fill()
                            .selectable();
                        if !a.details.is_empty() && icon(ui, "复制详情", I::Copy) {
                            ui.copy_text(&a.details);
                        }
                    }
                });
            });
    }

    fn command_palette(&mut self, ui: &mut Ui<'_>) {
        let key = ("commands", self.focused);
        ui.dialog(key).title("命令面板").children(|ui| {
            let enter = ui
                .text_input(&mut self.command)
                .icon(I::Search)
                .autofocus()
                .placeholder("切换主机、打开会话或搜索消息")
                .w_fill()
                .submitted();
            let query = self.command.trim().to_lowercase();
            let matches = |value: &str| value.to_lowercase().contains(&query);
            let mut session = None;
            let mut server = None;
            let mut page = None;
            let mut search = false;
            ui.scroll().max_h(320).w_fill().gap(5).children(|ui| {
                if !query.is_empty() {
                    for target in self
                        .account
                        .saved
                        .iter()
                        .filter(|s| {
                            s.address != self.address && (matches(s.label()) || matches(&s.address))
                        })
                        .take(4)
                    {
                        ui.key(("server", &target.address), |ui| {
                            if ui
                                .button(target.label())
                                .icon(I::Server)
                                .ghost()
                                .w_fill()
                                .clicked()
                                || (enter
                                    && (query == target.label().to_lowercase()
                                        || query == target.address.to_lowercase()))
                            {
                                server = Some(target.address.clone());
                            }
                        });
                    }
                    for item in self
                        .view
                        .sessions
                        .iter()
                        .filter(|s| {
                            !s.archived
                                && projects::includes(&self.project, s)
                                && (matches(&s.title)
                                    || matches(&s.agent)
                                    || s.project
                                        .as_deref()
                                        .and_then(|id| self.view.project(id))
                                        .is_some_and(|p| matches(&p.title)))
                        })
                        .take(6)
                    {
                        ui.key(&item.id, |ui| {
                            let clicked = ui
                                .button(&item.title)
                                .icon(I::MessageSquare)
                                .ghost()
                                .w_fill()
                                .clicked();
                            if clicked || (enter && session.is_none()) {
                                session = Some(item.id.clone());
                            }
                        });
                    }
                    search = ui
                        .button("搜索消息内容")
                        .icon(I::Search)
                        .ghost()
                        .w_fill()
                        .clicked();
                }
                for target in [
                    Page::Overview,
                    Page::Inbox,
                    Page::Search,
                    Page::Archive,
                    Page::Agents,
                    Page::Usage,
                    Page::Studio,
                    Page::Devices,
                    Page::Hosts,
                    Page::Settings,
                ] {
                    if matches(target.caption())
                        && (ui.button(target.caption()).ghost().w_fill().clicked()
                            || (enter && query == target.caption()))
                    {
                        page = Some(target);
                    }
                }
            });
            if let Some(address) = server {
                self.choose_server(address);
            } else if let Some(id) = session {
                self.select(id);
            } else if let Some(page) = page {
                self.open(page);
            } else if search || (enter && !query.is_empty()) {
                self.query = self.command.trim().to_owned();
                self.hits = None;
                self.open(Page::Search);
                self.search_messages();
            } else {
                return;
            }
            ui.close_dialog(key);
            self.command.clear();
        });
    }
}
