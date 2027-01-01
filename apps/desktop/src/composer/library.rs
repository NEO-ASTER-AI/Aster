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
    failed: bool,
    items: Vec<Memory>,
    edit: Option<Edit>,
    pub(super) message: String,
}
impl Library {
    fn edit_allowed(scope: Scope, draft_target: bool, role: Role) -> bool {
        if draft_target {
            role.can_shell() && scope != Scope::Session
        } else {
            role.can_shell() || scope == Scope::Session
        }
    }
    fn enforce_edit_role(&mut self, draft_target: bool, role: Role) {
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| !Self::edit_allowed(edit.scope, draft_target, role))
        {
            self.edit = None;
            self.message = "当前权限不能编辑该记忆。".into();
        }
    }
    fn reset_for_target_change(&mut self, cleared: bool) {
        self.loading = false;
        self.failed = false;
        self.items.clear();
        self.edit = None;
        self.message = if cleared {
            super::DRAFT_TARGET_CHANGED_HINT.into()
        } else {
            String::new()
        };
    }
}
impl Composer {
    pub(crate) fn sync_draft_target(&mut self, target: &MemoryTarget) -> bool {
        if !target.is_draft() {
            return false;
        }
        let changed = self
            .draft_target
            .as_ref()
            .is_some_and(|previous| previous != target);
        let same_named_project = matches!(
            (&self.draft_target, target),
            (
                Some(MemoryTarget::Draft {
                    project: Some(previous),
                    ..
                }),
                MemoryTarget::Draft {
                    project: Some(current),
                    ..
                },
            ) if previous == current
        );
        let mut cleared = false;
        if changed {
            if let Some(draft) = self.drafts.get_mut(NEW_SESSION) {
                let before = draft.notes.len();
                draft.notes.retain(|note| {
                    note.scope == Scope::Host
                        || (same_named_project && note.scope == Scope::Project)
                });
                cleared = draft.notes.len() != before;
            }
            self.library.reset_for_target_change(cleared);
        }
        self.draft_target = Some(target.clone());
        cleared
    }
    pub(crate) fn receive_error(&mut self, message: String) {
        let book = &mut self.library;
        book.loading = false;
        book.failed = true;
        book.message = message;
    }
    pub(super) fn list_notes(&mut self, target: &MemoryTarget) -> Call {
        let book = &mut self.library;
        book.loading = true;
        target.call(M::List {
            query: book.query.clone(),
            deleted: book.deleted,
        })
    }

    pub(crate) fn receive_target(&mut self, target: &MemoryTarget, reply: Reply) -> Option<Call> {
        let book = &mut self.library;
        book.loading = false;
        match reply {
            Reply::Memories(notes) => {
                if book.failed {
                    book.message.clear();
                    book.failed = false;
                }
                book.items = notes;
            }
            Reply::Memory(note) => {
                book.edit = None;
                book.failed = false;
                book.message = if note.deleted {
                    "已移至回收站。".into()
                } else {
                    format!("已保存第 {} 版。", note.revision)
                };
                for draft in self.drafts.values_mut() {
                    draft.notes.retain(|n| n.id != note.id);
                }
                return Some(self.list_notes(target));
            }
            _ => (),
        }
        None
    }

    pub(super) fn library(
        &mut self,
        ui: &mut Ui<'_>,
        target: &MemoryTarget,
        role: Role,
    ) -> Option<Call> {
        let t = ui.theme();
        let mut command = None;
        let draft_target = target.is_draft();
        let book = &mut self.library;
        book.enforce_edit_role(draft_target, role);
        let draft = self.drafts.entry(target.key().to_owned()).or_default();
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
                        ui.close_dialog(("memories", self.pane));
                    }
                });
                if !book.message.is_empty() {
                    ui.text(&book.message)
                        .w_fill()
                        .text_sm()
                        .text_color(t.secondary_foreground);
                }
                if draft_target {
                    ui.text("新会话尚未创建：仅可引用全局和当前项目（或 Agent 默认目录）记忆；会话级记忆需创建会话后添加或选择。")
                        .text_sm()
                        .muted()
                        .w_fill();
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
                    let scopes = if draft_target {
                        if role.can_shell() {
                            &SCOPES[1..]
                        } else {
                            &SCOPES[..0]
                        }
                    } else if role.can_shell() {
                        &SCOPES[..]
                    } else {
                        &SCOPES[..1]
                    };
                    if edit.previous.is_none() {
                        let _ = crate::navigation::popup_select!(ui, ui.select(&mut edit.scope, scopes).w_fill());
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
                    if !book.deleted {
                        let add = ui.button("添加记忆").icon(I::Plus).small().outline();
                        let add = if draft_target && !role.can_shell() {
                            add.disabled(true)
                                .tooltip("新会话创建前不能新增会话级记忆；项目和全局记忆需要维护权限")
                        } else {
                            add
                        };
                        if add.clicked() {
                            book.edit = Some(Edit {
                                scope: if draft_target { Scope::Project } else { Scope::Session },
                                previous: None,
                            title: String::new(),
                            text: String::new(),
                        });
                            book.message.clear();
                        }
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
                        if draft_target {
                            "新会话创建前仅显示全局和当前项目（或 Agent 默认目录）的记忆。"
                        } else {
                            "支持会话、项目和全局范围。"
                        },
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
                                            let can_manage = if draft_target {
                                                role.can_shell() && item.scope != Scope::Session
                                            } else {
                                                role.can_shell() || item.scope == Scope::Session
                                            };
                                            if can_manage {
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
                                                if draft_target && item.scope == Scope::Session {
                                                    ui.button("创建后可引用")
                                                        .outline()
                                                        .small()
                                                        .disabled(true)
                                                        .tooltip("会话级记忆需在创建会话后添加或选择");
                                                } else {
                                                    let active = draft.notes.iter().any(|n| {
                                                        n.id == item.id
                                                            && n.revision == item.revision
                                                    });
                                                    if ui
                                                        .button(if active {
                                                            "已选用"
                                                        } else {
                                                            "引用"
                                                        })
                                                        .icon(if active {
                                                            I::Check
                                                        } else {
                                                            I::Plus
                                                        })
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
                        ui.close_dialog(("memories", self.pane));
                    }
                });
            });
        command.map(|action| target.call(action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Memory, MemoryScope};

    fn note(id: &str, scope: MemoryScope) -> Memory {
        Memory {
            scope,
            id: id.into(),
            revision: 1,
            title: format!("Note {id}"),
            text: "text".into(),
            deleted: false,
            updated: 1,
        }
    }

    #[test]
    fn same_named_project_agent_switch_retains_project_memories() {
        let mut composer = Composer::default();
        let host = note("host", MemoryScope::Host);
        let project = note("project", MemoryScope::Project);
        composer.drafts.entry(NEW_SESSION.into()).or_default().notes =
            vec![host.clone(), project.clone()];
        let north_cli = MemoryTarget::Draft {
            agent: "cli".into(),
            project: Some("north".into()),
        };
        assert!(!composer.sync_draft_target(&north_cli));
        let north_other = MemoryTarget::Draft {
            agent: "other".into(),
            project: Some("north".into()),
        };
        assert!(!composer.sync_draft_target(&north_other));
        assert_eq!(
            composer.drafts[NEW_SESSION].notes,
            vec![host.clone(), project.clone()]
        );

        let default_other = MemoryTarget::Draft {
            agent: "other".into(),
            project: None,
        };
        assert!(composer.sync_draft_target(&default_other));
        assert_eq!(composer.drafts[NEW_SESSION].notes, vec![host.clone()]);

        composer
            .drafts
            .get_mut(NEW_SESSION)
            .unwrap()
            .notes
            .push(project.clone());
        let default_cli = MemoryTarget::Draft {
            agent: "cli".into(),
            project: None,
        };
        assert!(composer.sync_draft_target(&default_cli));
        assert_eq!(composer.drafts[NEW_SESSION].notes, vec![host.clone()]);

        composer
            .drafts
            .get_mut(NEW_SESSION)
            .unwrap()
            .notes
            .push(project.clone());
        let south_other = MemoryTarget::Draft {
            agent: "other".into(),
            project: Some("south".into()),
        };
        assert!(composer.sync_draft_target(&south_other));
        assert_eq!(composer.drafts[NEW_SESSION].notes, vec![host]);
    }

    #[test]
    fn role_downgrade_closes_disallowed_memory_edit() {
        let mut composer = Composer::default();
        let edit = |scope| Edit {
            scope,
            previous: None,
            title: "Title".into(),
            text: "Text".into(),
        };
        composer.library.edit = Some(edit(Scope::Project));
        composer.library.enforce_edit_role(true, Role::Maintainer);
        assert!(composer.library.edit.is_some());
        composer.library.enforce_edit_role(true, Role::Operator);
        assert!(composer.library.edit.is_none());
        assert_eq!(composer.library.message, "当前权限不能编辑该记忆。");

        composer.library.edit = Some(edit(Scope::Session));
        composer.library.enforce_edit_role(false, Role::Operator);
        assert!(composer.library.edit.is_some());
        composer.library.edit = Some(edit(Scope::Host));
        composer.library.enforce_edit_role(false, Role::Operator);
        assert!(composer.library.edit.is_none());
    }

    #[test]
    fn role_downgrade_closes_open_memory_editor() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, _receiver) = mpsc::channel(8);
        app.actions = actions;
        let (updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Maintainer;
        app.view.agents = vec!["cli".into()];
        app.view.projects = vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        }];
        app.agent = "cli".into();
        app.new_project = "north".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "添加文件、记忆或引用");
        window.click(TestRole::MenuItem, "记忆库引用…");
        updates
            .try_send(Update::Memory(
                MemoryTarget::Draft {
                    agent: "cli".into(),
                    project: Some("north".into()),
                },
                Reply::Memories(vec![note("north-note", MemoryScope::Project)]),
            ))
            .unwrap();
        window.frame();
        window.click(TestRole::Button, "编辑记忆");
        assert!(window.find(TestRole::Button, "保存记忆").is_some());
        window.app.view.role = aster_protocol::Role::Operator;
        window.frame();
        assert!(window.find(TestRole::Button, "保存记忆").is_none());
        assert_eq!(
            window.app.composer.library.message,
            "当前权限不能编辑该记忆。"
        );
    }
}
