use super::*;
use crate::design::{empty, state};
use aster_protocol::BranchKind;

mod approval;
mod find;
mod palette;
mod steps;

impl Desktop {
    pub(crate) fn open_find_in_session(&mut self) {
        if self.page != Page::Thread {
            self.open(Page::Thread);
        }
        self.thread_find_open = true;
        self.panel.find_focus = true;
    }

    pub fn thread(&mut self, ui: &mut Ui<'_>) {
        let Some(session) = self.view.active.clone() else {
            if self.view.agents.is_empty() {
                if !self.view.version.is_empty() {
                    if self.provider_access().is_some() {
                        self.provider_welcome(ui);
                    } else {
                        empty(
                            ui,
                            I::Prompt,
                            "当前主机没有可用的 Agent",
                            "请检查主机上的 Agent 配置，或连接其他主机。",
                        );
                        if ui.button("管理主机").primary().clicked() {
                            self.open(Page::Hosts);
                        }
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
            self.home(ui);
            return;
        };
        let narrow = self.pane != 0 || ui.available_width() < 650.;
        let dark = ui.theme().is_dark();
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
            .bg(design::app_bg(dark))
            .px(if narrow { 12 } else { 18 })
            .pt(if self.dense { 5 } else { 12 })
            .pb(if self.dense {
                5
            } else if narrow {
                12
            } else {
                22
            })
            .gap(10)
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
                if self.panel.chat() && !self.browser.side {
                    self.chat_body(ui, &session, narrow);
                } else if ui.available_width() >= 898. && !self.split_active {
                    let mut width = self.inspector_width;
                    ui.resizable(&mut width)
                        .size_second()
                        .min(370)
                        .min_rest(430)
                        .first(|ui| self.chat_body(ui, &session, true))
                        .second(|ui| self.inspector(ui, &session));
                    self.inspector_width = width;
                } else {
                    self.inspector(ui, &session);
                }
            });
    }
    fn inspector(&mut self, ui: &mut Ui<'_>, session: &Session) {
        self.show_right_inspector(ui, session);
    }
    fn chat_body(&mut self, ui: &mut Ui<'_>, session: &Session, narrow: bool) {
        let dark = ui.theme().is_dark();
        let pad = if narrow { 0. } else { 20. };
        let max = Self::conversation_width(ui).min(728.);
        ui.column()
            .fill()
            .items_center()
            .bg(design::app_bg(dark))
            .children(|ui| {
                ui.column()
                    .fill()
                    .max_w(max + pad * 2.)
                    .px(pad)
                    .gap(if self.dense { 3 } else { 9 })
                    .children(|ui| {
                        if self.thread_find_open {
                            self.find_bar(ui, session);
                        }
                        self.conversation(ui, session, narrow);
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
            self.prompt_hint(ui, &session.agent);
        } else {
            // Chat turns vary from a few lines to full code/diff blocks (hundreds of px).
            // Virtual lists with a small estimated row height misplace appended turns; a real
            // scroll container with sticky-end tracking lays out every turn at its true height.
            ui.key(&session.id, |ui| {
                let reveal_index = self.reveal_turn.as_ref().and_then(|(id, task)| {
                    if id == &session.id {
                        self.view.history.iter().position(|t| &t.id == task)
                    } else {
                        None
                    }
                });
                let mut reveal_response = None;
                let (_, area) = ui
                    .scroll()
                    .w_fill()
                    .fill()
                    .stick_to_end()
                    .children_with_response(|ui| {
                        for i in 0..self.view.history.len() {
                            let (_, row) = ui.column().w_fill().children_with_response(|ui| {
                                self.turn(ui, session, i, narrow);
                            });
                            if Some(i) == reveal_index {
                                reveal_response = Some(row);
                            }
                        }
                    });
                if let Some(row) = reveal_response {
                    ui.scroll_into_view(&row);
                    self.reveal_turn = None;
                } else if self
                    .reveal_turn
                    .as_ref()
                    .is_some_and(|(id, _)| id == &session.id)
                    && reveal_index.is_none()
                {
                    // Target turn is already gone (e.g. rewound); do not keep retrying forever.
                    self.reveal_turn = None;
                }
                let _ = area;
            });
        }
        if can_compose {
            self.compose(ui, Some(session), narrow);
        } else if !self.view.role.can_run() {
            label(ui, "当前设备仅有查看权限");
        }
    }
    fn turn(&mut self, ui: &mut Ui<'_>, session: &Session, i: usize, narrow: bool) {
        let t = ui.theme();
        let dark = t.is_dark();
        let mut command = None;
        let mut edit = None;
        let mut show_files: Option<String> = None;
        let mut copy_to_draft: Option<String> = None;
        let can_rewind = i + 1 == self.view.history.len() && self.can_rewind();
        let task = &self.view.history[i];
        let formatted = self.view.formatted.get(i);
        let turn_changes = changes::available(&self.view);
        let changes_label =
            changes::turn_changes_label(self.file_history.as_ref(), &session.id, &task.id);
        ui.key(&task.id, |ui| {
            ui.column()
                .w_fill()
                .gap(12)
                .py(6)
                .px(if narrow { 2 } else { 4 })
                .children(|ui| {
                    let max_w = (ui.available_width() * 0.80).clamp(200., 640.);
                    ui.row().w_fill().justify_end().children(|ui| {
                        ui.column()
                            .max_w(max_w)
                            .items_end()
                            .gap(6)
                            .children(|ui| {
                                self.composer.history(ui, task);
                                ui.column()
                                    .px(14)
                                    .py(8)
                                    .gap(4)
                                    .bg(design::chip_bg(dark))
                                    .rounded(12)
                                    .children(|ui| {
                                        ui.text(&task.prompt)
                                            .text_size(14.)
                                            .line_height(22.)
                                            .selectable();
                                    });
                                let mut muted = t;
                                muted.foreground = t.muted_foreground;
                                ui.with_theme(muted, |ui| {
                                    ui.row()
                                        .w_fill()
                                        .justify_end()
                                        .gap(2)
                                        .items_center()
                                        .children(|ui| {
                                            if icon(ui, "复制问题", I::Copy) {
                                                ui.copy_text(&task.prompt);
                                            }
                                            if self.view.role.can_run() && task.state == "queued" {
                                                if icon(ui, "修改排队内容", I::Edit) {
                                                    edit = Some((
                                                        task.id.clone(),
                                                        task.prompt.clone(),
                                                    ));
                                                }
                                                if icon(ui, "排到最前", I::ArrowUp) {
                                                    command = Some(Call::Prioritize {
                                                        id: task.id.clone(),
                                                        interrupt: false,
                                                    });
                                                }
                                                if icon(
                                                    ui,
                                                    "停止当前轮并立即发送",
                                                    I::FastForward,
                                                ) {
                                                    command = Some(Call::Prioritize {
                                                        id: task.id.clone(),
                                                        interrupt: true,
                                                    });
                                                }
                                            }
                                            if self.view.role.can_run()
                                                && !session.archived
                                                && !task.prompt.trim().is_empty()
                                                && icon(ui, "复制到输入框", I::ArrowDown)
                                            {
                                                copy_to_draft = Some(task.prompt.clone());
                                            }
                                            if can_rewind
                                                && ui
                                                    .button("回退一轮")
                                                    .small()
                                                    .ghost()
                                                    .icon(I::Undo)
                                                    .icon_only()
                                                    .tooltip(
                                                        "回退这一轮对话，保留工作区文件。可从输入框放回。",
                                                    )
                                                    .clicked()
                                            {
                                                command = Some(Call::Rewind {
                                                    session: session.id.clone(),
                                                    task: task.id.clone(),
                                                });
                                            }
                                            if !session.archived
                                                && self.view.workspace_available(session)
                                                && ui
                                                    .button("复制整个会话")
                                                    .small()
                                                    .ghost()
                                                    .icon(I::GitFork)
                                                    .icon_only()
                                                    .tooltip("复制整个会话到新会话（不是仅此轮）")
                                                    .clicked()
                                            {
                                                command = Some(Call::Fork {
                                                    session: session.id.clone(),
                                                    title: format!("{} · 分支", session.title),
                                                });
                                            }
                                        });
                                });
                            });
                    });
                    crate::composer::receipts(ui, task);
                    ui.column()
                        .w_fill()
                        .gap(10)
                        .px(if narrow { 0 } else { 2 })
                        .children(|ui| {
                            ui.row().w_fill().gap(7).items_center().children(|ui| {
                                ui.image(logo()).size(16, 16).alt("Agent");
                                ui.text(&session.agent)
                                    .font_semibold()
                                    .text_size(13.)
                                    .truncate()
                                    .w_fill();
                                state(ui, crate::design::turn_state(task));
                                if self.view.role.can_run()
                                    && matches!(task.state.as_str(), "running" | "queued")
                                    && icon(ui, "停止任务", I::Stop)
                                {
                                    command = Some(Call::Cancel {
                                        id: task.id.clone(),
                                    });
                                }
                                if !task.output.is_empty() && icon(ui, "复制回复", I::Copy)
                                {
                                    ui.copy_text(&task.output);
                                }
                            });
                            if steps::show(ui, task, &mut self.panel.tool_expanded) {
                                self.panel.progress_task = Some(task.id.clone());
                                ui.open_dialog(("progress", self.pane));
                            }
                            crate::composer::question_receipts(ui, task);
                            if let Some(doc) = formatted {
                                doc.show(ui);
                            } else {
                                ui.text(&task.output).w_fill().selectable();
                            }
                            if let Some(err) = &task.error {
                                ui.text(err)
                                    .w_fill()
                                    .text_size(13.)
                                    .text_color(t.danger)
                                    .selectable();
                            }
                            if let Some(call) = approval::card(
                                ui,
                                &self.view,
                                session,
                                task,
                                &mut self.review_open,
                            ) {
                                command = Some(call);
                            }
                            if turn_changes
                                && ui
                                    .button(&changes_label)
                                    .small()
                                    .ghost()
                                    .icon(I::FileDiff)
                                    .tooltip("查看本轮文件变更并申请恢复（恢复需要审批）")
                                    .clicked()
                            {
                                show_files = Some(task.id.clone());
                            }
                        });
                });
        });
        if let Some(call) = command {
            self.run(call);
        }
        if let Some(prompt) = copy_to_draft {
            self.copy_prompt_to_draft(&prompt);
            if let Some(response) = self.composer.input.as_ref() {
                ui.focus(response);
            }
        }
        if let Some(task_id) = show_files {
            self.show_task_changes(ui, &task_id);
        }
        if let Some((id, body)) = edit {
            self.edit_id = id;
            self.editing = body;
            ui.open_dialog(("edit-queued", self.pane));
        }
    }

    fn copy_prompt_to_draft(&mut self, prompt: &str) {
        if !self.view.role.can_run()
            || self
                .view
                .active
                .as_ref()
                .is_none_or(|session| session.archived)
            || prompt.trim().is_empty()
        {
            return;
        }
        match steps::append_draft(&self.draft, prompt, aster_plugin::MAX_INPUT) {
            Ok(next) => {
                self.draft = next;
                self.pending = None;
                self.panel.activate_chat();
                self.browser.side = false;
                self.open(Page::Thread);
            }
            Err(message) => self.error = message.into(),
        }
    }
    fn approvals(&mut self, ui: &mut Ui<'_>) {
        let inline: std::collections::BTreeSet<&str> = self
            .view
            .history
            .iter()
            .filter_map(|task| task.approval.as_deref())
            .collect();
        let pending: Vec<_> = self
            .view
            .approvals
            .iter()
            .filter(|a| a.state == "pending")
            .filter(|a| !(self.view.role.can_review() && inline.contains(a.id.as_str())))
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
                            "file_restore" => "恢复文件",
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

    fn progress_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("progress", self.pane);
        if self.panel.progress_task.is_none() {
            self.composer.progress_details(ui, &self.view);
            return;
        }
        if !ui.is_dialog_open(key) {
            self.panel.progress_task = None;
            return;
        }
        let Some(id) = self.panel.progress_task.clone() else {
            return;
        };
        let pane = self.pane;
        let Some(task) = self.view.history.iter().find(|task| task.id == id) else {
            ui.close_dialog(key);
            self.panel.progress_task = None;
            return;
        };
        steps::details_sheet(ui, pane, task);
        if !ui.is_dialog_open(key) || ui.dialog_dismissed(key) {
            self.panel.progress_task = None;
        }
    }

    pub fn dialogs(&mut self, ui: &mut Ui<'_>) {
        self.progress_dialog(ui);
        self.file_history_sheet(ui);
        ui.dialog(("new", self.pane))
            .title("新建会话")
            .children(|ui| {
                if self.view.agents.is_empty() {
                    ui.text("请先连接已配置 Agent 的服务器。");
                    return;
                }
                if self.can_register()
                    && ui
                        .button("打开项目目录")
                        .icon(I::FolderPlus)
                        .ghost()
                        .clicked()
                {
                    ui.close_dialog(("new", self.pane));
                    self.open_registration(ui);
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
                    let mut permissions = false;
                    ui.row().gap(6).items_center().w_fill().children(|ui| {
                        ui.select(&mut self.new_project, &projects).w_fill();
                        if !self.offline
                            && self.view.can_edit_access(&self.new_project)
                            && ui
                                .button("项目权限")
                                .icon(I::Shield)
                                .small()
                                .ghost()
                                .clicked()
                        {
                            permissions = true;
                        }
                    });
                    if permissions {
                        self.edit_access(ui, self.new_project.clone(), true);
                    }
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
                    if ui
                        .button("直接开始")
                        .ghost()
                        .disabled(self.launch_prompt.is_some())
                        .tooltip("打开空白输入框，发送时自动命名")
                        .clicked()
                    {
                        self.select(composer::NEW_SESSION.into());
                        self.title.clear();
                        ui.close_dialog(("new", self.pane));
                    }
                    if ui.button("取消").ghost().clicked() {
                        ui.close_dialog(("new", self.pane));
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
                        ui.close_dialog(("new", self.pane));
                    }
                });
            });
        self.command_palette(ui);
        let Some(s) = self.view.active.clone() else {
            return;
        };
        ui.dialog(("session-actions", self.pane))
            .title("会话操作")
            .children(|ui| {
                if self.view.role.can_run() {
                    if ui.button("重命名").icon(I::Edit).w_fill().clicked() {
                        self.editing = s.title.clone();
                        ui.close_dialog(("session-actions", self.pane));
                        ui.open_dialog(("rename", self.pane));
                    }
                    if self.can_rewind()
                        && ui
                            .button("回退一轮")
                            .icon(I::Undo)
                            .w_fill()
                            .tooltip("保留工作区文件和历史用量，回退后可放回。")
                            .clicked()
                    {
                        self.run(Call::Rewind {
                            session: s.id.clone(),
                            task: self.view.history.last().unwrap().id.clone(),
                        });
                        ui.close_dialog(("session-actions", self.pane));
                    }
                    if changes::available(&self.view)
                        && ui
                            .button("文件变更历史")
                            .icon(I::FileDiff)
                            .w_fill()
                            .clicked()
                    {
                        ui.close_dialog(("session-actions", self.pane));
                        self.show_changes(ui, None);
                    }
                    if !s.archived
                        && self.view.workspace_available(&s)
                        && ui.button("复制会话").icon(I::GitFork).w_fill().clicked()
                    {
                        self.run(Call::Fork {
                            session: s.id.clone(),
                            title: format!("{} · 分支", s.title),
                        });
                        ui.close_dialog(("session-actions", self.pane));
                    }
                    if !s.archived
                        && self.view.workspace_available(&s)
                        && ui.button("分支与交接").icon(I::GitFork).w_fill().clicked()
                    {
                        self.editing.clear();
                        self.branch_prompt.clear();
                        ui.close_dialog(("session-actions", self.pane));
                        ui.open_dialog(("branch", self.pane));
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
                        if s.archived {
                            self.run(Call::Archive {
                                session: s.id.clone(),
                                archived: false,
                            });
                        } else {
                            self.board.confirm_archive(s.id.clone(), s.title.clone());
                        }
                        ui.close_dialog(("session-actions", self.pane));
                    }
                }
                if ui.button("复制会话 ID").icon(I::Copy).w_fill().clicked() {
                    ui.copy_text(&s.id);
                    ui.close_dialog(("session-actions", self.pane));
                }
                if self.pane == 0
                    && ui
                        .button("在新窗口中打开")
                        .icon(I::FloatingWindow)
                        .w_fill()
                        .clicked()
                {
                    self.detached = true;
                    ui.close_dialog(("session-actions", self.pane));
                }
            });
        ui.dialog(("rename", self.pane))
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
                    ui.close_dialog(("rename", self.pane));
                }
            });
        ui.dialog(("edit-queued", self.pane))
            .title("编辑排队任务")
            .children(|ui| {
                ui.textarea(&mut self.editing).multiline(5).w_fill();
                if ui.button("更新任务").primary().clicked() {
                    self.run(Call::EditQueued {
                        id: self.edit_id.clone(),
                        prompt: self.editing.clone(),
                    });
                    ui.close_dialog(("edit-queued", self.pane));
                }
            });
        ui.dialog(("branch", self.pane))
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
                    ui.close_dialog(("branch", self.pane));
                }
            });
        ui.sheet(("reviews", self.pane))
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn task(id: &str, prompt: &str, output: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": "s1",
            "prompt": prompt,
            "output": output,
            "state": "completed"
        }))
        .unwrap()
    }

    fn thread_app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(12);
        app.actions = sender;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        let session = Session {
            id: "s1".into(),
            title: "Alpha".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        (app, receiver)
    }

    #[test]
    fn open_find_in_session_switches_to_thread_and_focuses() {
        let (mut app, _actions) = thread_app();
        app.page = Page::Settings;
        app.open_find_in_session();
        assert!(app.page == Page::Thread);
        assert!(app.thread_find_open);
        assert!(app.panel.find_focus);
    }

    #[test]
    fn copy_to_draft_appends_without_overwriting_the_draft() {
        let (mut app, _actions) = thread_app();
        app.draft = "keep me".into();
        app.view.history = vec![task("t1", "Question 1", "Answer 1")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "复制到输入框");
        window.frame();
        assert_eq!(window.app.draft, "keep me\nQuestion 1");
        let editor = window.only(TestRole::MultilineTextInput);
        assert_eq!(window.focused().map(|node| node.id), Some(editor.id));
    }

    #[test]
    fn inline_approval_card_decides_without_duplicating_the_banner() {
        let (mut app, mut actions) = thread_app();
        let details =
            serde_json::json!({"path":"a.txt","before":"old\n","after":"new\n"}).to_string();
        let mut item = task("t1", "Change a.txt", "");
        item.state = "running".into();
        item.approval = Some("approval-1".into());
        item.approval_details = Some(details.clone());
        app.view.history = vec![item];
        app.view.approvals = vec![Approval {
            id: "approval-1".into(),
            session: "s1".into(),
            kind: "file_write".into(),
            details,
            state: "pending".into(),
            decision: None,
        }];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "允许一次").is_some());
        assert!(window.find(TestRole::Button, "拒绝").is_some());
        assert!(window.find(TestRole::Button, "批准一次").is_none());
        assert!(window.find(TestRole::Label, "等待你的授权").is_some());
        window.click(TestRole::Button, "查看差异");
        window.frame();
        assert!(window.find(TestRole::Label, "+new").is_some());
        window.click(TestRole::Button, "允许一次");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: true })) if id == "approval-1"
        ));
        window.click(TestRole::Button, "拒绝");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: false })) if id == "approval-1"
        ));
    }

    #[test]
    fn compact_tool_flow_opens_the_progress_sheet() {
        let (mut app, _actions) = thread_app();
        let item: Task = serde_json::from_value(serde_json::json!({
            "id": "t1",
            "session": "s1",
            "prompt": "Run tests",
            "output": "",
            "state": "running",
            "progress": {
                "plan": [],
                "tools": [{
                    "id": "tool-1",
                    "kind": "exec",
                    "name": "cargo test",
                    "state": "running",
                    "started": 10,
                    "updated": 10
                }],
                "more_steps": false,
                "more_tools": false
            }
        }))
        .unwrap();
        app.view.history = vec![item];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(
            window
                .find(TestRole::Label, "正在执行 cargo test")
                .is_some()
        );
        window.click(TestRole::Button, "详情");
        window.frame();
        assert!(window.find(TestRole::Label, "执行进度").is_some());
        assert_eq!(window.app.panel.progress_task.as_deref(), Some("t1"));
        window.click(TestRole::Button, "关闭进度");
        window.frame();
        assert!(window.app.panel.progress_task.is_none());
    }

    #[test]
    fn find_in_session_focuses_and_cycles_matches() {
        let (mut app, _actions) = thread_app();
        app.view.history = vec![
            task("t1", "Alpha start", "one"),
            task("t2", "Beta", "two"),
            task("t3", "Gamma", "alpha end"),
        ];
        app.open_find_in_session();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.type_text("alpha");
        window.frame();
        assert!(window.find(TestRole::Label, "1/2").is_some());
        window.key(cpui::Key::Enter);
        assert!(window.find(TestRole::Label, "2/2").is_some());
        window.key(cpui::Key::Enter);
        assert!(window.find(TestRole::Label, "1/2").is_some());
        window.click(TestRole::Button, "关闭查找");
        window.frame();
        assert!(!window.app.thread_find_open);
        assert!(window.find(TestRole::Label, "1/2").is_none());
    }
}
