use super::*;
use aster_workflow::{MAX_BRANCHES, MAX_ROUNDS};

pub(super) fn branch(agent: &str) -> ParallelBranch {
    ParallelBranch {
        agent: agent.into(),
        prompt: "{{output}}".into(),
        worktree_session: None,
    }
}

fn choose_agent(ui: &mut Ui<'_>, branch: &mut ParallelBranch, view: &View) {
    let mut options = vec!["选择 Agent"];
    options.extend(view.agents.iter().map(String::as_str));
    let mut selected = options
        .iter()
        .position(|agent| *agent == branch.agent)
        .unwrap_or(0);
    if crate::navigation::popup_select!(
        ui,
        ui.select(&mut selected, &options_for(&options)).w_fill()
    )
    .changed()
        && selected != 0
    {
        branch.agent = options[selected].into();
        branch.worktree_session = None;
    }
}

fn choose_workspace(ui: &mut Ui<'_>, branch: &mut ParallelBranch, view: &View) {
    let choices: Vec<_> = view
        .sessions
        .iter()
        .filter(|s| {
            !s.archived
                && s.agent == branch.agent
                && s.worktree
                    .as_ref()
                    .is_some_and(|name| !name.starts_with("并行目录 · "))
                && view.active.as_ref().is_none_or(|active| {
                    active.project == s.project && active.worktree != s.worktree
                })
        })
        .collect();
    let mut labels = vec!["独立空目录 · 仅使用输入".to_string()];
    labels.extend(choices.iter().map(|s| {
        format!(
            "{} · {}",
            s.worktree.as_deref().unwrap_or_default(),
            s.title
        )
    }));
    let mut selected = branch.worktree_session.as_ref().map_or(0, |id| {
        choices
            .iter()
            .position(|s| s.id == *id)
            .map_or(labels.len(), |index| index + 1)
    });
    if selected == labels.len() {
        labels.push("工作树不可用，请重新选择".into());
    }
    let names: Vec<_> = labels.iter().map(String::as_str).collect();
    if crate::navigation::popup_select!(ui, ui.select(&mut selected, &options_for(&names)).w_fill())
        .changed()
        && selected <= choices.len()
    {
        branch.worktree_session = selected
            .checked_sub(1)
            .map(|index| choices[index].id.clone());
    }
}

pub(super) fn edit(ui: &mut Ui<'_>, view: &View, branches: &mut Vec<ParallelBranch>, agent: &str) {
    ui.text("各分支接收相同的 {{input}} 和 {{output}}。全部成功后，按分支顺序合并文本。")
        .muted()
        .text_sm()
        .w_fill();
    ui.text("需要项目文件时，请为每个分支选择不同的空闲 Git 工作树。文件改动留在各自工作树中。")
        .muted()
        .text_sm()
        .w_fill();
    let count = branches.len();
    let mut remove = None;
    let mut swap = None;
    for (index, branch) in branches.iter_mut().enumerate() {
        ui.key(index, |ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                label(ui, &format!("分支 {}", index + 1));
                choose_agent(ui, branch, view);
                if index > 0 && icon(ui, "上移分支", I::ChevronUp) {
                    swap = Some((index - 1, index));
                }
                if index + 1 < count && icon(ui, "下移分支", I::ChevronDown) {
                    swap = Some((index, index + 1));
                }
                if count > 2 && icon(ui, "移除分支", I::Trash) {
                    remove = Some(index);
                }
            });
            choose_workspace(ui, branch, view);
            ui.textarea(&mut branch.prompt)
                .multiline(2)
                .w_fill()
                .placeholder("分支指令");
        });
    }
    if let Some(index) = remove {
        branches.remove(index);
    } else if let Some((a, b)) = swap {
        branches.swap(a, b);
    }
    if ui
        .button("添加分支")
        .small()
        .outline()
        .icon(I::Plus)
        .disabled(count >= MAX_BRANCHES)
        .clicked()
    {
        branches.push(branch(agent));
    }
}

pub(super) fn repeat(
    ui: &mut Ui<'_>,
    destination: &mut String,
    rounds: &mut u8,
    until: &mut Option<String>,
    others: &[&str],
) {
    let mut selected = Some(destination.clone());
    target(ui, "返回节点", &mut selected, others, "选择已执行节点");
    *destination = selected.unwrap_or_default();
    let values: Vec<_> = (2..=MAX_ROUNDS).map(|n| format!("{n} 轮")).collect();
    let options: Vec<_> = values.iter().map(String::as_str).collect();
    let mut index = usize::from((*rounds).clamp(2, MAX_ROUNDS).saturating_sub(2));
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text("总轮数上限").text_sm().muted().w(87);
        if crate::navigation::popup_select!(
            ui,
            ui.select(&mut index, &options_for(&options)).w_fill()
        )
        .changed()
        {
            *rounds = index as u8 + 2;
        }
    });
    let mut value = until.clone().unwrap_or_default();
    ui.text_input(&mut value)
        .w_fill()
        .placeholder("可选 · 上一步输出包含此文本时提前结束");
    *until = (!value.is_empty()).then_some(value);
    ui.text("轮数包含首次执行。未填写提前结束条件时，达到上限后进入下一步。")
        .muted()
        .text_sm()
        .w_fill();
}

pub(super) fn template(preferred: &str, agents: &[String], repeat: bool) -> Workflow {
    let alternative = agents
        .iter()
        .find(|agent| *agent != preferred)
        .map(String::as_str)
        .unwrap_or(preferred);
    let mut workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: if repeat {
            "多轮复核"
        } else {
            "并行分析与汇总"
        }
        .to_owned(),
        revision: 0,
        nodes: Vec::new(),
    };
    if repeat {
        workflow.nodes.push(Node {
            key: "N1".into(),
            next: Some("N2".into()),
            step: Step::Agent {
                agent: preferred.into(),
                prompt: "请根据目标检查并改进上一版方案。首轮先给出完整方案，后续轮次逐项修正。只分析，不修改文件。\n目标：{{input}}\n上一版：{{output}}".into(),
            },
        });
        workflow.nodes.push(Node {
            key: "N2".into(),
            next: Some("N3".into()),
            step: Step::Agent {
                agent: alternative.into(),
                prompt: "对照目标复核方案。保留方案全文并附上遗漏项和修改建议。如果所有要求均满足，请在最后单独写 [验收通过]。\n目标：{{input}}\n方案：{{output}}".into(),
            },
        });
        workflow.nodes.push(Node {
            key: "N3".into(),
            next: Some("N4".into()),
            step: Step::Repeat {
                target: "N1".into(),
                rounds: 3,
                until: Some("[验收通过]".into()),
            },
        });
    } else {
        workflow.nodes.push(Node {
            key: "N1".into(),
            next: Some("N2".into()),
            step: Step::Parallel {
                branches: vec![
                    ParallelBranch {
                        prompt: "根据以下输入给出分阶段方案和可验证的验收标准。\n{{input}}".into(),
                        ..branch(preferred)
                    },
                    ParallelBranch {
                        prompt:
                            "独立检查以下任务的风险、遗漏条件和失败场景。给出解决建议。\n{{input}}"
                                .into(),
                        ..branch(alternative)
                    },
                ],
            },
        });
        workflow.nodes.push(Node {
            key: "N2".into(),
            next: Some("N4".into()),
            step: Step::Agent {
                agent: preferred.into(),
                prompt: "综合两份分析，用 Markdown 写出结论、实施步骤、风险和验收清单。只输出报告，不改动文件。\n目标：{{input}}\n各分支分析：{{output}}".into(),
            },
        });
    }
    workflow.nodes.push(Node {
        key: "N4".into(),
        next: None,
        step: Step::Artifact {
            title: workflow.name.clone(),
            format: Format::Markdown,
        },
    });
    workflow
}
