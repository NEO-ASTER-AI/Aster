//! Inline summary and a live detail sheet use the same server snapshot.
//! Local UI state only identifies the selected turn.
use super::*;
use aster_protocol::{ActivityState as State, Progress, ToolActivity};
use cpui::{Color, Rect, Sizing, Theme};

fn style(t: &Theme, state: State) -> (&'static str, I, Color) {
    match state {
        State::Pending => ("待开始", I::Clock, t.muted_foreground),
        State::Running => ("进行中", I::Play, t.accent),
        State::Completed => ("已完成", I::Check, t.success),
        State::Declined => ("已拒绝", I::Shield, t.warning),
        State::Cancelled => ("已取消", I::Stop, t.muted_foreground),
        State::Failed => ("失败", I::Alert, t.danger),
        State::Unconfirmed => ("未确认", I::Help, t.warning),
    }
}

fn tool_title(tool: &ToolActivity) -> (&'static str, I) {
    match tool.kind.as_str() {
        "read" => ("读取文件", I::FileText),
        "exec" => ("执行命令", I::Terminal),
        "edit" => ("修改文件", I::FileDiff),
        "search" => ("搜索", I::Search),
        "fetch" => ("获取资源", I::Globe),
        "mcp" => ("MCP 工具", I::Modules),
        "agent" => ("协作任务", I::Users),
        "plan" => ("更新计划", I::Layers),
        _ => ("工具调用", I::Code),
    }
}

fn summary(p: &Progress) -> String {
    let mut labels = Vec::new();
    if !p.plan.is_empty() {
        let done = p
            .plan
            .iter()
            .filter(|s| s.state == State::Completed)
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

fn segments(ui: &mut Ui<'_>, p: &Progress) {
    if p.plan.is_empty() {
        return;
    }
    let t = ui.theme();
    ui.canvas(Sizing::FILL, 5)
        .aria_label(summary(p))
        .paint(|canvas| {
            let (width, h) = canvas.size();
            let span = width / p.plan.len() as f32;
            let gap = 4_f32.min(span * 0.22);
            for (i, s) in p.plan.iter().enumerate() {
                let color = match s.state {
                    State::Pending => t.border,
                    other => style(&t, other).2,
                };
                canvas.rounded(
                    Rect::new(i as f32 * span, 0., (span - gap).max(1.), h),
                    2.5,
                    color,
                );
            }
        });
}

fn highlight(p: &Progress) -> Option<(&str, State)> {
    let steps = p.plan.iter().map(|s| (s.text.as_str(), s.state));
    let tools = p.tools.iter().rev().map(|s| (tool_title(s).0, s.state));
    let mut all = steps.chain(tools);
    for state in [
        State::Failed,
        State::Running,
        State::Declined,
        State::Unconfirmed,
        State::Pending,
    ] {
        if let Some(entry) = all.clone().find(|(_, s)| *s == state) {
            return Some(entry);
        }
    }
    all.find(|(_, s)| *s == State::Cancelled)
}

impl Composer {
    pub fn progress(&mut self, ui: &mut Ui<'_>, task: &Task) {
        let p = &task.progress;
        if p.plan.is_empty() && p.tools.is_empty() {
            return;
        }
        let t = ui.theme();
        let wide = ui.available_width() >= 440.;
        let current = highlight(p);
        ui.column()
            .w_fill()
            .gap(10)
            .px(14)
            .py(11)
            .rounded(14)
            .bg(t.surface.mix(t.accent, 0.025))
            .border(1, t.border)
            .children(|ui| {
                ui.row().items_center().gap(9).w_fill().children(|ui| {
                    ui.icon(I::Layers)
                        .size(17)
                        .text_color(t.secondary_foreground);
                    ui.text(summary(p))
                        .font_semibold()
                        .text_size(13)
                        .w_fill()
                        .truncate();
                    let mut button = ui
                        .button("查看进度")
                        .small()
                        .ghost()
                        .icon(I::ChevronRight)
                        .tooltip("查看计划和工具记录");
                    if !wide {
                        button = button.icon_only();
                    }
                    if button.clicked() {
                        self.inspecting = Some(task.id.clone());
                        ui.open_dialog(("progress", self.pane));
                    }
                });
                if let Some((text, status)) = current {
                    segments(ui, p);
                    ui.row().items_center().gap(8).w_fill().children(|ui| {
                        let (label, _, color) = style(&t, status);
                        badge(ui, label, color);
                        ui.text(text)
                            .font_medium()
                            .w_fill()
                            .truncate()
                            .tooltip(text);
                        if wide
                            && let Some(tool) = p.tools.last().filter(|tool| tool.state.active())
                        {
                            let (title, icon) = tool_title(tool);
                            if text != title {
                                ui.icon(icon).size(14).text_color(t.muted_foreground);
                                ui.text(title).text_size(12).muted();
                            }
                        }
                    });
                }
            });
    }
    pub fn progress_details(&self, ui: &mut Ui<'_>, view: &View) {
        let id = ("progress", self.pane);
        let Some(task) = self
            .inspecting
            .as_ref()
            .and_then(|key| view.history.iter().find(|task| task.id == *key))
        else {
            if ui.is_dialog_open(id) {
                ui.close_dialog(id);
            }
            return;
        };
        ui.sheet(id).size(462).children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.row().w_fill().items_center().children(|ui| {
                ui.text("执行进度").font_semibold().text_size(17).w_fill();
                if icon(ui, "关闭进度", I::Close) {
                    ui.close_dialog(id);
                }
            });
            let t = ui.theme();
            let p = &task.progress;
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
                        ui.text(summary(p)).font_semibold().w_fill().text_size(13);
                        crate::design::state(ui, crate::design::turn_state(task));
                    });
                    segments(ui, p);
                });
            ui.key(&task.id, |ui| {
                ui.scroll().fill().gap(14).children(|ui| {
                    if !p.plan.is_empty() {
                        ui.text("执行计划").font_semibold().text_size(15);
                        for (i, step) in p.plan.iter().enumerate() {
                            let (label, icon, color) = style(&t, step.state);
                            ui.row().w_fill().gap(10).items_center().children(|ui| {
                                ui.row()
                                    .p(6)
                                    .bg(t.surface.mix(color, 0.1))
                                    .rounded(14)
                                    .children(|ui| {
                                        ui.icon(icon).size(14).text_color(color);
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
                                    ui.text(&step.text).line_height(21).w_fill().selectable();
                                });
                                ui.text(label).text_size(12).text_color(color);
                            });
                        }
                        if p.more_steps {
                            label(ui, "仅显示前 64 步");
                        }
                    }
                    if !p.tools.is_empty() {
                        ui.text("工具记录").font_semibold().text_size(15);
                        if p.more_tools {
                            label(ui, "仅显示最近 32 项");
                        }
                        for tool in &p.tools {
                            let (title, icon) = tool_title(tool);
                            let (label, _, color) = style(&t, tool.state);
                            ui.row().gap(9).w_fill().items_center().children(|ui| {
                                ui.icon(icon).size(16).text_color(t.muted_foreground);
                                ui.text(title).font_medium();
                                if let Some(name) = &tool.name {
                                    ui.text(name).text_size(12).muted().truncate();
                                }
                                ui.spacer();
                                if matches!(
                                    tool.state,
                                    State::Completed
                                        | State::Failed
                                        | State::Declined
                                        | State::Cancelled
                                ) && let Some(started) = tool.started
                                    && tool.updated >= started
                                {
                                    let seconds = tool.updated.saturating_sub(started);
                                    ui.text(if seconds == 0 {
                                        "< 1 秒".into()
                                    } else {
                                        format!("{seconds} 秒")
                                    })
                                    .text_size(12)
                                    .muted();
                                }
                                badge(ui, label, color);
                            });
                        }
                    }
                })
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::PlanStep;
    #[test]
    fn failed_tools_remain_visible_and_partial_plans_are_labelled() {
        let mut p = Progress {
            plan: vec![PlanStep {
                text: "next".into(),
                state: State::Running,
                priority: None,
            }],
            more_steps: true,
            tools: vec![ToolActivity {
                id: "a".into(),
                name: None,
                kind: "edit".into(),
                state: State::Failed,
                started: None,
                updated: 1,
            }],
            more_tools: true,
            items: vec![],
            more_items: false,
        };
        assert_eq!(summary(&p), "计划  0 / 1+    ·    工具  1+");
        assert_eq!(highlight(&p), Some(("修改文件", State::Failed)));
        p.tools[0].state = State::Completed;
        assert_eq!(highlight(&p), Some(("next", State::Running)));
        p.close();
        assert_eq!(highlight(&p), Some(("next", State::Unconfirmed)));
        p.plan[0].state = State::Completed;
        assert_eq!(highlight(&p), None);
    }
}
