//! File checkpoints can optionally move the conversation at the same boundary.
use super::*;
use aster_protocol::{FileChange, FileChangeDirection, TurnFiles, WorkspaceAction};
mod checkpoint;
pub(super) use checkpoint::review;

pub(super) struct History {
    session: String,
    task: Option<String>,
    result: Option<Result<Vec<FileChange>, String>>,
    preview: Option<checkpoint::Preview>,
}

pub(super) fn available(view: &View) -> bool {
    view.role.can_run()
        && view.access.files
        && view.access.write_files
        && view
            .active
            .as_ref()
            .is_some_and(|s| !s.archived && view.workspace_available(s))
}

impl History {
    pub(super) fn receive(
        &mut self,
        session: &str,
        task: Option<&str>,
        result: Result<Vec<FileChange>, String>,
    ) {
        if session == self.session && task == self.task.as_deref() {
            self.result = Some(result);
        }
    }

    pub(super) fn receive_preview(&mut self, request: Uuid, result: Result<TurnFiles, String>) {
        if let Some(preview) = &mut self.preview {
            preview.receive(request, self.task.as_deref(), result);
        }
    }
}

fn describe(change: &FileChange) -> &'static str {
    match (&change.before_sha256, &change.after_sha256) {
        (None, Some(_)) => "新增",
        (Some(_), None) => "删除",
        _ => "修改",
    }
}

pub(super) fn turn_change_count(
    history: Option<&History>,
    session: &str,
    task: &str,
) -> Option<usize> {
    let history = history?;
    if history.session != session || history.task.as_deref() != Some(task) {
        return None;
    }
    let rows = history.result.as_ref()?.as_ref().ok()?;
    Some(
        rows.iter()
            .filter(|change| change.task.as_deref() == Some(task))
            .map(|change| {
                std::path::Path::new(&change.path)
                    .components()
                    .filter(|c| matches!(c, std::path::Component::Normal(_)))
                    .collect::<std::path::PathBuf>()
            })
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
    )
}

pub(super) fn turn_changes_label(history: Option<&History>, session: &str, task: &str) -> String {
    match turn_change_count(history, session, task) {
        Some(count) if count > 0 => format!("{count} 个文件有改动 · 查看对比"),
        _ => "本轮文件变更 · 查看对比".into(),
    }
}

impl Desktop {
    pub(super) fn show_task_changes(&mut self, ui: &mut Ui<'_>, task: &str) {
        self.show_changes(ui, Some(task.to_owned()));
    }

    pub(super) fn show_changes(&mut self, ui: &mut Ui<'_>, task: Option<String>) {
        if !available(&self.view) {
            return;
        }
        let Some(session) = self.view.active.as_ref().map(|s| s.id.clone()) else {
            return;
        };
        self.file_history = Some(History {
            session: session.clone(),
            task: task.clone(),
            result: None,
            preview: None,
        });
        self.run(Call::ListFileChanges { session, task });
        if !self.error.is_empty() {
            self.file_history = None;
            return;
        }
        ui.open_dialog(("file-changes", self.pane));
    }

    pub(super) fn file_history_sheet(&mut self, ui: &mut Ui<'_>) {
        let key = ("file-changes", self.pane);
        if !ui.is_dialog_open(key) {
            self.file_history = None;
            return;
        }
        let Some(history) = self.file_history.as_mut().filter(|h| {
            available(&self.view) && self.view.active.as_ref().is_some_and(|s| s.id == h.session)
        }) else {
            ui.close_dialog(key);
            return;
        };
        let restricted = history.task.is_some();
        let mut refresh = None;
        let mut restore = None;
        let mut preview_direction = None;
        let busy = self
            .view
            .history
            .iter()
            .any(|task| matches!(task.state.as_str(), "running" | "queued" | "cancelling"))
            || self
                .view
                .approvals
                .iter()
                .any(|a| matches!(a.state.as_str(), "pending" | "approved"));
        let disabled = self.offline || busy;
        let t = ui.theme();
        let now = metrics::now();
        let width = if history.preview.is_some() {
            (ui.window_size().0 - 24.).clamp(320., 620.)
        } else {
            485.
        };
        ui.sheet(key).size(width).title("文件变更历史").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            if let Some(preview) = history.preview.as_mut() {
                let boundary = self.view.rewind.as_ref().filter(|state| state.session == history.session)
                .and_then(|state| match preview.direction {
                    FileChangeDirection::Undo => state.latest.as_deref(),
                    FileChangeDirection::Redo => state.redo.as_ref().map(|turn|turn.id.as_str()),
                });
                match preview.show(ui, disabled, self.view.role.can_review(), boundary) {
                    Some(checkpoint::Command::Back) => history.preview = None,
                    Some(checkpoint::Command::Refresh) => preview_direction = Some(preview.direction),
                    Some(checkpoint::Command::Submit(action)) => {
                        restore = Some(Call::Workspace {session: history.session.clone(), action});
                    }
                    None => (),
                }
                return;
            }
            ui.row().w_fill().gap(6).items_center().children(|ui|{
                ui.text(if restricted {"本轮文件变更"} else {"全部轮次"}).font_semibold().w_fill();
                if restricted && ui.button("全部轮次").small().ghost().clicked() {
                    refresh = Some(None);
                }
                if icon(ui, "刷新文件变更", I::Refresh) {
                    refresh = Some(history.task.clone());
                }
            });
            ui.text("每个会话保留最近 32 次可恢复的文件写入。恢复前需要审批，主机会核对文件内容以保护后续修改。")
                .w_fill().muted().text_sm();
            match &history.result {
                None => { ui.text("正在读取记录…").muted(); }
                Some(Err(message)) => { ui.text(message).w_fill().text_color(t.danger); }
                Some(Ok(rows)) if rows.is_empty() => {
                    design::empty(ui, I::FileDiff, "暂无可恢复的变更", "这里只记录通过 Aster 文件接口完成的变更。终端和外部编辑器的修改请在 Git 中查看。");
                }
                Some(Ok(rows)) => {
                    if restricted {
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            for (side, direction, label, symbol) in [
                                (1, FileChangeDirection::Undo, "预览整轮撤销", I::Undo),
                                (0, FileChangeDirection::Redo, "预览整轮重做", I::Redo),
                            ] {
                                if rows.iter().any(|r| r.side == side)
                                    && ui.button(label).small().outline().icon(symbol)
                                        .disabled(disabled).clicked() {
                                    preview_direction = Some(direction);
                                }
                            }
                        });
                        if busy {
                            ui.text("请先结束任务并处理当前审批。").text_sm().muted();
                        }
                    }
                    ui.scroll().fill().gap(9).children(|ui|{
                        for change in rows {
                            let undo = change.side == 1;
                            ui.key(&change.id, |ui| {
                                ui.column().w_fill().p(12).gap(6).rounded(9).border(1, t.border).children(|ui|{
                                    ui.row().w_fill().gap(6).items_center().children(|ui|{
                                        ui.icon(I::FileDiff).size(16).text_color(t.muted_foreground);
                                        ui.text(&change.path).w_fill().truncate().font_semibold().tooltip(&change.path);
                                        if icon(ui, "复制变更路径", I::Copy) { ui.copy_text(&change.path); }
                                    });
                                    ui.row().items_center().gap(5).w_fill().children(|ui| {
                                        let status = if undo {describe(change)} else {"已撤销"};
                                        ui.text(format!("{status}  ·  {}", navigation::age(change.created, now))).text_sm().muted().w_fill();
                                        if change.task.is_some() && !restricted && ui.button("仅此轮").ghost().small().clicked() {
                                            refresh = Some(change.task.clone());
                                        }
                                        if ui.button(if undo {"申请撤销"} else {"申请重做"})
                                            .icon(if undo {I::Undo} else {I::Redo}).small()
                                            .disabled(self.offline || change.side > 1).clicked() {
                                            restore = Some(Call::Workspace {
                                                session: history.session.clone(),
                                                action: WorkspaceAction::RestoreFileChange {
                                                    change: change.id.clone(),
                                                    direction: if undo {FileChangeDirection::Undo} else {FileChangeDirection::Redo},
                                                },
                                            });
                                        }
                                    });
                                });
                            });
                        }
                    });
                }
            }
        });
        if let Some(direction) = preview_direction
            && let Some(task) = history.task.clone()
        {
            let request = Uuid::new_v4();
            let session = history.session.clone();
            history.preview = Some(checkpoint::Preview::new(request, direction));
            if !self.dispatch(Action::TurnPreview {
                request,
                session,
                task,
                direction,
            }) && let Some(history) = &mut self.file_history
            {
                history.receive_preview(request, Err(self.error.clone()));
            }
        } else if let Some(call) = restore {
            if self.dispatch(Action::Run(call)) {
                self.file_history = None;
                ui.close_dialog(key);
            }
        } else if let Some(task) = refresh {
            self.show_changes(ui, task);
        }
    }
}
