use super::*;
use crate::design::panel;

fn size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f32 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f32 / (1024. * 1024.))
    }
}
fn short(name: &str, n: usize) -> String {
    if name.chars().count() <= n {
        name.into()
    } else {
        format!("{}…", name.chars().take(n).collect::<String>())
    }
}
fn image(ui: &mut Ui<'_>, preview: &Bitmap, max: f32) {
    let (w, h) = preview.size();
    let k = (max / w.max(h) as f32).min(1.);
    ui.image(preview)
        .size(w as f32 * k, h as f32 * k)
        .alt("附件预览");
}

impl Composer {
    pub fn chips(&mut self, ui: &mut Ui<'_>, session: &str, narrow: bool) {
        let Some(data) = self.drafts.get_mut(session).filter(|b| b.full()) else {
            return;
        };
        let t = ui.theme();
        let count = data.notes.len() + data.files.len();
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            let visible = if narrow { 1 } else { 2 };
            let mut remove = None;
            for i in 0..count.min(visible) {
                let (name, kind, thumb) = if let Some(file) = data.files.get(i) {
                    (&file.input.name, I::FileText, file.image.as_ref())
                } else {
                    (&data.notes[i - data.files.len()].title, I::Bookmark, None)
                };
                ui.key(i, |ui| {
                    ui.row()
                        .bg(t.secondary)
                        .rounded(10)
                        .px(6)
                        .py(2)
                        .gap(2)
                        .items_center()
                        .children(|ui| {
                            if let Some(bitmap) = thumb {
                                image(ui, bitmap, 24.)
                            } else {
                                ui.icon(kind).size(14).text_color(t.secondary_foreground);
                            }
                            if ui
                                .button(short(name, if narrow { 7 } else { 11 }))
                                .small()
                                .ghost()
                                .tooltip(name)
                                .clicked()
                            {
                                ui.open_dialog(("context-tray", self.pane));
                            }
                            if icon(ui, "移除引用", I::Close) {
                                remove = Some(i)
                            }
                        });
                });
            }
            if let Some(i) = remove {
                if i < data.files.len() {
                    data.files.remove(i);
                } else {
                    data.notes.remove(i - data.files.len());
                }
            }
            ui.spacer();
            if ui
                .button(format!("查看 {count} 项"))
                .icon(I::ChevronRight)
                .small()
                .ghost()
                .clicked()
            {
                ui.open_dialog(("context-tray", self.pane));
            }
        });
        if !narrow {
            ui.text("本次引用会发给 Agent，回复可能在共享会话中复述这些内容。")
                .muted()
                .text_size(12)
                .w_fill();
        }
    }
    pub fn history(&mut self, ui: &mut Ui<'_>, task: &Task) {
        let t = ui.theme();
        if !task.memories.is_empty() {
            ui.row().gap(6).items_center().children(|ui| {
                ui.icon(I::Bookmark).size(14).text_color(t.muted_foreground);
                label(ui, &format!("已引用 {} 条记忆", task.memories.len()));
            });
        }
        for (index, file) in task.files.iter().enumerate() {
            ui.key(index, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.icon(if file.mime.starts_with("image/") {
                        I::FileImage
                    } else {
                        I::FileText
                    })
                    .size(17);
                    ui.text(&file.name)
                        .truncate()
                        .text_sm()
                        .w_fill()
                        .tooltip(&file.name);
                    label(ui, &size(file.bytes));
                    if icon(ui, "下载附件", I::Download) {
                        self.download = Some((
                            Call::Attachment {
                                session: task.session.clone(),
                                task: task.id.clone(),
                                index: index as u8,
                            },
                            file.sha256.clone(),
                        ));
                        ui.show_file_dialog(
                            ("attachment-save", self.pane, &task.session),
                            FileDialog::save_file().file_name(&file.name),
                        );
                    }
                });
            });
        }
    }
    fn tray(&mut self, ui: &mut Ui<'_>, session: &str) {
        let Some(data) = self.drafts.get_mut(session) else {
            return;
        };
        let t = ui.theme();
        ui.column()
            .fill()
            .gap(14)
            .p(18)
            .bg(t.surface)
            .children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.icon(I::Layers).size(20).text_color(t.accent);
                    ui.text("本次引用").text_size(21).font_bold().w_fill();
                    if icon(ui, "关闭预览", I::Close) {
                        ui.close_dialog(("context-tray", self.pane));
                    }
                });
                label(ui, "发送时会交给 Agent，回复可能复述这些内容。");
                let mut remove_file = None;
                let mut remove_note = None;
                ui.scroll().fill().gap(12).children(|ui| {
                    for (i, item) in data.files.iter().enumerate() {
                        ui.key(i, |ui| {
                            panel(ui, |ui| {
                                ui.row().w_fill().gap(8).items_center().children(|ui| {
                                    ui.text(&item.input.name)
                                        .truncate()
                                        .font_semibold()
                                        .w_fill()
                                        .tooltip(&item.input.name);
                                    label(ui, &size(item.size));
                                    if icon(ui, "移除附件", I::Trash) {
                                        remove_file = Some(i)
                                    }
                                });
                                if let Some(bitmap) = &item.image {
                                    image(ui, bitmap, 330.)
                                } else {
                                    ui.text(&item.excerpt)
                                        .mono()
                                        .text_sm()
                                        .w_fill()
                                        .line_clamp(12)
                                        .selectable();
                                }
                            })
                        });
                    }
                    for (i, note) in data.notes.iter().enumerate() {
                        ui.key(&note.id, |ui| {
                            panel(ui, |ui| {
                                ui.row().gap(6).w_fill().items_center().children(|ui| {
                                    ui.icon(I::Bookmark).size(16);
                                    ui.text(&note.title).font_semibold().w_fill().truncate();
                                    label(ui, &format!("v{}", note.revision));
                                    if icon(ui, "移除记忆", I::Trash) {
                                        remove_note = Some(i)
                                    }
                                });
                                ui.text(&note.text).selectable().w_fill();
                            })
                        });
                    }
                });
                if let Some(index) = remove_file {
                    data.files.remove(index);
                }
                if let Some(index) = remove_note {
                    data.notes.remove(index);
                }
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(format!(
                        "{} 个文件  ·  {} 条记忆",
                        data.files.len(),
                        data.notes.len()
                    ))
                    .muted()
                    .w_fill();
                    if ui.button("完成").primary().clicked() || !data.full() {
                        ui.close_dialog(("context-tray", self.pane));
                    }
                });
            });
    }
}

impl Desktop {
    pub(crate) fn memory_target(&self, session: &str) -> composer::MemoryTarget {
        if session == composer::NEW_SESSION {
            composer::MemoryTarget::Draft {
                agent: self.agent.clone(),
                project: (!self.new_project.is_empty()).then(|| self.new_project.clone()),
            }
        } else {
            composer::MemoryTarget::Session(session.to_owned())
        }
    }

    pub(crate) fn sync_draft_memory(&mut self) {
        if self.view.active.is_none() && self.view.role.can_run() {
            let target = self.memory_target(composer::NEW_SESSION);
            if self.composer.sync_draft_target(&target) {
                self.notice = composer::DRAFT_TARGET_CHANGED_HINT.into();
            }
        }
    }

    pub(crate) fn accepts_memory_target(&self, target: &composer::MemoryTarget) -> bool {
        target == &self.memory_target(target.key())
            && match target {
                composer::MemoryTarget::Session(id) => self
                    .view
                    .active
                    .as_ref()
                    .is_some_and(|session| &session.id == id),
                composer::MemoryTarget::Draft { .. } => self.view.active.is_none(),
            }
    }

    pub fn context_menu(&mut self, ui: &mut Ui<'_>, session: &str) {
        let trigger = ui
            .button("添加文件、记忆或引用")
            .icon(I::Plus)
            .small()
            .ghost()
            .icon_only()
            .tooltip("添加文件、记忆或引用")
            .response();
        let unavailable = session == composer::NEW_SESSION
            && (self.agent.is_empty() || self.view.project_agents(&self.new_project).is_empty());
        let can_project_files = session != composer::NEW_SESSION && self.view.access.files;
        let count = self.composer.context_count(session);
        let mut attach = false;
        let mut project_files = false;
        let mut memory = false;
        let mut tray = false;
        let mut reviews = false;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .w(250.)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                if ui
                    .menu_item("添加本地文件或照片…")
                    .icon(I::Paperclip)
                    .clicked()
                {
                    attach = true;
                    ui.close_popover();
                }
                if ui
                    .menu_item("提及项目文件…")
                    .icon(I::FolderOpen)
                    .disabled(!can_project_files)
                    .clicked()
                {
                    project_files = true;
                    ui.close_popover();
                }
                if ui
                    .menu_item("记忆库引用…")
                    .icon(I::Bookmark)
                    .disabled(unavailable)
                    .clicked()
                {
                    memory = true;
                    ui.close_popover();
                }
                if count > 0 {
                    ui.menu_separator();
                    if ui
                        .menu_item(format!("查看本次引用（{count}）"))
                        .icon(I::Layers)
                        .clicked()
                    {
                        tray = true;
                        ui.close_popover();
                    }
                }
                if session != composer::NEW_SESSION {
                    ui.menu_separator();
                    if ui.menu_item("审批历史…").icon(I::Inbox).clicked() {
                        reviews = true;
                        ui.close_popover();
                    }
                }
            });
        if attach {
            ui.show_file_dialog(
                ("attachment-open", self.pane, session),
                FileDialog::open_files().title("添加文件 · PNG、JPEG 或 UTF-8 文本"),
            );
        }
        if project_files {
            self.open_tab(workspace::Tab::Files);
        }
        if memory && !unavailable {
            if session == composer::NEW_SESSION {
                self.sync_draft_memory();
            }
            let target = self.memory_target(session);
            // Preserve a request failure if the sheet was closed before it arrived.
            let call = self.composer.list_notes(&target);
            self.run(call);
            ui.open_dialog(("memories", self.pane));
        }
        if tray {
            ui.open_dialog(("context-tray", self.pane));
        }
        if reviews {
            ui.open_dialog(("reviews", self.pane));
        }
    }
    pub fn context_dialogs(&mut self, ui: &mut Ui<'_>) {
        let session = match self.view.active.as_ref().map(|s| s.id.clone()) {
            Some(session) if self.view.role.can_run() => session,
            None if self.page == Page::Thread && self.view.role.can_run() => {
                composer::NEW_SESSION.into()
            }
            _ => return,
        };
        if session == composer::NEW_SESSION {
            self.sync_draft_memory();
        }
        if let Some([dest]) = ui.file_dialog_result(("attachment-save", self.pane, &session))
            && let Some((call, expected)) = self.composer.download.take()
        {
            self.dispatch(Action::SaveAttachment(call, dest.clone(), expected));
        }
        let editable = self.page == Page::Thread
            && self
                .view
                .active
                .as_ref()
                .is_none_or(|session| !session.archived);
        if editable {
            if let Some(paths) = ui.file_dialog_result(("attachment-open", self.pane, &session))
                && !paths.is_empty()
            {
                self.dispatch(Action::Collect(
                    session.clone(),
                    Source::Local(paths.to_vec()),
                ));
            }
            if self.pointer_in_pane(ui) && !ui.dropped_files().is_empty() && self.panel.chat() {
                self.dispatch(Action::Collect(
                    session.clone(),
                    Source::Local(ui.dropped_files().to_vec()),
                ));
            }
        }
        ui.sheet(("context-tray", self.pane))
            .size(464)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                self.composer.tray(ui, &session);
            });
        ui.sheet(("memories", self.pane)).size(478).children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let target = self.memory_target(&session);
            if let Some(call) = self.composer.library(ui, &target, self.view.role) {
                self.run(call);
            }
        });
    }
}
