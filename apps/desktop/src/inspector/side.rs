use super::*;

impl Desktop {
    pub(super) fn inspector_side(&mut self, ui: &mut Ui<'_>, session: &Session) {
        let t = ui.theme();
        let mut open = false;
        let mut returned = None;
        let mut submit = None;
        let mut load = false;
        let side = &mut self.shelf;
        let busy = side.pending.is_some();
        let children: Vec<_> = self
            .view
            .cards
            .iter()
            .filter(|card| {
                card.parent.as_deref() == Some(&session.id)
                    && card.origin == "side"
                    && !card.session.archived
            })
            .collect();
        ui.row().w_fill().gap(5).items_center().children(|ui| {
            let mut options = vec![(String::new(), "新侧聊")];
            options.extend(
                children
                    .iter()
                    .map(|c| (c.session.id.clone(), c.session.title.as_str())),
            );
            let mut chosen = side.child.clone();
            if ui
                .select(&mut chosen, &options)
                .w_fill()
                .disabled(busy)
                .changed()
            {
                side.choose_child(chosen);
            }
            if !side.child.is_empty() {
                if icon(ui, "刷新侧聊", I::Refresh) {
                    side.loaded_cursor = None;
                    side.problem.clear();
                }
                if icon(ui, "打开侧聊会话", I::ArrowUpRight) {
                    open = true;
                }
            }
        });
        let child = children
            .iter()
            .find(|c| c.session.id == side.child)
            .copied();
        if side.child.is_empty() {
            let names = self
                .view
                .project_agents(session.project.as_deref().unwrap_or_default());
            if !names.contains(&side.agent) {
                side.agent = session.agent.clone();
            }
            let agents: Vec<_> = names
                .iter()
                .map(|name| (name.clone(), name.as_str()))
                .collect();
            if !agents.is_empty() {
                ui.row().items_center().gap(8).w_fill().children(|ui| {
                    label(ui, "使用 Agent");
                    ui.select(&mut side.agent, &agents).w_fill().disabled(busy);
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
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(&card.session.agent)
                        .text_sm()
                        .muted()
                        .truncate()
                        .w_fill();
                    state(ui, &card.state);
                });
            }
            if !busy
                && !self.offline
                && side.loaded_cursor != Some(self.view.cursor)
                && side.problem.is_empty()
            {
                side.loaded_cursor = Some(self.view.cursor);
                load = true;
            }
            if side.turns.is_empty() {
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
                ui.key(&side.child, |ui| {
                    ui.list(side.turns.len())
                        .fill()
                        .stick_to_end()
                        .estimated_row_height(122)
                        .show(|ui, i| {
                            let (task, output) = &side.turns[i];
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
        let enabled = !session.archived
            && self.view.workspace_available(session)
            && if side.child.is_empty() {
                !side.agent.is_empty()
            } else {
                child.is_some_and(|c| self.view.workspace_available(&c.session))
            };
        let key = side.side_key();
        let prompt = side.drafts.entry(key).or_default();
        ui.textarea(prompt)
            .multiline(3)
            .w_fill()
            .placeholder("输入侧聊问题")
            .disabled(!enabled || busy);
        ui.row().gap(8).w_fill().items_center().children(|ui| {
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
                        || self.offline
                        || prompt.trim().is_empty()
                        || prompt.len() > 65536,
                )
                .clicked()
            {
                let text = prompt.trim().to_owned();
                submit = Some(if side.child.is_empty() {
                    Call::Branch {
                        session: session.id.clone(),
                        agent: side.agent.clone(),
                        title: format!(
                            "侧聊 · {}",
                            text.lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(48)
                                .collect::<String>()
                        ),
                        kind: BranchKind::Side,
                        prompt: Some(text),
                    }
                } else {
                    Call::Submit {
                        session: side.child.clone(),
                        id: Uuid::new_v4().to_string(),
                        prompt: text,
                    }
                });
            }
        });
        if open {
            let id = side.child.clone();
            self.select(id);
        } else if let Some(output) = returned {
            self.append_draft(&output);
        } else if let Some(call) = submit {
            self.inspect(call);
        } else if load {
            let session = side.child.clone();
            self.inspect(Call::History { session });
        }
    }
}
