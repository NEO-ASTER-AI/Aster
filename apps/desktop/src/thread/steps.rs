//! Compact plan and tool flow for one turn, plus the progress detail sheet.
use super::*;
use crate::design;
use aster_protocol::{ActivityState as State, Progress, ProgressItem, ToolActivity};
use cpui::{Color, Easing, Motion, Theme};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

const ROW_ENTER_SECONDS: f32 = 0.22;

fn reveal_motion() -> Motion {
    Motion::new(0.22).cubic_bezier(0.22, 1.0, 0.36, 1.0)
}

/// UI-thread animation bookkeeping kept on `Panel` so rebuilds of the widget
/// tree never reset in-flight entrances or re-animate restored rows.
#[derive(Default)]
pub struct StepsMotion {
    tasks: RefCell<HashSet<String>>,
    rows: RefCell<HashMap<String, Duration>>,
    heights: RefCell<HashMap<String, f32>>,
}

/// Renders `body` in a container whose height eases with `progress` (0..1),
/// clipping to last frame's measured natural height while moving. At `progress`
/// of 1 the height cap is removed so streaming text never lags behind.
fn clip_box(
    ui: &mut Ui<'_>,
    key: &str,
    progress: f32,
    slide_px: f32,
    motion: &StepsMotion,
    body: impl FnOnce(&mut Ui<'_>),
) {
    if progress >= 1.0 {
        let (_, response) = ui.column().w_fill().children_with_response(|ui| body(ui));
        motion
            .heights
            .borrow_mut()
            .insert(key.to_owned(), response.rect().h);
        return;
    }
    let full = motion.heights.borrow().get(key).copied().unwrap_or(0.0);
    ui.column()
        .w_fill()
        .h((full * progress).max(0.0))
        .overflow_hidden()
        .children(|ui| {
            let (_, response) = ui
                .column()
                .w_fill()
                .opacity(progress)
                .offset(0.0, (1.0 - progress) * slide_px)
                .children_with_response(|ui| body(ui));
            motion
                .heights
                .borrow_mut()
                .insert(key.to_owned(), response.rect().h);
        });
}

/// Shared expand/collapse transition for timeline bodies and inline details.
/// `body` also runs until the closing transition finishes and receives whether
/// the fold is currently moving. Off entirely when theme motion is disabled.
fn fold_body(
    ui: &mut Ui<'_>,
    key: &str,
    open: bool,
    motion: &StepsMotion,
    body: impl FnOnce(&mut Ui<'_>, bool),
) {
    let turn = ui.animate_with(("fold", key), if open { 1.0 } else { 0.0 }, reveal_motion());
    if turn <= 0.0 {
        return;
    }
    let moving = turn < 1.0;
    clip_box(ui, key, turn, 0.0, motion, |ui| body(ui, moving));
}

pub(super) fn category_title(kind: &str) -> &'static str {
    match kind {
        "read" => "读取文件",
        "exec" => "执行命令",
        "edit" => "修改文件",
        "search" => "搜索",
        "fetch" => "获取资源",
        "mcp" => "MCP 工具",
        "agent" => "协作任务",
        "plan" => "更新计划",
        _ => "工具调用",
    }
}

pub(super) fn category_icon(kind: &str) -> I {
    match kind {
        "read" => I::FileText,
        "exec" => I::Terminal,
        "edit" => I::FileDiff,
        "search" => I::Search,
        "fetch" => I::Globe,
        "mcp" => I::Modules,
        "agent" => I::Users,
        "plan" => I::Layers,
        _ => I::Code,
    }
}

fn state_color(t: &Theme, state: State) -> Color {
    match state {
        State::Running => t.accent,
        State::Pending => t.muted_foreground,
        State::Completed => t.success,
        State::Failed => t.danger,
        State::Declined | State::Unconfirmed => t.warning,
        State::Cancelled => t.muted_foreground,
    }
}

fn state_label(state: State) -> &'static str {
    match state {
        State::Pending => "待开始",
        State::Running => "进行中",
        State::Completed => "已完成",
        State::Declined => "已拒绝",
        State::Cancelled => "已取消",
        State::Failed => "失败",
        State::Unconfirmed => "未确认",
    }
}

fn tool_name(tool: &ToolActivity) -> String {
    tool.name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| category_title(&tool.kind).to_owned(), str::to_owned)
}

fn phrase_prefix(kind: &str) -> &'static str {
    match kind {
        "read" => "读取了",
        "edit" => "编辑了",
        "exec" => "运行了",
        "search" => "搜索了",
        "fetch" => "获取了",
        "mcp" => "调用了",
        "agent" => "协作处理了",
        "plan" => "更新了",
        _ => "调用了",
    }
}

fn unnamed_phrase(kind: &str, count: usize) -> String {
    let count = count.max(1);
    match kind {
        "read" => format!("读取了 {count} 项文件"),
        "edit" => format!("编辑了 {count} 个文件"),
        "exec" => format!("运行了 {count} 条命令"),
        "search" => format!("执行了 {count} 次搜索"),
        "fetch" => format!("获取了 {count} 项资源"),
        "mcp" => format!("调用了 {count} 次 MCP 工具"),
        "agent" => format!("处理了 {count} 项协作任务"),
        "plan" => "更新了计划".into(),
        _ => format!("执行了 {count} 项工具"),
    }
}

fn active_phrase(kind: &str) -> String {
    match kind {
        "read" => "正在读取文件".into(),
        "edit" => "正在修改文件".into(),
        "exec" => "正在运行命令".into(),
        "search" => "正在搜索".into(),
        "fetch" => "正在获取资源".into(),
        "mcp" => "正在调用 MCP 工具".into(),
        _ => format!("正在执行{}", category_title(kind)),
    }
}

fn group_phrase(kind: &str, names: &[String]) -> String {
    let prefix = phrase_prefix(kind);
    let category = category_title(kind);
    let mut unique: Vec<&str> = Vec::new();
    for name in names
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != category)
    {
        if !unique.contains(&name) {
            unique.push(name);
        }
    }
    if unique.is_empty() {
        return unnamed_phrase(kind, names.len());
    }
    if unique.len() == 1 && names.len() > 1 {
        return format!("{prefix} {} 等 {} 项", unique[0], names.len());
    }
    if unique.len() <= 2 && unique.len() == names.len() {
        return format!("{prefix} {}", unique.join("、"));
    }
    if unique.len() == 1 {
        return format!("{prefix} {} 等 {} 项", unique[0], names.len());
    }
    format!(
        "{prefix} {}、{} 等 {} 项",
        unique[0],
        unique[1],
        names.len()
    )
}

/// One-line summary of the latest tool snapshot. Names come from the server's
/// sanitized tool titles; arguments are never reconstructed here.
pub(super) fn tool_summary(p: &Progress) -> String {
    if p.tools.is_empty() {
        return String::new();
    }
    let active: Vec<&ToolActivity> = p.tools.iter().filter(|tool| tool.state.active()).collect();
    if let Some(last) = active.last() {
        let mut text = last
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(
                || active_phrase(&last.kind),
                |name| format!("正在执行 {name}"),
            );
        if active.len() > 1 {
            text.push_str(&format!(" 等 {} 项", active.len()));
        }
        return text;
    }
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for tool in &p.tools {
        let name = tool_name(tool);
        if let Some((_, names)) = groups.iter_mut().find(|(kind, _)| *kind == tool.kind) {
            names.push(name);
        } else {
            groups.push((tool.kind.as_str(), vec![name]));
        }
    }
    groups
        .iter()
        .map(|(kind, names)| group_phrase(kind, names))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub(super) fn tool_counts(p: &Progress) -> (usize, usize) {
    let failed = p
        .tools
        .iter()
        .filter(|tool| tool.state == State::Failed)
        .count();
    (p.tools.len(), failed)
}

/// `started` and `updated` are Unix seconds from the host event store.
pub(super) fn tool_duration(tool: &ToolActivity) -> Option<String> {
    duration_text(tool.started, tool.updated, tool.state)
}

fn duration_text(started: Option<i64>, updated: i64, state: State) -> Option<String> {
    if state.active() {
        return None;
    }
    let started = started?;
    if updated < started {
        return None;
    }
    let seconds = updated.saturating_sub(started);
    Some(if seconds == 0 {
        "< 1 秒".into()
    } else {
        format!("{seconds} 秒")
    })
}

pub(super) fn progress_summary(p: &Progress) -> String {
    let mut labels = Vec::new();
    if !p.plan.is_empty() {
        let done = p
            .plan
            .iter()
            .filter(|step| step.state == State::Completed)
            .count();
        labels.push(format!(
            "计划  {done} / {}{}",
            p.plan.len(),
            if p.more_steps { "+" } else { "" }
        ));
    }
    if !p.tools.is_empty() {
        labels.push(format!(
            "工具  {}{}",
            p.tools.len(),
            if p.more_tools { "+" } else { "" }
        ));
    }
    labels.join("    ·    ")
}

/// Appends copied text without replacing the user's existing draft.
pub(super) fn append_draft(draft: &str, text: &str, limit: usize) -> Result<String, &'static str> {
    if text.trim().is_empty() {
        return Err("没有可复制的内容。");
    }
    let separator = if draft.is_empty() || draft.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    if draft.len() + separator.len() + text.len() > limit {
        return Err("加入后将超过草稿长度上限。请复制所需部分。");
    }
    let mut out = String::with_capacity(draft.len() + separator.len() + text.len());
    out.push_str(draft);
    out.push_str(separator);
    out.push_str(text);
    Ok(out)
}

fn step_marker(ui: &mut Ui<'_>, state: State) {
    let t = ui.theme();
    match state {
        State::Completed => {
            ui.icon(I::Check).size(13).text_color(t.success);
        }
        State::Failed => {
            ui.icon(I::Alert).size(13).text_color(t.danger);
        }
        State::Running => {
            let color = t.accent;
            ui.canvas(8, 14)
                .paint(move |p| p.rounded(cpui::Rect::new(1., 4., 7., 10.), 3., color));
        }
        State::Pending => {
            let color = t.muted_foreground;
            ui.canvas(8, 14)
                .paint(move |p| p.rounded(cpui::Rect::new(1., 4., 7., 10.), 3., color));
        }
        other => {
            let color = state_color(&t, other);
            ui.canvas(8, 14)
                .paint(move |p| p.rounded(cpui::Rect::new(1., 4., 7., 10.), 3., color));
        }
    }
}

fn plan_card(ui: &mut Ui<'_>, task: &Task, p: &Progress, expanded: &mut BTreeSet<String>) {
    let t = ui.theme();
    let dark = t.is_dark();
    let plan_key = format!("plan:{}", task.id);
    let open = expanded.contains(&plan_key);
    let total = p.plan.len();
    let done = p
        .plan
        .iter()
        .filter(|step| step.state == State::Completed)
        .count();
    ui.column()
        .w_fill()
        .bg(design::chip_bg(dark))
        .rounded(12)
        .px(12)
        .py(9)
        .gap(6)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                ui.icon(I::Layers).size(14).text_color(t.muted_foreground);
                ui.text(format!(
                    "计划 · 已完成 {done}/{total}{}",
                    if p.more_steps { "+" } else { "" }
                ))
                .text_size(12.)
                .font_semibold()
                .w_fill()
                .truncate();
                if total > 6
                    && ui
                        .button(if open { "收起" } else { "展开全部" })
                        .small()
                        .ghost()
                        .clicked()
                {
                    if open {
                        expanded.remove(&plan_key);
                    } else {
                        expanded.insert(plan_key.clone());
                    }
                }
            });
            let shown = if open { total } else { total.min(6) };
            for step in p.plan.iter().take(shown) {
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    step_marker(ui, step.state);
                    let color = if matches!(step.state, State::Completed | State::Pending) {
                        t.muted_foreground
                    } else {
                        t.foreground
                    };
                    ui.text(&step.text)
                        .text_size(12.5)
                        .line_height(19.)
                        .text_color(color)
                        .truncate()
                        .w_fill()
                        .tooltip(&step.text);
                });
            }
            if p.more_steps && open {
                ui.text("仅显示前 64 步").text_size(11).muted();
            }
        });
}

fn tool_flow(ui: &mut Ui<'_>, task: &Task, p: &Progress, expanded: &mut BTreeSet<String>) -> bool {
    let t = ui.theme();
    let dark = t.is_dark();
    let open = expanded.contains(&task.id);
    let summary = tool_summary(p);
    let (total, failed) = tool_counts(p);
    let mut open_details = false;
    let last = p.tools.last();
    let summary_icon = last.map_or(I::Wrench, |tool| category_icon(&tool.kind));
    ui.column().w_fill().gap(0).children(|ui| {
        let mut toggle_summary = false;
        ui.row()
            .w_fill()
            .h(30.)
            .px(6.)
            .gap(7.)
            .items_center()
            .rounded(8.)
            .hover(|style| style.bg(design::hover_bg(dark)))
            .children(|ui| {
                // Transparent focusable overlay gives the summary row Button semantics and
                // keyboard focus without hiding the summary text label or covering "详情".
                let mut toggled = false;
                ui.stack().w_fill().h_fill().children(|ui| {
                    ui.row()
                        .w_fill()
                        .h_fill()
                        .gap(7.)
                        .items_center()
                        .children(|ui| {
                            ui.icon(if open {
                                I::ChevronDown
                            } else {
                                I::ChevronRight
                            })
                            .size(14)
                            .text_color(t.muted_foreground);
                            ui.icon(summary_icon)
                                .size(14)
                                .text_color(t.muted_foreground);
                            ui.text(&summary)
                                .text_size(12.5)
                                .w_fill()
                                .truncate()
                                .tooltip(&summary);
                            if failed > 0 {
                                ui.text(format!("{failed} 失败"))
                                    .text_size(11.)
                                    .text_color(t.danger);
                            } else {
                                ui.text(format!(
                                    "{total}{} 项",
                                    if p.more_tools { "+" } else { "" }
                                ))
                                .text_size(11.)
                                .muted();
                            }
                        });
                    let overlay = ui
                        .canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                        .keys(&[cpui::Key::Enter, cpui::Key::Space])
                        .rounded(8.)
                        .aria_role(cpui::accesskit::Role::Button)
                        .aria_label(&summary)
                        .aria_description(if open {
                            "收起工具摘要"
                        } else {
                            "展开工具摘要"
                        })
                        .paint(|_| {});
                    if overlay.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    ui.tooltip(&overlay, &summary);
                    toggled = overlay.clicked()
                        || ui.key_pressed_on(&overlay, cpui::Key::Enter)
                        || ui.key_pressed_on(&overlay, cpui::Key::Space);
                });
                if toggled {
                    toggle_summary = true;
                }
                if ui.button("详情").small().ghost().clicked() {
                    open_details = true;
                }
            });
        if toggle_summary {
            if open {
                expanded.remove(&task.id);
            } else {
                expanded.insert(task.id.clone());
            }
        }
        if open {
            ui.column().w_fill().pl(8.).gap(0).children(|ui| {
                for tool in &p.tools {
                    let name = tool_name(tool);
                    let color = state_color(&t, tool.state);
                    ui.row()
                        .w_fill()
                        .h(30.)
                        .gap(7.)
                        .items_center()
                        .children(|ui| {
                            ui.canvas(6, 6).paint(move |p| {
                                p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., color)
                            });
                            ui.icon(category_icon(&tool.kind))
                                .size(13.)
                                .text_color(t.muted_foreground);
                            ui.text(&name)
                                .text_size(12.)
                                .w_fill()
                                .truncate()
                                .tooltip(&name);
                            if let Some(duration) = tool_duration(tool) {
                                ui.text(duration).text_size(11.).muted();
                            }
                        });
                }
                if p.more_tools {
                    ui.text("仅显示最近 32 项").text_size(11).muted();
                }
            });
        }
    });
    open_details
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

fn format_secs(secs: i64) -> String {
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

fn item_duration(elapsed_ms: Option<u64>, started: Option<i64>, updated: i64) -> Option<String> {
    if let Some(ms) = elapsed_ms {
        return Some(format_ms(ms));
    }
    let started = started?;
    (updated >= started).then(|| format_secs(updated - started))
}

fn tool_line(name: Option<&str>, kind: &str, input: Option<&str>) -> (&'static str, String) {
    let prefix = match kind {
        "read" => "读取了",
        "edit" => "修改了",
        "search" => "搜索了",
        _ => "运行了",
    };
    let raw = input.map(str::trim).filter(|s| !s.is_empty());
    if let Some(raw) = raw
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(map) = value.as_object()
    {
        for key in ["command", "path", "file_path", "pattern", "query", "url"] {
            if let Some(text) = map.get(key).and_then(|v| v.as_str()) {
                return (prefix, truncate_preview(text, 160));
            }
        }
    }
    if let Some(raw) = raw
        && !raw.starts_with('{')
    {
        return (prefix, truncate_preview(raw, 160));
    }
    let label = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| category_title(kind));
    (prefix, truncate_preview(label, 160))
}

fn icon_tile(ui: &mut Ui<'_>, icon: I) {
    let t = ui.theme();
    ui.column()
        .w(24.)
        .h(24.)
        .rounded(6)
        .bg(t.surface)
        .border(1, t.border)
        .center()
        .children(|ui| {
            ui.icon(icon).size(13).text_color(t.secondary_foreground);
        });
}

fn summary_bar(
    ui: &mut Ui<'_>,
    open: bool,
    summary_plain: &str,
    segments: &[(String, bool)],
) -> bool {
    let t = ui.theme();
    let dark = t.is_dark();
    let hover_bg = design::chip_bg(dark).mix(t.foreground, 0.04);
    let mut toggled = false;
    ui.column()
        .w_fill()
        .h(42.)
        .bg(design::chip_bg(dark))
        .hover(move |style| style.bg(hover_bg))
        .rounded(10)
        .children(|ui| {
            ui.stack().w_fill().h_fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .h_fill()
                    .px(12)
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        ui.icon(if open {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .size(14)
                        .text_color(t.muted_foreground);
                        ui.row().gap(4).items_center().children(|ui| {
                            icon_tile(ui, I::Terminal);
                            icon_tile(ui, I::Sparkle);
                        });
                        ui.row().items_center().gap(8).children(|ui| {
                            for (index, (text, danger)) in segments.iter().enumerate() {
                                if index > 0 {
                                    ui.text("·").text_size(12.5).muted();
                                }
                                let color = if *danger {
                                    t.danger
                                } else {
                                    t.muted_foreground
                                };
                                ui.text(text)
                                    .text_size(12.5)
                                    .text_color(color)
                                    .font_medium();
                            }
                        });
                        ui.spacer();
                    });
                let overlay = ui
                    .canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                    .keys(&[cpui::Key::Enter, cpui::Key::Space])
                    .rounded(10)
                    .aria_role(cpui::accesskit::Role::Button)
                    .aria_label(summary_plain)
                    .aria_description(if open {
                        "收起执行过程"
                    } else {
                        "展开执行过程"
                    })
                    .paint(|_| {});
                if overlay.hovered() {
                    ui.set_cursor(cpui::CursorIcon::Pointer);
                }
                toggled = overlay.clicked()
                    || ui.key_pressed_on(&overlay, cpui::Key::Enter)
                    || ui.key_pressed_on(&overlay, cpui::Key::Space);
            });
        });
    toggled
}

fn summary_parts(p: &Progress) -> (Vec<(String, bool)>, String) {
    let has_items = !p.items.is_empty();
    let tools_n = if has_items {
        p.items
            .iter()
            .filter(|item| matches!(item, ProgressItem::Tool { .. }))
            .count()
    } else {
        p.tools.len()
    };
    let msgs_n = p
        .items
        .iter()
        .filter(|item| {
            matches!(
                item,
                ProgressItem::Thinking { .. } | ProgressItem::Text { .. }
            )
        })
        .count();
    let failed_n = if has_items {
        p.items
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    ProgressItem::Tool {
                        state: State::Failed,
                        ..
                    }
                )
            })
            .count()
    } else {
        tool_counts(p).1
    };
    let mut bounds: Vec<i64> = Vec::new();
    for item in &p.items {
        if let ProgressItem::Tool {
            started, updated, ..
        } = item
        {
            if let Some(started) = started {
                bounds.push(*started);
            }
            bounds.push(*updated);
        }
    }
    let duration = if bounds.len() >= 2 {
        let min = *bounds.iter().min().unwrap_or(&0);
        let max = *bounds.iter().max().unwrap_or(&min);
        (max > min).then(|| format_secs(max - min))
    } else {
        None
    };
    let mut segments: Vec<(String, bool)> = Vec::new();
    if tools_n > 0 {
        segments.push((format!("运行了 {tools_n} 条命令"), false));
    }
    if msgs_n > 0 {
        segments.push((format!("{msgs_n} 条消息"), false));
    }
    if failed_n > 0 {
        segments.push((format!("{failed_n} 项失败"), true));
    }
    if let Some(duration) = duration {
        segments.push((duration, false));
    }
    if segments.is_empty() {
        segments.push(("执行过程".into(), false));
    }
    let plain = segments
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    (segments, plain)
}

fn timeline_rail(ui: &mut Ui<'_>, is_first: bool, is_last: bool, hollow: bool, failed: bool) {
    let t = ui.theme();
    let line_color = t.accent.alpha(0.45);
    if !is_first {
        ui.column()
            .absolute()
            .left(9)
            .top(0)
            .h(8)
            .w(2)
            .bg(line_color);
    }
    if !is_last {
        ui.column()
            .absolute()
            .left(9)
            .top(16)
            .bottom(0)
            .w(2)
            .bg(line_color);
    }
    ui.column().w(20).pt(7).items_center().children(|ui| {
        let dot = ui.column().w(10).h(10).rounded(5);
        let dot = if hollow {
            dot.bg(t.surface).border(2, t.accent)
        } else {
            dot.bg(if failed { t.danger } else { t.accent })
        };
        dot.children(|_| {});
    });
}

#[allow(clippy::too_many_arguments)]
fn thinking_timeline_row(
    ui: &mut Ui<'_>,
    task: &Task,
    index: usize,
    text: &str,
    elapsed_ms: Option<u64>,
    is_first: bool,
    is_last: bool,
    expanded: &mut BTreeSet<String>,
    motion: &StepsMotion,
) {
    let t = ui.theme();
    let key = format!("thought-open:{}:{index}", task.id);
    let open = expanded.contains(&key);
    let preview = truncate_preview(text, 180);
    ui.row().w_fill().items_start().gap(8).children(|ui| {
        timeline_rail(ui, is_first, is_last, false, false);
        ui.column().w_fill().items_start().gap(4).children(|ui| {
            ui.row()
                .w_fill()
                .min_h(26)
                .items_center()
                .gap(8)
                .children(|ui| {
                    ui.text("思考").text_size(13).font_semibold();
                    if !open {
                        ui.text(&preview)
                            .text_size(12.5)
                            .text_color(t.muted_foreground)
                            .w_fill()
                            .truncate();
                    } else {
                        ui.spacer();
                    }
                    if let Some(ms) = elapsed_ms {
                        ui.text(format_ms(ms)).text_size(11).muted();
                    }
                    if ui
                        .button(if open {
                            "收起思考详情"
                        } else {
                            "展开思考详情"
                        })
                        .small()
                        .ghost()
                        .icon(if open {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .icon_only()
                        .tooltip(if open {
                            "收起思考详情"
                        } else {
                            "展开思考详情"
                        })
                        .aria_label(if open {
                            format!("收起思考 {index}")
                        } else {
                            format!("展开思考 {index}")
                        })
                        .clicked()
                    {
                        if open {
                            expanded.remove(&key);
                        } else {
                            expanded.insert(key.clone());
                        }
                    }
                });
            fold_body(ui, &key, open, motion, |ui, _| {
                ui.text(text)
                    .text_size(12.5)
                    .line_height(20)
                    .text_color(t.secondary_foreground)
                    .w_fill()
                    .selectable()
                    .mb(6);
            });
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn tool_timeline_row(
    ui: &mut Ui<'_>,
    task: &Task,
    id: &str,
    kind: &str,
    name: Option<&str>,
    input: Option<&str>,
    output: Option<&str>,
    state: State,
    elapsed_ms: Option<u64>,
    started: Option<i64>,
    updated: i64,
    is_first: bool,
    is_last: bool,
    expanded: &mut BTreeSet<String>,
    motion: &StepsMotion,
) {
    let t = ui.theme();
    let key = format!("tool-open:{}:{id}", task.id);
    let open = expanded.contains(&key);
    let (prefix, line) = tool_line(name, kind, input);
    let failed = state == State::Failed;
    ui.row().w_fill().items_start().gap(8).children(|ui| {
        timeline_rail(ui, is_first, is_last, false, failed);
        ui.column().w_fill().items_start().gap(4).children(|ui| {
            ui.row()
                .w_fill()
                .min_h(26)
                .items_center()
                .gap(8)
                .children(|ui| {
                    ui.text(prefix).text_size(13).font_semibold();
                    ui.text(&line)
                        .text_size(12)
                        .mono()
                        .text_color(t.muted_foreground)
                        .w_fill()
                        .truncate()
                        .tooltip(&line);
                    if failed {
                        ui.text("失败").text_size(11).text_color(t.danger);
                    }
                    if let Some(dur) = item_duration(elapsed_ms, started, updated) {
                        ui.text(dur).text_size(11).muted();
                    }
                    if ui
                        .button(if open {
                            "收起工具详情"
                        } else {
                            "展开工具详情"
                        })
                        .small()
                        .ghost()
                        .icon(if open {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .icon_only()
                        .tooltip(if open {
                            "收起工具详情"
                        } else {
                            "展开工具详情"
                        })
                        .aria_label(if open {
                            format!("收起工具 {id}")
                        } else {
                            format!("展开工具 {id}")
                        })
                        .clicked()
                    {
                        if open {
                            expanded.remove(&key);
                        } else {
                            expanded.insert(key.clone());
                        }
                    }
                });
            fold_body(ui, &key, open, motion, |ui, _| {
                if let Some(input) = input.filter(|s| !s.is_empty()) {
                    ui.text(input)
                        .mono()
                        .text_size(12)
                        .line_height(18)
                        .w_fill()
                        .selectable();
                }
                if let Some(output) = output.filter(|s| !s.is_empty()) {
                    ui.text(output)
                        .mono()
                        .text_size(12)
                        .line_height(18)
                        .text_color(t.secondary_foreground)
                        .w_fill()
                        .selectable()
                        .mb(6);
                }
            });
        });
    });
}

fn timeline(
    ui: &mut Ui<'_>,
    task: &Task,
    p: &Progress,
    expanded: &mut BTreeSet<String>,
    motion: &StepsMotion,
    animate_rows: bool,
) {
    let now = ui.elapsed();
    let motion_on = ui.theme().motion > 0.0;
    let first_mount = motion.tasks.borrow_mut().insert(task.id.clone());
    ui.column()
        .w_fill()
        .items_start()
        .gap(2)
        .pt(4)
        .children(|ui| {
            let last = p.items.len().saturating_sub(1);
            for (index, item) in p.items.iter().enumerate() {
                let row_key = match item {
                    ProgressItem::Thinking { .. } => format!("row-thought-{}:{index}", task.id),
                    ProgressItem::Text { msg_id, .. } => format!("row-text-{}:{msg_id}", task.id),
                    ProgressItem::Tool { id, .. } => format!("row-tool-{}:{id}", task.id),
                };
                let enter = if !animate_rows || !motion_on || first_mount {
                    motion.rows.borrow_mut().insert(row_key.clone(), now);
                    1.0
                } else {
                    let born = *motion
                        .rows
                        .borrow_mut()
                        .entry(row_key.clone())
                        .or_insert(now);
                    let linear = (now.saturating_sub(born).as_secs_f32() / ROW_ENTER_SECONDS)
                        .clamp(0.0, 1.0);
                    if linear < 1.0 {
                        ui.request_repaint();
                    }
                    Easing::CubicBezier(0.22, 1.0, 0.36, 1.0).at(linear)
                };
                ui.key(&row_key, |ui| {
                    clip_box(ui, &row_key, enter, 4.0, motion, |ui| match item {
                        ProgressItem::Thinking { text, elapsed_ms } => {
                            thinking_timeline_row(
                                ui,
                                task,
                                index,
                                text,
                                *elapsed_ms,
                                index == 0,
                                index == last,
                                expanded,
                                motion,
                            );
                        }
                        ProgressItem::Text { text, .. } => {
                            ui.row().w_fill().items_start().gap(8).children(|ui| {
                                timeline_rail(ui, index == 0, index == last, true, false);
                                ui.column().w_fill().items_start().py(2).children(|ui| {
                                    crate::content::Document::parse(text).show(ui);
                                });
                            });
                        }
                        ProgressItem::Tool {
                            id,
                            kind,
                            name,
                            input,
                            output,
                            state,
                            started,
                            updated,
                            elapsed_ms,
                        } => {
                            tool_timeline_row(
                                ui,
                                task,
                                id,
                                kind,
                                name.as_deref(),
                                input.as_deref(),
                                output.as_deref(),
                                *state,
                                *elapsed_ms,
                                *started,
                                *updated,
                                index == 0,
                                index == last,
                                expanded,
                                motion,
                            );
                        }
                    });
                });
            }
            if p.more_items {
                ui.text("部分过程因单轮展示容量上限未显示")
                    .text_size(11)
                    .muted()
                    .ml(28);
            }
        });
}

/// Renders the Kettu-style process summary bar and collapsible blue timeline
/// rail. Legacy snapshots without a timeline keep the previous tool flow.
pub(super) fn show(
    ui: &mut Ui<'_>,
    task: &Task,
    expanded: &mut BTreeSet<String>,
    motion: &StepsMotion,
) -> bool {
    let p = &task.progress;
    if p.is_empty() {
        return false;
    }
    if p.items.is_empty() {
        let mut open_details = false;
        ui.column().w_fill().gap(8).children(|ui| {
            if !p.plan.is_empty() {
                plan_card(ui, task, p, expanded);
            }
            if !p.tools.is_empty() {
                open_details = tool_flow(ui, task, p, expanded);
            }
        });
        return open_details;
    }

    ui.column().w_fill().gap(6).children(|ui| {
        if !p.plan.is_empty() {
            plan_card(ui, task, p, expanded);
        }
        let open_key = format!("process-open:{}", task.id);
        let closed_key = format!("process-closed:{}", task.id);
        let open = if expanded.contains(&open_key) {
            true
        } else if expanded.contains(&closed_key) {
            false
        } else {
            task.state == "running"
        };
        let (segments, plain) = summary_parts(p);
        if summary_bar(ui, open, &plain, &segments) {
            expanded.remove(&open_key);
            expanded.remove(&closed_key);
            expanded.insert(if open {
                closed_key.clone()
            } else {
                open_key.clone()
            });
        }
        let process_key = format!("process-body:{}", task.id);
        fold_body(ui, &process_key, open, motion, |ui, moving| {
            timeline(ui, task, p, expanded, motion, !moving);
        });
    });
    false
}

pub(super) fn details_sheet(ui: &mut Ui<'_>, pane: u8, task: &Task) {
    let key = ("progress", pane);
    let t = ui.theme();
    let p = &task.progress;
    ui.sheet(key).size(462).children(|ui| {
        crate::navigation::PopupScope::open(ui);
        ui.row().w_fill().items_center().children(|ui| {
            ui.text("执行进度").font_semibold().text_size(17).w_fill();
            if design::icon(ui, "关闭进度", I::Close) {
                ui.close_dialog(key);
            }
        });
        ui.column()
            .w_fill()
            .p(14)
            .gap(10)
            .rounded(14)
            .bg(t.muted)
            .children(|ui| {
                ui.text(&task.prompt)
                    .line_clamp(3)
                    .w_fill()
                    .tooltip(&task.prompt);
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(progress_summary(p))
                        .font_semibold()
                        .w_fill()
                        .text_size(13.);
                    design::state(ui, design::turn_state(task));
                });
            });
        ui.key(&task.id, |ui| {
            ui.scroll().fill().gap(14).children(|ui| {
                if !p.plan.is_empty() {
                    ui.text("执行计划").font_semibold().text_size(15.);
                    for (i, step) in p.plan.iter().enumerate() {
                        let color = state_color(&t, step.state);
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            ui.row()
                                .p(6)
                                .bg(t.surface.mix(color, 0.1))
                                .rounded(14)
                                .children(|ui| {
                                    step_marker(ui, step.state);
                                });
                            ui.column().gap(3).w_fill().children(|ui| {
                                let priority = match step.priority.as_deref() {
                                    Some("high") => " · 高优先级",
                                    Some("low") => " · 低优先级",
                                    Some("medium") => " · 中优先级",
                                    _ => "",
                                };
                                ui.text(format!("{:02}{priority}", i + 1))
                                    .text_size(11)
                                    .muted();
                                ui.text(&step.text).line_height(21.).w_fill().selectable();
                            });
                            ui.text(state_label(step.state))
                                .text_size(12.)
                                .text_color(color);
                        });
                    }
                    if p.more_steps {
                        design::label(ui, "仅显示前 64 步");
                    }
                }
                if !p.tools.is_empty() {
                    ui.text("工具记录").font_semibold().text_size(15.);
                    if p.more_tools {
                        design::label(ui, "仅显示最近 32 项");
                    }
                    for tool in &p.tools {
                        let color = state_color(&t, tool.state);
                        let name = tool_name(tool);
                        ui.row().gap(9).w_fill().items_center().children(|ui| {
                            ui.icon(category_icon(&tool.kind))
                                .size(16.)
                                .text_color(t.muted_foreground);
                            ui.text(category_title(&tool.kind)).font_medium();
                            if tool.name.is_some() {
                                ui.text(&name).text_size(12.).muted().truncate();
                            }
                            ui.spacer();
                            if let Some(duration) = tool_duration(tool) {
                                ui.text(duration).text_size(12.).muted();
                            }
                            design::badge(ui, state_label(tool.state), color);
                        });
                    }
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(
        kind: &str,
        name: Option<&str>,
        state: State,
        started: Option<i64>,
        updated: i64,
    ) -> ToolActivity {
        ToolActivity {
            id: format!("{kind}-{name:?}"),
            kind: kind.into(),
            name: name.map(str::to_owned),
            state,
            started,
            updated,
        }
    }

    #[test]
    fn tool_summary_groups_names_and_uses_category_fallback() {
        let p = Progress {
            plan: vec![],
            tools: vec![
                tool("read", Some("clock.ts"), State::Completed, Some(1), 2),
                tool("read", Some("session.ts"), State::Completed, Some(1), 2),
                tool("read", Some("extra.ts"), State::Completed, Some(1), 2),
                tool("edit", Some("clock.ts"), State::Completed, Some(1), 2),
            ],
            more_steps: false,
            more_tools: false,
            items: vec![],
            more_items: false,
        };
        assert_eq!(
            tool_summary(&p),
            "读取了 clock.ts、session.ts 等 3 项 · 编辑了 clock.ts"
        );
        let unnamed = Progress {
            plan: vec![],
            tools: vec![
                tool("read", None, State::Completed, Some(1), 2),
                tool("read", None, State::Completed, Some(1), 2),
            ],
            more_steps: false,
            more_tools: false,
            items: vec![],
            more_items: false,
        };
        assert_eq!(tool_summary(&unnamed), "读取了 2 项文件");
        let running = Progress {
            plan: vec![],
            tools: vec![tool("exec", Some("cargo test"), State::Running, Some(5), 5)],
            more_steps: false,
            more_tools: false,
            items: vec![],
            more_items: false,
        };
        assert_eq!(tool_summary(&running), "正在执行 cargo test");
    }

    #[test]
    fn tool_counts_and_duration_use_host_seconds() {
        let p = Progress {
            plan: vec![],
            tools: vec![
                tool("exec", Some("cargo test"), State::Failed, Some(10), 12),
                tool("read", None, State::Completed, Some(10), 10),
                tool("edit", Some("a.rs"), State::Running, Some(10), 15),
            ],
            more_steps: false,
            more_tools: false,
            items: vec![],
            more_items: false,
        };
        assert_eq!(tool_counts(&p), (3, 1));
        assert_eq!(tool_duration(&p.tools[0]).as_deref(), Some("2 秒"));
        assert_eq!(tool_duration(&p.tools[1]).as_deref(), Some("< 1 秒"));
        assert_eq!(tool_duration(&p.tools[2]), None);
        let bad = tool("exec", Some("x"), State::Completed, Some(20), 10);
        assert_eq!(tool_duration(&bad), None);
        let no_start = tool("exec", Some("x"), State::Completed, None, 10);
        assert_eq!(tool_duration(&no_start), None);
    }

    #[test]
    fn plan_progress_summary_reports_real_counts() {
        let p = Progress {
            plan: vec![
                aster_protocol::PlanStep {
                    text: "a".into(),
                    state: State::Completed,
                    priority: None,
                },
                aster_protocol::PlanStep {
                    text: "b".into(),
                    state: State::Running,
                    priority: None,
                },
            ],
            tools: vec![],
            more_steps: true,
            more_tools: false,
            items: vec![],
            more_items: false,
        };
        assert_eq!(progress_summary(&p), "计划  1 / 2+");
    }

    #[test]
    fn appended_draft_keeps_existing_text_and_enforces_limit() {
        assert_eq!(append_draft("", "first", 10).unwrap(), "first");
        assert_eq!(append_draft("mine", "next", 20).unwrap(), "mine\nnext");
        assert_eq!(append_draft("mine\n", "next", 20).unwrap(), "mine\nnext");
        assert!(append_draft("12345", "67890", 10).is_err());
        assert!(append_draft("mine", "   ", 100).is_err());
    }

    struct FlowApp {
        task: Task,
        expanded: BTreeSet<String>,
        details: bool,
        motion: StepsMotion,
    }

    impl cpui::App for FlowApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if show(ui, &self.task, &mut self.expanded, &self.motion) {
                self.details = true;
            }
        }
    }

    fn flow_app(task: Task) -> FlowApp {
        FlowApp {
            task,
            expanded: BTreeSet::new(),
            details: false,
            motion: StepsMotion::default(),
        }
    }

    #[test]
    fn tool_summary_row_has_button_role_and_separate_keyboard_targets() {
        use cpui_test::{Harness, Role, Setup};
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t-kb",
            "session": "s1",
            "prompt": "Run tests",
            "output": "",
            "state": "running",
            "progress": {
                "plan": [],
                "more_steps": false,
                "more_tools": false,
                "tools": [{
                    "id": "tool-1",
                    "kind": "exec",
                    "name": "cargo test",
                    "state": "completed",
                    "started": 10,
                    "updated": 12
                }],
                "more_steps": false,
                "more_tools": false
            }
        }))
        .unwrap();
        let mut window = Harness::with(Setup::new().size(640, 420), flow_app(task));
        let summary = window.get(Role::Button, "运行了 cargo test");
        assert!(!summary.node.is_disabled());
        assert!(
            (summary.rect().h - 30.0).abs() < 0.5,
            "summary keeps 30px row height"
        );
        assert_eq!(summary.node.description(), Some("展开工具摘要"));
        assert!(window.find(Role::Label, "运行了 cargo test").is_some());
        assert!(window.get(Role::Button, "详情").rect().w > 0.);

        window.key(cpui::Key::Tab);
        assert_eq!(window.focused(), Some(summary));
        window.key(cpui::Key::Enter);
        assert!(window.app.expanded.contains("t-kb"));
        assert_eq!(
            window
                .get(Role::Button, "运行了 cargo test")
                .node
                .description(),
            Some("收起工具摘要")
        );

        window.key(cpui::Key::Space);
        assert!(!window.app.expanded.contains("t-kb"));

        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(Role::Button, "详情")),
            "Tab after the summary reaches the detail button"
        );
        window.key(cpui::Key::Enter);
        assert!(window.app.details);
        assert!(!window.app.expanded.contains("t-kb"));
    }

    #[test]
    fn kettu_summary_bar_and_rail_expand_and_toggle_items() {
        use cpui_test::{Harness, Role, Setup};
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t-kettu",
            "session": "s1",
            "prompt": "Run tests",
            "output": "全部通过",
            "state": "completed",
            "progress": {
                "plan": [],
                "more_steps": false,
                "more_tools": false,
                "tools": [{
                    "id": "legacy-hash",
                    "kind": "exec",
                    "name": "bash",
                    "state": "completed",
                    "started": 10,
                    "updated": 12
                }],
                "items": [
                    {"type": "thinking", "text": "我在检查依赖关系，确认范围", "elapsed_ms": 38},
                    {"type": "text", "text": "分支为 `main`，准备提交", "msg_id": 1},
                    {
                        "type": "tool",
                        "id": "tool-a",
                        "kind": "exec",
                        "name": "bash",
                        "input": "{\"command\":\"cargo test -p aster-desktop\"}",
                        "output": "test result: ok. 12 passed",
                        "state": "completed",
                        "started": 10,
                        "updated": 12,
                        "elapsed_ms": 2300
                    }
                ]
            }
        }))
        .unwrap();
        let mut window = Harness::with(Setup::new().size(860, 700), flow_app(task));
        window.frame();

        // Completed turn starts with the Kettu summary bar collapsed.
        assert!(
            window
                .find(Role::Label, "我在检查依赖关系，确认范围")
                .is_none()
        );
        assert_eq!(
            window
                .hover(Role::Button, "运行了 1 条命令 · 2 条消息 · 2s")
                .cursor,
            cpui::CursorIcon::Pointer,
            "summary bar shows a pointer cursor on hover"
        );
        window.click(Role::Button, "运行了 1 条命令 · 2 条消息 · 2s");
        window.frame();
        assert!(window.find(Role::Label, "思考").is_some());
        assert!(
            window
                .find(Role::Label, "我在检查依赖关系，确认范围")
                .is_some()
        );
        assert!(window.all(Role::Label).iter().any(|l| {
            l.name()
                .is_some_and(|n| n.contains("分支为") && n.contains("准备提交"))
        }));
        assert!(window.find(Role::Label, "38ms").is_some());
        assert!(window.find(Role::Label, "2.3s").is_some());
        assert!(
            window
                .find(Role::Label, "test result: ok. 12 passed")
                .is_none()
        );

        // Expand thinking and tool details inline.
        window.click(Role::Button, "展开思考 0");
        assert!(
            window
                .find(Role::Label, "我在检查依赖关系，确认范围")
                .is_some()
        );
        window.click(Role::Button, "展开工具 tool-a");
        assert!(
            window
                .find(Role::Label, "test result: ok. 12 passed")
                .is_some()
        );

        // Collapse whole process via the summary bar.
        window.click(Role::Button, "运行了 1 条命令 · 2 条消息 · 2s");
        assert!(
            window
                .find(Role::Label, "test result: ok. 12 passed")
                .is_none()
        );
    }

    #[test]
    fn running_turn_expands_timeline_and_legacy_keeps_summary_flow() {
        use cpui_test::{Harness, Role, Setup};
        let running: Task = serde_json::from_value(serde_json::json!({
            "id": "t-running",
            "session": "s1",
            "prompt": "Run",
            "output": "",
            "state": "running",
            "progress": {
                "plan": [],
                "tools": [],
                "more_steps": false,
                "more_tools": false,
                "more_steps": false,
                "more_tools": false,
                "items": [{"type": "thinking", "text": "正在分析目录", "elapsed_ms": 120}]
            }
        }))
        .unwrap();
        let mut window = Harness::with(Setup::new().size(860, 500), flow_app(running));
        window.frame();
        assert!(window.find(Role::Label, "正在分析目录").is_some());

        let legacy: Task = serde_json::from_value(serde_json::json!({
            "id": "t-legacy",
            "session": "s1",
            "prompt": "Run",
            "output": "Done",
            "state": "completed",
            "progress": {
                "plan": [],
                "more_steps": false,
                "more_tools": false,
                "tools": [{
                    "id": "h1",
                    "kind": "exec",
                    "state": "completed",
                    "started": 10,
                    "updated": 11
                }]
            }
        }))
        .unwrap();
        let mut window = Harness::with(Setup::new().size(760, 500), flow_app(legacy));
        window.frame();
        assert!(!window.all(Role::Button).is_empty());
    }

    struct AnimApp {
        task: Task,
        expanded: BTreeSet<String>,
        motion: StepsMotion,
    }

    impl cpui::App for AnimApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            show(ui, &self.task, &mut self.expanded, &self.motion);
            ui.text("底部标记").text_size(12);
        }
    }

    #[test]
    fn timeline_folds_details_and_fresh_rows_animate_smoothly() {
        use cpui_test::{Harness, Role, Setup};
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t-anim",
            "session": "s1",
            "prompt": "Run",
            "output": "",
            "state": "completed",
            "progress": {
                "plan": [],
                "tools": [],
                "more_steps": false,
                "more_tools": false,
                "items": [
                    {"type": "thinking", "text": "初始思考内容", "elapsed_ms": 38},
                    {
                        "type": "tool",
                        "id": "tool-a",
                        "kind": "exec",
                        "name": "bash",
                        "input": "{\"command\":\"cargo test\"}",
                        "output": "test result: ok. 12 passed\nline 2\nline 3\nline 4",
                        "state": "completed",
                        "started": 10,
                        "updated": 12,
                        "elapsed_ms": 2000
                    }
                ]
            }
        }))
        .unwrap();
        let summary_label = summary_parts(&task.progress).1;
        let mut window = Harness::with(
            Setup::new().size(860, 700).motion(true),
            AnimApp {
                task,
                expanded: BTreeSet::new(),
                motion: StepsMotion::default(),
            },
        );
        window.settle();
        let footer_y = |w: &Harness<AnimApp>| w.get(Role::Label, "底部标记").rect().y;

        // Opening the process summary eases height from closed to full.
        let closed_y = footer_y(&window);
        window.click(Role::Button, &summary_label);
        window.advance(Duration::from_millis(45));
        let opening_y = footer_y(&window);
        window.settle();
        let opened_y = footer_y(&window);
        assert!(
            closed_y + 4.0 < opening_y && opening_y < opened_y - 4.0,
            "opening should ease through intermediate heights: {closed_y} -> {opening_y} -> {opened_y}"
        );

        // Expanding a tool detail for the first time also eases rather than jumping.
        window.click(Role::Button, "展开工具 tool-a");
        let detail_click_y = footer_y(&window);
        window.advance(Duration::from_millis(45));
        let detail_mid_y = footer_y(&window);
        window.settle();
        let detail_open_y = footer_y(&window);
        assert!(detail_open_y > detail_mid_y && detail_mid_y > detail_click_y - 1.0);
        assert!(
            window
                .find(
                    Role::Label,
                    "test result: ok. 12 passed\nline 2\nline 3\nline 4"
                )
                .is_some()
        );

        // A row appended after the timeline mounted enters gradually, then settles.
        window.app.task.progress.items.push(ProgressItem::Thinking {
            text: "新来的思考".into(),
            elapsed_ms: None,
        });
        window.frame();
        let appended_start_y = footer_y(&window);
        window.advance(Duration::from_millis(60));
        let appended_mid_y = footer_y(&window);
        window.settle();
        let appended_end_y = footer_y(&window);
        assert!(
            appended_start_y < appended_mid_y && appended_mid_y < appended_end_y - 2.0,
            "fresh row should grow into place: {appended_start_y} -> {appended_mid_y} -> {appended_end_y}"
        );
        assert!(window.find(Role::Label, "新来的思考").is_some());

        // Collapsing closes to zero and unmounts once the transition finishes.
        let summary_now = summary_parts(&window.app.task.progress).1;
        window.click(Role::Button, &summary_now);
        window.advance(Duration::from_millis(45));
        let closing_y = footer_y(&window);
        assert!(closing_y < appended_end_y - 2.0);
        window.settle();
        assert!((footer_y(&window) - closed_y).abs() < 2.0);
        assert!(window.find(Role::Label, "新来的思考").is_none());
    }
}
