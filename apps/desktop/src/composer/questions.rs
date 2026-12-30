//! Foreground review is explicit. No field claims focus or a shortcut while
//! the user is still composing an ordinary message.
use super::*;
use aster_protocol::{AgentQuestion, Answers, Field, FieldKind, QuestionAction};

#[derive(Default)]
pub(super) struct Questions {
    pub(super) opened: Option<String>,
    drafts: BTreeMap<String, Draft>,
}

struct Draft {
    session: String,
    answers: Answers,
    custom: BTreeMap<String, String>,
}

impl Draft {
    fn new(session: &str, question: &AgentQuestion) -> Self {
        let answers = question
            .form
            .fields
            .iter()
            .filter(|f| !f.initial.is_empty())
            .map(|f| (f.key.clone(), f.initial.clone()))
            .collect();
        Self {
            session: session.into(),
            answers,
            custom: BTreeMap::new(),
        }
    }

    fn choose(&mut self, field: &Field, value: &str) {
        let selected = self.answers.entry(field.key.clone()).or_default();
        if selected.iter().any(|v| v == value) {
            selected.retain(|v| v != value);
        } else {
            if field.kind != FieldKind::Multi {
                selected.clear()
            }
            selected.push(value.into());
        }
        self.custom.remove(&field.key);
        if selected.is_empty() {
            self.answers.remove(&field.key);
        }
    }

    fn option(&mut self, ui: &mut Ui<'_>, field: &Field, value: &str, label: &str, hint: &str) {
        let t = ui.theme();
        let selected = self
            .answers
            .get(&field.key)
            .is_some_and(|list| list.iter().any(|v| v == value));
        let multi = field.kind == FieldKind::Multi;
        let (_, response) = ui
            .row()
            .w_fill()
            .items_center()
            .gap(11)
            .px(13)
            .py(10)
            .rounded(11)
            .bg(if selected {
                t.surface.mix(t.accent, 0.075)
            } else {
                t.surface
            })
            .border(1, if selected { t.accent } else { t.border })
            .hover(|s| s.border(1, t.accent))
            .children_with_response(|ui| {
                ui.row()
                    .size(18, 18)
                    .rounded(if multi { 5 } else { 10 })
                    .items_center()
                    .justify_center()
                    .bg(if selected { t.accent } else { t.surface })
                    .border(1, if selected { t.accent } else { t.border_strong })
                    .children(|ui| {
                        if selected {
                            ui.icon(I::Check).size(13).text_color(t.accent_foreground);
                        }
                    });
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(label).font_medium().w_fill();
                    if label != value && field.kind != FieldKind::Boolean {
                        ui.text(value).text_size(12).mono().muted().w_fill();
                    }
                    if !hint.is_empty() {
                        ui.text(hint).muted().text_size(13).w_fill();
                    }
                });
            });
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        if response.clicked() {
            self.choose(field, value)
        }
    }

    fn text(&mut self, ui: &mut Ui<'_>, f: &Field) {
        let current = self
            .answers
            .get(&f.key)
            .and_then(|v| v.first())
            .cloned()
            .unwrap_or_default();
        let value = self
            .custom
            .entry(f.key.clone())
            .or_insert_with(|| if f.free_text { String::new() } else { current });
        let hint = match f.kind {
            FieldKind::Integer => "填写整数",
            FieldKind::Number => "填写数字",
            _ if f.free_text => "也可以填写其他答案",
            _ => "填写回答",
        };
        if ui
            .text_input(value)
            .placeholder(hint)
            .aria_label(&f.label)
            .w_fill()
            .changed()
        {
            if value.is_empty() {
                self.answers.remove(&f.key);
            } else {
                self.answers.insert(f.key.clone(), vec![value.clone()]);
            }
        }
    }

    fn field(&mut self, ui: &mut Ui<'_>, f: &Field, index: usize) {
        let t = ui.theme();
        ui.column().w_fill().gap(9).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(format!("{:02}", index + 1))
                    .mono()
                    .text_size(12)
                    .text_color(t.accent);
                ui.text(&f.label).w_fill().font_semibold().selectable();
                if !f.required {
                    label(ui, "选填");
                }
            });
            if !f.description.is_empty() {
                ui.text(&f.description)
                    .text_size(13)
                    .muted()
                    .w_fill()
                    .selectable();
            }
            let unit = match f.kind {
                FieldKind::Text => " 字",
                FieldKind::Multi => " 项",
                _ => "",
            };
            let bound = match (f.min, f.max) {
                (Some(min), Some(max)) => format!("{min} – {max}{unit}"),
                (Some(min), None) => format!("至少 {min}{unit}"),
                (None, Some(max)) => format!("最多 {max}{unit}"),
                _ if f.kind == FieldKind::Multi => "可多选".into(),
                _ => String::new(),
            };
            if !bound.is_empty() {
                label(ui, &bound);
            }
            if f.kind == FieldKind::Boolean {
                ui.row().w_fill().gap(8).children(|ui| {
                    self.option(ui, f, "true", "是", "");
                    self.option(ui, f, "false", "否", "");
                });
            } else {
                for opt in &f.options {
                    ui.key(&opt.value, |ui| {
                        self.option(ui, f, &opt.value, &opt.label, &opt.hint)
                    });
                }
                if f.free_text || f.options.is_empty() {
                    self.text(ui, f);
                }
            }
            if let Some(list) = self.answers.get(&f.key)
                && !f.accepts(list)
            {
                ui.text("请检查填写的内容和取值范围")
                    .text_size(12)
                    .text_color(t.danger);
            }
        });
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
                            ui.key(&f.key, |ui| draft.field(ui, f, i));
                        }
                    });
                    ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                    ui.text("回答将发给上方 Agent。请勿填写密码、密钥或验证码。")
                        .text_size(12)
                        .muted()
                        .w_fill();
                    let valid = q.form.accepts(QuestionAction::Accept, &draft.answers);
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
                        draft.answers.clone()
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
