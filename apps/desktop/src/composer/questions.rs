//! Foreground review is explicit. No field claims focus or a shortcut while
//! the user is still composing an ordinary message.
use super::*;
use crate::question_form;
use aster_protocol::{AgentQuestion, Answers, QuestionAction};

#[derive(Default)]
pub(super) struct Questions {
    pub(super) opened: Option<String>,
    drafts: BTreeMap<String, Draft>,
}

struct Draft {
    session: String,
    form: question_form::Draft,
}

impl Draft {
    fn new(session: &str, question: &AgentQuestion) -> Self {
        Self {
            session: session.into(),
            form: question_form::Draft::new(&question.form),
        }
    }
}

impl Composer {
    pub fn sync_questions(&mut self, view: &View) {
        if !view.role.can_run() {
            self.questions = Questions::default();
            return;
        }
        self.questions.drafts.retain(|id, draft| {
            if view.active.as_ref().is_some_and(|s| s.id == draft.session) {
                view.history
                    .iter()
                    .flat_map(|t| &t.questions)
                    .any(|q| q.id == *id && q.state == "pending")
            } else {
                view.cards
                    .iter()
                    .any(|c| c.session.id == draft.session && c.questions > 0)
            }
        });
        if self
            .questions
            .opened
            .as_ref()
            .is_some_and(|id| !self.questions.drafts.contains_key(id))
        {
            self.questions.opened = None;
        }
    }

    pub fn review(
        &mut self,
        ui: &mut Ui<'_>,
        view: &View,
        session: &Session,
        offline: bool,
    ) -> (bool, Option<Call>) {
        let Some((task, q)) = view
            .history
            .iter()
            .flat_map(|task| task.questions.iter().map(move |q| (task, q)))
            .find(|(_, q)| q.state == "pending")
        else {
            return (false, None);
        };
        let t = ui.theme();
        let drafts = &mut self.questions;
        if drafts.opened.as_deref() != Some(&q.id) {
            ui.row()
                .w_fill()
                .items_center()
                .px(13)
                .py(11)
                .bg(t.surface.mix(t.warning, 0.07))
                .rounded(12)
                .gap(10)
                .children(|ui| {
                    ui.icon(I::Help).size(19).text_color(t.warning);
                    ui.column().gap(3).w_fill().children(|ui| {
                        ui.text(format!("{} 正在等你回答", session.agent))
                            .text_size(12)
                            .text_color(t.warning)
                            .truncate()
                            .w_fill();
                        ui.text(&q.form.message).font_medium().truncate().w_fill();
                    });
                    if ui.button("查看问题").outline().small().clicked() {
                        drafts
                            .drafts
                            .entry(q.id.clone())
                            .or_insert_with(|| Draft::new(&session.id, q));
                        drafts.opened = Some(q.id.clone());
                    }
                });
            return (false, None);
        }
        let draft = drafts
            .drafts
            .entry(q.id.clone())
            .or_insert_with(|| Draft::new(&session.id, q));
        let mut action = None;
        ui.key(&q.id, |ui| {
            ui.column()
                .fill()
                .p(18)
                .gap(12)
                .bg(t.surface)
                .rounded(17)
                .border(1, t.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        ui.row().p(8).bg(t.secondary).rounded(11).children(|ui| {
                            ui.icon(I::Help).size(18).text_color(t.secondary_foreground);
                        });
                        ui.text(&session.agent).font_semibold().w_fill().truncate();
                        badge(ui, "等待回答", t.warning);
                        if ui
                            .button("返回对话")
                            .ghost()
                            .small()
                            .icon(I::ArrowLeft)
                            .clicked()
                        {
                            drafts.opened = None
                        }
                    });
                    ui.scroll().fill().gap(20).p(2).children(|ui| {
                        ui.text(&q.form.message)
                            .text_size(20)
                            .font_semibold()
                            .w_fill()
                            .selectable();
                        for (i, f) in q.form.fields.iter().enumerate() {
                            ui.key(&f.key, |ui| draft.form.field(ui, f, i));
                        }
                    });
                    ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                    ui.text("回答将发给上方 Agent。请勿填写密码、密钥或验证码。")
                        .text_size(12)
                        .muted()
                        .w_fill();
                    let valid = draft.form.valid(&q.form);
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        if ui.button("拒绝").ghost().disabled(offline).clicked() {
                            action = Some(QuestionAction::Decline)
                        }
                        ui.spacer();
                        if ui
                            .button("取消提问")
                            .outline()
                            .disabled(offline)
                            .tooltip("通知 Agent 取消这次提问")
                            .clicked()
                        {
                            action = Some(QuestionAction::Cancel)
                        }
                        if ui
                            .button("发送回答")
                            .primary()
                            .disabled(!valid || offline)
                            .clicked()
                            && valid
                        {
                            action = Some(QuestionAction::Accept)
                        }
                    });
                });
        });
        (
            true,
            action
                .filter(|_| !offline)
                .map(|action| Call::AnswerQuestion {
                    session: session.id.clone(),
                    task: task.id.clone(),
                    id: q.id.clone(),
                    action,
                    values: if action == QuestionAction::Accept {
                        draft.form.answers().clone()
                    } else {
                        Answers::new()
                    },
                }),
        )
    }
}

pub(crate) fn receipts(ui: &mut Ui<'_>, task: &Task) {
    let t = ui.theme();
    for q in &task.questions {
        let (label, color) = match q.state.as_str() {
            "accepted" => ("已回答", t.success),
            "declined" => ("已拒绝回答", t.muted_foreground),
            "cancelled" => ("已取消", t.muted_foreground),
            "pending" => continue,
            _ => ("问题已失效", t.warning),
        };
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.icon(I::Help).size(14).text_color(color);
            ui.text(&q.form.message)
                .text_size(13)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(&q.form.message);
            badge(ui, label, color);
        });
    }
}
