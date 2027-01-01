//! Inline approval card for the turn that requested permission.
use super::*;
use crate::design;
use serde_json::Value;

pub(super) fn title(kind: &str) -> &'static str {
    match kind {
        "command" => "想要运行命令",
        "file_write" => "请求文件修改审批",
        "file_restore" => "请求恢复文件审批",
        "git" => "请求 Git 操作审批",
        "workflow" => "工作流请求继续",
        "mcp" => "请求调用 MCP 工具",
        "artifact" => "请求写入产物",
        "memory" => "请求保存记忆",
        "agent" => "请求授权",
        _ => "请求审批",
    }
}

fn icon(kind: &str) -> I {
    match kind {
        "command" => I::Terminal,
        "file_write" | "file_restore" => I::FileDiff,
        "git" => I::GitBranch,
        "workflow" => I::Diagram,
        "mcp" => I::Plug,
        _ => I::ShieldCheck,
    }
}

fn truncate(value: &str, max: usize) -> String {
    let mut chars = value.chars();
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

pub(super) fn summary(kind: &str, details: &str) -> String {
    if let Ok(data) = serde_json::from_str::<Value>(details) {
        if let Some(call) = data.get("toolCall").and_then(Value::as_object) {
            if let Some(raw) = call.get("rawInput") {
                if let Some(command) = raw.get("command").and_then(Value::as_str) {
                    return truncate(command, 160);
                }
                if let Some(path) = raw.get("path").and_then(Value::as_str) {
                    return truncate(path, 160);
                }
            }
            if let Some(title) = call
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return truncate(title, 160);
            }
        }
        if kind == "artifact" {
            let title = data["title"].as_str().unwrap_or("未命名产物");
            let format = data["format"].as_str().unwrap_or("文档");
            return truncate(&format!("{title}（{format}）"), 160);
        }
        if kind == "memory" {
            return truncate(data["title"].as_str().unwrap_or("记忆提案"), 160);
        }
        if let Some(path) = data["path"].as_str() {
            if let Some(operation) = data["operation"].as_str() {
                return truncate(&format!("{operation}  {path}"), 160);
            }
            return truncate(path, 160);
        }
        if let Some(command) = data["command"].as_str() {
            return truncate(command, 160);
        }
        if let Some(server) = data["server"].as_str() {
            let tool = data["tool"].as_str().unwrap_or_default();
            return truncate(&format!("{server} / {tool}"), 160);
        }
        if let Some(workflow) = data["workflow"].as_str() {
            let node = data["node"].as_str().unwrap_or_default();
            return truncate(&format!("{workflow} · {node}"), 160);
        }
        if let Some(change) = data.get("change") {
            return truncate(&serde_json::to_string(change).unwrap_or_default(), 160);
        }
        if let Some(message) = data["message"].as_str() {
            return truncate(message, 160);
        }
        // Never fall through to dumping raw JSON (e.g. permission `options` arrays).
        return title(kind).into();
    }
    let lines: Vec<&str> = details
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let picked = if lines.iter().any(|line| line.starts_with("工作目录")) {
        lines.last().copied()
    } else {
        lines.first().copied()
    };
    truncate(picked.unwrap_or(kind), 160)
}

fn preview_is_diff(kind: &str) -> bool {
    !matches!(
        kind,
        "workflow" | "command" | "mcp" | "agent" | "artifact" | "memory"
    )
}

mod choices;
use choices::acp_permission_options;
pub(crate) use choices::{Actions, Decision};

pub(crate) struct EscapeApproval {
    pub(crate) id: String,
    pub(crate) can_reject_once: bool,
}

/// Pending approval targeted by thread Escape, using the same banner selection and
/// inline pending rules as the buttons. Role permission is checked by the caller;
/// returning a target even without permission keeps Escape from stopping the task.
pub(crate) fn escape_target(
    view: &View,
    session_id: &str,
    review_index: usize,
) -> Option<EscapeApproval> {
    let inline: std::collections::BTreeSet<&str> = view
        .history
        .iter()
        .filter(|task| task.session == session_id)
        .filter_map(|task| task.approval.as_deref())
        .collect();
    let banner: Vec<&Approval> = view
        .approvals
        .iter()
        .filter(|approval| {
            approval.session == session_id
                && approval.state == "pending"
                && approval.decision.is_none()
                && !(view.role.can_review() && inline.contains(approval.id.as_str()))
        })
        .collect();
    if let Some(approval) = banner.get(review_index.min(banner.len().saturating_sub(1))) {
        return Some(EscapeApproval {
            id: approval.id.clone(),
            can_reject_once: acp_permission_options(&approval.details)
                .is_none_or(|options| options.once(false).is_some()),
        });
    }
    // Inline cards render in history order; the newest pending card belongs to the
    // active turn rather than an earlier turn whose state has not caught up yet.
    view.history.iter().rev().find_map(|task| {
        if task.session != session_id || task.decision.is_some() {
            return None;
        }
        let id = task.approval.as_deref()?;
        let approval = view
            .approvals
            .iter()
            .find(|approval| approval.id == id && approval.session == session_id);
        if !approval
            .is_none_or(|approval| approval.state == "pending" && approval.decision.is_none())
        {
            return None;
        }
        let details = approval
            .map(|approval| approval.details.as_str())
            .or(task.approval_details.as_deref())
            .unwrap_or_default();
        Some(EscapeApproval {
            id: id.to_owned(),
            can_reject_once: acp_permission_options(details)
                .is_none_or(|options| options.once(false).is_some()),
        })
    })
}

pub(super) fn card(
    ui: &mut Ui<'_>,
    view: &View,
    session: &Session,
    task: &Task,
    review_open: &mut bool,
    disabled: bool,
) -> Option<Call> {
    let id = task.approval.as_deref()?;
    if !view.role.can_review() {
        return None;
    }
    let approval = view.approvals.iter().find(|approval| approval.id == id);
    let details = approval
        .map(|approval| approval.details.as_str())
        .or(task.approval_details.as_deref())?;
    let kind = approval.map_or("agent", |approval| approval.kind.as_str());
    let pending =
        task.decision.is_none() && approval.is_none_or(|approval| approval.state == "pending");
    let allowed = task
        .decision
        .or(approval.and_then(|approval| approval.decision))
        .or_else(|| {
            approval.map(|approval| matches!(approval.state.as_str(), "approved" | "completed"))
        });
    let computed = approval.map(content::review);
    let review = view
        .reviews
        .get(id)
        .map(String::as_str)
        .or(computed.as_deref())
        .unwrap_or(details);
    let summary = summary(kind, details);
    let actions = Actions::new(view, id, details, disabled);
    let t = ui.theme();
    let dark = t.is_dark();
    let mut decision = None;
    ui.column().w_fill().gap(6).children(|ui| {
        ui.column()
            .w_fill()
            .bg(t.surface)
            .border(1, t.border)
            .rounded(12)
            .p(14)
            .gap(10)
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.icon(I::ShieldCheck)
                        .size(18.)
                        .text_color(t.muted_foreground);
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(format!(
                            "{} {}",
                            Desktop::agent_name(&session.agent),
                            title(kind)
                        ))
                        .font_semibold()
                        .text_size(13.)
                        .truncate()
                        .w_fill();
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.icon(icon(kind)).size(13.).text_color(t.muted_foreground);
                            ui.text(&summary)
                                .text_size(12.)
                                .muted()
                                .truncate()
                                .w_fill()
                                .tooltip(&summary);
                        });
                    });
                    if !pending {
                        let ok = allowed.unwrap_or(false);
                        let (text, color) = if ok {
                            ("已允许", t.success)
                        } else {
                            ("已拒绝", t.danger)
                        };
                        design::badge(ui, text, color);
                    }
                });
                if *review_open {
                    ui.key(("approval-review", id), |ui| {
                        ui.scroll()
                            .max_h(180.)
                            .w_fill()
                            .bg(t.muted)
                            .rounded(8)
                            .p(8)
                            .children(|ui| {
                                if preview_is_diff(kind) {
                                    for line in review.lines() {
                                        content::diff_line(ui, line);
                                    }
                                } else {
                                    ui.text(review)
                                        .text_sm()
                                        .line_height(19.)
                                        .w_fill()
                                        .selectable();
                                }
                            });
                    });
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if design::icon(ui, "复制完整请求", I::Copy) {
                        ui.copy_text(review);
                    }
                    let toggle = if *review_open {
                        "收起差异"
                    } else if preview_is_diff(kind) {
                        "查看差异"
                    } else {
                        "查看详情"
                    };
                    if ui
                        .button(toggle)
                        .small()
                        .ghost()
                        .icon(if *review_open { I::ChevronUp } else { I::Eye })
                        .clicked()
                    {
                        *review_open = !*review_open;
                    }
                    if pending {
                        ui.spacer();
                        decision = actions
                            .buttons(ui, true)
                            .map(|decision| decision.call(id.to_owned()));
                    }
                });
            });
        if pending {
            ui.row()
                .w_fill()
                .gap(6)
                .items_center()
                .px(2)
                .children(|ui| {
                    let dot = design::attention(dark);
                    ui.canvas(6, 6)
                        .paint(move |p| p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., dot));
                    let note = actions.note();
                    if let Some(note) = note {
                        ui.text(note).text_size(12.).text_color(t.warning).w_fill();
                    } else {
                        ui.text("等待你的授权").text_size(12.).muted();
                    }
                });
        }
    });
    decision
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_titles_and_summaries_use_known_kinds() {
        assert_eq!(title("command"), "想要运行命令");
        assert_eq!(title("file_write"), "请求文件修改审批");
        assert_eq!(
            summary("file_write", r#"{"path":"src/lib.rs","operation":"write"}"#),
            "write  src/lib.rs"
        );
        assert_eq!(
            summary(
                "command",
                "Codex  ·  执行一次命令\n工作目录  /tmp\n\ncargo test"
            ),
            "cargo test"
        );
        assert_eq!(
            summary("mcp", r#"{"server":"docs","tool":"search"}"#),
            "docs / search"
        );
    }

    #[test]
    fn acp_options_ignore_non_acp_details_and_normal_once() {
        assert_eq!(acp_permission_options("plain command text"), None);
        assert_eq!(
            acp_permission_options(r#"{"path":"a.txt","operation":"write"}"#),
            None
        );
        assert_eq!(acp_permission_options(r#"{"options":["a","b"]}"#), None);

        // `allow_always` listed first must still leave the one-time buttons.
        let details = r#"{"options":[
            {"kind":"allow_always","optionId":"always"},
            {"kind":"reject_once","optionId":"no"},
            {"kind":"allow_once","optionId":"yes"}
        ]}"#;
        let parsed = acp_permission_options(details).unwrap();
        assert_eq!(parsed.once(true).unwrap().id, "yes");
        assert_eq!(parsed.once(false).unwrap().id, "no");
        assert_eq!(parsed.note(false, Role::Admin), None);
        assert!(parsed.note(true, Role::Admin).unwrap().contains("再次确认"));
    }

    #[test]
    fn acp_only_always_explains_persistent_semantics_and_hides_unsupported_buttons() {
        let only_always = acp_permission_options(
            r#"{"options":[
                {"kind":"allow_always","optionId":"always"},
                {"kind":"reject_always","optionId":"never"}
            ]}"#,
        )
        .unwrap();
        assert!(only_always.once(true).is_none());
        assert!(only_always.once(false).is_none());
        let note = only_always.note(false, Role::Admin).unwrap();
        assert!(note.contains("始终允许") && note.contains("持久授权"));

        // Mixed allow_always + reject_once also cannot offer one-time approval.
        let mixed = acp_permission_options(
            r#"{"options":[
                {"kind":"allow_always","optionId":"always"},
                {"kind":"reject_once","optionId":"no"}
            ]}"#,
        )
        .unwrap();
        assert!(mixed.once(true).is_none());
        assert!(mixed.once(false).is_some());
        assert!(mixed.note(false, Role::Admin).is_some());
    }

    #[test]
    fn escape_target_respects_session_state_selection_and_acp_once() {
        let mut view = View {
            role: Role::Viewer,
            approvals: vec![
                Approval {
                    id: "other-session".into(),
                    session: "s2".into(),
                    kind: "command".into(),
                    details: "ls".into(),
                    state: "pending".into(),
                    decision: None,
                },
                Approval {
                    id: "first".into(),
                    session: "s1".into(),
                    kind: "file_write".into(),
                    details: r#"{"path":"a"}"#.into(),
                    state: "pending".into(),
                    decision: None,
                },
                Approval {
                    id: "second".into(),
                    session: "s1".into(),
                    kind: "command".into(),
                    details: r#"{"options":[{"kind":"reject_always","optionId":"never"}]}"#.into(),
                    state: "pending".into(),
                    decision: None,
                },
            ],
            ..View::default()
        };
        // Viewer cannot review, so the top banner lists both of s1's approvals.
        assert_eq!(
            escape_target(&view, "s1", 1).map(|target| (target.id, target.can_reject_once)),
            Some(("second".into(), false))
        );

        view.role = Role::Reviewer;
        view.history = vec![task_with_approval("t1", "first")];
        // Once "first" has an inline card, only non-inline approvals stay in the banner.
        assert_eq!(
            escape_target(&view, "s1", 0).map(|target| (target.id, target.can_reject_once)),
            Some(("second".into(), false))
        );
        view.approvals[1].state = "approved".into();
        view.approvals[2].state = "approved".into();
        assert!(escape_target(&view, "s1", 0).is_none());
    }

    fn task_with_approval(id: &str, approval: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": "s1",
            "prompt": "approve",
            "output": "",
            "state": "running",
            "approval": approval
        }))
        .unwrap()
    }

    #[test]
    fn acp_missing_option_id_disables_affected_decision() {
        let missing_allow_id = acp_permission_options(
            r#"{"options":[
                {"kind":"allow_once"},
                {"kind":"reject_once","optionId":"no"}
            ]}"#,
        )
        .unwrap();
        assert!(missing_allow_id.once(true).is_none());
        assert!(missing_allow_id.once(false).is_some());
        assert!(missing_allow_id.note(false, Role::Admin).is_some());

        let missing_reject_id = acp_permission_options(
            r#"{"options":[
                {"kind":"allow_once","optionId":"yes"},
                {"kind":"reject_always","optionId":"never"}
            ]}"#,
        )
        .unwrap();
        assert!(missing_reject_id.once(true).is_some());
        assert!(missing_reject_id.once(false).is_none());
        assert!(missing_reject_id.note(false, Role::Admin).is_some());
    }
}
