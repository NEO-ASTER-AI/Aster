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

pub(super) fn card(
    ui: &mut Ui<'_>,
    view: &View,
    session: &Session,
    task: &Task,
    review_open: &mut bool,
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
                        let mut reject_theme = t;
                        reject_theme.foreground = t.danger;
                        reject_theme.muted = t.surface.mix(t.danger, 0.10);
                        if ui.with_theme(reject_theme, |ui| {
                            ui.button("拒绝").small().ghost().icon(I::Close).clicked()
                        }) {
                            decision = Some(Call::Decide {
                                id: id.to_owned(),
                                allow: false,
                            });
                        }
                        let approve_theme = design::soft_primary_theme(t, true, dark);
                        if ui.with_theme(approve_theme, |ui| {
                            ui.button("允许一次")
                                .small()
                                .primary()
                                .icon(I::Check)
                                .clicked()
                        }) {
                            decision = Some(Call::Decide {
                                id: id.to_owned(),
                                allow: true,
                            });
                        }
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
                    ui.text("等待你的授权").text_size(12.).muted();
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
}
