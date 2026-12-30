use super::*;

impl Composer {
    fn instruction(&mut self, session: &str, task: &str, text: &str) -> Call {
        if let Some(
            existing @ Call::Steer {
                task: turn,
                text: body,
                ..
            },
        ) = self.instructions.get(session)
            && task == turn
            && body == text
        {
            return existing.clone();
        }
        let call = Call::Steer {
            id: Uuid::new_v4().to_string(),
            session: session.into(),
            task: task.into(),
            text: text.into(),
        };
        self.instructions.insert(session.into(), call.clone());
        call
    }

    pub fn accept_instruction(&mut self, session: &str, id: &str) -> Option<String> {
        if let Some(Call::Steer { id: sent, text, .. }) = self.instructions.get(session)
            && sent == id
        {
            let text = text.clone();
            self.instructions.remove(session);
            Some(text)
        } else {
            None
        }
    }

    pub fn steering_bar(
        &mut self,
        ui: &mut Ui<'_>,
        task: &Task,
        text: &str,
        offline: bool,
    ) -> Option<Call> {
        let t = ui.theme();
        let has_context = self.drafts.get(&task.session).is_some_and(Basket::full);
        let valid = !offline && !has_context && !text.trim().is_empty() && text.len() <= 16384;
        let mut submit = false;
        ui.row()
            .w_fill()
            .items_center()
            .gap(8)
            .px(10)
            .py(6)
            .rounded(12)
            .bg(t.surface.mix(t.success, 0.07))
            .children(|ui| {
                ui.icon(I::Sparkle).size(16).text_color(t.success);
                ui.text(if has_context {
                    "附件或记忆需要加入队列"
                } else if text.len() > 16384 {
                    "本轮补充最多 16 KiB"
                } else {
                    "可向当前任务补充文字"
                })
                .text_sm()
                .w_fill()
                .truncate()
                .text_color(t.success);
                submit = ui
                    .button("补充本轮")
                    .outline()
                    .small()
                    .disabled(!valid)
                    .tooltip("发送给正在执行的 Agent。发送快捷键仍会加入下一轮队列。")
                    .clicked();
            });
        (submit && valid).then(|| self.instruction(&task.session, &task.id, text))
    }
}

pub(crate) fn receipts(ui: &mut Ui<'_>, task: &Task) {
    let t = ui.theme();
    for item in &task.steering {
        let (label, color) = match item.state.as_str() {
            "injected" => ("已送达", t.success),
            "pending" => ("等待发送", t.muted_foreground),
            "sending" => ("等待回执", t.accent),
            "prompt_required" => ("需另发一轮", t.warning),
            "unsent" => ("未发送", t.warning),
            "rejected" => ("Agent 已拒绝", t.danger),
            _ => ("送达未知", t.warning),
        };
        ui.key(&item.id, |ui| {
            ui.column()
                .w_fill()
                .gap(6)
                .rounded(12)
                .px(14)
                .py(10)
                .bg(t.surface.mix(color, 0.055))
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.icon(I::ArrowUpRight).size(15).text_color(color);
                        ui.text("本轮补充").font_medium().text_sm();
                        badge(ui, label, color);
                        ui.spacer();
                        if icon(ui, "复制补充内容", I::Copy) {
                            ui.copy_text(&item.text);
                        }
                    });
                    ui.text(&item.text).selectable().w_fill().line_height(22);
                });
        });
    }
}

#[test]
fn retries_are_per_turn_and_late_responses_do_not_erase_new_text() {
    let mut composer = Composer::default();
    let Call::Steer { id, .. } = composer.instruction("s", "a", "x") else {
        panic!()
    };
    let Call::Steer { id: retry, .. } = composer.instruction("s", "a", "x") else {
        panic!()
    };
    assert_eq!(id, retry);
    let Call::Steer { id: second, .. } = composer.instruction("s", "a", "y") else {
        panic!()
    };
    assert_ne!(id, second);
    assert_eq!(composer.accept_instruction("s", &id), None);
    let Call::Steer { id: next, .. } = composer.instruction("s", "b", "y") else {
        panic!()
    };
    assert_ne!(next, second);
    assert_eq!(composer.accept_instruction("s", &next), Some("y".into()));
}
