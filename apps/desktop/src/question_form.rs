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
    focus_next: bool,
    focused: Option<cpui::Response>,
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
            ..Self::default()
        }
    }

    pub(crate) fn answers(&self) -> &Answers {
        &self.answers
    }

    pub(crate) fn valid(&self, form: &QuestionForm) -> bool {
        form.accepts(QuestionAction::Accept, &self.answers)
    }

    /// Number keys only edit a single, unambiguous field. Sending the
    /// resulting answer always requires an independent submit action.
    pub(crate) fn choose_number(&mut self, field: &Field, index: usize) {
        let value = if field.kind == FieldKind::Boolean {
            let Some(value) = ["true", "false"].get(index) else {
                return;
            };
            *value
        } else {
            let Some(option) = field.options.get(index) else {
                return;
            };
            &option.value
        };
        if field.kind != FieldKind::Multi
            && self
                .answers
                .get(&field.key)
                .is_some_and(|items| items.iter().any(|v| v == value))
        {
            return;
        }
        self.choose(field, value);
    }

    pub(crate) fn begin_reply(&mut self, focus: bool) {
        self.focus_next = focus;
        self.focused = None;
    }

    pub(crate) fn focused_reply(&self) -> Option<cpui::Response> {
        self.focused
    }

    fn reply_control(&mut self, ui: &mut Ui<'_>, control: cpui::Response) {
        if std::mem::take(&mut self.focus_next) {
            ui.focus(&control);
        }
        if control.focused() {
            self.focused = Some(control);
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
        // A native checkbox supplies Tab focus, Space/Enter activation, assistive clicks
        // and the `toggled` state. A transparent ink theme (node opacity stays 1 so Tab
        // and assistive focus still reach it) hides its own chrome behind the painted
        // indicator; `aria_role` gives single choice options RadioButton semantics while
        // keeping every option a Tab stop. The card draws the visible focus ring.
        let mut hidden_ink = t;
        let clear = t.surface.alpha(0.0);
        hidden_ink.foreground = clear;
        hidden_ink.muted_foreground = clear;
        hidden_ink.surface = clear;
        hidden_ink.border_strong = clear;
        hidden_ink.accent = clear;
        hidden_ink.accent_hover = clear;
        hidden_ink.accent_foreground = clear;
        hidden_ink.ring = clear;
        let mut checked = selected;
        let (anchor, response) = ui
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
            .focus_within(|s| s.focus_ring(&t, 1.0))
            .children_with_response(|ui| {
                let anchor = ui.stack().size(18, 18).children(|ui| {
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
                    ui.column().size(18, 18).overflow_hidden().children(|ui| {
                        ui.with_theme(hidden_ink, |ui| {
                            let control = ui
                                .checkbox(&mut checked, "")
                                .aria_label(label)
                                .when(!multi, |c| c.aria_role(cpui::accesskit::Role::RadioButton));
                            let control = if hint.is_empty() {
                                control
                            } else {
                                control.aria_description(hint)
                            };
                            control.response()
                        })
                    })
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
                anchor
            });
        self.reply_control(ui, anchor);
        if response.hovered() || anchor.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        if anchor.changed() || anchor.clicked() || response.clicked() {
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
        let control = ui
            .text_input(value)
            .placeholder(hint)
            .aria_label(&f.label)
            .w_fill()
            .response();
        if control.changed() {
            if value.is_empty() {
                self.answers.remove(&f.key);
            } else {
                self.answers.insert(f.key.clone(), vec![value.clone()]);
            }
        }
        self.reply_control(ui, control);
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

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Choice;
    use cpui::accesskit::Toggled;
    use cpui_test::{Harness, Role, Setup};

    struct FormApp {
        draft: Draft,
        fields: Vec<Field>,
    }

    impl cpui::App for FormApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().p(12).gap(12).children(|ui| {
                for (index, field) in self.fields.iter().enumerate() {
                    self.draft.field(ui, field, index);
                }
            });
        }
    }

    fn field(kind: FieldKind, options: &[(&str, &str, &str)], initial: &[&str]) -> Field {
        Field {
            key: "choice".into(),
            label: "Pick one".into(),
            description: String::new(),
            kind,
            required: true,
            free_text: false,
            options: options
                .iter()
                .map(|(value, label, hint)| Choice {
                    value: (*value).into(),
                    label: (*label).into(),
                    hint: (*hint).into(),
                })
                .collect(),
            min: None,
            max: None,
            initial: initial.iter().map(|v| (*v).into()).collect(),
        }
    }

    fn answers_for(app: &Harness<FormApp>) -> Vec<String> {
        app.app
            .draft
            .answers()
            .get("choice")
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn single_choice_options_are_radios_and_activate_with_tab_space_enter() {
        let f = field(
            FieldKind::Select,
            &[("a", "Alpha", "First hint"), ("b", "Beta", "")],
            &["a"],
        );
        let app = FormApp {
            draft: Draft::new(&QuestionForm {
                message: String::new(),
                fields: vec![f.clone()],
            }),
            fields: vec![f],
        };
        let mut window = Harness::with(Setup::new().size(460, 360), app);

        assert_eq!(
            window.get(Role::RadioButton, "Alpha").node.toggled(),
            Some(Toggled::True)
        );
        assert_eq!(
            window.get(Role::RadioButton, "Alpha").node.description(),
            Some("First hint")
        );
        assert_eq!(
            window.get(Role::RadioButton, "Beta").node.toggled(),
            Some(Toggled::False)
        );
        assert!(window.find(Role::CheckBox, "Alpha").is_none());

        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused().and_then(|e| e.name().map(str::to_owned)),
            Some("Alpha".to_owned())
        );
        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused().and_then(|e| e.name().map(str::to_owned)),
            Some("Beta".to_owned())
        );
        window.key(cpui::Key::Space);
        assert_eq!(answers_for(&window), vec!["b".to_owned()]);
        assert_eq!(
            window.get(Role::RadioButton, "Beta").node.toggled(),
            Some(Toggled::True)
        );
        assert_eq!(
            window.get(Role::RadioButton, "Alpha").node.toggled(),
            Some(Toggled::False)
        );

        window.hold_shift(true);
        window.key(cpui::Key::Tab);
        window.hold_shift(false);
        assert_eq!(
            window.focused().and_then(|e| e.name().map(str::to_owned)),
            Some("Alpha".to_owned())
        );
        window.key(cpui::Key::Enter);
        assert_eq!(answers_for(&window), vec!["a".to_owned()]);
        assert_eq!(
            window.get(Role::RadioButton, "Alpha").node.toggled(),
            Some(Toggled::True)
        );
    }

    #[test]
    fn multi_choice_options_are_checkboxes_and_toggle_independently_by_keyboard() {
        let f = field(
            FieldKind::Multi,
            &[("x", "Xray", ""), ("y", "Yankee", "")],
            &[],
        );
        let draft = Draft::new(&QuestionForm {
            message: String::new(),
            fields: vec![f.clone()],
        });
        let mut window = Harness::with(
            Setup::new().size(460, 360),
            FormApp {
                draft,
                fields: vec![f],
            },
        );
        assert_eq!(
            window.get(Role::CheckBox, "Xray").node.toggled(),
            Some(Toggled::False)
        );
        assert_eq!(
            window.get(Role::CheckBox, "Yankee").node.toggled(),
            Some(Toggled::False)
        );

        window.key(cpui::Key::Tab);
        window.key(cpui::Key::Space);
        window.key(cpui::Key::Tab);
        window.key(cpui::Key::Enter);
        assert_eq!(answers_for(&window), vec!["x".to_owned(), "y".to_owned()]);
        assert_eq!(
            window.get(Role::CheckBox, "Xray").node.toggled(),
            Some(Toggled::True)
        );
        assert_eq!(
            window.get(Role::CheckBox, "Yankee").node.toggled(),
            Some(Toggled::True)
        );

        window.key(cpui::Key::Enter);
        assert_eq!(answers_for(&window), vec!["x".to_owned()]);
        assert_eq!(
            window.get(Role::CheckBox, "Yankee").node.toggled(),
            Some(Toggled::False)
        );
    }

    #[test]
    fn boolean_options_are_radios_and_click_still_works_on_card_body() {
        let f = field(
            FieldKind::Boolean,
            &[("true", "unused", ""), ("false", "unused", "")],
            &[],
        );
        let draft = Draft::new(&QuestionForm {
            message: String::new(),
            fields: vec![f.clone()],
        });
        let mut window = Harness::with(
            Setup::new().size(460, 360),
            FormApp {
                draft,
                fields: vec![f],
            },
        );
        window.key(cpui::Key::Tab);
        window.key(cpui::Key::Space);
        assert_eq!(answers_for(&window), vec!["true".to_owned()]);
        assert_eq!(
            window.get(Role::RadioButton, "是").node.toggled(),
            Some(Toggled::True)
        );

        let no_label = window.get(Role::Label, "否").center();
        window.click_at(no_label);
        assert_eq!(answers_for(&window), vec!["false".to_owned()]);
        assert_eq!(
            window.get(Role::RadioButton, "否").node.toggled(),
            Some(Toggled::True)
        );
    }
}
