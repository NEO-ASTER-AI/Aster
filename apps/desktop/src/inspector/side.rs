use super::*;
use aster_protocol::TurnOptions;

impl Desktop {
    pub(super) fn inspector_side(&mut self, ui: &mut Ui<'_>, session: &Session) {
        let t = ui.theme();
        let mut open = false;
        let mut returned = None;
        let mut submit = None;
        let mut switch_agent: Option<(String, String, String)> = None;
        let mut load = false;
        let busy = self.shelf.pending.is_some();
        let offline = self.offline;
        let children: Vec<_> = self
            .view
            .cards
            .iter()
            .filter(|card| {
                card.parent.as_deref() == Some(&session.id)
                    && card.origin == "side"
                    && !card.session.archived
            })
            .cloned()
            .collect();
        ui.row()
            .w_fill()
            .gap(6)
            .items_center()
            .bg(t.surface)
            .border(1, t.border)
            .rounded(10)
            .p(8)
            .children(|ui| {
                let mut options = vec![(String::new(), "新侧聊")];
                options.extend(
                    children
                        .iter()
                        .map(|c| (c.session.id.clone(), c.session.title.as_str())),
                );
                let mut chosen = self.shelf.child.clone();
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut chosen, &options).w_fill().disabled(busy)
                )
                .changed()
                {
                    self.shelf.choose_child(chosen);
                }
                if !self.shelf.child.is_empty() {
                    if icon(ui, "刷新侧聊", I::Refresh) {
                        self.shelf.loaded_cursor = None;
                        self.shelf.problem.clear();
                    }
                    if icon(ui, "打开侧聊会话", I::ArrowUpRight) {
                        open = true;
                    }
                }
            });
        let child = children.iter().find(|c| c.session.id == self.shelf.child);
        let side_child = (!self.shelf.child.is_empty()).then(|| self.shelf.child.clone());
        if self.shelf.child.is_empty() {
            let names = self
                .view
                .project_agents(session.project.as_deref().unwrap_or_default());
            if !names.contains(&self.shelf.agent) {
                self.shelf.agent = session.agent.clone();
            }
            let agents: Vec<_> = names
                .iter()
                .map(|name| (name.clone(), name.as_str()))
                .collect();
            if !agents.is_empty() {
                ui.row().items_center().gap(8).w_fill().children(|ui| {
                    label(ui, "使用 Agent");
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.shelf.agent, &agents)
                            .w_fill()
                            .disabled(busy)
                    );
                });
            }
            empty(
                ui,
                I::MessageSquare,
                "在旁边追问",
                "发送时会复制当前会话已完成的轮次。侧聊有独立的历史，回答可带回主会话。",
            );
        } else {
            if let Some(card) = child {
                ui.column()
                    .w_fill()
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded(10)
                    .p(10)
                    .gap(6)
                    .children(|ui| {
                        let narrow = ui.available_width() < 320.;
                        self.composer
                            .bind_agent(&card.session.id, &card.session.agent);
                        let names = self
                            .view
                            .project_agents(card.session.project.as_deref().unwrap_or_default());
                        let mut agents: Vec<(String, String)> = names
                            .iter()
                            .map(|name| (name.clone(), name.clone()))
                            .collect();
                        if !agents.iter().any(|(id, _)| id == &card.session.agent) {
                            agents.insert(0, (card.session.agent.clone(), card.session.agent.clone()));
                        }
                        let reason = if !self.view.side_agent_switch {
                            Some("此主机不支持侧聊切换 Agent".to_owned())
                        } else if !self.view.role.can_run() {
                            Some("当前角色不能切换 Agent".to_owned())
                        } else if offline {
                            Some("离线，暂时不能切换 Agent".to_owned())
                        } else if !self.view.workspace_available(&card.session) {
                            Some("当前 Agent 不可用或不在项目允许列表".to_owned())
                        } else if !card.idle {
                            Some(
                                if card.state == "running" {
                                    "任务运行中，结束后可切换 Agent"
                                } else if card.state == "cancelling" {
                                    "任务停止中，结束后可切换 Agent"
                                } else if card.queued > 0 {
                                    "有排队任务，完成后可切换 Agent"
                                } else if card.pending > 0 {
                                    "有待处理审批，处理后可切换 Agent"
                                } else if card.active_workflows > 0 {
                                    "有活动工作流，结束后可切换 Agent"
                                } else {
                                    "会话忙碌，空闲后可切换 Agent"
                                }
                                .to_owned(),
                            )
                        } else if busy {
                            Some("正在处理侧聊请求".to_owned())
                        } else {
                            None
                        };
                        let mut selected = card.session.agent.clone();
                        let mut changed = false;
                        if narrow {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                label(ui, "Agent");
                                ui.spacer();
                                state(ui, &card.state);
                            });
                            changed = crate::navigation::popup_select!(ui, ui
                                .select(&mut selected, &agents)
                                .small()
                                .w_fill()
                                .disabled(reason.is_some())
                                ).changed();
                        } else {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                label(ui, "Agent");
                                changed = crate::navigation::popup_select!(ui, ui
                                    .select(&mut selected, &agents)
                                    .small()
                                    .w_fill()
                                    .disabled(reason.is_some())
                                    ).changed();
                                state(ui, &card.state);
                            });
                        }
                        if changed && selected != card.session.agent {
                            switch_agent = Some((
                                card.session.id.clone(),
                                selected,
                                card.session.agent.clone(),
                            ));
                        }
                        if let Some(reason) = &reason {
                            ui.text(reason).w_fill().text_sm().muted().line_clamp(2);
                        }
                        if let Some(previous) = self
                            .shelf
                            .previous_agent(&card.session.id)
                            .map(str::to_owned)
                            && previous != card.session.agent
                        {
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                if ui
                                    .button(format!("切回 {previous}"))
                                    .small()
                                    .primary()
                                    .disabled(reason.is_some())
                                    .clicked()
                                {
                                    switch_agent = Some((
                                        card.session.id.clone(),
                                        previous.clone(),
                                        card.session.agent.clone(),
                                    ));
                                }
                                ui.text("一键切回上一 Agent").text_sm().muted().w_fill();
                            });
                        }
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            self.effort_menu(ui, &card.session.id, &card.session.agent, narrow);
                            self.side_model_menu(ui, &card.session, narrow);
                        });
                        if self.view.side_agent_switch {
                            ui.text("切换 Agent 会重置模型并可能影响提示缓存（来源：Kettu 0.2.1 Release Notes，未验证 Kettu 内部实现）。")
                            .w_fill()
                            .text_sm()
                            .muted()
                            .line_clamp(4);
                            ui.text("草稿与模型选择不跨 Desktop 进程重启持久化；会话 Agent 绑定与原生线程清理会持久化。")
                            .w_fill()
                            .text_sm()
                            .muted()
                            .line_clamp(4);
                        }
                    });
            }
            if !busy
                && !self.offline
                && self.shelf.loaded_cursor != Some(self.view.cursor)
                && self.shelf.problem.is_empty()
            {
                self.shelf.loaded_cursor = Some(self.view.cursor);
                load = true;
            }
            if self.shelf.turns.is_empty() {
                empty(
                    ui,
                    I::MessageSquare,
                    if busy || load {
                        "正在读取侧聊…"
                    } else {
                        "暂时没有对话"
                    },
                    "",
                );
            } else {
                ui.key(&self.shelf.child, |ui| {
                    ui.list(self.shelf.turns.len())
                        .fill()
                        .stick_to_end()
                        .estimated_row_height(122)
                        .show(|ui, i| {
                            let (task, output) = &self.shelf.turns[i];
                            ui.column().w_fill().gap(9).py(8).children(|ui| {
                                ui.column()
                                    .w_fill()
                                    .bg(t.secondary)
                                    .rounded(10)
                                    .p(10)
                                    .children(|ui| {
                                        ui.text(&task.prompt).w_fill().selectable();
                                    });
                                ui.row().items_center().gap(4).w_fill().children(|ui| {
                                    state(ui, design::turn_state(task));
                                    ui.spacer();
                                    if !task.output.is_empty() {
                                        if icon(ui, "复制侧聊回答", I::Copy) {
                                            ui.copy_text(&task.output);
                                        }
                                        if ui
                                            .button("带回草稿")
                                            .small()
                                            .ghost()
                                            .disabled(session.archived)
                                            .clicked()
                                        {
                                            returned = Some(task.output.clone());
                                        }
                                    }
                                });
                                if !task.output.is_empty() {
                                    output.show(ui);
                                }
                                if let Some(message) = &task.error {
                                    ui.text(message).w_fill().text_sm().text_color(t.danger);
                                }
                            });
                        });
                });
            }
        }
        let side_agent = child.map(|card| card.session.agent.clone());
        let options = side_child
            .as_ref()
            .zip(side_agent.as_deref())
            .map(|(id, agent)| self.composer.selected_options_for(id, agent))
            .unwrap_or_default();
        let enabled = !session.archived
            && self.view.workspace_available(session)
            && if self.shelf.child.is_empty() {
                !self.shelf.agent.is_empty()
            } else {
                child.is_some_and(|c| self.view.workspace_available(&c.session))
            };
        let new_agent = self.shelf.agent.clone();
        let key = self.shelf.side_key();
        let prompt = self.shelf.drafts.entry(key).or_default();
        ui.column()
            .w_fill()
            .bg(t.surface)
            .border(1, t.border)
            .rounded(12)
            .p(10)
            .gap(8)
            .children(|ui| {
                ui.textarea(prompt)
                    .multiline(3)
                    .w_fill()
                    .placeholder("输入侧聊问题")
                    .disabled(!enabled || busy);
                ui.row().gap(6).w_fill().items_center().children(|ui| {
                    ui.text(if prompt.len() > 65536 {
                        "超出 64 KiB 限制"
                    } else if !enabled {
                        "此会话当前无法发送"
                    } else {
                        "仅发送到侧聊"
                    })
                    .text_sm()
                    .w_fill()
                    .muted();
                    if ui
                        .button("发送侧聊")
                        .small()
                        .icon(I::ArrowUp)
                        .primary()
                        .disabled(
                            !enabled
                                || busy
                                || offline
                                || prompt.trim().is_empty()
                                || prompt.len() > 65536,
                        )
                        .clicked()
                    {
                        let text = prompt.trim().to_owned();
                        submit = Some(if let Some(id) = side_child.clone() {
                            if options != TurnOptions::default() {
                                Call::SubmitWithOptions {
                                    session: id,
                                    id: Uuid::new_v4().to_string(),
                                    prompt: text,
                                    files: Vec::new(),
                                    memories: Vec::new(),
                                    options: options.clone(),
                                }
                            } else {
                                Call::Submit {
                                    session: id,
                                    id: Uuid::new_v4().to_string(),
                                    prompt: text,
                                }
                            }
                        } else {
                            Call::Branch {
                                session: session.id.clone(),
                                agent: new_agent,
                                title: side_title(&text),
                                kind: BranchKind::Side,
                                prompt: Some(text),
                            }
                        });
                    }
                });
            });
        if open {
            let id = self.shelf.child.clone();
            self.select(id);
        } else if let Some(output) = returned {
            self.append_draft(&output);
        } else if let Some((session, agent, expected_agent)) = switch_agent {
            let _ = self.inspect(Call::SetSideAgent {
                session,
                agent,
                expected_agent,
            });
        } else if let Some(call) = submit {
            let _ = self.inspect(call);
        } else if load {
            let session = self.shelf.child.clone();
            let _ = self.inspect(Call::History { session });
        }
    }
}
