use super::*;

pub(crate) fn reedit_tooltip(allowed: bool) -> &'static str {
    if allowed {
        "回退这条消息及之后的对话，保留工作区文件，并把提示词放进输入框；可在上方一键放回原处。"
    } else {
        "当前无法从这里重新编辑：请等待任务结束、处理审批，或确认连接与权限。"
    }
}

#[derive(Default)]
pub(crate) struct RewindDraft {
    restore: String,
    auto: String,
    putting_back: bool,
}

impl Desktop {
    // Prepend the rewound turn's prompt above the existing draft and remember the
    // pre-rewind draft for Put back. Partial stack changes or new submissions never
    // overwrite text the user is editing.
    pub(crate) fn sync_rewind(&mut self, view: &View) {
        let Some(state) = view.rewind.as_ref().filter(|state| {
            view.role.can_run()
                && view
                    .active
                    .as_ref()
                    .is_some_and(|session| session.id == state.session)
        }) else {
            return;
        };
        let sid = state.session.as_str();
        let same_session = self
            .view
            .active
            .as_ref()
            .is_some_and(|session| session.id == sid);
        let prev_depth = if same_session {
            self.view
                .rewind
                .as_ref()
                .filter(|prev| prev.session == sid)
                .map_or(0, |prev| prev.depth)
        } else {
            0
        };

        let Some(redo) = state.redo.as_ref().filter(|_| state.depth > 0) else {
            if let Some(entry) = self.rewind_drafts.remove(sid)
                && entry.putting_back
                && prev_depth > 0
                && self.draft == entry.auto
            {
                self.draft = entry.restore;
                self.pending = None;
                self.request_composer_focus(sid);
            }
            return;
        };

        if same_session && state.depth > prev_depth {
            let restore = self
                .rewind_drafts
                .get(sid)
                .map(|entry| entry.restore.clone())
                .unwrap_or_else(|| self.draft.clone());
            let combined = if self.draft.trim().is_empty() {
                redo.prompt.clone()
            } else {
                format!("{}\n\n{}", redo.prompt, self.draft)
            };
            let auto = if combined.len() <= aster_plugin::MAX_INPUT {
                combined
            } else {
                redo.prompt.clone()
            };
            self.rewind_drafts.insert(
                sid.to_owned(),
                RewindDraft {
                    restore,
                    auto: auto.clone(),
                    putting_back: false,
                },
            );
            self.draft = auto;
            self.pending = None;
            self.request_composer_focus(sid);
        } else if !same_session && self.draft.is_empty() && !self.rewind_drafts.contains_key(sid) {
            self.draft = redo.prompt.clone();
            self.rewind_drafts.insert(
                sid.to_owned(),
                RewindDraft {
                    restore: String::new(),
                    auto: redo.prompt.clone(),
                    putting_back: false,
                },
            );
            self.request_composer_focus(sid);
        }
    }

    fn finished_turn(task: &aster_protocol::Task) -> bool {
        matches!(
            task.state.as_str(),
            "completed" | "failed" | "interrupted" | "cancelled"
        )
    }

    fn can_rewind_session(&self, session_id: &str) -> bool {
        self.view.role.can_run()
            && !self.offline
            && self
                .view
                .active
                .as_ref()
                .is_some_and(|s| s.id == session_id && !s.archived)
            && !self.view.approvals.iter().any(|a| a.state == "pending")
            && self.view.history.iter().all(Self::finished_turn)
    }

    pub(crate) fn can_rewind(&self) -> bool {
        let Some(state) = &self.view.rewind else {
            return false;
        };
        self.can_rewind_session(&state.session)
            && self
                .view
                .history
                .last()
                .is_some_and(|t| state.latest.as_ref() == Some(&t.id))
    }

    pub(crate) fn can_rewind_turn(&self, task_id: &str) -> bool {
        let Some(session) = &self.view.active else {
            return false;
        };
        self.can_rewind_session(&session.id)
            && self
                .view
                .rewind
                .as_ref()
                .is_some_and(|state| state.session == session.id)
            && self
                .view
                .history
                .iter()
                .any(|task| task.id == task_id && Self::finished_turn(task))
    }

    pub(crate) fn rewind_bar(&mut self, ui: &mut Ui<'_>) {
        let Some(state) = &self.view.rewind else {
            return;
        };
        let Some(redo) = &state.redo else {
            return;
        };
        let can_put_back = self.can_rewind_session(&state.session);
        let can_step = self.can_rewind();
        let mut action = None;
        let mut put_back = false;
        let mut files = None;
        let t = ui.theme();
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.icon(I::Undo).size(15).text_color(t.muted_foreground);
            ui.text(format!("已回退 {} 轮", state.depth))
                .muted()
                .text_sm()
                .tooltip("只回退对话，保留工作区文件和历史用量。发送新任务后将无法放回。");
            if !redo.files.is_empty() || !redo.memories.is_empty() {
                ui.text("原引用保留在历史中")
                    .muted()
                    .text_sm()
                    .truncate()
                    .tooltip("放回可恢复原附件和记忆。修改后重新发送时请重新选择引用。");
            }
            ui.spacer();
            if changes::available(&self.view) && icon(ui, "已回退轮次的文件变更", I::FileDiff)
            {
                files = Some(redo.id.clone());
            }
            if can_step && icon(ui, "再回退一轮", I::Rewind) {
                action = Some(Call::Rewind {
                    session: state.session.clone(),
                    task: state.latest.clone().unwrap(),
                });
            }
            if ui
                .button("放回原处")
                .small()
                .ghost()
                .disabled(!can_put_back)
                .tooltip("一键恢复全部已回退的对话，不重新执行任务、不修改文件；未改动过的回填草稿会还原。")
                .clicked()
            {
                put_back = true;
                action = Some(Call::RedoTurns {
                    session: state.session.clone(),
                    task: redo.id.clone(),
                });
            }
        });
        if put_back && let Some(entry) = self.rewind_drafts.get_mut(&state.session) {
            entry.putting_back = true;
        }
        if files.is_some() {
            self.show_changes(ui, files);
        }
        if let Some(call) = action {
            self.run(call);
        }
    }
}
