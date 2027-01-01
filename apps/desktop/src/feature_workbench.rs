use super::*;
use crate::design::panel;
use aster_protocol::{
    ArtifactAction as Doc, FeatureDetailData, FlowAction as Flow, FlowRun, Format, Node, RunStep,
    RunTarget, Step, Workflow, WorkflowPolicy,
};
use cpui::Ui;

#[derive(Clone, Default)]
pub(crate) struct NodeBindingDraft {
    pub(crate) agent: String,
    pub(crate) model: String,
    pub(crate) reasoning_effort: String,
    pub(crate) host: String,
}

impl NodeBindingDraft {
    fn from_step(step: &Step) -> Self {
        match step {
            Step::Agent { agent, .. } => Self {
                agent: agent.clone(),
                ..Self::default()
            },
            Step::BoundAgent {
                agent,
                model,
                reasoning_effort,
                host,
                ..
            } => Self {
                agent: agent.clone(),
                model: model.clone().unwrap_or_default(),
                reasoning_effort: reasoning_effort.clone().unwrap_or_default(),
                host: host.clone().unwrap_or_default(),
            },
            _ => Self::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct FeatureWorkbenchState {
    pub(crate) run: Option<String>,
    pub(crate) runs: Vec<FlowRun>,
    pub(crate) detail: Option<FeatureDetailData>,
    pub(crate) selected_node: Option<String>,
    pub(crate) tab: u8,
    pub(crate) rerun_input: String,
    pub(crate) answer_input: String,
    pub(crate) policies: Vec<WorkflowPolicy>,
    pub(crate) flows: Vec<Workflow>,
    pub(crate) loading: bool,
    pub(crate) message: String,
    pub(crate) initialized: bool,
    pub(crate) detail_requested: Option<String>,
    pub(crate) auto_selected: bool,
    pub(crate) binding: NodeBindingDraft,
    pub(crate) binding_node: Option<String>,
}

pub(crate) fn rerun_action(run: &str, node: &str, input: &str) -> Flow {
    let input = input.trim();
    Flow::Rerun {
        run: run.to_owned(),
        node: node.to_owned(),
        input: (!input.is_empty()).then(|| input.to_owned()),
    }
}

fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn build_bound_workflow(
    flow: &Workflow,
    node_key: &str,
    draft: &NodeBindingDraft,
) -> Option<Workflow> {
    let mut updated = flow.clone();
    let node = updated.nodes.iter_mut().find(|node| node.key == node_key)?;
    let agent = non_empty(&draft.agent);
    let model = non_empty(&draft.model);
    let reasoning_effort = non_empty(&draft.reasoning_effort);
    let host = non_empty(&draft.host);
    match &node.step {
        Step::Agent {
            agent: current,
            prompt,
        } => {
            let next_agent = agent.unwrap_or_else(|| current.clone());
            let prompt = prompt.clone();
            if model.is_some() || reasoning_effort.is_some() || host.is_some() {
                node.step = Step::BoundAgent {
                    agent: next_agent,
                    prompt,
                    model,
                    reasoning_effort,
                    host,
                };
            } else if let Step::Agent { agent: current, .. } = &mut node.step {
                *current = next_agent;
            }
        }
        Step::BoundAgent { .. } => {
            if let Step::BoundAgent {
                agent: current,
                model: current_model,
                reasoning_effort: current_effort,
                host: current_host,
                ..
            } = &mut node.step
            {
                if let Some(agent) = agent {
                    *current = agent;
                }
                *current_model = model;
                *current_effort = reasoning_effort;
                *current_host = host;
            }
        }
        _ => return None,
    }
    Some(updated)
}

fn run_state_label(state: &str) -> &str {
    match state {
        "running" => "运行中",
        "completed" => "已完成",
        "failed" => "失败",
        "approval" => "待审批",
        "question" => "等待回答",
        "ready" => "已就绪",
        "paused" => "已暂停",
        "cancelled" => "已取消",
        "queued" => "排队中",
        other => other,
    }
}

fn step_type_label(step: &Step) -> &'static str {
    match step {
        Step::Agent { .. } => "执行智能体",
        Step::BoundAgent { .. } => "绑定模型执行",
        Step::Parallel { .. } => "并行执行",
        Step::Repeat { .. } => "循环复核",
        Step::Approval { .. } => "人工审批",
        Step::Question { .. } => "向我提问",
        Step::Condition { .. } => "条件判断",
        Step::Artifact { .. } => "保存产物",
    }
}

fn describe_run_step(step: &RunStep) -> String {
    match &step.target {
        Some(RunTarget::Agent { agent, .. }) => format!("执行智能体 · {agent}"),
        Some(RunTarget::Parallel) => "并行执行".into(),
        Some(RunTarget::Branch { index, agent, .. }) => format!("分支 {index} · {agent}"),
        Some(RunTarget::Repeat {
            round,
            rounds,
            target,
        }) => {
            if step.state == "repeated" {
                format!("第 {round}/{rounds} 轮 · 返回 {target}")
            } else {
                format!("第 {round}/{rounds} 轮 · 结束循环")
            }
        }
        Some(RunTarget::Approval) => "人工审批".into(),
        Some(RunTarget::Question) => "向我提问".into(),
        Some(RunTarget::Condition) => "条件判断".into(),
        Some(RunTarget::Artifact { title }) => format!("保存产物 · {title}"),
        None => step.reference.clone().unwrap_or_else(|| "步骤".into()),
    }
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Markdown => "Markdown",
        Format::Text => "纯文本",
        Format::Html => "HTML",
        Format::Sheet => "表格",
        Format::Slides => "幻灯片",
        Format::Canvas => "画布",
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn utc_time(timestamp: i64) -> String {
    let days = timestamp.div_euclid(86_400);
    let seconds = timestamp.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        seconds % 3600 / 60
    )
}

fn workflow_node<'a>(flows: &'a [Workflow], flow_id: &str, node_key: &str) -> Option<&'a Node> {
    flows
        .iter()
        .find(|flow| flow.id == flow_id)
        .and_then(|flow| flow.nodes.iter().find(|node| node.key == node_key))
}

impl Desktop {
    pub(crate) fn open_feature_run(&mut self, run: String) {
        self.feature_workbench.run = Some(run.clone());
        self.feature_workbench.detail = None;
        self.feature_workbench.selected_node = None;
        self.feature_workbench.detail_requested = Some(run.clone());
        self.feature_workbench.loading = true;
        self.feature_workbench.auto_selected = true;
        self.open(Page::Features);
        self.run(Call::Workflow {
            action: Flow::FeatureDetail { run },
        });
    }

    pub(crate) fn feature_workbench_receive(&mut self, reply: &Reply) {
        match reply {
            Reply::Runs(items) => {
                self.feature_workbench.runs = items.clone();
                let auto = self.page == Page::Features
                    && self.feature_workbench.run.is_none()
                    && !self.feature_workbench.auto_selected
                    && !self.feature_workbench.runs.is_empty();
                if auto {
                    self.feature_workbench.auto_selected = true;
                    let run = self.feature_workbench.runs[0].id.clone();
                    self.feature_workbench.run = Some(run.clone());
                    self.feature_workbench.detail_requested = Some(run.clone());
                    self.feature_workbench.loading = true;
                    self.run(Call::Workflow {
                        action: Flow::FeatureDetail { run },
                    });
                }
            }
            Reply::FeatureDetail(data) => {
                let data = (**data).clone();
                let run_id = data.run.id.clone();
                let matches = self
                    .feature_workbench
                    .run
                    .as_deref()
                    .is_none_or(|run| run == run_id);
                if matches {
                    self.feature_workbench.run = Some(run_id);
                    self.feature_workbench.detail_requested = None;
                    self.feature_workbench.loading = false;
                    let selected_valid = self
                        .feature_workbench
                        .selected_node
                        .as_deref()
                        .is_some_and(|node| data.steps.iter().any(|step| step.step.node == node));
                    if !selected_valid {
                        self.feature_workbench.selected_node = data
                            .steps
                            .first()
                            .map(|step| step.step.node.clone())
                            .or_else(|| data.run.node.clone());
                    }
                    self.feature_workbench.detail = Some(data);
                    self.feature_workbench.binding_node = None;
                }
            }
            Reply::WorkflowPolicies(items) => {
                self.feature_workbench.policies = items.clone();
            }
            Reply::Workflows(items) => {
                self.feature_workbench.flows = items.clone();
            }
            Reply::Workflow(workflow) => {
                if let Some(slot) = self
                    .feature_workbench
                    .flows
                    .iter_mut()
                    .find(|item| item.id == workflow.id)
                {
                    *slot = workflow.clone();
                } else {
                    self.feature_workbench.flows.push(workflow.clone());
                }
                self.feature_workbench.binding_node = None;
                self.feature_workbench.message = format!(
                    "已保存工作流 v{}，审批门禁开启时需批准后运行",
                    workflow.revision
                );
                self.run(Call::Workflow {
                    action: Flow::Policies,
                });
            }
            Reply::Run(run) if self.page == Page::Features => {
                let run = run.clone();
                if let Some(slot) = self
                    .feature_workbench
                    .runs
                    .iter_mut()
                    .find(|item| item.id == run.id)
                {
                    *slot = run.clone();
                } else {
                    self.feature_workbench.runs.insert(0, run.clone());
                }
                self.feature_workbench.run = Some(run.id.clone());
                self.feature_workbench.detail = None;
                self.feature_workbench.selected_node = run.node.clone();
                self.feature_workbench.rerun_input.clear();
                self.feature_workbench.answer_input.clear();
                self.feature_workbench.detail_requested = Some(run.id.clone());
                self.feature_workbench.loading = true;
                self.feature_workbench.auto_selected = true;
                self.feature_workbench.message = format!("已切换到新运行 {}", short_id(&run.id));
                self.run(Call::Workflow {
                    action: Flow::FeatureDetail {
                        run: run.id.clone(),
                    },
                });
                self.run(Call::Workflow {
                    action: Flow::Runs { session: None },
                });
            }
            _ => (),
        }
    }

    pub(crate) fn feature_workbench_page(&mut self, ui: &mut Ui<'_>) {
        let can_review = self.view.role.can_review();
        if !self.feature_workbench.initialized {
            self.feature_workbench.initialized = true;
            self.run(Call::Workflow {
                action: Flow::Runs { session: None },
            });
            self.run(Call::Workflow { action: Flow::List });
            self.run(Call::Workflow {
                action: Flow::Policies,
            });
        }
        let pending_detail = self.feature_workbench.run.clone().filter(|run| {
            self.feature_workbench
                .detail
                .as_ref()
                .map(|detail| &detail.run.id)
                != Some(run)
                && self.feature_workbench.detail_requested.as_deref() != Some(run.as_str())
        });
        if let Some(run) = pending_detail {
            self.feature_workbench.detail_requested = Some(run.clone());
            self.feature_workbench.loading = true;
            self.run(Call::Workflow {
                action: Flow::FeatureDetail { run },
            });
        }
        let mut actions: Vec<FeatureAction> = Vec::new();
        {
            let wb = &mut self.feature_workbench;
            let detail = wb.detail.clone();
            let flows = wb.flows.clone();
            ui.column().fill().gap(0).children(|ui| {
                ui.column().w_fill().px(20).py(12).gap(8).children(|ui| {
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        ui.column().gap(3).w_fill().children(|ui| {
                            ui.text("需求").font_bold().text_size(23);
                            ui.text("按运行与步骤查看任务说明、待处理、交付物与节点绑定，可从指定节点带输入重跑")
                                .muted()
                                .text_sm()
                                .w_fill()
                                .line_height(18);
                        });
                        if !wb.runs.is_empty() {
                            let options: Vec<(String, String)> = wb
                                .runs
                                .iter()
                                .map(|run| {
                                    (
                                        run.id.clone(),
                                        format!(
                                            "{} · {} · {}",
                                            run.name,
                                            run_state_label(&run.state),
                                            short_id(&run.id)
                                        ),
                                    )
                                })
                                .collect();
                            let mut selected = wb
                                .run
                                .clone()
                                .filter(|run| options.iter().any(|(id, _)| id == run))
                                .unwrap_or_else(|| options[0].0.clone());
                            if crate::navigation::popup_select!(
                                ui,
                                ui.select(&mut selected, &options).w(280)
                            )
                            .changed()
                            {
                                wb.run = Some(selected.clone());
                                wb.auto_selected = true;
                                wb.detail = None;
                                wb.detail_requested = Some(selected.clone());
                                wb.loading = true;
                                wb.binding_node = None;
                                actions.push(FeatureAction::Call(Call::Workflow {
                                    action: Flow::FeatureDetail { run: selected },
                                }));
                            }
                        }
                        if ui.button("刷新").small().outline().icon(I::Refresh).clicked() {
                            actions.push(FeatureAction::Call(Call::Workflow {
                                action: Flow::Runs { session: None },
                            }));
                            actions.push(FeatureAction::Call(Call::Workflow {
                                action: Flow::List,
                            }));
                            actions.push(FeatureAction::Call(Call::Workflow {
                                action: Flow::Policies,
                            }));
                            if let Some(run) = wb.run.clone() {
                                wb.detail_requested = Some(run.clone());
                                wb.loading = true;
                                actions.push(FeatureAction::Call(Call::Workflow {
                                    action: Flow::FeatureDetail { run },
                                }));
                            }
                        }
                    });
                });
                if !wb.message.is_empty() {
                    ui.column().w_fill().px(20).children(|ui| {
                        ui.text(&wb.message).text_sm().muted().w_fill();
                    });
                }
                let Some(detail) = detail else {
                    ui.scroll().w_fill().fill().px(20).py(12).children(|ui| {
                        if wb.loading {
                            ui.text("正在读取运行与步骤…").muted();
                        } else {
                            panel(ui, |ui| {
                                ui.text("暂无工作流运行记录，可先运行一个工作流或创建需求任务")
                                    .font_semibold()
                                    .w_fill();
                                ui.text("运行工作流后，这里会显示步骤、待处理、交付物与节点绑定。")
                                    .muted()
                                    .text_sm()
                                    .w_fill();
                                ui.row().w_fill().gap(8).children(|ui| {
                                    if ui.button("新建工作流").primary().clicked() {
                                        actions.push(FeatureAction::OpenStudio(
                                            crate::studio::Destination::Workflows,
                                        ));
                                    }
                                    if ui.button("从模板创建并运行").outline().clicked() {
                                        actions.push(FeatureAction::OpenStudio(
                                            crate::studio::Destination::Workflows,
                                        ));
                                    }
                                });
                            });
                        }
                    });
                    return;
                };
                {
                    let selected_node = wb
                        .selected_node
                        .clone()
                        .or_else(|| detail.steps.first().map(|step| step.step.node.clone()))
                        .or_else(|| detail.run.node.clone())
                        .unwrap_or_default();
                    if wb.selected_node.as_deref() != Some(selected_node.as_str())
                        && !selected_node.is_empty()
                    {
                        wb.selected_node = Some(selected_node.clone());
                    }
                    if wb.binding_node.as_deref() != Some(selected_node.as_str()) {
                        if let Some(node) = workflow_node(&flows, &detail.run.flow, &selected_node)
                        {
                            wb.binding = NodeBindingDraft::from_step(&node.step);
                            wb.binding_node = Some(selected_node.clone());
                        } else if !flows.is_empty() {
                            wb.binding = NodeBindingDraft::default();
                            wb.binding_node = Some(selected_node.clone());
                        }
                    }
                    ui.scroll().w_fill().fill().px(20).py(10).children(|ui| {
                        ui.column().w_fill().gap(12).children(|ui| {
                            task_card(ui, &detail, &mut actions);
                            let wide = ui.available_width() >= 780.;
                            if wide {
                                ui.row().w_fill().gap(12).items_start().children(|ui| {
                                    ui.column().w(280).gap(8).children(|ui| {
                                        step_list(
                                            ui,
                                            &detail,
                                            &mut wb.selected_node,
                                            &mut wb.tab,
                                        );
                                    });
                                    ui.column().w_fill().gap(10).children(|ui| {
                                        detail_tabs(
                                            ui,
                                            wb,
                                            &detail,
                                            &flows,
                                            &selected_node,
                                            &mut actions,
                                            can_review,
                                        );
                                    });
                                });
                            } else {
                                ui.column().w_fill().gap(10).children(|ui| {
                                    step_list(ui, &detail, &mut wb.selected_node, &mut wb.tab);
                                    detail_tabs(
                                        ui,
                                        wb,
                                        &detail,
                                        &flows,
                                        &selected_node,
                                        &mut actions,
                                        can_review,
                                    );
                                });
                            }
                        });
                    });
                    let surface = ui.theme().surface;
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(8)
                        .px(20)
                        .py(10)
                        .bg(surface)
                        .children(|ui| {
                            ui.text_input(&mut wb.rerun_input)
                                .w_fill()
                                .placeholder("给所选节点的新指令（留空沿用原输入）…");
                            if ui
                                .button("带输入重跑")
                                .primary()
                                .disabled(selected_node.is_empty())
                                .clicked()
                            {
                                let action =
                                    rerun_action(&detail.run.id, &selected_node, &wb.rerun_input);
                                actions.push(FeatureAction::Call(Call::Workflow {
                                    action,
                                }));
                            }
                        });
                }
            });
        }
        for action in actions {
            match action {
                FeatureAction::Call(call) => self.run(call),
                FeatureAction::OpenStudio(destination) => self.open_studio(destination),
                FeatureAction::Select(session) => self.select(session),
                FeatureAction::OpenArtifact(id) => {
                    self.open_studio(crate::studio::Destination::Documents);
                    self.run(Call::Artifact {
                        action: Doc::Read { id, version: None },
                    });
                }
            }
        }
    }
}

#[allow(clippy::large_enum_variant)]
enum FeatureAction {
    Call(Call),
    OpenStudio(crate::studio::Destination),
    Select(String),
    OpenArtifact(String),
}

fn task_card(ui: &mut Ui<'_>, detail: &FeatureDetailData, actions: &mut Vec<FeatureAction>) {
    let run = &detail.run;
    panel(ui, |ui| {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(&run.name)
                .font_semibold()
                .text_size(17)
                .w_fill()
                .line_clamp(1);
            crate::design::state(ui, &run.state);
            let muted = ui.theme().muted_foreground;
            crate::design::badge(ui, &short_id(&run.id), muted);
        });
        crate::design::label(ui, "输入说明");
        if detail.input.trim().is_empty() {
            ui.text("（无输入说明）").muted().text_sm();
        } else {
            crate::content::Document::parse(&detail.input).show(ui);
        }
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(format!(
                "节点 {}  ·  更新 {}",
                run.node.as_deref().unwrap_or("结束"),
                utc_time(run.updated)
            ))
            .muted()
            .text_sm()
            .w_fill();
            if ui.button("打开源会话").small().outline().clicked() {
                actions.push(FeatureAction::Select(run.session.clone()));
            }
            if ui.button("在编辑器查看工作流").small().outline().clicked() {
                actions.push(FeatureAction::OpenStudio(
                    crate::studio::Destination::Workflows,
                ));
            }
        });
    });
}

fn step_list(
    ui: &mut Ui<'_>,
    detail: &FeatureDetailData,
    selected_node: &mut Option<String>,
    tab: &mut u8,
) {
    panel(ui, |ui| {
        crate::design::label(ui, "步骤");
        if detail.steps.is_empty() {
            ui.text("暂无步骤记录").muted().text_sm();
        }
        for (index, step) in detail.steps.iter().enumerate() {
            ui.key(("feature-step", index), |ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let selected = selected_node.as_deref() == Some(step.step.node.as_str());
                    let clicked = if selected {
                        ui.button(&step.step.node).small().primary().clicked()
                    } else {
                        ui.button(&step.step.node).small().outline().clicked()
                    };
                    if clicked {
                        *selected_node = Some(step.step.node.clone());
                        *tab = 0;
                    }
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(describe_run_step(&step.step))
                            .text_sm()
                            .w_fill()
                            .line_clamp(2);
                        let state = step
                            .task_state
                            .as_deref()
                            .unwrap_or(step.step.state.as_str());
                        crate::design::state(ui, state);
                    });
                });
            });
        }
    });
}

fn detail_tabs(
    ui: &mut Ui<'_>,
    wb: &mut FeatureWorkbenchState,
    detail: &FeatureDetailData,
    flows: &[Workflow],
    selected_node: &str,
    actions: &mut Vec<FeatureAction>,
    can_review: bool,
) {
    let pending_count = detail.pending_approvals.len();
    let artifact_count = detail.artifacts.len();
    let accent = ui.theme().accent;
    ui.row().w_fill().items_center().gap(6).children(|ui| {
        let tabs = [
            (0u8, "步骤详情"),
            (1u8, "待处理"),
            (2u8, "交付物"),
            (3u8, "节点绑定"),
        ];
        for (index, label_text) in tabs {
            let selected = wb.tab == index;
            let clicked = if selected {
                ui.button(label_text).small().primary().clicked()
            } else {
                ui.button(label_text).small().outline().clicked()
            };
            if clicked {
                wb.tab = index;
            }
            if index == 1 {
                crate::design::badge(ui, &pending_count.to_string(), accent);
            } else if index == 2 {
                crate::design::badge(ui, &artifact_count.to_string(), accent);
            }
        }
    });
    match wb.tab {
        1 => pending_tab(ui, wb, detail, actions, can_review),
        2 => artifacts_tab(ui, detail, actions),
        3 => binding_tab(ui, wb, detail, flows, selected_node, actions),
        _ => step_detail_tab(ui, detail, flows, selected_node, actions),
    }
}

fn step_detail_tab(
    ui: &mut Ui<'_>,
    detail: &FeatureDetailData,
    flows: &[Workflow],
    selected_node: &str,
    actions: &mut Vec<FeatureAction>,
) {
    let step = detail
        .steps
        .iter()
        .find(|step| step.step.node == selected_node)
        .or_else(|| detail.steps.first());
    let Some(step) = step else {
        panel(ui, |ui| {
            ui.text("请选择左侧步骤查看详情。").muted();
        });
        return;
    };
    let node = workflow_node(flows, &detail.run.flow, &step.step.node);
    let (actor, model) = match node.map(|node| &node.step) {
        Some(Step::Agent { agent, .. }) => (agent.clone(), "工作流默认".to_owned()),
        Some(Step::BoundAgent {
            agent,
            model,
            reasoning_effort,
            ..
        }) => (
            agent.clone(),
            match (model, reasoning_effort) {
                (Some(model), Some(effort)) => format!("{model} · {effort}"),
                (Some(model), None) => model.clone(),
                _ => "工作流默认".to_owned(),
            },
        ),
        Some(step) => ("—".to_owned(), step_type_label(step).to_owned()),
        None => ("—".to_owned(), "工作流默认".to_owned()),
    };
    panel(ui, |ui| {
        crate::design::label(ui, "步骤详情");
        let columns = if ui.available_width() > 520. { 2 } else { 1 };
        let state = step
            .task_state
            .as_deref()
            .unwrap_or(step.step.state.as_str());
        ui.grid_cols(columns).gap(8).w_fill().children(|ui| {
            meta_card(ui, "节点", &step.step.node);
            meta_card(
                ui,
                "状态",
                &format!("{} · {}", run_state_label(state), state),
            );
            meta_card(ui, "执行者", &actor);
            meta_card(ui, "模型", &model);
            meta_card(ui, "时间", &utc_time(step.step.created));
        });
        if let Some(prompt) = step
            .prompt
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            crate::design::label(ui, "指令");
            ui.text(prompt)
                .selectable()
                .text_sm()
                .w_fill()
                .line_height(20);
        }
        crate::design::label(ui, "关联任务输出");
        if let Some(output) = step
            .output
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            crate::content::Document::parse(output).show(ui);
        } else {
            ui.text("尚未产出输出").muted().text_sm();
        }
        let session = match &step.step.target {
            Some(RunTarget::Agent {
                session: Some(session),
                ..
            }) => Some(session.clone()),
            Some(RunTarget::Branch { session, .. }) => Some(session.clone()),
            _ => None,
        };
        if let Some(session) = session
            && ui.button("打开步骤会话").small().outline().clicked()
        {
            actions.push(FeatureAction::Select(session));
        }
        if let Some(error) = detail.run.error.as_deref().filter(|text| !text.is_empty()) {
            let danger = ui.theme().danger;
            ui.text(error).text_color(danger).w_fill();
        }
    });
}

fn meta_card(ui: &mut Ui<'_>, label_text: &str, value: &str) {
    let muted = ui.theme().muted;
    ui.column()
        .w_fill()
        .gap(2)
        .bg(muted)
        .rounded(8)
        .px(9)
        .py(6)
        .children(|ui| {
            crate::design::label(ui, label_text);
            ui.text(value).text_sm().w_fill().line_clamp(2);
        });
}

fn pending_tab(
    ui: &mut Ui<'_>,
    wb: &mut FeatureWorkbenchState,
    detail: &FeatureDetailData,
    actions: &mut Vec<FeatureAction>,
    can_review: bool,
) {
    panel(ui, |ui| {
        crate::design::label(ui, "待处理");
        if detail.pending_approvals.is_empty()
            && detail.run.state != "question"
            && detail.run.question.is_none()
        {
            let success = ui.theme().success;
            ui.text("当前一切运行正常，无待处理项")
                .text_color(success)
                .w_fill();
        }
        let muted = ui.theme().muted;
        for approval in &detail.pending_approvals {
            ui.key(&approval.id, |ui| {
                ui.column()
                    .w_fill()
                    .gap(6)
                    .bg(muted)
                    .rounded(8)
                    .p(9)
                    .children(|ui| {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text(&approval.kind)
                                .font_semibold()
                                .w_fill()
                                .line_clamp(1);
                            crate::design::state(ui, &approval.state);
                        });
                        let summary = crate::content::review(approval);
                        ui.text(summary).muted().text_sm().w_fill().line_clamp(4);
                        if approval.state == "pending" {
                            if !can_review {
                                ui.text("需审核员及以上角色处理审批")
                                    .muted()
                                    .text_sm()
                                    .w_fill();
                                return;
                            }
                            ui.row().w_fill().gap(8).children(|ui| {
                                if ui.button("批准").small().primary().clicked() {
                                    actions.push(FeatureAction::Call(Call::Decide {
                                        id: approval.id.clone(),
                                        allow: true,
                                    }));
                                    actions.push(FeatureAction::Call(Call::Workflow {
                                        action: Flow::FeatureDetail {
                                            run: detail.run.id.clone(),
                                        },
                                    }));
                                    actions.push(FeatureAction::Call(Call::Approvals {
                                        session: detail.run.session.clone(),
                                    }));
                                }
                                if ui.button("拒绝").small().outline().clicked() {
                                    actions.push(FeatureAction::Call(Call::Decide {
                                        id: approval.id.clone(),
                                        allow: false,
                                    }));
                                    actions.push(FeatureAction::Call(Call::Workflow {
                                        action: Flow::FeatureDetail {
                                            run: detail.run.id.clone(),
                                        },
                                    }));
                                    actions.push(FeatureAction::Call(Call::Approvals {
                                        session: detail.run.session.clone(),
                                    }));
                                }
                            });
                        }
                    });
            });
        }
        if detail.run.state == "question" || detail.run.question.is_some() {
            if let Some(question) = detail.run.question.as_deref() {
                ui.text(question).font_semibold().w_fill();
            }
            ui.textarea(&mut wb.answer_input)
                .multiline(2)
                .w_fill()
                .placeholder("回复后进入下一步");
            if ui
                .button("提交回答")
                .primary()
                .disabled(wb.answer_input.trim().is_empty())
                .clicked()
            {
                let run = detail.run.id.clone();
                let node = detail
                    .run
                    .node
                    .clone()
                    .or_else(|| wb.selected_node.clone())
                    .unwrap_or_default();
                let text = wb.answer_input.trim().to_owned();
                let action = match detail.run.question_step.or_else(|| {
                    detail
                        .steps
                        .iter()
                        .find(|step| step.step.node == node)
                        .map(|step| step.step.seq)
                }) {
                    Some(step) => Flow::AnswerStep {
                        run,
                        node,
                        step,
                        text,
                    },
                    None => Flow::Answer { run, node, text },
                };
                actions.push(FeatureAction::Call(Call::Workflow { action }));
                actions.push(FeatureAction::Call(Call::Workflow {
                    action: Flow::FeatureDetail {
                        run: detail.run.id.clone(),
                    },
                }));
                wb.answer_input.clear();
            }
        }
    });
}

fn artifacts_tab(ui: &mut Ui<'_>, detail: &FeatureDetailData, actions: &mut Vec<FeatureAction>) {
    panel(ui, |ui| {
        crate::design::label(ui, "交付物");
        if detail.artifacts.is_empty() {
            ui.text("暂未产出交付物").muted().text_sm();
        }
        let muted = ui.theme().muted;
        for artifact in &detail.artifacts {
            ui.key(&artifact.id, |ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(8)
                    .bg(muted)
                    .rounded(8)
                    .p(8)
                    .children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(&artifact.title)
                                .font_medium()
                                .w_fill()
                                .line_clamp(1);
                            ui.text(format!(
                                "{} · v{} · {}",
                                format_name(artifact.format),
                                artifact.version,
                                short_id(&artifact.id)
                            ))
                            .muted()
                            .text_sm()
                            .w_fill();
                        });
                        if ui.button("打开").small().outline().clicked() {
                            actions.push(FeatureAction::OpenArtifact(artifact.id.clone()));
                        }
                    });
            });
        }
    });
}

fn binding_tab(
    ui: &mut Ui<'_>,
    wb: &mut FeatureWorkbenchState,
    detail: &FeatureDetailData,
    flows: &[Workflow],
    selected_node: &str,
    actions: &mut Vec<FeatureAction>,
) {
    let flow = flows.iter().find(|flow| flow.id == detail.run.flow);
    let node = workflow_node(flows, &detail.run.flow, selected_node);
    panel(ui, |ui| {
        crate::design::label(ui, "节点绑定");
        if selected_node.is_empty() {
            ui.text("请先在左侧选择节点。").muted();
            return;
        }
        let Some(node) = node else {
            ui.text("尚未加载源工作流定义，请点击刷新。").muted();
            if ui.button("加载工作流定义").small().outline().clicked() {
                actions.push(FeatureAction::Call(Call::Workflow { action: Flow::List }));
            }
            return;
        };
        ui.text(format!("{} · {}", node.key, step_type_label(&node.step)))
            .font_semibold()
            .w_fill();
        if !matches!(node.step, Step::Agent { .. } | Step::BoundAgent { .. }) {
            ui.text("该节点类型不支持模型绑定。").muted().text_sm();
            return;
        }
        ui.text("未填模型则沿用 Agent 默认模型")
            .muted()
            .text_sm()
            .w_fill();
        binding_input(ui, "执行者 Agent", &mut wb.binding.agent, "Agent 名称");
        binding_input(ui, "模型", &mut wb.binding.model, "留空沿用默认模型");
        binding_input(
            ui,
            "推理强度",
            &mut wb.binding.reasoning_effort,
            "low / medium / high",
        );
        binding_input(ui, "固定主机", &mut wb.binding.host, "本机或指定主机名");
        let approval_required = wb
            .policies
            .iter()
            .find(|policy| policy.id == detail.run.flow)
            .is_some_and(|policy| policy.required);
        if approval_required {
            ui.text("保存为新版本后，审批门禁已开启，需先批准新版本才能运行。")
                .muted()
                .text_sm()
                .w_fill();
        } else {
            ui.text("保存为新版本后即可运行。")
                .muted()
                .text_sm()
                .w_fill();
        }
        if ui.button("保存为新版本并应用绑定").primary().clicked() {
            if let Some(flow) = flow
                && let Some(workflow) = build_bound_workflow(flow, selected_node, &wb.binding)
            {
                actions.push(FeatureAction::Call(Call::Workflow {
                    action: Flow::Save { workflow },
                }));
            } else {
                wb.message = "当前节点不支持模型绑定。".into();
            }
        }
    });
}

fn binding_input(ui: &mut Ui<'_>, label_text: &str, value: &mut String, placeholder: &str) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(label_text).text_sm().muted().w(96);
        ui.text_input(value).w_fill().placeholder(placeholder);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Approval, Artifact, FeatureStepInfo};
    use cpui_test::{Harness, Role, Setup};
    use tokio::sync::mpsc;

    fn run(id: &str) -> FlowRun {
        FlowRun {
            id: id.into(),
            session: "s1".into(),
            flow: "f1".into(),
            name: "需求流程".into(),
            node: Some("N1".into()),
            state: "running".into(),
            paused: false,
            task: None,
            approval: None,
            question: None,
            question_step: None,
            output: String::new(),
            error: None,
            updated: 1_700_000_000,
        }
    }

    fn step_info(seq: i64, node: &str, prompt: &str, output: &str) -> FeatureStepInfo {
        FeatureStepInfo {
            step: RunStep {
                seq,
                node: node.into(),
                state: "completed".into(),
                reference: Some("ref".into()),
                created: 1_700_000_000 + seq,
                target: Some(RunTarget::Agent {
                    agent: "cli".into(),
                    session: Some(format!("s-{node}")),
                }),
            },
            prompt: Some(prompt.into()),
            output: Some(output.into()),
            task_state: Some("completed".into()),
        }
    }

    fn detail_with(pending: Vec<Approval>, artifacts: Vec<Artifact>) -> FeatureDetailData {
        FeatureDetailData {
            run: run("run-1"),
            input: "实现需求".into(),
            steps: vec![
                step_info(1, "N1", "先分析", "分析完成"),
                step_info(2, "N2", "再实现", "实现完成"),
            ],
            artifacts,
            pending_approvals: pending,
        }
    }

    fn workflow() -> Workflow {
        Workflow {
            id: "f1".into(),
            name: "需求流程".into(),
            revision: 1,
            nodes: vec![
                Node {
                    key: "N1".into(),
                    next: Some("N2".into()),
                    step: Step::Agent {
                        agent: "cli".into(),
                        prompt: "先分析".into(),
                    },
                },
                Node {
                    key: "N2".into(),
                    next: None,
                    step: Step::BoundAgent {
                        agent: "cli".into(),
                        prompt: "再实现".into(),
                        model: Some("m1".into()),
                        reasoning_effort: Some("high".into()),
                        host: None,
                    },
                },
            ],
        }
    }

    fn app(detail: FeatureDetailData) -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(64);
        app.actions = sender;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        let session = Session {
            id: "s1".into(),
            title: "需求会话".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        app.page = Page::Features;
        app.feature_workbench.initialized = true;
        app.feature_workbench.run = Some(detail.run.id.clone());
        app.feature_workbench.runs = vec![detail.run.clone()];
        app.feature_workbench.detail = Some(detail);
        app.feature_workbench.flows = vec![workflow()];
        (app, receiver)
    }

    #[test]
    fn feature_page_renders_tabs_and_empty_pending_state() {
        let (app, _actions) = app(detail_with(vec![], vec![]));
        let mut window = Harness::with(Setup::new().size(1200, 820), app);
        window.frame();
        for label in ["步骤详情", "待处理", "交付物", "节点绑定"] {
            assert!(
                window.find(Role::Button, label).is_some(),
                "missing tab {label}"
            );
        }
        window.click(Role::Button, "待处理");
        window.frame();
        assert!(
            window
                .find(Role::Label, "当前一切运行正常，无待处理项")
                .is_some()
        );
        window.click(Role::Button, "交付物");
        window.frame();
        assert!(window.find(Role::Label, "暂未产出交付物").is_some());
        window.click(Role::Button, "节点绑定");
        window.frame();
        assert!(
            window
                .find(Role::Label, "未填模型则沿用 Agent 默认模型")
                .is_some()
        );
        window.click(Role::Button, "步骤详情");
        window.frame();
        assert!(window.find(Role::Label, "关联任务输出").is_some());
    }

    #[test]
    fn selecting_step_updates_selected_node() {
        let (app, _actions) = app(detail_with(vec![], vec![]));
        let mut window = Harness::with(Setup::new().size(1200, 820), app);
        window.frame();
        window.click(Role::Button, "N2");
        window.frame();
        assert_eq!(
            window.app.feature_workbench.selected_node.as_deref(),
            Some("N2")
        );
    }

    #[test]
    fn pending_approval_buttons_send_decide_and_refresh() {
        let approval = Approval {
            id: "a1".into(),
            session: "s1".into(),
            kind: "workflow".into(),
            details: "{\"message\":\"请批准\"}".into(),
            state: "pending".into(),
            decision: None,
        };
        let (app, mut actions) = app(detail_with(vec![approval], vec![]));
        let mut window = Harness::with(Setup::new().size(1200, 820), app);
        window.frame();
        window.click(Role::Button, "待处理");
        window.frame();
        assert!(window.find(Role::Button, "批准").is_some());
        assert!(window.find(Role::Button, "拒绝").is_some());
        while actions.try_recv().is_ok() {}
        window.click(Role::Button, "批准");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: true })) if id == "a1"
        ));
    }

    #[test]
    fn rerun_action_uses_trimmed_optional_input() {
        assert!(matches!(
            rerun_action("run-1", "N2", "   "),
            Flow::Rerun { run, node, input: None } if run == "run-1" && node == "N2"
        ));
        assert!(matches!(
            rerun_action("run-1", "N2", "  新指令  "),
            Flow::Rerun { run, node, input: Some(input) }
                if run == "run-1" && node == "N2" && input == "新指令"
        ));
    }

    #[test]
    fn binding_builds_bound_agent_from_agent_node_and_updates_existing() {
        let flow = workflow();
        let draft = NodeBindingDraft {
            agent: "cli".into(),
            model: "m2".into(),
            reasoning_effort: "medium".into(),
            host: "host-a".into(),
        };
        let updated = build_bound_workflow(&flow, "N1", &draft).unwrap();
        assert!(matches!(
            &updated.nodes[0].step,
            Step::BoundAgent { model, reasoning_effort, host, .. }
                if model.as_deref() == Some("m2")
                    && reasoning_effort.as_deref() == Some("medium")
                    && host.as_deref() == Some("host-a")
        ));
        let cleared = NodeBindingDraft::default();
        let updated = build_bound_workflow(&flow, "N2", &cleared).unwrap();
        assert!(matches!(
            &updated.nodes[1].step,
            Step::BoundAgent {
                model: None,
                reasoning_effort: None,
                host: None,
                ..
            }
        ));
    }

    #[test]
    fn receive_new_run_switches_selection_and_clears_rerun_input() {
        let (mut app, _actions) = app(detail_with(vec![], vec![]));
        app.feature_workbench.rerun_input = "old".into();
        let new_run = run("run-2");
        app.feature_workbench_receive(&Reply::Run(new_run.clone()));
        assert_eq!(app.feature_workbench.run.as_deref(), Some("run-2"));
        assert!(app.feature_workbench.rerun_input.is_empty());
        assert!(
            app.feature_workbench
                .runs
                .iter()
                .any(|item| item.id == "run-2")
        );
    }

    #[test]
    fn open_feature_run_presets_run_and_opens_page() {
        let (mut app, _actions) = app(detail_with(vec![], vec![]));
        app.page = Page::Thread;
        app.open_feature_run("run-9".into());
        assert_eq!(app.page, Page::Features);
        assert_eq!(app.feature_workbench.run.as_deref(), Some("run-9"));
    }

    #[test]
    fn operator_role_cannot_see_approval_decision_buttons() {
        let approval = Approval {
            id: "a-op".into(),
            session: "s1".into(),
            kind: "workflow".into(),
            details: "{\"message\":\"审批\"}".into(),
            state: "pending".into(),
            decision: None,
        };
        let (mut app, _actions) = app(detail_with(vec![approval], vec![]));
        app.view.role = aster_protocol::Role::Operator;
        let mut window = Harness::with(Setup::new().size(1200, 820), app);
        window.frame();
        window.click(Role::Button, "待处理");
        window.frame();
        assert!(window.find(Role::Button, "批准").is_none());
        assert!(window.find(Role::Button, "拒绝").is_none());
        assert!(
            window
                .find(Role::Label, "需审核员及以上角色处理审批")
                .is_some()
        );
    }
}
