//! In-session message find: pure matching helpers and the find bar.
use super::*;
use crate::design;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MessageMatch {
    pub turn_index: usize,
    pub reply: bool,
}

pub(super) fn matching_messages(history: &[Task], query: &str) -> Vec<MessageMatch> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for (turn_index, task) in history.iter().enumerate() {
        if task.prompt.to_lowercase().contains(&query) {
            matches.push(MessageMatch {
                turn_index,
                reply: false,
            });
        }
        if task.output.to_lowercase().contains(&query) {
            matches.push(MessageMatch {
                turn_index,
                reply: true,
            });
        }
    }
    matches
}

pub(super) fn step(index: usize, len: usize, next: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let index = index % len;
    if next {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

pub(super) fn counter(index: usize, len: usize) -> String {
    if len == 0 {
        "0 个匹配".into()
    } else {
        format!("{}/{}", index.min(len - 1) + 1, len)
    }
}

impl Desktop {
    pub(super) fn find_bar(&mut self, ui: &mut Ui<'_>, session: &Session) -> Option<MessageMatch> {
        let mut selected = None;
        let t = ui.theme();
        let dark = t.is_dark();
        let mut close = false;
        ui.row()
            .w_fill()
            .items_center()
            .gap(6)
            .px(8)
            .py(6)
            .bg(design::chip_bg(dark))
            .rounded(10)
            .children(|ui| {
                ui.icon(I::Search).size(15).text_color(t.muted_foreground);
                let response = ui
                    .text_input(&mut self.thread_find_query)
                    .placeholder("在当前会话中查找…")
                    .w_fill()
                    .response();
                if self.panel.find_focus {
                    ui.focus(&response);
                    self.panel.find_focus = false;
                }
                let matches = matching_messages(&self.view.history, &self.thread_find_query);
                if response.changed() {
                    self.thread_find_index = 0;
                }
                if matches.is_empty() {
                    self.thread_find_index = 0;
                } else {
                    self.thread_find_index = self.thread_find_index.min(matches.len() - 1);
                }
                let mut target = if response.changed() {
                    matches.first().map(|item| item.turn_index)
                } else {
                    None
                };
                if response.submitted() && !matches.is_empty() {
                    self.thread_find_index = step(self.thread_find_index, matches.len(), true);
                    target = matches
                        .get(self.thread_find_index)
                        .map(|item| item.turn_index);
                }
                let mut next = false;
                let mut prev = false;
                let source = matches.get(self.thread_find_index).map_or("", |item| {
                    if item.reply {
                        " · 回复"
                    } else {
                        " · 问题"
                    }
                });
                ui.text(format!(
                    "{}{source}",
                    counter(self.thread_find_index, matches.len())
                ))
                .text_size(12.)
                .muted();
                if design::icon(ui, "上一个匹配", I::ChevronUp) {
                    prev = true;
                }
                if design::icon(ui, "下一个匹配", I::ChevronDown) {
                    next = true;
                }
                if design::icon(ui, "关闭查找", I::Close) {
                    close = true;
                }
                if (prev || next) && !matches.is_empty() {
                    self.thread_find_index = step(self.thread_find_index, matches.len(), next);
                    target = matches
                        .get(self.thread_find_index)
                        .map(|item| item.turn_index);
                }
                selected = matches.get(self.thread_find_index).copied();
                if let Some(row) = target
                    && let Some(task) = self.view.history.get(row)
                {
                    self.reveal_turn = Some((session.id.clone(), task.id.clone()));
                }
            });
        if close {
            self.thread_find_open = false;
            self.panel.find_focus = false;
            ui.clear_focus();
            return None;
        }
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, prompt: &str, output: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": "s",
            "prompt": prompt,
            "output": output,
            "state": "completed"
        }))
        .unwrap()
    }

    #[test]
    fn matches_prompt_and_output_messages_case_insensitively() {
        let history = vec![
            task("1", "Fix Clock", "done"),
            task("2", "other", "needs clock too"),
            task("3", "nothing", "else"),
        ];
        assert_eq!(
            matching_messages(&history, "CLOCK"),
            vec![
                MessageMatch {
                    turn_index: 0,
                    reply: false
                },
                MessageMatch {
                    turn_index: 1,
                    reply: true
                },
            ]
        );
        assert!(matching_messages(&history, "  ").is_empty());
        assert!(matching_messages(&history, "missing").is_empty());
    }

    #[test]
    fn question_and_reply_are_distinct_matches_in_one_turn() {
        let history = vec![task("1", "clock setup", "clock is ready")];
        assert_eq!(
            matching_messages(&history, "clock"),
            vec![
                MessageMatch {
                    turn_index: 0,
                    reply: false
                },
                MessageMatch {
                    turn_index: 0,
                    reply: true
                },
            ]
        );
    }

    #[test]
    fn step_and_counter_wrap_around_matches() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 0);
        assert_eq!(step(0, 3, false), 2);
        assert_eq!(step(5, 3, false), 1);
        assert_eq!(step(0, 0, true), 0);
        assert_eq!(counter(0, 0), "0 个匹配");
        assert_eq!(counter(1, 3), "2/3");
        assert_eq!(counter(9, 3), "3/3");
    }
}
