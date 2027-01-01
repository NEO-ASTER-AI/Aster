use super::*;

impl Desktop {
    // Replace only the text that Aster put back. A hand-edited draft always wins,
    // even when a different window changes the history.
    pub(crate) fn sync_rewind(&mut self, view: &View) {
        let Some(state) = view.rewind.as_ref().filter(|state| {
            view.role.can_run() && view.active.as_ref().is_some_and(|s| s.id == state.session)
        }) else {
            return;
        };
        let previous = self
            .view
            .rewind
            .as_ref()
            .filter(|s| s.session == state.session)
            .and_then(|s| s.redo.as_ref());
        if previous.map(|t| &t.id) == state.redo.as_ref().map(|t| &t.id) {
            return;
        }
        if self.draft.is_empty() || previous.is_some_and(|t| t.prompt == self.draft) {
            self.draft = state
                .redo
                .as_ref()
                .map(|t| t.prompt.clone())
                .unwrap_or_default();
            self.pending = None;
            self.request_composer_focus(&state.session);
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
        let mut action = None;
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
            if self.can_rewind() && icon(ui, "再回退一轮", I::Rewind) {
                action = Some(Call::Rewind {
                    session: state.session.clone(),
                    task: state.latest.clone().unwrap(),
                });
            }
            if ui
                .button("放回原处")
                .small()
                .ghost()
                .disabled(self.offline)
                .tooltip("恢复一轮对话，不会重新执行任务或修改文件")
                .clicked()
            {
                action = Some(Call::Redo {
                    session: state.session.clone(),
                    task: redo.id.clone(),
                });
            }
        });
        if files.is_some() {
            self.show_changes(ui, files);
        }
        if let Some(call) = action {
            self.run(call);
        }
    }
}
