use super::*;
use crate::design::{empty, panel};

const SCOPES: [(Scope, &str); 3] = [
    (Scope::Session, "当前会话"),
    (Scope::Project, "当前项目"),
    (Scope::Host, "整个服务器"),
];
fn caption(scope: Scope) -> &'static str {
    match scope {
        Scope::Session => "会话",
        Scope::Project => "项目",
        Scope::Host => "全局",
    }
}
struct Edit {
    scope: Scope,
    previous: Option<aster_protocol::MemoryRef>,
    title: String,
    text: String,
}
#[derive(Default)]
pub(super) struct Library {
    query: String,
    deleted: bool,
    loading: bool,
    items: Vec<Memory>,
    edit: Option<Edit>,
    pub(super) message: String,
}
impl Composer {
    pub(super) fn list_notes(&mut self, session: &str) -> Call {
        let book = &mut self.library;
        book.loading = true;
        Call::Memory {
            session: session.to_string(),
            action: M::List {
                query: book.query.clone(),
                deleted: book.deleted,
            },
        }
    }

    pub fn receive(&mut self, session: String, reply: Reply) -> Option<Call> {
        let book = &mut self.library;
        book.loading = false;
        match reply {
            Reply::Memories(notes) => book.items = notes,
            Reply::Memory(note) => {
                book.edit = None;
                book.message = if note.deleted {
                    "已移至回收站。".into()
                } else {
                    format!("已保存第 {} 版。", note.revision)
                };
                for draft in self.drafts.values_mut() {
                    draft.notes.retain(|n| n.id != note.id);
                }
                return Some(self.list_notes(&session));
            }
            _ => (),
        }
        None
    }

    pub(super) fn library(&mut self, ui: &mut Ui<'_>, session: &str, role: Role) -> Option<Call> {
        let t = ui.theme();
        let mut command = None;
        let book = &mut self.library;
        let draft = self.drafts.entry(session.to_owned()).or_default();
        ui.column()
            .fill()
            .p(20)
            .gap(16)
            .bg(t.surface)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.icon(I::Bookmark).text_color(t.accent).size(20);
                    ui.text("记忆库").text_size(21).font_bold().w_fill();
                    if icon(ui, "关闭记忆库", I::Close) {
                        ui.close_dialog(("memories", self.secondary));
                    }
                });
                if !book.message.is_empty() {
                    ui.text(&book.message)
                        .w_fill()
                        .text_sm()
                        .text_color(t.secondary_foreground);
                }
                if let Some(edit) = &mut book.edit {
                    label(
                        ui,
                        if edit.previous.is_some() {
                            "编辑记忆"
                        } else {
                            "新建记忆"
                        },
                    );
                    let scopes = if role.can_shell() {
                        &SCOPES[..]
                    } else {
                        &SCOPES[..1]
                    };
                    if edit.previous.is_none() {
                        ui.select(&mut edit.scope, scopes).w_fill();
                    } else {
                        badge(ui, caption(edit.scope), t.secondary_foreground);
                    }
                    ui.text_input(&mut edit.title)
                        .placeholder("标题 · 如测试命令")
                        .autofocus()
                        .w_fill();
                    ui.textarea(&mut edit.text)
                        .multiline(7)
                        .max_rows(12)
                        .placeholder("记录可在对话中引用的事实或偏好")
                        .w_fill();
                    let valid = !edit.title.trim().is_empty()
                        && !edit.text.trim().is_empty()
                        && edit.title.len() <= 160
                        && edit.text.len() <= 4096;
                    ui.text(format!(
                        "{} / 4096 字节  ·  不要存放密码或令牌",
                        edit.text.len()
                    ))
                    .text_sm()
                    .muted();
                    let mut cancel = false;
                    ui.row().w_fill().gap(8).children(|ui| {
                        cancel = ui.button("返回列表").outline().clicked();
                        ui.spacer();
                        if ui
                            .button("保存记忆")
                            .primary()
                            .icon(I::Check)
                            .disabled(!valid)
                            .clicked()
                        {
                            if aster_context::validate_memory(&edit.title, &edit.text).is_ok() {
                                command = Some(M::Save {
                                    scope: edit.scope,
                                    previous: edit.previous.clone(),
                                    title: edit.title.trim().into(),
                                    text: edit.text.trim().into(),
                                });
                            } else {
                                book.message = "请检查长度并移除疑似凭据的内容。".into()
                            }
                        }
                    });
                    if cancel {
                        book.edit = None;
                        book.message.clear();
                    }
                    return;
                }
                ui.text("只会发送你本次选中的记忆。其他有操作权限的设备也可以查看这些记录。")
                    .text_sm()
                    .muted()
                    .w_fill();
                ui.row().gap(7).w_fill().items_center().children(|ui| {
                    if ui
                        .text_input(&mut book.query)
                        .icon(I::Search)
                        .clearable()
                        .placeholder("搜索标题或内容")
                        .w_fill()
                        .submitted()
                        || icon(ui, "搜索记忆", I::Search)
                    {
                        command = Some(M::List {
                            query: book.query.clone(),
                            deleted: book.deleted,
                        });
                    }
                    if icon(
                        ui,
                        if book.deleted {
                            "返回记忆库"
                        } else {
                            "最近删除"
                        },
                        if book.deleted { I::ArrowLeft } else { I::Trash },
                    ) {
                        book.deleted = !book.deleted;
                        book.message.clear();
                        command = Some(M::List {
                            query: book.query.clone(),
                            deleted: book.deleted,
                        });
                    }
                });
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    label(
                        ui,
                        if book.deleted {
                            "最近删除"
                        } else {
                            "可用记忆"
                        },
                    );
                    ui.text(book.items.len().to_string()).muted().text_sm();
                    ui.spacer();
                    if !book.deleted
                        && ui
                            .button("添加记忆")
                            .icon(I::Plus)
                            .small()
                            .outline()
                            .clicked()
                    {
                        book.edit = Some(Edit {
                            scope: Scope::Session,
                            previous: None,
                            title: String::new(),
                            text: String::new(),
                        });
                        book.message.clear();
                    }
                });
                if book.items.is_empty() {
                    empty(
                        ui,
                        I::Bookmark,
                        if book.loading {
                            "正在载入…"
                        } else if book.deleted {
                            "回收站为空"
                        } else {
                            "还没有匹配的记忆"
                        },
                        "支持会话、项目和全局范围。",
                    );
                } else {
                    ui.list(book.items.len())
                        .estimated_row_height(154)
                        .fill()
                        .show(|ui, i| {
                            let item = &book.items[i];
                            ui.key(&item.id, |ui| {
                                ui.column().w_fill().py(5).children(|ui| {
                                    panel(ui, |ui| {
                                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                                            badge(ui, caption(item.scope), t.accent);
                                            ui.text(&item.title)
                                                .font_semibold()
                                                .truncate()
                                                .w_fill()
                                                .tooltip(&item.title);
                                            label(ui, &format!("v{}", item.revision));
                                        });
                                        ui.text(&item.text)
                                            .w_fill()
                                            .line_clamp(5)
                                            .selectable()
                                            .tooltip(&item.text);
                                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                                            if role.can_shell() || item.scope == Scope::Session {
                                                if !item.deleted && icon(ui, "编辑记忆", I::Edit)
                                                {
                                                    book.edit = Some(Edit {
                                                        scope: item.scope,
                                                        previous: Some(item.reference()),
                                                        title: item.title.clone(),
                                                        text: item.text.clone(),
                                                    });
                                                    book.message.clear();
                                                }
                                                if !item.deleted && icon(ui, "移到回收站", I::Trash)
                                                {
                                                    command = Some(M::Remove {
                                                        scope: item.scope,
                                                        previous: item.reference(),
                                                    });
                                                }
                                                if item.revision > 1
                                                    && ui
                                                        .button(if item.deleted {
                                                            "恢复记忆"
                                                        } else {
                                                            "撤销上次修改"
                                                        })
                                                        .icon(I::Undo)
                                                        .small()
                                                        .ghost()
                                                        .clicked()
                                                {
                                                    command = Some(M::Undo {
                                                        scope: item.scope,
                                                        previous: item.reference(),
                                                    });
                                                }
                                            }
                                            ui.spacer();
                                            if !item.deleted {
                                                let active = draft.notes.iter().any(|n| {
                                                    n.id == item.id && n.revision == item.revision
                                                });
                                                if ui
                                                    .button(if active {
                                                        "已选用"
                                                    } else {
                                                        "引用"
                                                    })
                                                    .icon(if active { I::Check } else { I::Plus })
                                                    .outline()
                                                    .small()
                                                    .disabled(
                                                        !active
                                                            && draft.notes.len() >= MAX_MEMORIES,
                                                    )
                                                    .clicked()
                                                {
                                                    draft.notes.retain(|n| n.id != item.id);
                                                    if !active {
                                                        draft.notes.push(item.clone());
                                                    }
                                                }
                                            }
                                        });
                                    })
                                });
                            });
                        });
                }
                ui.row().w_fill().items_center().children(|ui| {
                    label(
                        ui,
                        &format!("已选 {} / {MAX_MEMORIES} 条", draft.notes.len()),
                    );
                    ui.spacer();
                    if ui.button("返回对话").primary().clicked() {
                        ui.close_dialog(("memories", self.secondary));
                    }
                });
            });
        command.map(|action| Call::Memory {
            session: session.to_string(),
            action,
        })
    }
}
