use super::*;

pub(super) struct Draft {
    id: Option<String>,
    expected: u32,
    pub title: String,
    format: Format,
    pub body: String,
}

const FORMATS: [(Format, &str); 6] = [
    (Format::Markdown, "Markdown"),
    (Format::Text, "纯文本"),
    (Format::Html, "HTML"),
    (Format::Sheet, "CSV 表格"),
    (Format::Slides, "幻灯片"),
    (Format::Canvas, "画布"),
];

fn format_name(format: Format) -> &'static str {
    FORMATS
        .iter()
        .find(|(kind, _)| *kind == format)
        .map_or("产物", |(_, name)| *name)
}

impl Desktop {
    pub(super) fn inspector_artifacts(&mut self, ui: &mut Ui<'_>, session: &Session) {
        let t = ui.theme();
        let mut call = None;
        let mut new = false;
        let mut open = None;
        let mut edit = None;
        let mut close = false;
        let busy = self.shelf.pending.is_some();
        if !busy && !self.offline && (self.shelf.artifacts.is_none() || self.shelf.dirty) {
            self.shelf.dirty = false;
            call = Some(Call::Artifact {
                action: Doc::List {
                    session: Some(session.id.clone()),
                },
            });
        }
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            ui.text("会话产物").text_size(14.).font_semibold().w_fill();
            if self.view.role.can_run()
                && !session.archived
                && self.shelf.draft.is_none()
                && ui.button("新建").small().icon(I::Plus).outline().clicked()
            {
                new = true;
            }
            if icon(ui, "刷新会话产物", I::Refresh) {
                call = Some(Call::Artifact {
                    action: Doc::List {
                        session: Some(session.id.clone()),
                    },
                });
            }
        });

        if let Some(draft) = self.shelf.draft.as_mut() {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if icon(ui, "返回产物列表", I::ArrowLeft) {
                    close = true;
                }
                ui.text(if draft.id.is_some() {
                    "编辑产物"
                } else {
                    "新建产物"
                })
                .text_size(14.)
                .font_semibold()
                .w_fill();
                if ui
                    .button("保存版本")
                    .small()
                    .icon(I::Save)
                    .primary()
                    .disabled(
                        busy || self.offline
                            || !self.view.role.can_run()
                            || session.archived
                            || draft.title.trim().is_empty()
                            || draft.body.len() > 1_048_576,
                    )
                    .clicked()
                {
                    call = Some(Call::Artifact {
                        action: Doc::Save {
                            session: session.id.clone(),
                            id: draft.id.clone(),
                            expected: draft.expected,
                            title: draft.title.trim().to_owned(),
                            format: draft.format,
                            content: draft.body.clone(),
                        },
                    });
                }
            });
            ui.column()
                .w_fill()
                .bg(t.surface)
                .border(1, t.border)
                .rounded(12)
                .p(12)
                .gap(8)
                .children(|ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text_input(&mut draft.title)
                            .w_fill()
                            .placeholder("产物标题");
                        let _ = crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut draft.format, &FORMATS).w(116)
                        );
                    });
                    ui.textarea(&mut draft.body)
                        .multiline(12)
                        .w_fill()
                        .placeholder("在这里撰写内容…");
                    ui.text(format!("{} 字节 · 最大 1 MiB", draft.body.len()))
                        .text_sm()
                        .muted();
                });
        } else if let Some((revision, preview)) = self.shelf.revision.as_mut() {
            let artifact = &revision.artifact;
            let writable = self.view.role.can_run() && !session.archived && !self.shelf.dirty;
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                if icon(ui, "返回产物列表", I::ArrowLeft) {
                    close = true;
                }
                ui.text(&artifact.title)
                    .text_size(14.)
                    .font_semibold()
                    .truncate()
                    .w_fill()
                    .tooltip(&artifact.title);
                if writable && ui.button("编辑").small().icon(I::Edit).outline().clicked() {
                    edit = Some(Draft {
                        id: Some(artifact.id.clone()),
                        expected: artifact.version,
                        title: artifact.title.clone(),
                        format: artifact.format,
                        body: revision.content.clone(),
                    });
                }
                if icon(ui, "复制产物正文", I::Copy) {
                    ui.copy_text(&revision.content);
                }
            });
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                badge(ui, format_name(artifact.format), ui.theme().accent);
                label(ui, &format!("v{} · {} B", artifact.version, artifact.size));
                ui.spacer();
                if artifact.format == Format::Html
                    && ui
                        .button(if self.shelf.raw {
                            "安全预览"
                        } else {
                            "查看源码"
                        })
                        .small()
                        .ghost()
                        .clicked()
                {
                    self.shelf.raw = !self.shelf.raw;
                }
            });
            ui.column()
                .w_fill()
                .bg(t.surface)
                .border(1, t.border)
                .rounded(12)
                .p(12)
                .gap(8)
                .children(|ui| {
                    preview.show(
                        ui,
                        &revision.content,
                        &mut self.shelf.slide,
                        &mut self.shelf.column,
                        &mut self.shelf.anchor,
                        self.shelf.raw,
                    );
                });
            if !revision.comments.is_empty() {
                ui.text(format!(
                    "此版本有 {} 条批注，请在 Studio 产物库中处理。",
                    revision.comments.len()
                ))
                .text_sm()
                .muted()
                .w_fill();
            }
        } else if let Some(items) = self.shelf.artifacts.as_ref() {
            if items.is_empty() {
                empty(
                    ui,
                    I::Files,
                    if busy || call.is_some() {
                        "正在读取产物…"
                    } else {
                        "还没有会话产物"
                    },
                    "Agent 保存的文档会出现在这里，也可以手动新建。",
                );
            } else {
                for artifact in items {
                    ui.key(&artifact.id, |ui| {
                        ui.column()
                            .w_fill()
                            .bg(t.surface)
                            .border(1, t.border)
                            .rounded(10)
                            .p(10)
                            .gap(6)
                            .children(|ui| {
                                ui.row().w_fill().items_center().gap(7).children(|ui| {
                                    ui.icon(I::FileText).size(16);
                                    ui.text(&artifact.title)
                                        .text_size(14.)
                                        .font_semibold()
                                        .truncate()
                                        .w_fill();
                                });
                                ui.row().w_fill().items_center().gap(8).children(|ui| {
                                    ui.text(format!(
                                        "{} · v{} · {} B",
                                        format_name(artifact.format),
                                        artifact.version,
                                        artifact.size
                                    ))
                                    .text_sm()
                                    .muted()
                                    .w_fill();
                                    if ui.button("打开产物").small().outline().clicked() {
                                        open = Some(artifact.id.clone());
                                    }
                                });
                            });
                    });
                }
            }
        } else {
            empty(ui, I::Files, "正在读取产物…", "");
        }

        if close {
            self.shelf.draft = None;
            self.shelf.revision = None;
            self.shelf.raw = false;
            self.shelf.anchor.clear();
        }
        if new {
            self.shelf.revision = None;
            self.shelf.draft = Some(Draft {
                id: None,
                expected: 0,
                title: String::new(),
                format: Format::Markdown,
                body: String::new(),
            });
        }
        if let Some(draft) = edit {
            self.shelf.draft = Some(draft);
        }
        if let Some(id) = open {
            call = Some(Call::Artifact {
                action: Doc::Read { id, version: None },
            });
        }
        if let Some(call) = call {
            self.inspect(call);
        }
    }
}
