use super::*;

impl Desktop {
    pub(super) fn inspector_tasks(&mut self, ui: &mut Ui<'_>, session: &Session) {
        let t = ui.theme();
        let mut call = None;
        let mut jump = None;
        let mut linked = None;
        let current = self.view.cards.iter().find(|c| c.session.id == session.id);
        let can_manage = self.view.role.can_run() && !session.archived && !self.offline;
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.text(format!("会话任务  ·  {}", self.view.history.len()))
                .text_size(14.)
                .font_semibold()
                .w_fill();
            if let Some(card) = current
                && can_manage
                && ui
                    .button(if card.paused {
                        "恢复队列"
                    } else {
                        "暂停队列"
                    })
                    .small()
                    .outline()
                    .clicked()
            {
                call = Some(Call::PauseQueue {
                    session: session.id.clone(),
                    paused: !card.paused,
                });
            }
            if icon(ui, "刷新会话任务", I::Refresh) {
                let _ = self.actions.try_send(Action::Refresh);
            }
        });
        let parent = current.and_then(|c| c.parent.as_deref());
        let related = self
            .view
            .cards
            .iter()
            .filter(|card| {
                card.parent.as_deref() == Some(&session.id) || parent == Some(&card.session.id)
            })
            .collect::<Vec<_>>();
        if !related.is_empty() {
            ui.column()
                .w_fill()
                .bg(t.surface)
                .border(1, t.border)
                .rounded(10)
                .p(10)
                .gap(6)
                .children(|ui| {
                    label(ui, "关联会话");
                    ui.scroll().max_h(120).gap(4).w_fill().children(|ui| {
                        for card in related {
                            ui.row().gap(6).w_fill().items_center().children(|ui| {
                                let kind = if parent == Some(&card.session.id) {
                                    "来源"
                                } else {
                                    match card.origin.as_str() {
                                        "side" => "侧聊",
                                        "subagent" => "子任务",
                                        "handoff" => "交接",
                                        _ => "分支",
                                    }
                                };
                                label(ui, kind);
                                if ui
                                    .button(&card.session.title)
                                    .ghost()
                                    .small()
                                    .w_fill()
                                    .tooltip(&card.session.title)
                                    .clicked()
                                {
                                    linked = Some(card.session.id.clone());
                                }
                                state(ui, &card.state);
                            });
                        }
                    });
                });
        }
        if self.view.history.is_empty() {
            empty(
                ui,
                I::Layers,
                "还没有任务",
                "发送消息后可在这里查看进度和排队情况。",
            );
        } else {
            let total = self.view.history.len();
            ui.list(total)
                .fill()
                .estimated_row_height(112)
                .show(|ui, index| {
                    let task = &self.view.history[total - index - 1];
                    ui.column().w_fill().pb(8).children(|ui| {
                        ui.column()
                            .w_fill()
                            .bg(t.surface)
                            .border(1, t.border)
                            .rounded(12)
                            .p(12)
                            .gap(8)
                            .children(|ui| {
                                ui.row().items_center().gap(6).w_fill().children(|ui| {
                                    label(ui, &format!("第 {} 轮", total - index));
                                    state(ui, design::turn_state(task));
                                    ui.spacer();
                                    if icon(ui, "定位到消息", I::ArrowUpRight) {
                                        jump = Some(task.id.clone());
                                    }
                                });
                                ui.text(&task.prompt)
                                    .w_fill()
                                    .line_clamp(3)
                                    .tooltip(&task.prompt);
                                if !task.progress.plan.is_empty() || !task.progress.tools.is_empty()
                                {
                                    self.composer.progress(ui, task);
                                }
                                if can_manage && matches!(task.state.as_str(), "queued" | "running")
                                {
                                    ui.row().gap(6).w_fill().children(|ui| {
                                        if task.state == "queued"
                                            && ui.button("优先执行").small().outline().clicked()
                                        {
                                            call = Some(Call::Prioritize {
                                                id: task.id.clone(),
                                                interrupt: false,
                                            });
                                        }
                                        if ui.button("停止任务").small().ghost().clicked() {
                                            call = Some(Call::Cancel {
                                                id: task.id.clone(),
                                            });
                                        }
                                    });
                                }
                            });
                    });
                });
        }
        if let Some(id) = linked {
            self.select(id);
        }
        if let Some(id) = jump {
            self.panel.activate_chat();
            self.reveal_turn = Some((session.id.clone(), id));
        }
        if let Some(call) = call {
            self.run(call);
        }
    }
}
