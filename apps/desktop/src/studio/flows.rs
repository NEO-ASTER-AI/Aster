use super::*;
use aster_protocol::{Node, Step};
use cpui::{Font, Rect, Sizing};
mod graph;

#[derive(Default)]
pub(super) struct Designer {
    list: Vec<Workflow>,
    editor: Option<Editor>,
    input: String,
    selected: String,
    reveal: Option<String>,
    history: Vec<FlowRun>,
    detail: Option<(FlowRun, Vec<RunStep>)>,
    output: Option<crate::content::Document>,
    answer: String,
    inspecting: Option<String>,
    removing: Option<Workflow>,
    filter: String,
    pending: Option<Flow>,
}

impl Designer {
    pub(super) fn catalog(&self) -> Vec<(String, String)> {
        self.list
            .iter()
            .map(|w| (w.id.clone(), w.name.clone()))
            .collect()
    }

    pub(super) fn reveal(&mut self, id: &str) -> bool {
        if !self.list.iter().any(|workflow| workflow.id == id) {
            return false;
        }
        self.selected = id.to_owned();
        self.reveal = Some(id.to_owned());
        true
    }

    #[cfg(test)]
    pub(super) fn selected(&self) -> &str {
        &self.selected
    }
}

struct Editor {
    workflow: Workflow,
    focus: usize,
    kind: usize,
    layout: graph::Layout,
    undo: Vec<Workflow>,
    redo: Vec<Workflow>,
}

const STEPS: [&str; 5] = ["Agent 执行", "人工审批", "向我提问", "条件判断", "保存产物"];
fn kind(step: &Step) -> usize {
    match step {
        Step::Agent { .. } => 0,
        Step::Approval { .. } => 1,
        Step::Question { .. } => 2,
        Step::Condition { .. } => 3,
        Step::Artifact { .. } => 4,
    }
}
fn symbol(step: &Step) -> I {
    match step {
        Step::Agent { .. } => I::Cpu,
        Step::Approval { .. } => I::Shield,
        Step::Question { .. } => I::Inbox,
        Step::Condition { .. } => I::GitBranch,
        Step::Artifact { .. } => I::FileText,
    }
}
fn new_step(index: usize, agent: &str) -> Step {
    match index {
        0 => Step::Agent {
            agent: agent.into(),
            prompt: "{{output}}".into(),
        },
        1 => Step::Approval {
            message: "请检查上一步的输出，确认后继续。".into(),
            on_deny: None,
        },
        2 => Step::Question {
            question: "下一步应该使用哪些信息？".into(),
        },
        3 => Step::Condition {
            contains: String::new(),
            otherwise: String::new(),
        },
        _ => Step::Artifact {
            title: "交付文档".into(),
            format: Format::Markdown,
        },
    }
}
impl Editor {
    fn new(agent: &str, template: bool) -> Self {
        let mut value = Self {
            workflow: Workflow {
                id: Uuid::new_v4().to_string(),
                name: if template {
                    "评审与归档".into()
                } else {
                    String::new()
                },
                revision: 0,
                nodes: vec![],
            },
            focus: 0,
            kind: 0,
            layout: graph::Layout::default(),
            undo: Vec::new(),
            redo: Vec::new(),
        };
        value.add(agent);
        if template {
            if let Step::Agent { prompt, .. } = &mut value.workflow.nodes[0].step {
                *prompt = "请评审当前项目并用 Markdown 汇总结果。补充要求\n{{input}}".into();
            }
            value.kind = 1;
            value.add(agent);
            value.kind = 4;
            value.add(agent);
            value.focus = 0;
        }
        value
    }

    fn new_orchestration(agent: &str, agents: &[String]) -> Self {
        Self {
            workflow: sequential_orchestration(agent, agents),
            focus: 0,
            kind: 0,
            layout: graph::Layout::default(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
    fn remember(&mut self, before: Workflow) {
        if before != self.workflow {
            self.undo.push(before);
            if self.undo.len() > 40 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }
    fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.workflow, previous));
        self.focus = self.focus.min(self.workflow.nodes.len().saturating_sub(1));
        self.layout.fit_requested = true;
        true
    }
    fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.workflow, next));
        self.focus = self.focus.min(self.workflow.nodes.len().saturating_sub(1));
        self.layout.fit_requested = true;
        true
    }
    fn add(&mut self, agent: &str) {
        let nodes = &mut self.workflow.nodes;
        let key = (1..)
            .map(|i| format!("N{i}"))
            .find(|key| nodes.iter().all(|n| &n.key != key))
            .unwrap();
        let next = nodes
            .get_mut(self.focus)
            .and_then(|at| at.next.replace(key.clone()));
        let pos = (self.focus + 1).min(nodes.len());
        nodes.insert(
            pos,
            Node {
                key,
                next,
                step: new_step(self.kind, agent),
            },
        );
        self.focus = pos;
    }
    fn remove(&mut self) {
        let node = self.workflow.nodes.remove(self.focus);
        for other in &mut self.workflow.nodes {
            if other.next.as_ref() == Some(&node.key) {
                other.next = node.next.clone()
            }
            match &mut other.step {
                Step::Condition { otherwise, .. } if otherwise == &node.key => {
                    *otherwise = node.next.clone().unwrap_or_default()
                }
                Step::Approval { on_deny, .. } if on_deny.as_ref() == Some(&node.key) => {
                    *on_deny = node.next.clone()
                }
                _ => (),
            }
        }
        self.focus = self.focus.saturating_sub(1);
        self.layout.fit_requested = true;
    }
    fn duplicate(&mut self) {
        let at = self.focus.min(self.workflow.nodes.len().saturating_sub(1));
        let original = self.workflow.nodes[at].clone();
        let key = (1..)
            .map(|i| format!("N{i}"))
            .find(|key| self.workflow.nodes.iter().all(|node| &node.key != key))
            .unwrap();
        let mut copy = original.clone();
        copy.key = key.clone();
        self.workflow.nodes[at].next = Some(key.clone());
        let index = at + 1;
        self.workflow.nodes.insert(index, copy);
        self.focus = index;
        self.layout.fit_requested = true;
    }
    fn insert_control(&mut self, ui: &mut Ui<'_>, agent: &str) {
        let _ = crate::navigation::popup_select!(
            ui,
            ui.select(&mut self.kind, &options_for(&STEPS)).w(120)
        );
        if ui
            .button("插入节点")
            .icon(I::Plus)
            .outline()
            .disabled(self.workflow.nodes.len() >= 64)
            .clicked()
        {
            self.add(agent);
        }
    }
    fn show(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) -> bool {
        let before = self.workflow.clone();
        let mut history_action = false;
        let mut close = false;
        let agent = view
            .active
            .as_ref()
            .map(|s| s.agent.as_str())
            .or_else(|| view.agents.first().map(String::as_str))
            .unwrap_or_default();
        ui.row().w_fill().items_center().gap(9).children(|ui| {
            if icon(ui, "返回工作流列表", I::ArrowLeft) {
                close = true
            }
            ui.text_input(&mut self.workflow.name)
                .placeholder("工作流名称")
                .w_fill();
            if self.workflow.revision > 0 {
                let accent = ui.theme().accent;
                badge(ui, &format!("v{}", self.workflow.revision), accent);
            }
            if icon(ui, "导出 JSON 到剪贴板", I::Copy)
                && let Ok(text) = serde_json::to_string_pretty(&self.workflow)
            {
                ui.copy_text(text)
            }
            if ui
                .button("撤销")
                .small()
                .outline()
                .disabled(self.undo.is_empty())
                .clicked()
            {
                history_action = self.undo();
            }
            if ui
                .button("重做")
                .small()
                .outline()
                .disabled(self.redo.is_empty())
                .clicked()
            {
                history_action = self.redo();
            }
            if ui
                .button("保存工作流")
                .primary()
                .disabled(!view.role.can_review())
                .clicked()
            {
                match aster_workflow::validate(&self.workflow, &view.agents) {
                    Ok(()) => changes.call(flow(Flow::Save {
                        workflow: self.workflow.clone(),
                    })),
                    Err(e) => changes.error = Some(format!("请检查节点名称、内容和连线  ·  {e}")),
                }
            }
        });
        panel(ui, |ui| {
            let node_labels: Vec<String> = self
                .workflow
                .nodes
                .iter()
                .map(|node| format!("{} · {}", node.key, STEPS[kind(&node.step)]))
                .collect();
            let node_options: Vec<&str> = node_labels.iter().map(String::as_str).collect();
            let compact = ui.available_width() < 710.;
            let controls = |ui: &mut Ui<'_>, editor: &mut Self| {
                if ui.button("−").small().outline().clicked() {
                    editor.layout.zoom_by(-0.1);
                }
                label(ui, &format!("{:.0}%", editor.layout.zoom * 100.));
                if ui.button("+").small().outline().clicked() {
                    editor.layout.zoom_by(0.1);
                }
                if ui.button("适配").small().outline().clicked() {
                    editor.layout.fit_requested = true;
                }
            };
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                if !compact {
                    ui.text("执行路径").font_semibold();
                }
                label(ui, &format!("{} 个节点", self.workflow.nodes.len()));
                let mut focused = self.focus.min(node_options.len().saturating_sub(1));
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut focused, &options_for(&node_options))
                        .w_fill()
                )
                .changed()
                {
                    self.focus = focused;
                }
                if !compact {
                    controls(ui, self);
                }
                if compact {
                    return;
                }
                self.insert_control(ui, agent);
            });
            if compact {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    controls(ui, self);
                    ui.spacer();
                    self.insert_control(ui, agent);
                });
            }
            graph(ui, &self.workflow, &mut self.focus, &mut self.layout);
            ui.text("点击节点编辑，拖动调整位置。蓝线指向下一步，橙线指向其他分支。")
                .muted()
                .text_sm();
        });
        let names: Vec<_> = self.workflow.nodes.iter().map(|n| n.key.clone()).collect();
        let mut remove = false;
        panel(ui, |ui| {
            ui.row().w_fill().gap(9).items_center().children(|ui| {
                let node = &self.workflow.nodes[self.focus];
                let t = ui.theme();
                badge(ui, &node.key, t.accent);
                ui.text(STEPS[kind(&node.step)]).font_semibold().w_fill();
                if icon(ui, "上一个节点", I::ChevronLeft) {
                    self.focus = self.focus.saturating_sub(1)
                }
                if icon(ui, "下一个节点", I::ChevronRight) {
                    self.focus = (self.focus + 1).min(names.len() - 1)
                }
                if names.len() < 64 && icon(ui, "复制节点", I::Copy) {
                    self.duplicate()
                }
                if names.len() > 1 && icon(ui, "删除节点", I::Trash) {
                    remove = true
                }
            });
            let node = &mut self.workflow.nodes[self.focus];
            ui.key(&node.key, |ui| {
                let others: Vec<_> = names
                    .iter()
                    .filter(|key| **key != node.key)
                    .map(String::as_str)
                    .collect();
                match &mut node.step {
                    Step::Agent { agent, prompt } => {
                        let options: Vec<_> = view.agents.iter().map(String::as_str).collect();
                        let mut i = options.iter().position(|a| a == agent).unwrap_or_default();
                        if !options.is_empty()
                            && crate::navigation::popup_select!(
                                ui,
                                ui.select(&mut i, &options_for(&options)).w_fill()
                            )
                            .changed()
                        {
                            *agent = options[i].into()
                        }
                        if !view.agents.contains(agent) {
                            ui.text("请先注册 Agent，再选择执行器。").muted();
                        }
                        ui.textarea(prompt)
                            .multiline(3)
                            .w_fill()
                            .placeholder("输入任务指令");
                        ui.text("{{input}} 是运行输入，{{output}} 是上一步输出。首步两者相同。")
                            .muted()
                            .text_sm();
                    }
                    Step::Approval { message, on_deny } => {
                        ui.textarea(message)
                            .multiline(2)
                            .w_fill()
                            .placeholder("审批说明");
                        target(ui, "拒绝时", on_deny, &others, "终止运行");
                    }
                    Step::Question { question } => {
                        ui.textarea(question)
                            .multiline(2)
                            .w_fill()
                            .placeholder("等待用户回答的问题");
                    }
                    Step::Condition {
                        contains,
                        otherwise,
                    } => {
                        ui.text_input(contains)
                            .placeholder("上一步输出包含的文本")
                            .w_fill();
                        let mut other = Some(otherwise.clone());
                        target(ui, "不包含时", &mut other, &others, "选择节点");
                        *otherwise = other.unwrap_or_default();
                    }
                    Step::Artifact { title, format } => {
                        ui.text_input(title).placeholder("产物标题").w_fill();
                        format_select(ui, format);
                    }
                }
                target(ui, "下一步", &mut node.next, &others, "完成运行");
            });
        });
        if remove {
            self.remove()
        }
        if !history_action {
            self.remember(before);
        }
        close
    }
}

fn sequential_orchestration(preferred: &str, agents: &[String]) -> Workflow {
    let pool: Vec<&str> = if agents.is_empty() {
        vec![preferred]
    } else {
        agents.iter().map(String::as_str).collect()
    };
    let start = pool
        .iter()
        .position(|agent| *agent == preferred)
        .unwrap_or(0);
    let selected = |offset: usize| pool[(start + offset) % pool.len()].to_owned();
    let keys = ["N1", "N2", "N3", "N4", "N5"];
    Workflow {
        id: Uuid::new_v4().to_string(),
        name: "多 Agent 顺序编排".into(),
        revision: 0,
        nodes: vec![
            Node {
                key: keys[0].into(),
                next: Some(keys[1].into()),
                step: Step::Agent {
                    agent: selected(0),
                    prompt: "请先分析用户目标，输出可执行计划、关键风险和明确的验收条件。只做规划，不要开始修改。\n用户目标：{{input}}".into(),
                },
            },
            Node {
                key: keys[1].into(),
                next: Some(keys[2].into()),
                step: Step::Approval {
                    message: "请审阅规划 Agent 提出的步骤、风险和验收条件。批准后才会启动实现 Agent；拒绝会终止流程。".into(),
                    on_deny: None,
                },
            },
            Node {
                key: keys[2].into(),
                next: Some(keys[3].into()),
                step: Step::Agent {
                    agent: selected(1),
                    prompt: "请根据用户目标和已批准计划完成实现，按验收条件自检，并说明改动及验证结果。\n用户目标：{{input}}\n已批准计划：{{output}}".into(),
                },
            },
            Node {
                key: keys[3].into(),
                next: Some(keys[4].into()),
                step: Step::Agent {
                    agent: selected(2),
                    prompt: "请独立复核实现结果，检查它是否满足原始目标与验收条件，指出缺陷或剩余风险。结论需明确，并给出必要的验证证据。\n用户目标：{{input}}\n实现结果：{{output}}".into(),
                },
            },
            Node {
                key: keys[4].into(),
                next: None,
                step: Step::Artifact {
                    title: "多 Agent 复核归档".into(),
                    format: Format::Markdown,
                },
            },
        ],
    }
}

fn target(ui: &mut Ui<'_>, name: &str, link: &mut Option<String>, options: &[&str], end: &str) {
    let mut choices = vec![end];
    choices.extend_from_slice(options);
    let mut index = link
        .as_ref()
        .and_then(|key| choices.iter().position(|x| x == key))
        .unwrap_or_default();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(name).text_sm().muted().w(87);
        if crate::navigation::popup_select!(
            ui,
            ui.select(&mut index, &options_for(&choices)).w_fill()
        )
        .changed()
        {
            *link = (index != 0).then(|| choices[index].to_owned());
        }
    });
}

// Compact routing lanes above the nodes keep branch targets selectable on narrow windows.
fn graph(ui: &mut Ui<'_>, w: &Workflow, focus: &mut usize, layout: &mut graph::Layout) {
    if w.nodes.is_empty() {
        return;
    }
    let width = ui.available_width();
    let columns = ((width / 156.).floor() as usize).clamp(2, 5);
    let start = (*focus / columns) * columns;
    let end = w.nodes.len().min(start + columns);
    let visible: Vec<_> = w.nodes[start..end].iter().collect();
    let canvas_height = if width < 620. { 144. } else { 190. };
    layout.use_page(start);
    layout.update_viewport(width, columns, &visible);
    if layout.fit_requested {
        layout.fit(&visible, width, canvas_height, columns);
    }
    let centers: Vec<_> = visible
        .iter()
        .enumerate()
        .map(|(index, node)| (node.key.as_str(), layout.screen(node, index, columns)))
        .collect();
    let node_width = 145. * layout.zoom;
    let node_height = 74. * layout.zoom;
    let t = ui.theme();
    let response = ui
        .canvas(Sizing::FILL, canvas_height)
        .track_pointer()
        .paint(|p| {
            let (width, height) = p.size();
            p.rounded(Rect::new(0., 0., width, height), 9., t.background);
            for node in &visible {
                let source = centers
                    .iter()
                    .find(|(key, _)| *key == node.key)
                    .map(|(_, point)| *point)
                    .unwrap();
                for edge in aster_workflow::edges(node) {
                    let alternate = node.next.as_ref() != Some(edge);
                    let color = if alternate { t.warning } else { t.accent };
                    let label = match &node.step {
                        Step::Condition { .. } if alternate => "不包含",
                        Step::Condition { .. } => "包含",
                        Step::Approval { .. } if alternate => "拒绝",
                        Step::Approval { .. } => "批准",
                        _ => "下一步",
                    };
                    let from_x = source.x;
                    let from_y = source.y + node_height * 0.5;
                    let target = centers
                        .iter()
                        .find(|(key, _)| key == edge)
                        .map(|(_, point)| *point);
                    let dest = target.unwrap_or_else(|| {
                        let before = w.nodes[..start].iter().any(|item| &item.key == edge);
                        graph::Point {
                            x: if before { 10. } else { width - 10. },
                            y: if before { 22. } else { height - 22. },
                        }
                    });
                    if !alternate
                        && target.is_some()
                        && (source.y - dest.y).abs() < 1.
                        && (dest.x - source.x - 185. * layout.zoom).abs() < 1.
                    {
                        let right = source.x + node_width * 0.5;
                        let left = dest.x - node_width * 0.5;
                        p.line((right, source.y), (left - 3., dest.y), 1.6, color);
                        p.icon(
                            I::ChevronRight,
                            Rect::new(left - 14., dest.y - 7., 14., 14.),
                            color,
                        );
                        continue;
                    }
                    let to_y = if target.is_some() {
                        dest.y - node_height * 0.5
                    } else {
                        dest.y
                    };
                    let bend_y = if alternate {
                        from_y + 15. * layout.zoom
                    } else {
                        from_y + 6. * layout.zoom
                    };
                    p.line((from_x, from_y), (from_x, bend_y), 1.5, color);
                    p.line((from_x, bend_y), (dest.x, bend_y), 1.5, color);
                    p.line((dest.x, bend_y), (dest.x, to_y), 1.5, color);
                    p.icon(
                        if alternate {
                            I::ChevronDown
                        } else {
                            I::ChevronUp
                        },
                        Rect::new(
                            dest.x - 7. * layout.zoom,
                            to_y - 7. * layout.zoom,
                            14. * layout.zoom,
                            14. * layout.zoom,
                        ),
                        color,
                    );
                    p.text(
                        Font::ui(9. * layout.zoom.max(0.7)).bold(),
                        ((from_x + dest.x) * 0.5, bend_y - 3. * layout.zoom),
                        format!("{label} → {}", edge),
                        color,
                    );
                }
            }
            for (index, node) in visible.iter().enumerate() {
                let center = centers[index].1;
                let x = center.x - node_width * 0.5;
                let y = center.y - node_height * 0.5;
                let selected = start + index == *focus;
                let border = if selected { t.accent } else { t.border_strong };
                p.rounded(
                    Rect::new(x, y, node_width, node_height),
                    10. * layout.zoom,
                    border,
                );
                p.rounded(
                    Rect::new(x + 1.5, y + 1.5, node_width - 3., node_height - 3.),
                    9. * layout.zoom,
                    if selected { t.secondary } else { t.surface },
                );
                let foreground = if selected {
                    t.secondary_foreground
                } else {
                    t.foreground
                };
                let kind_label = match node.step {
                    Step::Condition { .. } => "分支判断",
                    Step::Approval { .. } => "审批节点",
                    _ => STEPS[kind(&node.step)],
                };
                p.icon(
                    symbol(&node.step),
                    Rect::new(
                        x + 10. * layout.zoom,
                        y + 10. * layout.zoom,
                        17. * layout.zoom,
                        17. * layout.zoom,
                    ),
                    foreground,
                );
                p.text(
                    Font::mono(11. * layout.zoom.max(0.65)),
                    (x + 33. * layout.zoom, y + 12. * layout.zoom),
                    &node.key,
                    foreground,
                );
                p.text(
                    Font::ui(12. * layout.zoom.max(0.65)).bold(),
                    (x + 10. * layout.zoom, y + 40. * layout.zoom),
                    kind_label,
                    foreground,
                );
                if matches!(node.step, Step::Condition { .. } | Step::Approval { .. }) {
                    p.text(
                        Font::ui(9. * layout.zoom.max(0.65)),
                        (x + 10. * layout.zoom, y + 58. * layout.zoom),
                        if matches!(node.step, Step::Condition { .. }) {
                            "满足走蓝线 · 否则走橙线"
                        } else {
                            "批准走蓝线 · 拒绝走橙线"
                        },
                        foreground,
                    );
                }
            }
        });

    let input = ui.input();
    let rect = response.rect();
    if input.pressed
        && let Some((x, y)) = input.pointer
        && rect.contains(x, y)
    {
        let local = (x - rect.x, y - rect.y);
        if let Some((index, node)) = visible.iter().enumerate().find(|(index, _)| {
            let center = centers[*index].1;
            (local.0 - center.x).abs() <= node_width * 0.5
                && (local.1 - center.y).abs() <= node_height * 0.5
        }) {
            *focus = start + index;
            layout.begin_drag(node.key.clone(), graph::Point { x, y });
        }
    }
    if input.middle_pressed
        && let Some((x, y)) = input.pointer
        && rect.contains(x, y)
    {
        layout.begin_drag("@pan".into(), graph::Point { x, y });
    }
    let middle_down = input.middle_down;
    let pointer = input.pointer;
    let released = input.released || input.middle_released || input.cancel;
    if input.down
        && response.pressed()
        && let Some((x, y)) = input.pointer
        && let Some(key) = layout.dragging.clone()
    {
        if let Some(delta) = layout.set_pointer(graph::Point { x, y }) {
            if key == "@pan" {
                layout.shift(delta);
            } else {
                layout.move_node(&key, delta);
            }
        }
        ui.set_cursor(if key == "@pan" {
            cpui::CursorIcon::AllScroll
        } else {
            cpui::CursorIcon::Grabbing
        });
    }
    if middle_down
        && let Some((x, y)) = pointer
        && layout.dragging.as_deref() == Some("@pan")
        && let Some(delta) = layout.set_pointer(graph::Point { x, y })
    {
        layout.shift(delta);
    }
    if released {
        layout.finish_drag();
    }
}

impl Designer {
    pub(super) fn list(&self) -> &[Workflow] {
        &self.list
    }

    pub(super) fn inspect(&mut self, id: &str) -> Option<Call> {
        if !self.answer.is_empty() && self.detail.as_ref().is_some_and(|(r, _)| r.id != id) {
            return None;
        }
        self.detail = None;
        self.output = None;
        self.inspecting = Some(id.to_string());
        Some(flow(Flow::Inspect {
            run: id.to_string(),
        }))
    }
    pub(super) fn history(&self) -> Vec<Call> {
        let mut requests = vec![flow(Flow::Runs { session: None })];
        if let Some((run, _)) = &self.detail {
            requests.push(flow(Flow::Inspect {
                run: run.id.clone(),
            }))
        }
        requests
    }
    pub(super) fn receive(
        &mut self,
        action: Flow,
        reply: Reply,
        run_output: Option<crate::content::Document>,
        tab: &mut Tab,
    ) -> Vec<Call> {
        match reply {
            Reply::Workflow(w) => {
                if self.editor.as_ref().is_some_and(|e| e.workflow.id == w.id) {
                    self.editor = None
                }
                self.selected = w.id;
                return vec![flow(Flow::List)];
            }
            Reply::Workflows(items) => {
                if !items.iter().any(|w| w.id == self.selected) {
                    self.selected = items.first().map(|w| w.id.clone()).unwrap_or_default()
                }
                self.list = items;
            }
            Reply::Runs(items) => self.history = items,
            Reply::Run(run) => {
                if matches!(action, Flow::Start { .. }) {
                    self.pending = None;
                    self.input.clear();
                    *tab = Tab::Runs;
                }
                self.answer.clear();
                self.output = run_output;
                self.detail = Some((run, vec![]));
                return self.history();
            }
            Reply::RunDetail { run, steps } => {
                if self.inspecting.as_deref() == Some(&run.id) {
                    self.inspecting = None;
                    self.output = run_output;
                    self.detail = Some((run, steps));
                } else if self
                    .detail
                    .as_ref()
                    .is_some_and(|(current, _)| current.id == run.id)
                {
                    self.output = run_output;
                    self.detail = Some((run, steps))
                }
            }
            Reply::Ok => return vec![flow(Flow::List)],
            _ => (),
        }
        vec![]
    }
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        if let Some(editor) = &mut self.editor {
            if editor.show(ui, view, changes) {
                self.editor = None
            }
            return;
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text("工作流").font_bold().text_size(23).w_fill();
            if view.role.can_review() {
                let agent = view
                    .active
                    .as_ref()
                    .map(|s| s.agent.as_str())
                    .or_else(|| view.agents.first().map(String::as_str))
                    .unwrap_or_default();
                if icon(ui, "从剪贴板导入 JSON", I::Download) {
                    if let Some(raw) = ui.clipboard_text().filter(|s| s.len() <= 1024 * 1024)
                        && let Ok(mut workflow) = serde_json::from_str::<Workflow>(&raw)
                        && (1..=64).contains(&workflow.nodes.len())
                    {
                        workflow.id = Uuid::new_v4().to_string();
                        workflow.revision = 0;
                        self.editor = Some(Editor {
                            workflow,
                            focus: 0,
                            kind: 0,
                            layout: graph::Layout::default(),
                            undo: Vec::new(),
                            redo: Vec::new(),
                        });
                    } else {
                        changes.error = Some("剪贴板中没有可用的工作流定义。".into());
                    }
                }
                if ui.button("从模板创建").outline().clicked() {
                    self.editor = Some(Editor::new(agent, true))
                }
                if ui
                    .button("多 Agent 顺序编排")
                    .outline()
                    .disabled(view.agents.is_empty())
                    .clicked()
                {
                    self.editor = Some(Editor::new_orchestration(agent, &view.agents))
                }
                if ui.button("新建").icon(I::Plus).primary().clicked() {
                    self.editor = Some(Editor::new(agent, false))
                }
            }
        });
        if self.list.is_empty() {
            panel(ui, |ui| {
                heading(
                    ui,
                    "把多步任务串联起来",
                    "用“从模板创建”打开一个包含 Agent、人工审批和归档的流程，保存后即可在会话中运行。",
                );
            });
        } else if view.role.can_run() {
            if let Some(session) = view.active.as_ref().filter(|s| !s.archived) {
                panel(ui, |ui| {
                    let names: Vec<_> = self.list.iter().map(|w| w.name.as_str()).collect();
                    let mut index = self
                        .list
                        .iter()
                        .position(|w| w.id == self.selected)
                        .unwrap_or_default();
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut index, &options_for(&names)).w_fill()
                    );
                    self.selected = self.list[index].id.clone();
                    ui.textarea(&mut self.input)
                        .multiline(2)
                        .w_fill()
                        .placeholder("交给工作流的初始输入");
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        ui.text(format!("当前会话  ·  {}", session.title))
                            .muted()
                            .w_fill()
                            .line_clamp(1);
                        if ui.button("运行工作流").icon(I::Play).primary().clicked() {
                            let mut req = Flow::Start {
                                id: self.selected.clone(),
                                session: session.id.clone(),
                                input: self.input.clone(),
                                request_id: Uuid::new_v4().to_string(),
                            };
                            if let Some(Flow::Start {
                                id,
                                session: s,
                                input,
                                ..
                            }) = &self.pending
                                && id == &self.selected
                                && s == &session.id
                                && input == &self.input
                            {
                                req = self.pending.clone().unwrap();
                            }
                            self.pending = Some(req.clone());
                            changes.call(flow(req));
                        }
                    });
                });
            } else {
                ui.text("新建或打开会话后即可运行工作流。").muted();
            }
        }
        let reveal = self.reveal.take();
        for item in &self.list {
            let (_, row) = ui.key(&item.id, |ui| {
                ui.column().w_fill().children_with_response(|ui| {
                    panel(ui, |ui| {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            named(
                                ui,
                                &item.name,
                                &format!("修订 {}  ·  {} 个节点", item.revision, item.nodes.len()),
                                I::GitBranch,
                            );
                            if icon(ui, "复制 JSON", I::Copy)
                                && let Ok(text) = serde_json::to_string_pretty(item)
                            {
                                ui.copy_text(text)
                            }
                            if view.role.can_review() {
                                if icon(ui, "编辑工作流", I::Edit) {
                                    self.editor = Some(Editor {
                                        workflow: item.clone(),
                                        focus: 0,
                                        kind: 0,
                                        layout: graph::Layout::default(),
                                        undo: Vec::new(),
                                        redo: Vec::new(),
                                    });
                                }
                                if icon(ui, "移除工作流", I::Trash) {
                                    self.removing = Some(item.clone());
                                    ui.open_dialog("remove-workflow");
                                }
                            }
                        });
                        let summary = item
                            .nodes
                            .iter()
                            .take(9)
                            .map(|node| STEPS[kind(&node.step)])
                            .collect::<Vec<_>>()
                            .join("   ·   ");
                        ui.text(summary).text_sm().muted().w_fill().line_clamp(2);
                    });
                })
            });
            if reveal.as_deref() == Some(item.id.as_str()) {
                ui.scroll_into_view(&row);
            }
        }
        ui.dialog("remove-workflow")
            .title("移除工作流")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                if let Some(w) = &self.removing {
                    ui.text(format!(
                        "移除“{}”后，已启动的任务和运行历史会保留。",
                        w.name
                    ))
                    .w_fill();
                    if ui.button("确认移除").primary().clicked() {
                        changes.call(flow(Flow::Remove {
                            id: w.id.clone(),
                            revision: w.revision,
                        }));
                        ui.close_dialog("remove-workflow");
                    }
                }
            });
    }

    pub(super) fn runs(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        if let Some((r, steps)) = &self.detail {
            let mut close = false;
            ui.row().w_fill().items_center().gap(9).children(|ui| {
                if icon(ui, "所有运行记录", I::ArrowLeft) {
                    close = true
                }
                ui.text(&r.name)
                    .font_bold()
                    .text_size(21)
                    .w_fill()
                    .line_clamp(1);
                state(ui, &r.state);
                if r.paused {
                    label(ui, "已暂停")
                }
            });
            panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(format!("节点  ·  {}", r.node.as_deref().unwrap_or("结束")))
                        .font_semibold()
                        .w_fill();
                    if view.role.can_run()
                        && matches!(
                            r.state.as_str(),
                            "approval" | "question" | "running" | "ready"
                        )
                    {
                        if ui
                            .button(if r.paused { "继续" } else { "暂停" })
                            .small()
                            .outline()
                            .clicked()
                        {
                            changes.call(flow(Flow::Pause {
                                run: r.id.clone(),
                                paused: !r.paused,
                            }))
                        }
                        if ui.button("取消运行").small().outline().clicked() {
                            changes.call(flow(Flow::Cancel { run: r.id.clone() }))
                        }
                    }
                    if ui
                        .button(if r.state == "approval" {
                            "查看审批"
                        } else {
                            "会话"
                        })
                        .small()
                        .primary()
                        .clicked()
                    {
                        changes.session = Some(r.session.clone())
                    }
                });
                if let Some(question) = &r.question {
                    ui.text(question).font_semibold().w_fill();
                    if view.role.can_run() {
                        ui.textarea(&mut self.answer)
                            .multiline(2)
                            .w_fill()
                            .placeholder("回复后进入下一步");
                        if ui
                            .button("提交回答")
                            .primary()
                            .disabled(r.paused || self.answer.trim().is_empty())
                            .clicked()
                        {
                            changes.call(flow(Flow::Answer {
                                run: r.id.clone(),
                                node: r.node.clone().unwrap_or_default(),
                                text: self.answer.clone(),
                            }));
                        }
                    }
                }
                if let Some(error) = &r.error {
                    let danger = ui.theme().danger;
                    ui.text(error).text_color(danger).w_fill();
                }
                if !r.output.is_empty() {
                    ui.row().w_fill().gap(10).items_center().children(|ui| {
                        label(ui, "当前输出");
                        ui.spacer();
                        if icon(ui, "复制完整输出", I::Copy) {
                            ui.copy_text(&r.output)
                        }
                    });
                    if let Some(output) = &self.output {
                        output.show(ui);
                    } else {
                        ui.text(&r.output).selectable().w_fill().line_clamp(12);
                    }
                }
            });
            if !steps.is_empty() {
                panel(ui, |ui| {
                    label(ui, "执行轨迹");
                    for s in steps {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text(&s.node).font_semibold().w(85).line_clamp(1);
                            state(ui, &s.state);
                            ui.text(s.reference.as_deref().unwrap_or_default())
                                .muted()
                                .text_sm()
                                .w_fill()
                                .line_clamp(1);
                        });
                    }
                });
            }
            if close {
                self.answer.clear();
                self.output = None;
                self.detail = None
            }
            return;
        }
        heading(
            ui,
            "运行记录",
            "查看服务器上最近的 100 次运行，等待输入的步骤会在断线后保留。",
        );
        ui.text_input(&mut self.filter)
            .icon(I::Search)
            .clearable()
            .placeholder("按工作流名称筛选")
            .w_fill();
        for item in self
            .history
            .iter()
            .filter(|w| w.name.contains(&self.filter))
        {
            ui.key(&item.id, |ui| {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(10).items_center().children(|ui| {
                        let title = view
                            .sessions
                            .iter()
                            .find(|s| s.id == item.session)
                            .map(|s| s.title.as_str())
                            .unwrap_or("已归档");
                        let sub = format!(
                            "{}  ·  {}",
                            title,
                            item.id.chars().take(8).collect::<String>()
                        );
                        named(ui, &item.name, &sub, I::History);
                        state(ui, &item.state);
                        if item.paused {
                            label(ui, "暂停")
                        }
                        if icon(ui, "查看运行", I::ChevronRight) {
                            self.detail = Some((item.clone(), vec![]));
                            changes.call(flow(Flow::Inspect {
                                run: item.id.clone(),
                            }));
                        }
                    });
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_then_remove_keeps_template_edges() {
        let mut editor = Editor::new("text", true);
        let original = editor.workflow.clone();
        assert_eq!(original.nodes.len(), 3);
        assert!(matches!(original.nodes[0].step, Step::Agent { .. }));
        assert!(matches!(original.nodes[1].step, Step::Approval { .. }));
        assert!(matches!(original.nodes[2].step, Step::Artifact { .. }));
        editor.kind = 2;
        editor.add("text");
        aster_workflow::validate(&editor.workflow, &["text".into()]).unwrap();
        editor.remove();
        assert_eq!(original, editor.workflow);
    }

    #[test]
    fn multi_agent_template_is_linear_and_assigns_distinct_roles() {
        let agents = vec!["planner".into(), "builder".into(), "reviewer".into()];
        let workflow = sequential_orchestration("planner", &agents);
        aster_workflow::validate(&workflow, &agents).unwrap();
        assert_eq!(workflow.nodes.len(), 5);
        assert!(
            matches!(workflow.nodes[0].step, Step::Agent { ref agent, .. } if agent == "planner")
        );
        assert!(matches!(
            workflow.nodes[1].step,
            Step::Approval { on_deny: None, .. }
        ));
        assert!(
            matches!(workflow.nodes[2].step, Step::Agent { ref agent, .. } if agent == "builder")
        );
        assert!(
            matches!(workflow.nodes[3].step, Step::Agent { ref agent, .. } if agent == "reviewer")
        );
        assert!(matches!(workflow.nodes[4].step, Step::Artifact { .. }));
        for (index, node) in workflow.nodes.iter().enumerate() {
            assert_eq!(
                node.next.as_deref(),
                workflow.nodes.get(index + 1).map(|next| next.key.as_str())
            );
        }
        let prompts: Vec<_> = workflow
            .nodes
            .iter()
            .filter_map(|node| match &node.step {
                Step::Agent { prompt, .. } => Some(prompt.as_str()),
                _ => None,
            })
            .collect();
        assert!(prompts[0].contains("{{input}}"));
        assert!(prompts[1].contains("{{input}}") && prompts[1].contains("{{output}}"));
        assert!(prompts[2].contains("{{input}}") && prompts[2].contains("{{output}}"));
    }

    #[test]
    fn multi_agent_template_rotates_available_agents_from_active_choice() {
        let agents = vec!["one".into(), "two".into()];
        let workflow = sequential_orchestration("two", &agents);
        let assigned: Vec<_> = workflow
            .nodes
            .iter()
            .filter_map(|node| match &node.step {
                Step::Agent { agent, .. } => Some(agent.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(assigned, vec!["two", "one", "two"]);
        aster_workflow::validate(&workflow, &agents).unwrap();
    }

    #[test]
    fn editor_undo_redo_restores_workflow_edits() {
        let mut editor = Editor::new("text", false);
        let initial = editor.workflow.clone();
        let before = editor.workflow.clone();
        editor.workflow.name = "First edit".into();
        editor.remember(before);
        assert_eq!(editor.undo.len(), 1);
        assert!(editor.undo());
        assert_eq!(editor.workflow, initial);
        assert!(editor.redo());
        assert_eq!(editor.workflow.name, "First edit");
    }
}
