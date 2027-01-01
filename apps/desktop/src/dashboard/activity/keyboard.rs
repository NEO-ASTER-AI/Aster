//! Keyboard navigation stays in the current filter and never decides a hidden
//! card. The window dispatcher runs after all panes, popups and dialogs.
use super::*;
use cpui::{Key, KeyCode, Mods, Response};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Keyboard {
    rendered: bool,
    narrow: bool,
    ready: Option<i64>,
    submit: Option<i64>,
    pub(super) reveal: Option<i64>,
    pub(super) focus_reply: Option<i64>,
    pub(super) focused_reply: Option<Response>,
    last_write_key: Option<(Shortcut, Duration)>,
}

impl Keyboard {
    // CPUI delivers key presses without release events. Ignore a sustained
    // stream of the same chord, including repeats arriving while the next
    // notice is loading. A different command remains immediately usable.
    fn repeated(&mut self, key: Shortcut, now: Duration) -> bool {
        self.last_write_key
            .replace((key, now))
            .is_some_and(|(previous, at)| {
                key == previous && now.saturating_sub(at) < Duration::from_millis(800)
            })
    }
}

impl Detail {
    fn matches(&self, notice: &Notice) -> bool {
        match (self, inbox::Target::from_notice(notice)) {
            (Self::Permission(view), Some(inbox::Target::Permission { session, reference })) => {
                view.approval.id == reference && view.approval.session == session
            }
            (
                Self::AgentQuestion(view),
                Some(inbox::Target::AgentQuestion { session, reference }),
            ) => {
                view.question.id == reference
                    && view.session == session
                    && view.question.state == "pending"
            }
            (
                Self::WorkflowQuestion(view),
                Some(inbox::Target::WorkflowQuestion { session, run }),
            ) => view.run.id == run && view.run.session == session,
            _ => false,
        }
    }
}

impl Inbox {
    pub(in crate::dashboard) fn pending_order(&self, view: &View, project: &str) -> Vec<i64> {
        let mut order: Vec<_> = self
            .active_notices_in(view, project)
            .into_iter()
            .filter(|n| {
                self.filter.matches(n, self.effective_seen(n))
                    && !self.completed.contains(&n.seq)
                    && inbox::Target::from_notice(n).is_some()
            })
            .map(|n| n.seq)
            .collect();
        order.sort_unstable();
        order.dedup();
        order
    }

    pub(super) fn next_pending_after(&self, submitted: &Submitted, view: &View) -> Option<i64> {
        let at = submitted
            .order
            .iter()
            .position(|seq| *seq == submitted.seq)?;
        submitted.order[at + 1..]
            .iter()
            .chain(&submitted.order[..at])
            .copied()
            .find(|seq| {
                self.order.contains(seq)
                    && !self.completed.contains(seq)
                    && find_notice(view, *seq).is_some_and(|n| {
                        self.effective_later(n).is_none() && inbox::Target::from_notice(n).is_some()
                    })
            })
    }

    pub(super) fn keyboard_target(&self, view: &View) -> Option<i64> {
        let seq = self.selected?;
        if self.keyboard.ready != Some(seq)
            || self.submitting.is_some()
            || self.completed.contains(&seq)
            || self.keyboard.narrow && !self.detail
            || !(self.order.contains(&seq) || self.later_order.contains(&seq))
        {
            return None;
        }
        let LoadState::Ready(detail) = self.loaded.get(&seq)? else {
            return None;
        };
        detail.matches(find_notice(view, seq)?).then_some(seq)
    }

    pub(super) fn prepare_keyboard(&mut self, ui: &mut Ui<'_>, narrow: bool) {
        let keys = &mut self.keyboard;
        keys.rendered = true;
        keys.narrow = narrow;
        let previous = keys.ready;
        keys.ready = self.selected.filter(|seq| {
            (!narrow || self.detail) && matches!(self.loaded.get(seq), Some(LoadState::Ready(_)))
        });
        keys.submit = None;
        // Take Mod+Enter before a focused textarea inserts a newline or a
        // focused option toggles. Dispatch only after the popup guards.
        let focused = keys.focused_reply.take();
        if let Some(seq) = keys.ready
            && previous == Some(seq)
            && ui.input().preedit.is_empty()
            && ui.input().shortcuts == [Shortcut::command(Key::Enter)]
            && focused.is_some_and(|r| ui.key_pressed_on(&r, Key::Enter))
            && ui.take_key(Key::Enter)
        {
            keys.submit = Some(seq);
        }
        if keys.focus_reply != keys.ready {
            keys.focus_reply = None;
        }
    }

    fn move_in_list(&mut self, key: Key) {
        let order: Vec<_> = self
            .order
            .iter()
            .chain(&self.later_order)
            .copied()
            .collect();
        let current = self
            .selected
            .and_then(|seq| order.iter().position(|s| *s == seq));
        let index = match (key, current) {
            (Key::End, _) => order.len().saturating_sub(1),
            (Key::Down, Some(i)) => (i + 1).min(order.len().saturating_sub(1)),
            (Key::Up, Some(i)) => i.saturating_sub(1),
            _ => 0,
        };
        if let Some(&seq) = order.get(index)
            && self.selected != Some(seq)
        {
            self.select(seq, self.keyboard.narrow && self.detail);
            self.keyboard.reveal = Some(seq);
        }
    }

    fn answer_intent(&self, seq: i64) -> Option<Intent> {
        let LoadState::Ready(detail) = self.loaded.get(&seq)? else {
            return None;
        };
        match detail.as_ref() {
            Detail::AgentQuestion(view) => {
                let draft = self.question_drafts.get(&seq)?;
                draft
                    .valid(&view.question.form)
                    .then(|| Intent::InboxAnswer {
                        seq,
                        session: view.session.clone(),
                        task: view.task.clone(),
                        id: view.question.id.clone(),
                        action: QuestionAction::Accept,
                        values: draft.answers().clone(),
                    })
            }
            Detail::WorkflowQuestion(view) if view.answerable() => {
                let node = view.node()?;
                let text = self
                    .workflow_drafts
                    .get(&seq)?
                    .get(&(node.to_owned(), view.run.question_step))?;
                inbox::validate_workflow_submission(view, node, view.run.question_step, text)
                    .ok()?;
                Some(Intent::InboxFlowAnswer {
                    seq,
                    session: view.run.session.clone(),
                    run: view.run.id.clone(),
                    node: node.to_owned(),
                    step: view.run.question_step,
                    text: text.clone(),
                })
            }
            _ => None,
        }
    }
}

impl Board {
    pub(crate) fn take_inbox_frame(&mut self) -> Option<bool> {
        let keys = &mut self.inbox.keyboard;
        std::mem::take(&mut keys.rendered)
            .then_some(keys.focused_reply.is_some() || keys.submit.is_some())
    }
}

impl Desktop {
    pub(crate) fn inbox_keys(&mut self, ui: &mut Ui<'_>, decision: Option<bool>) {
        if decision.is_none()
            && self.split_active
            && self.keyboard_focus_pane() != self.pane
            && self.board.inbox.keyboard.focused_reply.is_none()
            && self.board.inbox.keyboard.submit.is_none()
        {
            return;
        }
        let inbox = &mut self.board.inbox;
        let keys = &mut inbox.keyboard;
        let submit = keys.submit.take();
        let answer = Shortcut::command(Key::Enter);
        let pressed = if submit.is_some() {
            answer
        } else if let [shortcut] = ui.input().shortcuts.as_slice()
            && ui.shortcut_pressed(*shortcut)
        {
            *shortcut
        } else {
            return;
        };
        let narrow = keys.narrow;
        if pressed.mods == Mods::default() {
            match pressed.key {
                KeyCode::Named(key @ (Key::Up | Key::Down | Key::Home | Key::End)) => {
                    inbox.move_in_list(key);
                    ui.request_repaint();
                    return;
                }
                KeyCode::Named(Key::Enter) if narrow && !inbox.detail => {
                    inbox.detail = inbox.selected.is_some();
                    ui.request_repaint();
                    return;
                }
                KeyCode::Named(Key::Escape) if keys.focused_reply.is_some() => {
                    ui.clear_focus();
                    return;
                }
                KeyCode::Named(Key::Escape) if narrow && inbox.detail => {
                    keys.reveal = inbox.selected;
                    inbox.back();
                    ui.request_repaint();
                    return;
                }
                _ => (),
            }
        }
        if self.offline || self.view.version.is_empty() || ui.input().pressed || ui.input().released
        {
            return;
        }
        if let Some(allow) = decision {
            if !keys.repeated(pressed, ui.elapsed())
                && let Some((seq, id, decision)) = self.board.keyboard_decision(&self.view, allow)
            {
                self.submit_inbox_decide(seq, id, decision);
            }
            return;
        }
        if pressed == Shortcut::new('m') || pressed == Shortcut::new('s') {
            if let Some(seq) = inbox.selected
                && let Some(n) = find_notice(&self.view, seq)
                && !keys.repeated(pressed, ui.elapsed())
            {
                if pressed == Shortcut::new('m') {
                    let seen = !inbox.effective_seen(n);
                    self.write_notice(seq, seen);
                } else if self.view.later && self.view.server_now > 0 {
                    self.board.later_custom = Some(LaterCustom::new(seq));
                }
                ui.request_repaint();
            }
            return;
        }
        if !self.view.role.can_run() {
            return;
        }
        if pressed == answer && keys.repeated(pressed, ui.elapsed()) {
            return;
        }
        let Some(seq) = inbox.keyboard_target(&self.view) else {
            return;
        };
        if pressed == answer {
            if submit.is_none_or(|target| target == seq)
                && let Some(intent) = inbox.answer_intent(seq)
            {
                self.handle_activity(intent, narrow);
            }
            return;
        }
        let Some(LoadState::Ready(detail)) = inbox.loaded.get(&seq) else {
            return;
        };
        if pressed == Shortcut::new('r') && !matches!(detail.as_ref(), Detail::Permission(_)) {
            inbox.keyboard.focus_reply = Some(seq);
            ui.request_repaint();
        } else if pressed.mods == Mods::default()
            && let KeyCode::Char(key @ '1'..='9') = pressed.key
            && let Detail::AgentQuestion(q) = detail.as_ref()
            && let [field] = q.question.form.fields.as_slice()
            && let Some(draft) = inbox.question_drafts.get_mut(&seq)
        {
            draft.choose_number(field, key as usize - '1' as usize);
            ui.request_repaint();
        }
    }
}

pub(super) fn help(
    ui: &mut Ui<'_>,
    view: &View,
    narrow: bool,
    bindings: Option<&BTreeMap<String, String>>,
) {
    use crate::pages::shortcuts::{Action, display};
    let trigger = ui
        .button("收件箱快捷键")
        .icon(I::Keyboard)
        .icon_only()
        .small()
        .ghost()
        .tooltip("收件箱快捷键")
        .response();
    ui.popover(&trigger)
        .side(cpui::Side::Bottom)
        .align(cpui::Align::End)
        .w(304.)
        .children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let row = |ui: &mut Ui<'_>, action: &str, key: &str| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(8)
                    .px(8)
                    .py(4)
                    .children(|ui| {
                        ui.text(action).text_size(12).w_fill();
                        ui.text(key).mono().text_size(11.5).muted();
                    });
            };
            ui.menu_label("收件箱快捷键");
            row(ui, "切换通知", "↑ / ↓");
            row(ui, "首条 / 末条", "Home / End");
            if narrow {
                row(ui, "打开详情 / 返回列表", "Enter / Esc");
            }
            row(ui, "切换已读状态", "M");
            if view.later {
                row(ui, "自定义稍后时间", "S");
            }
            if view.role.can_run() {
                row(ui, "聚焦回答", "R");
                row(ui, "单个问题选择选项", "1 – 9");
                row(ui, "提交回答", &Shortcut::command(Key::Enter).to_string());
            }
            if let Some(bindings) = bindings {
                ui.menu_label("当前筛选中的待办");
                row(ui, "下一个待办", &display(bindings, Action::NextPending));
                if view.role.can_review() {
                    row(ui, "允许一次", &display(bindings, Action::ApprovePending));
                    row(ui, "拒绝一次", &display(bindings, Action::RejectPending));
                }
            }
        });
}
