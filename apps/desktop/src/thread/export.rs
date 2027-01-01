//! Text-only transcript. Do not serialize tool payloads, attachment bytes or approval data.
use super::*;
use std::fmt::Write as _;

fn markdown(session: &Session, history: &[Task]) -> String {
    let mut body = format!("# {}\n", session.title.replace(['\r', '\n'], " "));
    for (n, turn) in history.iter().enumerate() {
        let _ = write!(
            body,
            "\n## {} · 提问\n\n{}\n\n## 回复\n\n{}\n",
            n + 1,
            turn.prompt,
            turn.output
        );
        if turn.state != "completed" {
            let _ = writeln!(body, "\n> 状态 · {}", turn.state);
        }
    }
    body
}

impl Desktop {
    pub(super) fn export_actions(&mut self, ui: &mut Ui<'_>, session: &Session) {
        if self.view.history.is_empty() {
            return;
        }
        ui.row().w_fill().gap(6).children(|ui| {
            if ui
                .button("复制对话")
                .icon(I::Copy)
                .w_fill()
                .tooltip("复制提问和回复的 Markdown 文本")
                .clicked()
            {
                ui.copy_text(markdown(session, &self.view.history));
                ui.close_dialog(("session-actions", self.pane));
            }
            if ui
                .button("导出 Markdown")
                .icon(I::Download)
                .w_fill()
                .tooltip("保存提问和回复，不含附件和工具记录")
                .clicked()
            {
                self.transcript = Some(markdown(session, &self.view.history).into_bytes());
                ui.close_dialog(("session-actions", self.pane));
                ui.show_file_dialog(
                    ("transcript", self.pane),
                    cpui::FileDialog::save_file().file_name("aster-chat.md"),
                );
            }
        });
    }
    pub(super) fn export_result(&mut self, ui: &mut Ui<'_>) {
        if let Some(paths) = ui.file_dialog_result(("transcript", self.pane))
            && let Some(bytes) = self.transcript.take()
            && let [path] = paths
        {
            self.dispatch(Action::Export(path.clone(), bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transcript_keeps_markdown_and_omits_approval_payloads() {
        let session = Session {
            id: "s".into(),
            title: "Demo".into(),
            agent: "agent".into(),
            project: None,
            archived: false,
            worktree: None,
        };
        let turn = serde_json::from_value(serde_json::json!({"id":"t","session":"s","prompt":"如何使用","output":"**你好**","state":"completed","approval_details":"private-payload"})).unwrap();
        let text = markdown(&session, &[turn]);
        assert!(text.contains("如何使用"));
        assert!(text.contains("**你好**"));
        assert!(!text.contains("private-payload"));
    }
}
