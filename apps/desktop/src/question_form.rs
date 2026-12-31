//! Shared structured question form. Drafts are owned by the surface that
//! presents the form, so the composer and inbox never share or overwrite state.
use crate::design::label;
use aster_protocol::{Answers, Field, FieldKind, QuestionAction, QuestionForm};
use cpui::{IconName as I, Ui};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Draft {
    answers: Answers,
    custom: BTreeMap<String, String>,
}

impl Draft {
    pub(crate) fn new(form: &QuestionForm) -> Self {
        let answers = form
            .fields
            .iter()
            .filter(|f| !f.initial.is_empty())
            .map(|f| (f.key.clone(), f.initial.clone()))
            .collect();
        Self {
            answers,
            custom: BTreeMap::new(),
        }
    }

    pub(crate) fn answers(&self) -> &Answers {
        &self.answers
    }

    pub(crate) fn valid(&self, form: &QuestionForm) -> bool {
        form.accepts(QuestionAction::Accept, &self.answers)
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

    pub(crate) fn field(&mut self, ui: &mut Ui<'_>, f: &Field, index: usize) {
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
