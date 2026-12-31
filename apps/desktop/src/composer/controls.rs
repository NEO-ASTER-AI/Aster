use super::*;
use cpui::Key;

impl Desktop {
    fn send_shortcut(&self, ui: &mut Ui<'_>) -> bool {
        // CPUI text areas reserve Enter. Consume the command chord before the
        // editor handles it, but leave plain Enter and IME composition alone.
        let command = Shortcut::command(Key::Enter);
        let focused = self
            .composer
            .input
            .as_ref()
            .is_some_and(|r| ui.key_pressed_on(r, Key::Enter));
        let shortcut = (focused && ui.input().shortcuts.contains(&command))
            || (!self.split_active
                && self.panel.chat()
                && !self.browser.side
                && ui.shortcut_pressed(command));
        shortcut
            && ![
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
            ]
            .iter()
            .any(|id| (0..9u8).any(|pane| ui.is_dialog_open((*id, pane))))
            && !ui.is_dialog_open("nav")
            && !ui.is_dialog_open("tree-rename")
            && ui.take_key(Key::Enter)
    }

    fn permission_details(&mut self, ui: &mut Ui<'_>, agent: &str, narrow: bool) {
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
        let label = match self.view.role {
            Role::Viewer => "只读",
            Role::Operator => "操作权限",
            Role::Reviewer => "审批权限",
            Role::Maintainer => "维护权限",
            Role::Admin => "管理员",
        };
        let button = ui
            .button(label)
            .small()
            .ghost()
            .icon(I::Shield)
            .tooltip("查看主机授权与当前 Agent 的工作区权限");
        let anchor = if narrow { button.icon_only() } else { button }.response();
        ui.popover(&anchor)
            .side(cpui::Side::Top)
            .w(278)
            .children(|ui| {
                ui.column().w_fill().p(7).gap(8).children(|ui| {
                    ui.text(format!("主机权限 · {label}")).font_semibold();
                    for (name, allowed) in [
                        ("读取项目文件", access.files),
                        ("申请写入文件", access.write_files),
                        ("查看 Git", access.git),
                        ("申请 Git 变更", access.git_write),
                        ("交互式终端", access.terminal),
                    ] {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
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

    fn location_strip(&mut self, ui: &mut Ui<'_>, session: Option<&Session>, narrow: bool) {
        let t = ui.theme();
        let id = session.map_or_else(
            || self.new_project.clone(),
            |s| s.project.clone().unwrap_or_default(),
        );
        let title = self
            .view
            .project(&id)
            .map_or("Agent 默认目录", |p| &p.title)
            .to_owned();
        let display: String = title.chars().take(if narrow { 10 } else { 25 }).collect();
        let agent = session.map_or_else(|| self.agent.clone(), |s| s.agent.clone());
        let mut home = false;
        let mut usage = false;
        let mut use_project = None;
        let mut register = false;
        ui.row()
            .w_fill()
            .items_center()
            .px(9)
            .h(if self.dense { 26 } else { 34 })
            .gap(4)
            .children(|ui| {
                let host: String = self.host_name().chars().take(16).collect();
                let button = ui
                    .button(host)
                    .icon(self.host_icon())
                    .small()
                    .ghost()
                    .tooltip(&self.address);
                if (if narrow { button.icon_only() } else { button }).clicked() {
                    home = true;
                }
                let trigger = ui
                    .button(display)
                    .icon(if session.is_some_and(|s| s.worktree.is_some()) {
                        I::Worktree
                    } else {
                        I::Folder
                    })
                    .small()
                    .ghost()
                    .tooltip(title)
                    .response();
                ui.popover(&trigger)
                    .side(cpui::Side::Top)
                    .w(250)
                    .children(|ui| {
                        if let Some(s) = session {
                            if let Some(tree) = &s.worktree {
                                ui.text(format!("工作树 · {tree}"))
                                    .text_sm()
                                    .muted()
                                    .truncate();
                            }
                            ui.text("选择项目后新建会话").text_sm().muted();
                        }
                        if self.can_register()
                            && ui.menu_item("打开项目目录").icon(I::FolderPlus).clicked()
                        {
                            register = true;
                        }
                        ui.scroll().w_fill().max_h(220).children(|ui| {
                            if ui
                                .menu_item("Agent 默认目录")
                                .icon(if id.is_empty() { I::Check } else { I::Folder })
                                .clicked()
                            {
                                use_project = Some(String::new());
                            }
                            for p in &self.view.projects {
                                if ui
                                    .menu_item(&p.title)
                                    .icon(if id == p.id { I::Check } else { I::Folder })
                                    .clicked()
                                {
                                    use_project = Some(p.id.clone());
                                }
                            }
                        });
                    });
                ui.spacer();
                if let Some(clicked) = self.quota(ui, &agent, narrow) {
                    usage = clicked;
                } else if let Some(count) = self.metrics.recent
                    && self.metrics.total.is_some_and(|n| n > 0)
                {
                    if ui
                        .button(format!("近 5 小时  {} tokens", metrics::tokens(count)))
                        .small()
                        .ghost()
                        .tooltip("主机近 5 小时上报的输入与输出总量")
                        .clicked()
                    {
                        usage = true;
                    }
                } else if !narrow {
                    let hint = if self.offline {
                        "主机离线"
                    } else if self.view.agents.is_empty() {
                        "未配置 Agent"
                    } else if cfg!(target_os = "macos") {
                        "⌘ Enter 发送"
                    } else {
                        "Ctrl + Enter 发送"
                    };
                    ui.text(hint).text_size(11).text_color(t.muted_foreground);
                }
            });
        if register {
            self.open_registration(ui);
        }
        if home {
            self.open(Page::Hosts);
        }
        if usage {
            self.open(Page::Usage);
        }
        if let Some(id) = use_project {
            if session.is_some() {
                self.open_new_session(ui, None);
            }
            self.new_project = id;
        }
    }

    pub(crate) fn compose(&mut self, ui: &mut Ui<'_>, session: Option<&Session>, narrow: bool) {
        if session.is_none() {
            self.sync_draft_memory();
        }
        let t = ui.theme();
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
        let shortcut = self.send_shortcut(ui);
        let thin = self.dense || ui.window_size().1 < 640.;
        let mut footer = t;
        footer.foreground = t.muted_foreground;
        footer.font_size_sm = 12.;
        ui.column()
            .w_fill()
            .rounded(16)
            .bg(t.background)
            .border(1, t.border)
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .bg(t.surface)
                    .rounded(15)
                    .border(1, t.border)
                    .disabled(self.launch_prompt.is_some())
                    .px(if narrow { 9 } else { 13 })
                    .py(if thin { 5 } else { 9 })
                    .gap(if thin { 4 } else { 7 })
                    .focus_within(|style| style.border(1, t.border_strong))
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
                        if incompatible_image {
                            ui.text("当前 Agent 只接受文本。请移除图片，或选择支持图片的 Agent。")
                                .text_sm()
                                .w_fill()
                                .text_color(t.warning);
                        }
                        let editor = ui.key(key, |ui| {
                            let hovering = ui.files_hovering() && self.pointer_in_pane(ui);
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
                                .placeholder(if hovering {
                                    "松开以添加文件".to_owned()
                                } else {
                                    format!("给 {} 发送任务，或拖入文件…", Self::agent_name(&agent))
                                })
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
                            .gap(if narrow { 2 } else { 5 })
                            .children(|ui| {
                                self.context_actions(ui, key, true);
                                self.stash_menu(ui, key, &agent, narrow);
                                self.permission_details(ui, &agent, narrow);
                                self.effort_menu(ui, key, &agent, narrow);
                                if session.is_some() {
                                    let button = ui
                                        .button(if paused {
                                            "继续执行队列"
                                        } else {
                                            "暂停队列"
                                        })
                                        .icon(if paused { I::Play } else { I::Pause })
                                        .small()
                                        .ghost()
                                        .tooltip(if paused {
                                            "继续执行队列"
                                        } else {
                                            "暂停队列"
                                        });
                                    if (if paused && !narrow {
                                        button
                                    } else {
                                        button.icon_only()
                                    })
                                    .clicked()
                                    {
                                        self.run(Call::PauseQueue {
                                            session: key.into(),
                                            paused: !paused,
                                        });
                                    }
                                }
                                ui.spacer();
                                if session.is_some() && icon(ui, "审批历史", I::Inbox) {
                                    ui.open_dialog(("reviews", self.pane));
                                }
                                self.model_menu(ui, session, narrow);
                                let ready = !self.offline
                                    && !incompatible_image
                                    && !self.draft.trim().is_empty()
                                    && self.draft.len() <= 65536
                                    && !agent.is_empty()
                                    && self.launch_prompt.is_none();
                                let label = if self.launch_prompt.is_some() {
                                    "创建中"
                                } else if paused || busy {
                                    "加入队列"
                                } else {
                                    "发送"
                                };
                                let mut button = t;
                                button.radius = 17.;
                                button.control_height = 31.;
                                button.accent = if ready {
                                    t.accent
                                } else {
                                    t.surface.mix(t.accent, 0.18)
                                };
                                button.accent_foreground =
                                    if ready { t.accent_foreground } else { t.accent };
                                let clicked = ui.with_theme(button, |ui| {
                                    let b = ui
                                        .button(label)
                                        .primary()
                                        .icon(I::ArrowUp)
                                        .disabled(!ready)
                                        .tooltip(label);
                                    if (busy || paused) && !narrow {
                                        b.clicked()
                                    } else {
                                        b.icon_only().clicked()
                                    }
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
                            });
                    });
                ui.with_theme(footer, |ui| self.location_strip(ui, session, narrow));
            });
    }
}
