use super::*;
use aster_protocol::{TurnFile, TurnFileConflict as Conflict};

pub(super) struct Preview {
    request: Uuid,
    pub(super) direction: FileChangeDirection,
    result: Option<Result<TurnFiles, String>>,
    expanded: Option<usize>,
    conversation: bool,
}

pub(super) enum Command {
    Back,
    Refresh,
    Submit(WorkspaceAction),
}

fn verb(direction: FileChangeDirection) -> &'static str {
    match direction {
        FileChangeDirection::Undo => "撤销",
        FileChangeDirection::Redo => "重做",
    }
}

fn action(file: &TurnFile) -> &'static str {
    if file.conflict.is_some() {
        "冲突"
    } else if file.before_sha256 == file.after_sha256 {
        "无需变更"
    } else if file.before_bytes.is_none() {
        "新建"
    } else if file.after_bytes.is_none() {
        "删除"
    } else {
        "修改"
    }
}

fn reason(reason: Conflict) -> &'static str {
    match reason {
        Conflict::Discontinuous => "这轮写入之间夹有其他改动，请逐条核对记录。",
        Conflict::Missing => "文件已移走或删除。",
        Conflict::Modified => "文件内容已变化，请先保留后续改动。",
        Conflict::Exists => "目标位置已有同名文件。",
        Conflict::Unavailable => "无法安全读取文件，请检查路径、权限、链接或文件大小。",
    }
}

fn metadata(file: &TurnFile) -> String {
    fn side(bytes: Option<usize>, hash: &Option<String>) -> String {
        match (bytes, hash) {
            (Some(size), Some(hash)) => format!(
                "{size} 字节 · {}",
                hash.chars().take(12).collect::<String>()
            ),
            _ => "无文件".into(),
        }
    }
    format!(
        "{}  →  {}",
        side(file.before_bytes, &file.before_sha256),
        side(file.after_bytes, &file.after_sha256)
    )
}

fn count(preview: &TurnFiles) -> usize {
    preview
        .files
        .iter()
        .filter(|f| f.before_sha256 != f.after_sha256)
        .count()
}

pub(crate) fn review(details: &str, conversation: bool) -> String {
    let Ok(preview) = serde_json::from_str::<TurnFiles>(details) else {
        return details.to_owned();
    };
    let mut result = format!(
        "{}整轮文件变更 · {} 个文件 · {}\n",
        verb(preview.direction),
        count(&preview),
        if conversation {
            "同时变更本轮对话"
        } else {
            "保留对话"
        }
    );
    for file in &preview.files {
        result.push_str(&format!(
            "\n{}  {}\n{}\n",
            action(file),
            file.path,
            metadata(file)
        ));
        if let Some(diff) = &file.diff {
            result.push_str(diff);
            result.push('\n');
        } else if file.before_sha256 != file.after_sha256 {
            result.push_str("文件较大或包含二进制内容，未显示文本差异。\n");
        }
    }
    result
}

impl Preview {
    pub(super) fn new(request: Uuid, direction: FileChangeDirection) -> Self {
        Self {
            request,
            direction,
            result: None,
            expanded: None,
            conversation: false,
        }
    }

    pub(super) fn receive(
        &mut self,
        request: Uuid,
        task: Option<&str>,
        result: Result<TurnFiles, String>,
    ) {
        if request != self.request || self.result.is_some() {
            return;
        }
        self.result = Some(result.and_then(|preview| {
            if Some(preview.task.as_str()) != task || self.direction != preview.direction {
                return Err("回复与所选轮次不符，请重新核对。".into());
            }
            self.expanded = preview
                .files
                .iter()
                .position(|file| file.conflict.is_none() && file.diff.is_some());
            Ok(preview)
        }));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        disabled: bool,
        can_review: bool,
        boundary: Option<&str>,
    ) -> Option<Command> {
        let t = ui.theme();
        let mut command = None;
        let label = verb(self.direction);
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            if ui
                .button("返回记录")
                .small()
                .ghost()
                .icon(I::ArrowLeft)
                .clicked()
            {
                command = Some(Command::Back);
            }
            ui.text(format!("{}整轮文件变更", label))
                .font_semibold()
                .w_fill()
                .truncate();
            if ui
                .button("重新核对")
                .icon(I::Refresh)
                .ghost()
                .small()
                .disabled(disabled || self.result.is_none())
                .clicked()
            {
                command = Some(Command::Refresh);
            }
        });
        let preview = match &self.result {
            None => {
                ui.text("正在核对所有文件…").muted();
                return command;
            }
            Some(Err(err)) => {
                ui.text(err).w_fill().text_color(t.danger);
                return command;
            }
            Some(Ok(p)) => p,
        };
        let changed = count(preview);
        let conflicts = preview
            .files
            .iter()
            .filter(|file| file.conflict.is_some())
            .count();
        let blocked = if preview.recorded != preview.retained {
            Some(format!(
                "本轮 {} 次写入只保留了 {} 次，无法整轮恢复。请返回记录逐条核对。",
                preview.recorded, preview.retained
            ))
        } else if conflicts > 0 {
            Some(format!(
                "{conflicts} 个文件存在冲突，整轮操作已暂停。处理后请重新核对。"
            ))
        } else if changed == 0 || preview.fingerprint.is_none() {
            Some("本轮没有需要恢复的文件。".to_owned())
        } else {
            None
        };
        if let Some(message) = &blocked {
            ui.text(message).w_fill().text_sm().text_color(t.warning);
        } else {
            if boundary == Some(preview.task.as_str()) || self.conversation {
                ui.checkbox(&mut self.conversation, format!("同时{label}本轮对话"))
                    .response();
            }
            if self.conversation && boundary != Some(preview.task.as_str()) {
                ui.text("对话已变化；请取消勾选仅恢复文件，或重新核对后再联合恢复。")
                    .text_color(t.warning);
            }
            ui.text(format!(
                "{} 次写入 · 将{} {} 个文件。仅处理 Aster 记录的写入，{}。",
                preview.recorded,
                label,
                changed,
                if self.conversation {
                    "同时变更对话，保留手动草稿"
                } else {
                    "保留对话和草稿"
                }
            ))
            .text_sm()
            .w_fill()
            .muted();
        }
        ui.key(("checkpoint-list", self.request), |ui| {
            ui.scroll().fill().gap(8).children(|ui| {
                for (i, file) in preview.files.iter().enumerate() {
                    let open = self.expanded == Some(i);
                    ui.key(&file.path, |ui| {
                        ui.column()
                            .w_fill()
                            .rounded(9)
                            .border(1, t.border)
                            .gap(6)
                            .p(10)
                            .children(|ui| {
                                ui.row().w_fill().items_center().gap(6).children(|ui| {
                                    let color =
                                        if file.conflict.is_some() || file.after_bytes.is_none() {
                                            t.danger
                                        } else if file.before_bytes.is_none() {
                                            t.success
                                        } else {
                                            t.muted_foreground
                                        };
                                    badge(ui, action(file), color);
                                    ui.text(&file.path)
                                        .w_fill()
                                        .truncate()
                                        .font_medium()
                                        .tooltip(&file.path);
                                    if file.edits > 1 {
                                        ui.text(format!("{} 次写入", file.edits)).text_sm().muted();
                                    }
                                    if file.diff.is_some()
                                        && can_review
                                        && ui
                                            .button(if open {
                                                "收起差异"
                                            } else {
                                                "查看差异"
                                            })
                                            .small()
                                            .ghost()
                                            .icon(if open { I::ChevronUp } else { I::ChevronDown })
                                            .clicked()
                                    {
                                        self.expanded = (!open).then_some(i);
                                    }
                                });
                                if let Some(conflict) = file.conflict {
                                    ui.text(reason(conflict))
                                        .w_fill()
                                        .text_sm()
                                        .text_color(t.danger);
                                } else if file.before_sha256 != file.after_sha256 {
                                    ui.text(metadata(file))
                                        .text_sm()
                                        .w_fill()
                                        .muted()
                                        .selectable();
                                    if !can_review {
                                        ui.text("仅审批人可查看内容差异。").text_sm().muted();
                                    } else if let Some(diff) = &file.diff {
                                        if open {
                                            for line in diff.lines() {
                                                content::diff_line(ui, line);
                                            }
                                        }
                                    } else {
                                        ui.text("文件较大或包含二进制内容，未显示文本差异。")
                                            .text_sm()
                                            .w_fill()
                                            .muted();
                                    }
                                }
                            });
                    });
                }
            });
        });
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(if disabled {
                "主机离线或会话仍有待处理任务。"
            } else {
                "审批通过后主机会再次核对。"
            })
            .muted()
            .text_sm()
            .w_fill();
            if ui
                .button(if self.conversation {
                    format!("申请联合{label}")
                } else {
                    format!("申请整轮{label}")
                })
                .primary()
                .disabled(
                    disabled
                        || blocked.is_some()
                        || (self.conversation && boundary != Some(preview.task.as_str())),
                )
                .clicked()
                && let Some(fingerprint) = &preview.fingerprint
            {
                command = Some(Command::Submit(if self.conversation {
                    WorkspaceAction::RestoreTurnWithConversation {
                        task: preview.task.clone(),
                        direction: self.direction,
                        fingerprint: fingerprint.clone(),
                    }
                } else {
                    WorkspaceAction::RestoreTurnFiles {
                        task: preview.task.clone(),
                        direction: self.direction,
                        fingerprint: fingerprint.clone(),
                    }
                }));
            }
        });
        command
    }
}
