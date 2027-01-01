use crate::{Desktop, design::badge};
use aster_protocol::{Call, CliHistoryItem, CliImportItem, ExtensionAction as Op, Reply};
use cpui::{IconName as I, Ui};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct ImportDialogState {
    pub(crate) open: bool,
    pub(crate) project_id: Option<String>,
    pub(crate) project_root: Option<String>,
    pub(crate) query: String,
    pub(crate) source_idx: usize,
    pub(crate) project_only: bool,
    pub(crate) items: Vec<CliHistoryItem>,
    pub(crate) total: usize,
    pub(crate) truncated: bool,
    pub(crate) checked: BTreeSet<String>,
    pub(crate) focus_path: Option<String>,
    pub(crate) native: bool,
    pub(crate) agent: String,
    pub(crate) busy: bool,
    pub(crate) message: String,
    pub(crate) need_scan: bool,
}

fn source_label(source: &str) -> &str {
    match source {
        "claude" => "Claude",
        "codex" => "Codex",
        "pi" => "Pi",
        _ => source,
    }
}

fn dir_label(cwd: &str) -> String {
    if cwd.trim().is_empty() {
        return "未知目录".into();
    }
    std::path::Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(cwd)
        .to_owned()
}

fn import_targets<'a>(
    items: &'a [CliHistoryItem],
    checked: &BTreeSet<String>,
    focus_path: Option<&str>,
) -> Vec<&'a CliHistoryItem> {
    if checked.is_empty() {
        items
            .iter()
            .filter(|item| focus_path == Some(item.path.as_str()))
            .collect()
    } else {
        items
            .iter()
            .filter(|item| checked.contains(&item.path))
            .collect()
    }
}

impl Desktop {
    fn sync_import_agent(&mut self) {
        if !self.import_dialog.agent.is_empty()
            && self.view.agents.contains(&self.import_dialog.agent)
        {
            return;
        }
        if !self.agent.is_empty() && self.view.agents.contains(&self.agent) {
            self.import_dialog.agent = self.agent.clone();
        } else if let Some(first) = self.view.agents.first() {
            self.import_dialog.agent = first.clone();
        } else {
            self.import_dialog.agent.clear();
        }
    }

    pub(crate) fn import_dialog_overlay(&mut self, ui: &mut Ui<'_>) {
        if !self.import_dialog.open {
            return;
        }
        ui.open_dialog("cli-import");
        if let Some(project) = self.import_dialog.project_id.clone()
            && let Some(location) = self.view.project_locations.get(&project)
            && !location.root.is_empty()
        {
            self.import_dialog.project_root = Some(location.root.clone());
        }
        self.sync_import_agent();
        let agents = self.view.agents.clone();
        let can_review = self.view.role.can_review();
        let can_run = self.view.role.can_run();
        let effective_root = if self.import_dialog.project_only {
            self.import_dialog.project_root.clone()
        } else {
            None
        };
        let items = self.import_dialog.items.clone();
        let t = ui.theme();
        let mut scan_now = false;
        let mut import_items: Option<Vec<CliImportItem>> = None;
        let mut close_now = false;

        ui.dialog("cli-import")
            .title("导入会话")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("直接读取本机 CLI 历史目录，不启动 Agent，也不会修改原始会话文件。")
                    .muted()
                    .text_sm()
                    .w_fill();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let submitted = ui
                        .text_input(&mut self.import_dialog.query)
                        .placeholder("搜索标题、目录或内容")
                        .submitted();
                    if ui.button("搜索").small().outline().icon(I::Search).clicked() || submitted {
                        scan_now = true;
                    }
                });
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let all_dirs = if self.import_dialog.project_only {
                        ui.button("全部目录").small().outline().clicked()
                    } else {
                        ui.button("全部目录").small().primary().clicked()
                    };
                    if all_dirs && self.import_dialog.project_only {
                        self.import_dialog.project_only = false;
                        scan_now = true;
                    }
                    let project_disabled = effective_root.is_none();
                    let project_only = if self.import_dialog.project_only {
                        ui.button("仅当前项目")
                            .small()
                            .primary()
                            .disabled(project_disabled)
                            .clicked()
                    } else {
                        ui.button("仅当前项目")
                            .small()
                            .outline()
                            .disabled(project_disabled)
                            .clicked()
                    };
                    if project_only && !self.import_dialog.project_only {
                        self.import_dialog.project_only = true;
                        scan_now = true;
                    }
                    ui.spacer();
                    for (index, label) in ["全部", "Claude", "Codex", "Pi"].iter().enumerate() {
                        let active = self.import_dialog.source_idx == index;
                        let button = ui.button(*label).small();
                        let clicked = if active {
                            button.primary().clicked()
                        } else {
                            button.outline().clicked()
                        };
                        if clicked && !active {
                            self.import_dialog.source_idx = index;
                            scan_now = true;
                        }
                    }
                });
                if !can_review {
                    ui.text("当前角色无权扫描本机 CLI 历史。")
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                } else if self.import_dialog.project_only && effective_root.is_none() {
                    ui.text("当前没有可用的项目目录，无法仅筛选当前项目。")
                        .text_sm()
                        .text_color(t.warning)
                        .w_fill();
                }
                if !self.import_dialog.message.is_empty() {
                    let color = if self.import_dialog.message.contains("失败")
                        || self.import_dialog.message.contains("无权")
                        || self.import_dialog.message.contains("无法")
                    {
                        t.danger
                    } else {
                        t.muted_foreground
                    };
                    ui.text(&self.import_dialog.message)
                        .text_sm()
                        .text_color(color)
                        .w_fill()
                        .line_height(18);
                }
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    ui.text(format!(
                        "共 {} 条 · 已选 {} 条",
                        self.import_dialog.total,
                        self.import_dialog.checked.len()
                    ))
                    .text_sm()
                    .muted();
                    if self.import_dialog.truncated {
                        ui.text("（文件过多，已截断）")
                            .text_sm()
                            .text_color(t.warning);
                    }
                    if self.import_dialog.busy {
                        ui.text("正在导入…").text_sm().muted();
                    }
                });
                ui.row().w_fill().gap(12).items_start().children(|ui| {
                    ui.column().w(200.).gap(4).children(|ui| {
                        if items.is_empty() {
                            ui.text(if self.import_dialog.busy {
                                "正在导入…"
                            } else {
                                "没有匹配的 CLI 历史会话"
                            })
                            .muted()
                            .text_sm()
                            .w_fill();
                        } else {
                            ui.scroll().w_fill().max_h(340.).gap(4).children(|ui| {
                                for item in &items {
                                    let key = item.path.clone();
                                    let focused =
                                        self.import_dialog.focus_path.as_deref() == Some(key.as_str());
                                    let mut is_checked =
                                        self.import_dialog.checked.contains(&key);
                                    let (_, row) = ui
                                        .row()
                                        .w_fill()
                                        .gap(8)
                                        .items_start()
                                        .p(6)
                                        .rounded(8)
                                        .bg(if focused { t.muted } else { t.background })
                                        .border(
                                            1,
                                            if focused { t.border_strong } else { t.border },
                                        )
                                        .hover(|style| style.border(1, t.border_strong))
                                        .children_with_response(|ui| {
                                            if ui.checkbox(&mut is_checked, "").changed() {
                                                if is_checked {
                                                    self.import_dialog.checked.insert(key.clone());
                                                } else {
                                                    self.import_dialog.checked.remove(&key);
                                                }
                                            }
                                            ui.column().w_fill().gap(2).children(|ui| {
                                                ui.row()
                                                    .w_fill()
                                                    .gap(6)
                                                    .items_center()
                                                    .children(|ui| {
                                                        badge(
                                                            ui,
                                                            source_label(&item.source),
                                                            t.accent,
                                                        );
                                                        ui.text(&item.title)
                                                            .text_sm()
                                                            .font_medium()
                                                            .w_fill()
                                                            .line_clamp(1);
                                                    });
                                                ui.text(format!(
                                                    "{} 轮 · {}",
                                                    item.turns,
                                                    dir_label(&item.cwd)
                                                ))
                                                .text_sm()
                                                .muted()
                                                .w_fill()
                                                .line_clamp(1);
                                            });
                                        });
                                    if row.clicked() {
                                        self.import_dialog.focus_path = Some(key);
                                    }
                                }
                            });
                        }
                    });
                    ui.column().w_fill().gap(6).children(|ui| {
                        let Some(item) = items.iter().find(|item| {
                            self.import_dialog.focus_path.as_deref() == Some(item.path.as_str())
                        }) else {
                            ui.text("选择左侧会话查看详情").muted().text_sm().w_fill();
                            return;
                        };
                        ui.text(&item.title)
                            .text_size(14.)
                            .font_semibold()
                            .w_fill();
                        ui.text(format!(
                            "归属目录：{}",
                            if item.cwd.trim().is_empty() {
                                "未知"
                            } else {
                                item.cwd.as_str()
                            }
                        ))
                        .text_sm()
                        .w_fill()
                        .line_clamp(2);
                        ui.text("只读扫描：不会启动 Agent，也不会修改原始会话文件；导入时在 Server 端重新读取并校验路径。")
                            .text_sm()
                            .muted()
                            .w_fill()
                            .line_height(18);
                        ui.text(format!(
                            "来源：{} · external_id：{} · 大小：{} B · {} 轮 / {} 条消息",
                            source_label(&item.source),
                            if item.external_id.is_empty() {
                                "—"
                            } else {
                                item.external_id.as_str()
                            },
                            item.size_bytes,
                            item.turns,
                            item.message_count
                        ))
                        .text_sm()
                        .muted()
                        .w_fill();
                        ui.text("首条提问").text_sm().font_semibold().w_fill();
                        ui.text(if item.first_prompt.is_empty() {
                            "—"
                        } else {
                            item.first_prompt.as_str()
                        })
                        .text_sm()
                        .w_fill()
                        .line_clamp(4);
                        ui.text("最近回复").text_sm().font_semibold().w_fill();
                        ui.text(if item.last_reply.is_empty() {
                            "—"
                        } else {
                            item.last_reply.as_str()
                        })
                        .text_sm()
                        .w_fill()
                        .line_clamp(4);
                        ui.text("导入方式").text_sm().font_semibold().w_fill();
                        ui.row().w_fill().gap(6).children(|ui| {
                            let native_clicked = if self.import_dialog.native {
                                ui.button("原生续接").small().primary().clicked()
                            } else {
                                ui.button("原生续接").small().outline().clicked()
                            };
                            if native_clicked {
                                self.import_dialog.native = true;
                            }
                            let copy_clicked = if !self.import_dialog.native {
                                ui.button("作为副本续聊").small().primary().clicked()
                            } else {
                                ui.button("作为副本续聊").small().outline().clicked()
                            };
                            if copy_clicked {
                                self.import_dialog.native = false;
                            }
                        });
                        if self.import_dialog.native {
                            let reason = if item.native_reason.is_empty() {
                                "原生续接依赖目标 Agent 协议与目录匹配"
                            } else {
                                item.native_reason.as_str()
                            };
                            ui.text(format!("原生续接：{reason}"))
                                .text_sm()
                                .muted()
                                .w_fill()
                                .line_height(18);
                        } else {
                            ui.text("作为副本续聊：创建新会话并复制已完成的对话轮次，不绑定原 CLI 会话。")
                                .text_sm()
                                .muted()
                                .w_fill()
                                .line_height(18);
                        }
                        ui.text("目标 Agent").text_sm().font_semibold().w_fill();
                        if agents.is_empty() {
                            ui.text("Server 没有可用 Agent，无法导入。")
                                .text_sm()
                                .text_color(t.danger)
                                .w_fill();
                        } else {
                            let options: Vec<(String, String)> = agents
                                .iter()
                                .map(|name| (name.clone(), name.clone()))
                                .collect();
                            ui.select(&mut self.import_dialog.agent, &options)
                                .w_fill();
                        }
                    });
                });
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button("取消").outline().clicked() {
                        close_now = true;
                    }
                    let targets = import_targets(
                        &items,
                        &self.import_dialog.checked,
                        self.import_dialog.focus_path.as_deref(),
                    );
                    let agent_ok = agents.contains(&self.import_dialog.agent);
                    let can_import = can_run
                        && agent_ok
                        && !targets.is_empty()
                        && !self.import_dialog.busy;
                    if ui
                        .button(if self.import_dialog.busy {
                            "正在导入…"
                        } else {
                            "导入选中"
                        })
                        .primary()
                        .disabled(!can_import)
                        .clicked()
                        && can_import
                    {
                        let project = self.import_dialog.project_id.clone();
                        let native = self.import_dialog.native;
                        let agent = self.import_dialog.agent.clone();
                        import_items = Some(
                            targets
                                .into_iter()
                                .map(|item| CliImportItem {
                                    source: item.source.clone(),
                                    path: item.path.clone(),
                                    title: (!item.title.trim().is_empty())
                                        .then(|| item.title.clone()),
                                    agent: agent.clone(),
                                    project: project.clone(),
                                    native,
                                })
                                .collect(),
                        );
                    }
                });
            });

        if close_now || ui.dialog_dismissed("cli-import") {
            self.import_dialog.open = false;
            ui.close_dialog("cli-import");
            return;
        }
        if scan_now {
            self.import_dialog.need_scan = true;
        }
        let scan_root = if self.import_dialog.project_only {
            self.import_dialog.project_root.clone()
        } else {
            None
        };
        if self.import_dialog.need_scan && !self.import_dialog.busy {
            self.import_dialog.need_scan = false;
            if !can_review {
                self.import_dialog.message = "当前角色无权扫描本机 CLI 历史。".into();
            } else if self.import_dialog.project_only && scan_root.is_none() {
                self.import_dialog.message = "当前没有可用的项目目录，无法仅筛选当前项目。".into();
            } else {
                let source = match self.import_dialog.source_idx {
                    1 => Some("claude".into()),
                    2 => Some("codex".into()),
                    3 => Some("pi".into()),
                    _ => None,
                };
                self.import_dialog.items.clear();
                self.import_dialog.focus_path = None;
                self.import_dialog.message.clear();
                self.run(Call::Extension {
                    action: Op::ScanCliHistory {
                        query: self.import_dialog.query.trim().to_owned(),
                        project_root: scan_root,
                        source,
                        limit: 100,
                        offset: 0,
                    },
                });
            }
        }
        if let Some(items) = import_items {
            self.import_dialog.busy = true;
            self.import_dialog.message.clear();
            self.run(Call::Extension {
                action: Op::ImportCliHistory { items },
            });
        }
    }

    pub(crate) fn import_dialog_receive(&mut self, reply: &Reply) {
        match reply {
            Reply::CliHistory {
                items,
                total,
                truncated,
            } => {
                self.import_dialog.items = items.clone();
                self.import_dialog.total = *total;
                self.import_dialog.truncated = *truncated;
                let focus_valid = self
                    .import_dialog
                    .focus_path
                    .as_ref()
                    .is_some_and(|path| items.iter().any(|item| &item.path == path));
                if !focus_valid {
                    self.import_dialog.focus_path = items.first().map(|item| item.path.clone());
                }
                self.import_dialog.busy = false;
            }
            Reply::CliImportResult { imported, errors } => {
                self.import_dialog.busy = false;
                let native = imported.iter().filter(|item| item.native_bound).count();
                if errors.is_empty() {
                    self.import_dialog.message = format!(
                        "成功导入 {} 条（其中原生绑定 {} 条）",
                        imported.len(),
                        native
                    );
                    self.import_dialog.open = false;
                    self.run(Call::Sessions);
                    if imported.len() == 1 {
                        self.select(imported[0].session.id.clone());
                    }
                } else {
                    self.import_dialog.message = format!(
                        "成功导入 {} 条（其中原生绑定 {} 条），失败 {} 条：\n{}",
                        imported.len(),
                        native,
                        errors.len(),
                        errors.join("\n")
                    );
                }
            }
            _ => {}
        }
    }

    pub(crate) fn open_import_dialog(&mut self) {
        self.import_dialog = ImportDialogState {
            open: true,
            need_scan: true,
            ..Default::default()
        };
        self.sync_import_agent();
    }

    pub(crate) fn open_import_for_project(&mut self, project: Option<String>) {
        let project_root = project
            .as_ref()
            .and_then(|id| self.view.project_locations.get(id))
            .map(|location| location.root.clone())
            .filter(|root| !root.is_empty());
        self.import_dialog = ImportDialogState {
            open: true,
            need_scan: true,
            project_only: project.is_some(),
            project_id: project,
            project_root,
            ..Default::default()
        };
        self.sync_import_agent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::Action;
    use aster_host::Host;
    use aster_protocol::{CliImportedItem, ProjectLocation, Reply, Session};
    use cpui_test::{Harness, Role, Setup};
    use tokio::sync::mpsc;

    fn history_item(path: &str, title: &str, source: &str) -> CliHistoryItem {
        CliHistoryItem {
            source: source.into(),
            path: path.into(),
            external_id: "ext-1".into(),
            cwd: "/work/project".into(),
            title: title.into(),
            updated: 100,
            message_count: 2,
            turns: 1,
            first_prompt: format!("{title} first prompt"),
            last_reply: format!("{title} last reply"),
            preview: format!("{title} preview"),
            native_supported: true,
            native_reason: "原生续接依赖目标 Agent 协议与目录匹配".into(),
            size_bytes: 2048,
        }
    }

    fn app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into(), "pi".into()];
        app.agent = "pi".into();
        let (tx, rx) = mpsc::channel(32);
        app.actions = tx;
        (app, rx)
    }

    fn drain(rx: &mut mpsc::Receiver<Action>) -> Vec<Action> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[test]
    fn import_dialog_renders_modes_and_builds_import_request() {
        let (mut app, mut actions) = app();
        app.open_import_dialog();
        let mut window = Harness::with(Setup::new().size(1280, 900), app);
        window.frame();
        let sent = drain(&mut actions);
        assert!(sent.iter().any(|action| matches!(
            action,
            Action::Run(Call::Extension {
                action: Op::ScanCliHistory {
                    limit: 100,
                    offset: 0,
                    ..
                }
            })
        )));

        let first = history_item("/home/u/.claude/projects/a.jsonl", "Alpha", "claude");
        let second = history_item("/home/u/.codex/sessions/b.jsonl", "Beta", "codex");
        window.app.import_dialog_receive(&Reply::CliHistory {
            items: vec![first.clone(), second.clone()],
            total: 2,
            truncated: false,
        });
        window.frame();
        assert!(window.find(Role::Dialog, "导入会话").is_some());
        assert!(window.find(Role::Button, "原生续接").is_some());
        assert!(window.find(Role::Button, "作为副本续聊").is_some());
        assert_eq!(
            window.app.import_dialog.focus_path.as_deref(),
            Some(first.path.as_str())
        );

        window.click(Role::Button, "原生续接");
        window.frame();
        assert!(window.app.import_dialog.native);
        window.click(Role::Button, "导入选中");
        window.frame();
        let imported = drain(&mut actions)
            .into_iter()
            .find_map(|action| match action {
                Action::Run(Call::Extension {
                    action: Op::ImportCliHistory { items },
                }) => Some(items),
                _ => None,
            });
        let items = imported.expect("import request");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].path, first.path);
        assert_eq!(items[0].source, "claude");
        assert_eq!(items[0].agent, "pi");
        assert!(items[0].native);
        assert!(items[0].title.as_deref() == Some("Alpha"));
    }

    #[test]
    fn import_result_closes_on_success_and_stays_open_on_errors() {
        let (mut app, mut actions) = app();
        app.open_import_dialog();
        app.import_dialog.need_scan = false;
        app.import_dialog_receive(&Reply::CliImportResult {
            imported: Vec::new(),
            errors: vec!["/etc/passwd: 文件不在允许的 CLI 历史目录内".into()],
        });
        assert!(app.import_dialog.open);
        assert!(!app.import_dialog.busy);
        assert!(app.import_dialog.message.contains("失败 1 条"));
        assert!(app.import_dialog.message.contains("/etc/passwd"));
        assert!(drain(&mut actions).is_empty());

        let session = Session {
            id: "imported-1".into(),
            title: "Alpha".into(),
            agent: "pi".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.import_dialog_receive(&Reply::CliImportResult {
            imported: vec![CliImportedItem {
                session,
                native_bound: true,
                note: "已绑定原生续接".into(),
            }],
            errors: Vec::new(),
        });
        assert!(!app.import_dialog.open);
        assert!(!app.import_dialog.busy);
        let sent = drain(&mut actions);
        assert!(
            sent.iter()
                .any(|action| matches!(action, Action::Run(Call::Sessions)))
        );
        assert!(sent.iter().any(|action| matches!(
            action,
            Action::Select(id) if id == "imported-1"
        )));
    }

    #[test]
    fn open_for_project_sets_project_scope_and_root() {
        let (mut app, _actions) = app();
        app.view.project_locations.insert(
            "proj-1".into(),
            ProjectLocation {
                root: "/work/project".into(),
                available: true,
                registered: true,
            },
        );
        app.open_import_for_project(Some("proj-1".into()));
        assert!(app.import_dialog.open);
        assert!(app.import_dialog.need_scan);
        assert!(app.import_dialog.project_only);
        assert_eq!(app.import_dialog.project_id.as_deref(), Some("proj-1"));
        assert_eq!(
            app.import_dialog.project_root.as_deref(),
            Some("/work/project")
        );
        app.open_import_dialog();
        assert!(!app.import_dialog.project_only);
        assert!(app.import_dialog.project_id.is_none());
    }
}
