//! In-session message find: pure matching helpers and the find bar.
use super::*;
use crate::design;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MessageMatch {
    pub turn_index: usize,
    pub reply: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FindHit {
    pub turn_index: usize,
    pub reply: bool,
    pub range: (usize, usize),
}

/// All non-overlapping occurrences of `query` in `text`, case-insensitively.
/// Returned ranges always lie on `text` character boundaries and slice to the
/// matched text, even when lowercasing expands a character (such as `İ`).
pub(crate) fn find_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    let query = query.trim();
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let needle = query.to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut lower = String::with_capacity(text.len());
    // For every lowercased character, remember where it started in `text`.
    // The final entry maps the end of `lower` to the end of `text`.
    let mut boundaries: Vec<(usize, usize)> = Vec::with_capacity(text.len() + 1);
    for (offset, ch) in text.char_indices() {
        boundaries.push((lower.len(), offset));
        lower.extend(ch.to_lowercase());
    }
    boundaries.push((lower.len(), text.len()));
    let map_start = |offset: usize| -> usize {
        match boundaries.binary_search_by_key(&offset, |&(low, _)| low) {
            Ok(index) => boundaries[index].1,
            Err(index) => boundaries
                .get(index.saturating_sub(1))
                .map_or(0, |&(_, original)| original),
        }
    };
    let map_end = |offset: usize| -> usize {
        match boundaries.binary_search_by_key(&offset, |&(low, _)| low) {
            Ok(index) => boundaries[index].1,
            Err(index) => boundaries
                .get(index)
                .map_or(text.len(), |&(_, original)| original),
        }
    };
    let mut ranges = Vec::new();
    let mut from = 0;
    while from < lower.len() {
        let Some(found) = lower[from..].find(&needle) else {
            break;
        };
        let start = from + found;
        let end = start + needle.len();
        let original_start = map_start(start);
        let original_end = map_end(end);
        if original_start < original_end
            && original_end <= text.len()
            && text.is_char_boundary(original_start)
            && text.is_char_boundary(original_end)
        {
            ranges.push((original_start, original_end));
        }
        if end <= from {
            break;
        }
        from = end;
    }
    ranges
}

/// Every occurrence in document order: per turn, the prompt first, then the reply.
pub(crate) fn find_occurrences(history: &[Task], query: &str) -> Vec<FindHit> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (turn_index, task) in history.iter().enumerate() {
        for range in find_ranges(&task.prompt, query) {
            hits.push(FindHit {
                turn_index,
                reply: false,
                range,
            });
        }
        for range in find_ranges(&task.output, query) {
            hits.push(FindHit {
                turn_index,
                reply: true,
                range,
            });
        }
    }
    hits
}

/// The occurrence's zero-based position among the hits in its own message.
pub(crate) fn local_occurrence(hits: &[FindHit], index: usize) -> usize {
    let Some(target) = hits.get(index) else {
        return 0;
    };
    hits[..index]
        .iter()
        .filter(|hit| hit.turn_index == target.turn_index && hit.reply == target.reply)
        .count()
}

#[allow(dead_code)]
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

#[allow(dead_code)]
pub(super) fn counter(index: usize, len: usize) -> String {
    if len == 0 {
        "0 个匹配".into()
    } else {
        format!("{}/{}", index.min(len - 1) + 1, len)
    }
}

pub(super) fn occurrence_counter(index: usize, len: usize) -> String {
    if len == 0 {
        "0 个匹配".into()
    } else {
        format!("{} / {}", index.min(len - 1) + 1, len)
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
                let hits = find_occurrences(&self.view.history, &self.thread_find_query);
                if response.changed() {
                    self.thread_find_index = 0;
                }
                if hits.is_empty() {
                    self.thread_find_index = 0;
                } else {
                    self.thread_find_index = self.thread_find_index.min(hits.len() - 1);
                }
                let mut target = if response.changed() {
                    hits.first().map(|item| item.turn_index)
                } else {
                    None
                };
                if response.submitted() && !hits.is_empty() {
                    self.thread_find_index = step(self.thread_find_index, hits.len(), true);
                    target = hits.get(self.thread_find_index).map(|item| item.turn_index);
                }
                let mut next = false;
                let mut prev = false;
                let source = hits.get(self.thread_find_index).map_or("", |item| {
                    if item.reply {
                        " · 回复"
                    } else {
                        " · 问题"
                    }
                });
                ui.text(format!(
                    "{}{source}",
                    occurrence_counter(self.thread_find_index, hits.len())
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
                if (prev || next) && !hits.is_empty() {
                    self.thread_find_index = step(self.thread_find_index, hits.len(), next);
                    target = hits.get(self.thread_find_index).map(|item| item.turn_index);
                }
                selected = hits.get(self.thread_find_index).map(|item| MessageMatch {
                    turn_index: item.turn_index,
                    reply: item.reply,
                });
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
    fn occurrence_ranges_are_case_insensitive_and_on_char_boundaries() {
        assert_eq!(
            find_ranges("Clock clock CLOCK", "clock"),
            vec![(0, 5), (6, 11), (12, 17)]
        );
        let text = "查找 查找";
        let ranges = find_ranges(text, "查找");
        assert_eq!(ranges.len(), 2);
        for (start, end) in ranges {
            assert!(text.is_char_boundary(start) && text.is_char_boundary(end));
            assert_eq!(&text[start..end], "查找");
        }
        assert_eq!(
            find_ranges("alpha alpha", "  "),
            Vec::<(usize, usize)>::new()
        );
        assert!(find_ranges("alpha", "").is_empty());
    }

    #[test]
    fn regex_characters_match_literally() {
        assert_eq!(find_ranges("a+b and a+b", "a+b"), vec![(0, 3), (8, 11)]);
        assert_eq!(find_ranges("x[1] y[1]", "[1]"), vec![(1, 4), (6, 9)]);
    }

    #[test]
    fn unicode_lowercase_expansion_maps_back_to_original_char() {
        let text = "İx İx";
        let ranges = find_ranges(text, "İX");
        assert_eq!(ranges.len(), 2);
        for (start, end) in ranges {
            assert!(text.is_char_boundary(start) && text.is_char_boundary(end));
            assert_eq!(&text[start..end], "İx");
        }
    }

    #[test]
    fn occurrences_keep_document_order_and_local_index() {
        let history = vec![
            task("1", "alpha alpha", "none"),
            task("2", "beta", "alpha then alpha"),
        ];
        let hits = find_occurrences(&history, "alpha");
        let layout: Vec<_> = hits
            .iter()
            .map(|hit| (hit.turn_index, hit.reply, hit.range))
            .collect();
        assert_eq!(
            layout,
            vec![
                (0, false, (0, 5)),
                (0, false, (6, 11)),
                (1, true, (0, 5)),
                (1, true, (11, 16)),
            ]
        );
        assert_eq!(local_occurrence(&hits, 1), 1);
        assert_eq!(local_occurrence(&hits, 3), 1);
        assert_eq!(occurrence_counter(1, 5), "2 / 5");
        assert_eq!(occurrence_counter(0, 0), "0 个匹配");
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
