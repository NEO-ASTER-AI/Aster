use super::*;

fn describe(step: &RunStep) -> (String, Option<&str>) {
    match &step.target {
        Some(RunTarget::Agent { agent, session }) => (agent.clone(), session.as_deref()),
        Some(RunTarget::Parallel) => ("并行执行".into(), None),
        Some(RunTarget::Branch {
            index,
            agent,
            session,
            worktree,
            reused,
        }) => (
            format!(
                "分支 {index} · {agent} · {}{}",
                worktree.as_deref().unwrap_or("独立目录"),
                if *reused { " · 沿用结果" } else { "" }
            ),
            Some(session),
        ),
        Some(RunTarget::Repeat {
            round,
            rounds,
            target,
        }) => (
            if step.state == "repeated" {
                format!("第 {round}/{rounds} 轮 · 返回 {target}")
            } else {
                format!("第 {round}/{rounds} 轮 · 结束循环")
            },
            None,
        ),
        Some(RunTarget::Approval) => ("人工审批".into(), None),
        Some(RunTarget::Question) => ("向我提问".into(), None),
        Some(RunTarget::Artifact { title }) => (format!("保存产物 · {title}"), None),
        Some(RunTarget::Condition) => (
            format!("跳转至 {}", step.reference.as_deref().unwrap_or("结束")),
            None,
        ),
        None => (step.reference.clone().unwrap_or_default(), None),
    }
}

pub(super) fn show(ui: &mut Ui<'_>, steps: &[RunStep], changes: &mut Changes) {
    panel(ui, |ui| {
        label(ui, "执行轨迹");
        for (index, step) in steps.iter().enumerate() {
            let (description, session) = describe(step);
            ui.key(index, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(&step.node).font_semibold().w(66).line_clamp(1);
                    match step.state.as_str() {
                        "parallel" => badge(ui, "启动并行", ui.theme().accent),
                        "repeated" => badge(ui, "继续循环", ui.theme().accent),
                        "retry" => badge(ui, "重试", ui.theme().accent),
                        "running" if matches!(step.target, Some(RunTarget::Agent { .. })) => {
                            badge(ui, "已启动", ui.theme().accent)
                        }
                        _ => state(ui, &step.state),
                    }
                    ui.text(description)
                        .muted()
                        .text_sm()
                        .w_fill()
                        .line_clamp(2);
                    if let Some(id) = session
                        && icon(ui, "打开分支会话", I::MessageSquare)
                    {
                        changes.session = Some(id.to_owned());
                    }
                });
            });
        }
    });
}

pub(super) fn retry_step(run: &FlowRun, steps: &[RunStep]) -> Option<i64> {
    let failure = steps.last()?;
    if run.state != "failed"
        || failure.seq <= 0
        || failure.state != "failed"
        || run.node.as_ref() != Some(&failure.node)
    {
        return None;
    }
    match failure.target {
        Some(RunTarget::Agent { .. }) => Some(failure.seq),
        Some(RunTarget::Parallel)
            if run.task.is_none()
                || steps
                    .iter()
                    .rev()
                    .take_while(|s| s.state != "parallel")
                    .any(|s| {
                        matches!(s.target, Some(RunTarget::Branch { .. })) && s.state != "completed"
                    }) =>
        {
            Some(failure.seq)
        }
        _ => None,
    }
}

pub(super) fn retry(ui: &mut Ui<'_>, run: &FlowRun, failed_step: i64, changes: &mut Changes) {
    // Bind the confirmation dialog itself to this exact failure. A late click
    // cannot acknowledge a newer failure on another device or attempt.
    let dialog = ("retry-workflow", &run.id, failed_step);
    if ui
        .button("重试失败步骤")
        .icon(I::Refresh)
        .outline()
        .small()
        .clicked()
    {
        ui.open_dialog(dialog);
    }
    ui.dialog(dialog).title("重试失败步骤").children(|ui| {
        crate::navigation::PopupScope::open(ui);
        ui.text("已成功的并行分支将沿用原结果。重试前请检查失败分支留下的文件和外部操作，避免重复执行。")
            .w_fill();
        ui.row().w_fill().gap(8).children(|ui| {
            ui.spacer();
            if ui.button("取消").outline().clicked() {
                ui.close_dialog(dialog);
            }
            if ui.button("确认重试").primary().clicked() {
                changes.call(flow(Flow::Retry {run: run.id.clone(), failed_step}));
                ui.close_dialog(dialog);
            }
        });
    });
}
