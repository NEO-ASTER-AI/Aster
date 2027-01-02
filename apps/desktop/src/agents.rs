//! Server-owned agent inventory and Harness catalog. The confirmation dialogue
//! retains the exact revision and active IDs that the operator saw before
//! pressing Stop.
use super::*;
use crate::design::{heading, page, panel};
use aster_protocol::{AgentAction as Op, AgentState, HarnessInfo};
use aster_runtime::managed_harness::{Choice, Offer, Package, Phase};
use cpui::Color;
use std::path::PathBuf;

const INSTALL_POLICY: &str = "当前版本仅展示安装方式，不会执行包管理器，也不会自动安装或更新 Harness。安装与更新将在下一阶段提供。";
const LOCAL_INSTALL_POLICY: &str = "本机管理员可从 npm 官方源安装到 Aster 专用目录。仅在点击检查后联网，不修改 PATH，不运行包生命周期脚本。";
const FALLBACK_INSTALL_HINT: &str =
    "请参考对应 Harness 的官方文档安装命令行程序，并确保其位于 PATH 中。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FleetView {
    #[default]
    Agents,
    Harness,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FleetDetail {
    Agent(String),
    Harness(String),
}

#[derive(Clone)]
struct FleetReturn {
    view: FleetView,
    detail: FleetDetail,
    query: String,
}

const FLEET_TABS: [(FleetView, &str); 2] = [
    (FleetView::Agents, "智能体"),
    (FleetView::Harness, "Harness"),
];

#[derive(Default)]
pub struct Fleet {
    pub(crate) view: FleetView,
    pub(crate) detail: Option<FleetDetail>,
    pub(crate) query: String,
    pub(crate) search_focus: bool,
    selection: Option<Selection>,
    harness: Option<HarnessOperation>,
    /// Latest checked offer per harness, kept so a batch check can label every row.
    offers: BTreeMap<String, Offer>,
    /// Installed harnesses still waiting for their turn in a batch check.
    check_queue: Vec<String>,
    restore_focus: Option<String>,
    search_focused: bool,
    back: Vec<FleetReturn>,
}

impl FleetView {
    fn title(self) -> &'static str {
        match self {
            Self::Agents => "智能体",
            Self::Harness => "Harness",
        }
    }
}

impl Fleet {
    #[cfg(test)]
    pub(crate) fn back_len(&self) -> usize {
        self.back.len()
    }

    pub(crate) fn title(&self) -> &'static str {
        self.view.title()
    }

    pub(crate) fn reset_to_agents(&mut self) {
        self.view = FleetView::Agents;
        self.detail = None;
        self.query.clear();
        self.selection = None;
        self.restore_focus = None;
        self.search_focus = false;
        self.search_focused = false;
        self.back.clear();
    }

    fn switch_view(&mut self, view: FleetView) {
        if self.view != view {
            self.view = view;
            self.query.clear();
            self.detail = None;
            self.selection = None;
            self.restore_focus = None;
            self.search_focused = false;
            self.back.clear();
        }
    }

    pub(crate) fn leave_page(&mut self) {
        if self.detail.is_some() || !self.query.is_empty() || self.selection.is_some() {
            self.detail = None;
            self.query.clear();
            self.selection = None;
            self.restore_focus = None;
            self.search_focus = false;
        }
        self.back.clear();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HarnessStage {
    Checking,
    Offer,
    Selecting,
    Choosing,
    Choice,
    Running(Phase),
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug)]
struct HarnessOperation {
    id: String,
    stage: HarnessStage,
    offer: Option<Offer>,
    choice: Option<Choice>,
    message: String,
}

impl HarnessOperation {
    fn new(id: &str, stage: HarnessStage) -> Self {
        Self {
            id: id.to_owned(),
            stage,
            offer: None,
            choice: None,
            message: String::new(),
        }
    }

    fn running(&self) -> bool {
        matches!(
            self.stage,
            HarnessStage::Checking | HarnessStage::Choosing | HarnessStage::Running(_)
        )
    }

    fn fail(&mut self, message: String) {
        if matches!(self.stage, HarnessStage::Running(Phase::Cancelled)) {
            self.stage = HarnessStage::Cancelled;
        } else {
            self.stage = HarnessStage::Failed;
        }
        self.message = message;
        self.choice = None;
    }
}

impl Fleet {
    fn harness_operation(&mut self, id: &str) -> Option<&mut HarnessOperation> {
        self.harness.as_mut().filter(|operation| operation.id == id)
    }

    pub(crate) fn harness_checked(&mut self, id: String, result: Result<Offer, String>) {
        if let Ok(offer) = &result {
            self.offers.insert(id.clone(), offer.clone());
        }
        let Some(operation) = self.harness_operation(&id) else {
            return;
        };
        match result {
            Ok(offer) if !matches!(operation.stage, HarnessStage::Running(Phase::Cancelled)) => {
                operation.stage = HarnessStage::Offer;
                operation.offer = Some(offer);
                operation.choice = None;
                operation.message.clear();
            }
            Ok(_) => operation.stage = HarnessStage::Cancelled,
            Err(error) => operation.fail(error),
        }
    }

    pub(crate) fn harness_choice(&mut self, id: String, result: Result<Choice, String>) {
        let Some(operation) = self.harness_operation(&id) else {
            return;
        };
        match result {
            Ok(choice) if !matches!(operation.stage, HarnessStage::Running(Phase::Cancelled)) => {
                operation.stage = HarnessStage::Choice;
                operation.choice = Some(choice);
                operation.offer = None;
                operation.message.clear();
            }
            Ok(_) => operation.stage = HarnessStage::Cancelled,
            Err(error) => operation.fail(error),
        }
    }

    pub(crate) fn harness_progress(&mut self, id: String, phase: Phase) {
        let Some(operation) = self.harness_operation(&id) else {
            return;
        };
        if operation.running() {
            operation.stage = HarnessStage::Running(phase);
        }
    }

    pub(crate) fn harness_finished(&mut self, id: String, result: Result<(), String>) {
        let Some(operation) = self.harness_operation(&id) else {
            return;
        };
        match result {
            Ok(()) => {
                operation.stage = HarnessStage::Succeeded;
                operation.message = "更改已应用，本机 Harness 目录已重新扫描。".into();
                operation.offer = None;
                operation.choice = None;
                self.offers.remove(&id);
            }
            Err(error) => operation.fail(error),
        }
    }
}

struct Selection {
    name: String,
    snapshot: AgentState,
    limit: Option<u16>,
    confirm: Option<Op>,
}

impl Selection {
    fn new(name: &str, state: &AgentState) -> Self {
        Self {
            name: name.to_owned(),
            snapshot: state.clone(),
            limit: state.concurrency,
            confirm: None,
        }
    }
    fn changed(&self, state: &AgentState) -> bool {
        self.snapshot.revision != state.revision || self.snapshot.active != state.active
    }
    fn call(&self, action: Op) -> Call {
        Call::ControlAgent {
            agent: self.name.clone(),
            revision: self.snapshot.revision,
            action,
        }
    }
    fn editor(&mut self, ui: &mut Ui<'_>, latest: &AgentState) -> Option<Call> {
        let t = ui.theme();
        let mut result = None;
        if self.changed(latest) {
            ui.text("服务器上的设置或运行任务已变化。请重新核对后操作。")
                .w_fill()
                .text_color(t.warning);
            if ui
                .button("读取当前状态")
                .icon(I::Refresh)
                .outline()
                .w_fill()
                .clicked()
            {
                *self = Self::new(&self.name, latest);
            }
            return None;
        }
        ui.text(format!(
            "执行中 {}    ·    排队 {}    ·    待审批 {}",
            latest.active.len(),
            latest.queued,
            latest.approvals
        ))
        .muted()
        .text_sm();
        if let Some(op) = self.confirm.clone() {
            let restart = matches!(&op, Op::Restart { .. });
            ui.column()
                .w_fill()
                .p(14)
                .gap(8)
                .rounded(12)
                .bg(t.surface.mix(t.danger, 0.07))
                .children(|ui| {
                    ui.text(if restart {
                        "确认重启此 Agent？"
                    } else {
                        "确认停止此 Agent？"
                    })
                    .font_semibold()
                    .text_color(t.danger);
                    if latest.active.is_empty() {
                        ui.text("当前没有运行中的任务。").w_fill();
                    } else {
                        ui.text(format!(
                            "将中断 {} 个运行任务，已产生的文件改动会保留。",
                            latest.active.len()
                        ))
                        .w_fill();
                    }
                    ui.text(if restart {
                        "下次执行将重新载入会话历史，放弃外部程序的续接状态。排队任务继续执行。"
                    } else {
                        "排队任务会保留，恢复调度后继续。"
                    })
                    .w_fill();
                    if !latest.active.is_empty() {
                        ui.text("被中断的任务不会自动重跑。").text_sm().muted();
                    }
                });
            ui.row().w_fill().gap(10).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    self.confirm = None;
                }
                if ui
                    .button(if restart {
                        "确认重启"
                    } else {
                        "确认停止"
                    })
                    .danger()
                    .clicked()
                {
                    result = Some(self.call(op));
                }
            });
            return result;
        }
        label(ui, "同时执行的任务数");
        let mut options = vec![(None, format!("跟随服务器（{}）", latest.workers))];
        options.extend((1..=latest.workers).map(|n| (Some(n), format!("{n} 个任务"))));
        if let Some(limit) = self.limit
            && limit > latest.workers
        {
            options.push((
                Some(limit),
                format!("{limit} 个任务（当前上限 {}）", latest.workers),
            ));
        }
        ui.row().w_fill().gap(8).children(|ui| {
            let _ =
                crate::navigation::popup_select!(ui, ui.select(&mut self.limit, &options).w_fill());
            if ui
                .button("应用")
                .primary()
                .disabled(self.limit == latest.concurrency)
                .clicked()
            {
                result = Some(self.call(Op::Limit {
                    concurrency: self.limit,
                }));
            }
        });
        ui.text("多个 Agent 共用服务器的执行名额。下调上限会等待现有任务结束。")
            .text_sm()
            .muted()
            .w_fill();
        ui.row().w_fill().h(1).bg(t.border).children(|_| {});
        label(ui, "进程管理");
        ui.text("停止或重启会影响此服务器上使用该 Agent 的所有会话。")
            .text_sm()
            .muted()
            .w_fill();
        ui.row().w_fill().gap(10).children(|ui| {
            if ui
                .button("停止")
                .icon(I::Stop)
                .outline()
                .w_fill()
                .disabled(!latest.enabled && latest.active.is_empty())
                .clicked()
            {
                self.confirm = Some(Op::Stop {
                    active: self.snapshot.active.clone(),
                });
            }
            if ui
                .button("重启")
                .icon(I::RotateCcw)
                .outline()
                .w_fill()
                .clicked()
            {
                self.confirm = Some(Op::Restart {
                    active: self.snapshot.active.clone(),
                });
            }
        });
        result
    }
}

fn status(ui: &mut Ui<'_>, s: &AgentState, offline: bool) {
    let t = ui.theme();
    if offline {
        badge(ui, "离线快照", t.muted_foreground);
        return;
    }
    let (name, color) = if s.cancelling > 0 {
        ("停止中", t.warning)
    } else if !s.enabled && !s.active.is_empty() {
        ("等待收尾", t.warning)
    } else if !s.enabled {
        ("已暂停", t.warning)
    } else if s.approvals > 0 {
        ("待审批", t.warning)
    } else if !s.active.is_empty() {
        ("执行中", t.success)
    } else if s.queued > 0 {
        ("排队中", t.accent)
    } else {
        ("就绪", t.success)
    };
    badge(ui, name, color);
}

fn metric(ui: &mut Ui<'_>, title: &str, count: String, color: Color) {
    ui.column().w_fill().gap(3).children(|ui| {
        label(ui, title);
        ui.text(count)
            .text_color(color)
            .font_semibold()
            .text_size(18)
            .truncate();
    });
}

fn usage(ui: &mut Ui<'_>, s: &AgentState) {
    let t = ui.theme();
    let color = if !s.enabled { t.warning } else { t.accent };
    ui.row().w_fill().gap(10).children(|ui| {
        metric(
            ui,
            "并发",
            format!("{} / {}", s.active.len(), s.effective_limit()),
            color,
        );
        metric(ui, "排队", s.queued.to_string(), t.foreground);
        metric(ui, "会话", s.sessions.to_string(), t.foreground);
    });
    let count = usize::from(s.effective_limit()).max(1);
    let parts = count.min(12);
    ui.row().w_fill().gap(3).children(|ui| {
        for n in 0..parts {
            let used = n * count < s.active.len() * parts;
            ui.row()
                .w_fill()
                .h(4)
                .rounded(2)
                .bg(if used { color } else { t.muted })
                .children(|_| {});
        }
    });
}

fn protocol_label(protocol: &str) -> &str {
    match protocol {
        "acp" => "ACP",
        "text" => "基础文本",
        "pi-rpc" => "Pi RPC",
        "codex-app-server" => "Codex App Server",
        "codex" => "Codex CLI JSON",
        "claude" => "Claude CLI JSON",
        "openai-chat" => "Chat Completions",
        other => other,
    }
}

fn protocol_glyph(ui: &mut Ui<'_>, protocol: &str) -> (I, Color) {
    let t = ui.theme();
    match protocol {
        "acp" => (I::Modules, t.success),
        "codex" | "codex-app-server" => (I::Code, t.accent),
        "pi-rpc" => (I::Sparkle, t.accent),
        "claude" => (I::Sparkle, t.warning),
        _ => (I::Terminal, t.secondary_foreground),
    }
}

fn harness_for<'a>(harnesses: &'a [HarnessInfo], name: &str) -> Option<&'a HarnessInfo> {
    harnesses.iter().find(|harness| harness.id == name)
}

fn agent_harness<'a>(agent: &AgentInfo, harnesses: &'a [HarnessInfo]) -> Option<&'a HarnessInfo> {
    agent
        .discovered
        .then(|| harness_for(harnesses, &agent.name))
        .flatten()
}

fn agent_label<'a>(agent: &'a AgentInfo, harness: Option<&'a HarnessInfo>) -> &'a str {
    harness.map_or(agent.name.as_str(), harness_label)
}

/// Concise product label for a known profile, even when an older remote host
/// still reports a transport-suffixed label such as `Codex ACP`.
pub(crate) fn harness_label(info: &HarnessInfo) -> &str {
    aster_runtime::harness(&info.id).map_or(info.label.as_str(), |profile| profile.label)
}

/// One underlying program in the Harness catalog, backed by one or more launch
/// profiles on the server. Indices refer to `self.view.harnesses`.
pub(crate) struct HarnessGroup {
    pub key: String,
    pub label: String,
    pub representative: usize,
    pub members: Vec<usize>,
}

pub(crate) fn harness_groups(harnesses: &[HarnessInfo]) -> Vec<HarnessGroup> {
    let rank = |info: &HarnessInfo| {
        aster_runtime::harness(&info.id).map_or(u8::MAX, |profile| profile.product_rank)
    };
    let mut buckets: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, info) in harnesses.iter().enumerate() {
        let key =
            aster_runtime::harness(&info.id).map_or(info.id.as_str(), |profile| profile.product);
        buckets.entry(key.to_owned()).or_default().push(index);
    }
    buckets
        .into_iter()
        .map(|(key, mut members)| {
            // Installed profiles represent the group first; ties prefer the
            // product's primary program over optional transport adapters.
            members.sort_by(|&left, &right| {
                let a = &harnesses[left];
                let b = &harnesses[right];
                (!a.installed, rank(a), &a.id).cmp(&(!b.installed, rank(b), &b.id))
            });
            let representative = members[0];
            let label = harness_label(&harnesses[representative]).to_owned();
            HarnessGroup {
                key,
                label,
                representative,
                members,
            }
        })
        .collect()
}

fn find_harness_group<'a>(
    groups: &'a [HarnessGroup],
    harnesses: &[HarnessInfo],
    id: &str,
) -> Option<&'a HarnessGroup> {
    groups.iter().find(|group| group.key == id).or_else(|| {
        groups
            .iter()
            .find(|group| group.members.iter().any(|&index| harnesses[index].id == id))
    })
}

pub(crate) fn resolve_harness_key(harnesses: &[HarnessInfo], id: &str) -> String {
    find_harness_group(&harness_groups(harnesses), harnesses, id)
        .map_or_else(|| id.to_owned(), |group| group.key.clone())
}

fn version_text(info: &HarnessInfo) -> &str {
    if !info.version.trim().is_empty() {
        info.version.as_str()
    } else if info.installed {
        "未返回版本"
    } else {
        "未检测"
    }
}

fn path_text(info: &HarnessInfo) -> &str {
    if !info.path.trim().is_empty() {
        info.path.as_str()
    } else if info.installed {
        "未返回路径"
    } else {
        "未检测"
    }
}

fn harness_matches(info: &HarnessInfo, query: &str) -> bool {
    query.is_empty()
        || [
            info.id.as_str(),
            info.label.as_str(),
            info.command.as_str(),
            info.protocol.as_str(),
            protocol_label(&info.protocol),
            info.provider.as_str(),
            info.version.as_str(),
            info.path.as_str(),
            info.install_hint.as_str(),
            if info.installed {
                "已安装"
            } else {
                "未安装"
            },
        ]
        .into_iter()
        .any(|value| value.to_lowercase().contains(query))
}

fn meta_row(ui: &mut Ui<'_>, name: &str, value: &str, lines: u32) {
    ui.row().w_fill().gap(8).items_start().children(|ui| {
        ui.text(name).text_size(11).font_semibold().muted().w(38.);
        ui.text(value).text_sm().w_fill().line_clamp(lines);
    });
}

fn icon_tile(ui: &mut Ui<'_>, protocol: &str) {
    let t = ui.theme();
    let (glyph, tint) = protocol_glyph(ui, protocol);
    ui.row()
        .w(34)
        .h(34)
        .items_center()
        .justify_center()
        .rounded(9)
        .bg(t.surface.mix(tint, 0.10))
        .children(|ui| {
            ui.icon(glyph).size(18).text_color(tint);
        });
}

fn add_agent_button(ui: &mut Ui<'_>) -> bool {
    let t = ui.theme();
    let mut theme = crate::design::soft_primary_theme(t, true, t.is_dark());
    theme.radius = 10.;
    ui.with_theme(theme, |ui| {
        ui.button("添加 Agent")
            .icon(I::Plus)
            .primary()
            .small()
            .clicked()
    })
}

fn rescan_button(ui: &mut Ui<'_>, local_host: bool) -> bool {
    ui.button(if local_host {
        "重新加载环境"
    } else {
        "刷新状态"
    })
    .icon(I::Refresh)
    .outline()
    .small()
    .tooltip(if local_host {
        "重新加载本机环境并检测已安装的 Harness"
    } else {
        "刷新服务器上的 Agent 与 Harness 状态"
    })
    .clicked()
}

fn agent_model_name(agent: &AgentInfo) -> String {
    [agent.provider.as_str(), agent.model.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn agent_model_summary(agent: &AgentInfo) -> String {
    let model = agent_model_name(agent);
    format!(
        "{} · {} · {}",
        if model.is_empty() {
            "使用程序默认配置"
        } else {
            &model
        },
        protocol_label(&agent.protocol),
        if agent.discovered {
            "自动发现"
        } else {
            "配置文件"
        }
    )
}

/// One compact Kettu-style instance row (~60px). Returns its overlay response and
/// `(open_detail, new_session)`; the independent button sits outside the overlay.
fn agent_row(
    ui: &mut Ui<'_>,
    agent: &AgentInfo,
    label: &str,
    offline: bool,
    can_session: bool,
) -> (cpui::Response, bool, bool) {
    let t = ui.theme();
    let dark = t.is_dark();
    let summary = agent_model_summary(agent);
    let mut overlay_response = None;
    let mut open = false;
    let mut session = false;
    ui.row()
        .w_fill()
        .h(60.)
        .px(12)
        .gap(8)
        .items_center()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(10)
        .hover(|s| s.bg(crate::design::hover_bg(dark)))
        .children(|ui| {
            let overlay = ui
                .stack()
                .w_fill()
                .h_fill()
                .children_with_response(|ui| {
                    ui.row()
                        .w_fill()
                        .h_fill()
                        .gap(10)
                        .items_center()
                        .children(|ui| {
                            icon_tile(ui, &agent.protocol);
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.text(label)
                                    .text_size(14)
                                    .font_medium()
                                    .w_fill()
                                    .truncate();
                                ui.text(&summary).text_sm().muted().w_fill().truncate();
                            });
                            if offline {
                                badge(ui, "离线快照", t.muted_foreground);
                            } else if let Some(s) = &agent.runtime {
                                status(ui, s, false);
                            } else {
                                ui.text("未上报状态").text_sm().muted();
                            }
                            ui.icon(I::ChevronRight)
                                .size(14)
                                .text_color(t.muted_foreground);
                        });
                    ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                        .keys(&[cpui::Key::Enter, cpui::Key::Space])
                        .rounded(10.)
                        .aria_role(cpui::accesskit::Role::Button)
                        .aria_label(label)
                        .aria_description(&summary)
                        .paint(|_| {})
                })
                .0;
            open = overlay.clicked()
                || ui.key_pressed_on(&overlay, cpui::Key::Enter)
                || ui.key_pressed_on(&overlay, cpui::Key::Space);
            overlay_response = Some(overlay);
            if can_session
                && ui
                    .button("新建会话")
                    .icon(I::Plus)
                    .outline()
                    .small()
                    .disabled(offline)
                    .clicked()
            {
                session = true;
            }
        });
    (overlay_response.expect("agent row overlay"), open, session)
}

/// Where an installed program came from, from the path the host reported.
fn harness_source(info: &HarnessInfo) -> &'static str {
    if info.path.contains("/harnesses/") {
        "Aster 专用目录"
    } else {
        "你自己装的"
    }
}

/// The install method Aster can actually perform for this harness, when it has one.
fn harness_install_method(id: &str) -> Option<String> {
    Package::for_id(id).map(|package| format!("npm · {}", package.name()))
}

fn harness_summary(info: &HarnessInfo, agent_count: usize) -> String {
    let mut parts = vec![
        version_text(info).to_owned(),
        harness_source(info).to_owned(),
    ];
    if let Some(method) = harness_install_method(&info.id) {
        parts.push(method);
    }
    if agent_count > 0 {
        parts.push(format!("{agent_count} 个智能体"));
    }
    parts.join(" · ")
}

/// What the row says about the installed version, from the last real check.
/// Nothing is claimed before a check has actually answered.
fn harness_status(
    t: cpui::Theme,
    info: &HarnessInfo,
    operation: Option<&HarnessOperation>,
    offer: Option<&Offer>,
) -> Option<(&'static str, cpui::Color)> {
    if let Some(operation) = operation
        && operation.running()
    {
        return Some(("检查中…", t.muted_foreground));
    }
    let offer = operation
        .and_then(|operation| operation.offer.as_ref())
        .or(offer)?;
    Some(if offer.current_at_least(&info.version) {
        ("已是最新", t.success)
    } else {
        ("可更新", t.warning)
    })
}

fn installed_harness_row(
    ui: &mut Ui<'_>,
    info: &HarnessInfo,
    agent_count: usize,
    status: Option<(&'static str, cpui::Color)>,
) -> (cpui::Response, bool) {
    let t = ui.theme();
    let label = harness_label(info);
    let summary = harness_summary(info, agent_count);
    let (overlay, _) = ui.stack().w_fill().children_with_response(|ui| {
        ui.row()
            .w_fill()
            .gap(12)
            .items_center()
            .p(12)
            .bg(t.surface)
            .border(1, t.border)
            .rounded(12)
            .children(|ui| {
                icon_tile(ui, &info.protocol);
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(label)
                        .font_semibold()
                        .text_size(14)
                        .w_fill()
                        .truncate();
                    ui.text(&summary).text_sm().muted().w_fill().truncate();
                });
                if !info.supported {
                    badge(ui, "不受支持", t.warning);
                }
                if let Some((text, color)) = status {
                    ui.row().gap(6).items_center().children(|ui| {
                        ui.canvas(6, 6)
                            .paint(move |p| p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., color));
                        ui.text(text).text_sm().text_color(color);
                    });
                }
                ui.icon(I::ChevronRight)
                    .size(14)
                    .text_color(t.muted_foreground);
            });
        ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
            .keys(&[cpui::Key::Enter, cpui::Key::Space])
            .rounded(12)
            .aria_role(cpui::accesskit::Role::Button)
            .aria_label(label)
            .aria_description(&summary)
            .paint(|_| {})
    });
    let open = overlay.clicked()
        || ui.key_pressed_on(&overlay, cpui::Key::Enter)
        || ui.key_pressed_on(&overlay, cpui::Key::Space);
    if overlay.hovered() {
        ui.tooltip(&overlay, &summary);
    }
    (overlay, open)
}

fn missing_harness_card(
    ui: &mut Ui<'_>,
    info: &HarnessInfo,
    installable: bool,
) -> (cpui::Response, bool, bool) {
    let t = ui.theme();
    let label = harness_label(info);
    let summary = "未安装";
    let mut install = false;
    let mut open = false;
    let mut target = None;
    ui.row()
        .w_fill()
        .gap(10)
        .items_center()
        .p(12)
        .bg(t.surface)
        .border(1, t.border)
        .rounded(12)
        .children(|ui| {
            let (overlay, _) = ui.stack().w_fill().children_with_response(|ui| {
                // The padding lives inside the click target so the whole card
                // height is reachable, not just the text row.
                ui.row()
                    .w_fill()
                    .gap(10)
                    .items_center()
                    .py(11)
                    .children(|ui| {
                        icon_tile(ui, &info.protocol);
                        ui.column().w_fill().gap(3).children(|ui| {
                            ui.text(label)
                                .font_semibold()
                                .text_size(14)
                                .w_fill()
                                .truncate();
                            ui.text(summary).text_sm().muted().w_fill().truncate();
                        });
                    });
                ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                    .keys(&[cpui::Key::Enter, cpui::Key::Space])
                    .aria_role(cpui::accesskit::Role::Button)
                    .aria_label(label)
                    .aria_description(summary)
                    .paint(|_| {})
            });
            open = overlay.clicked()
                || ui.key_pressed_on(&overlay, cpui::Key::Enter)
                || ui.key_pressed_on(&overlay, cpui::Key::Space);
            target = Some(overlay);
            if installable {
                install = ui
                    .button("安装")
                    .small()
                    .outline()
                    .icon_end(I::ChevronRight)
                    .tooltip("检查 npm 官方源的正式版并核对精确包与版本")
                    .clicked();
            } else {
                ui.text("安装方式").text_sm().muted();
                ui.icon(I::ChevronRight)
                    .size(14)
                    .text_color(t.muted_foreground);
            }
        });
    (
        target.expect("harness card overlay"),
        open || install,
        install,
    )
}

fn harness_group_matches(harnesses: &[HarnessInfo], group: &HarnessGroup, query: &str) -> bool {
    query.is_empty()
        || group.label.to_lowercase().contains(query)
        || group.key.to_lowercase().contains(query)
        || group
            .members
            .iter()
            .any(|&index| harness_matches(&harnesses[index], query))
}

fn associated_agents<'a>(
    agents: &'a [AgentInfo],
    harnesses: &[HarnessInfo],
    group: &HarnessGroup,
) -> Vec<&'a AgentInfo> {
    agents
        .iter()
        .filter(|agent| {
            agent_harness(agent, harnesses).is_some_and(|harness| {
                group
                    .members
                    .iter()
                    .any(|&index| harnesses[index].id == harness.id)
            })
        })
        .collect()
}

fn empty_state(
    ui: &mut Ui<'_>,
    symbol: I,
    title: &str,
    description: &str,
    actions: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(8)
        .p(18)
        .items_center()
        .children(|ui| {
            ui.row()
                .bg(t.secondary)
                .border(1, t.border)
                .rounded(10)
                .p(10)
                .children(|ui| {
                    ui.icon(symbol).size(20).text_color(t.muted_foreground);
                });
            ui.column()
                .w_fill()
                .max_w(520.)
                .gap(5)
                .items_center()
                .children(|ui| {
                    ui.text(title).text_size(15).font_semibold();
                    ui.text(description)
                        .muted()
                        .text_sm()
                        .w_fill()
                        .line_clamp(4)
                        .text_align(cpui::Align::Center);
                });
            ui.flow()
                .w_fill()
                .gap(8)
                .justify_center()
                .items_center()
                .children(actions);
        });
}

impl Desktop {
    fn start_harness_action(&mut self, id: &str, stage: HarnessStage, action: Action) {
        if self.provider_access().is_none() {
            return;
        }
        self.fleet.harness = Some(HarnessOperation::new(id, stage));
        if !self.dispatch(action)
            && let Some(operation) = self.fleet.harness.as_mut()
        {
            operation.fail(self.error.clone());
        }
    }

    fn check_harness(&mut self, id: &str) {
        self.start_harness_action(
            id,
            HarnessStage::Checking,
            Action::HarnessCheck(id.to_owned()),
        );
    }

    /// Queue every installed harness for a version check. The host allows one
    /// operation at a time, so they run one after another.
    fn check_all_installed_harnesses(&mut self) {
        if self.provider_access().is_none() {
            return;
        }
        let harnesses = &self.view.harnesses;
        let mut ids: Vec<String> = harness_groups(harnesses)
            .iter()
            .map(|group| &harnesses[group.representative])
            .filter(|info| info.installed && info.supported)
            .map(|info| info.id.clone())
            .collect();
        ids.sort();
        self.fleet.check_queue = ids;
        self.start_next_harness_check();
    }

    /// Starts the next queued check once the previous operation has finished.
    pub(crate) fn start_next_harness_check(&mut self) {
        if self.fleet.check_queue.is_empty() || self.provider_access().is_none() {
            return;
        }
        if self
            .fleet
            .harness
            .as_ref()
            .is_some_and(|operation| operation.running())
        {
            return;
        }
        let next = self.fleet.check_queue.remove(0);
        self.check_harness(&next);
    }

    fn install_harness(&mut self, id: &str, offer: Offer) {
        self.start_harness_action(
            id,
            HarnessStage::Running(Phase::Checking),
            Action::HarnessInstall {
                id: id.to_owned(),
                offer,
            },
        );
    }

    fn apply_harness_choice(&mut self, id: &str, choice: Choice) {
        self.start_harness_action(
            id,
            HarnessStage::Running(Phase::Checking),
            Action::HarnessApply {
                id: id.to_owned(),
                choice,
            },
        );
    }

    fn cancel_harness(&mut self, id: &str) {
        if self.provider_access().is_none() {
            return;
        }
        if self.dispatch(Action::HarnessCancel(id.to_owned())) {
            if let Some(operation) = self.fleet.harness.as_mut()
                && operation.running()
            {
                operation.stage = HarnessStage::Running(Phase::Cancelled);
            }
        } else if let Some(operation) = self.fleet.harness.as_mut() {
            operation.stage = HarnessStage::Failed;
            operation.message = self.error.clone();
        }
    }

    fn choose_harness_program(&mut self, ui: &mut Ui<'_>, id: &str) {
        if self.provider_access().is_none() {
            return;
        }
        self.fleet.harness = Some(HarnessOperation::new(id, HarnessStage::Selecting));
        ui.show_file_dialog(
            ("harness-executable", self.pane, id),
            cpui::FileDialog::open_file().title("选择受信任的 Harness 可执行程序"),
        );
    }

    fn harness_management(&mut self, ui: &mut Ui<'_>, info: &HarnessInfo) {
        let t = ui.theme();
        let id = info.id.clone();
        let operation = self
            .fleet
            .harness
            .as_ref()
            .filter(|operation| operation.id == id)
            .cloned();
        panel(ui, |ui| {
            ui.text("本机安装与程序选择")
                .font_semibold()
                .text_size(14)
                .w_fill();
            match operation.map(|operation| operation.stage.clone()) {
                None => {
                    ui.text("检查 npm 官方源的正式版，确认精确包和版本后安装到 Aster 专用目录。也可以选用不在 PATH 中的本机程序。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.flow().w_fill().gap(8).children(|ui| {
                        if ui
                            .button(if info.installed {
                                "检查更新"
                            } else {
                                "检查安装"
                            })
                            .icon(I::Refresh)
                            .primary()
                            .small()
                            .clicked()
                        {
                            self.check_harness(&id);
                        }
                        if ui
                            .button("选择 PATH 外程序…")
                            .icon(I::FolderOpen)
                            .outline()
                            .small()
                            .clicked()
                        {
                            self.choose_harness_program(ui, &id);
                        }
                    });
                }
                Some(HarnessStage::Offer) => {
                    let offer = self
                        .fleet
                        .harness
                        .as_ref()
                        .and_then(|operation| operation.offer.clone());
                    if let Some(offer) = offer {
                        ui.text(
                            "请核对即将安装的精确包与版本。下载后还会校验清单、入口和程序版本。",
                        )
                        .text_sm()
                        .w_fill();
                        meta_row(ui, "包", offer.package().name(), 1);
                        meta_row(ui, "版本", &offer.version(), 1);
                        meta_row(ui, "当前", version_text(info), 1);
                        if offer.current_at_least(&info.version) {
                            ui.text("当前版本已不低于此正式版；继续将重新安装同一版本。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                        ui.flow().w_fill().gap(8).children(|ui| {
                            if ui
                                .button("确认安装此版本")
                                .icon(I::Download)
                                .primary()
                                .small()
                                .clicked()
                            {
                                self.install_harness(&id, offer);
                            }
                            if ui.button("关闭").ghost().small().clicked() {
                                self.fleet.harness = None;
                            }
                        });
                    }
                }
                Some(HarnessStage::Selecting) => {
                    ui.text("请在系统文件对话框中选择程序。仅选择路径不会执行它；应用前还需核对目标路径。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                Some(HarnessStage::Choice) => {
                    let choice = self
                        .fleet
                        .harness
                        .as_ref()
                        .and_then(|operation| operation.choice.clone());
                    if let Some(choice) = choice {
                        ui.text(
                            "确认后，Aster 将使用此 PATH 外程序并重新扫描目录。只选择可信程序。",
                        )
                        .text_sm()
                        .text_color(t.warning)
                        .w_fill();
                        let target = choice
                            .target()
                            .map(|path| path.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        meta_row(ui, "目标", &target, 3);
                        ui.flow().w_fill().gap(8).children(|ui| {
                            if ui.button("确认使用此程序").primary().small().clicked() {
                                self.apply_harness_choice(&id, choice);
                            }
                            if ui.button("重新选择").outline().small().clicked() {
                                self.choose_harness_program(ui, &id);
                            }
                            if ui.button("关闭").ghost().small().clicked() {
                                self.fleet.harness = None;
                            }
                        });
                    }
                }
                Some(
                    stage @ (HarnessStage::Checking
                    | HarnessStage::Choosing
                    | HarnessStage::Running(_)),
                ) => {
                    let phase = match stage {
                        HarnessStage::Running(phase) => phase,
                        _ => Phase::Checking,
                    };
                    let text = match phase {
                        Phase::Checking if stage == HarnessStage::Choosing => {
                            "正在核对本机程序路径…"
                        }
                        Phase::Checking => "正在检查版本或准备专用目录…",
                        Phase::Downloading => "正在从 npm 官方源下载已确认的版本…",
                        Phase::Verifying => "正在校验包清单、程序入口和版本…",
                        Phase::Activating => "正在切换并重新扫描目录；此阶段不可取消…",
                        Phase::Cancelled => "正在取消并清理临时文件…",
                    };
                    ui.text(text).text_sm().w_fill();
                    if !matches!(phase, Phase::Activating | Phase::Cancelled)
                        && ui.button("取消").icon(I::Close).outline().small().clicked()
                    {
                        self.cancel_harness(&id);
                    }
                }
                Some(HarnessStage::Succeeded) => {
                    let message = self
                        .fleet
                        .harness
                        .as_ref()
                        .map(|operation| operation.message.as_str())
                        .unwrap_or_default();
                    ui.text(message).text_sm().text_color(t.success).w_fill();
                    if ui.button("再次检查").outline().small().clicked() {
                        self.check_harness(&id);
                    }
                }
                Some(HarnessStage::Failed) => {
                    let (message, offer) = self
                        .fleet
                        .harness
                        .as_ref()
                        .map(|operation| (operation.message.clone(), operation.offer.clone()))
                        .unwrap_or_default();
                    ui.text(message).text_sm().text_color(t.danger).w_fill();
                    ui.text("操作未成功。可重试已确认的版本，或重新检查；激活或重扫失败时引擎会尝试恢复原版本。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.flow().w_fill().gap(8).children(|ui| {
                        if let Some(offer) = offer
                            && ui.button("重试此版本").primary().small().clicked()
                        {
                            self.install_harness(&id, offer);
                        }
                        if ui.button("重新检查").outline().small().clicked() {
                            self.check_harness(&id);
                        }
                        if ui.button("选择本机程序").outline().small().clicked() {
                            self.choose_harness_program(ui, &id);
                        }
                    });
                }
                Some(HarnessStage::Cancelled) => {
                    ui.text("操作已取消，临时文件已清理，当前选择未更改。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    if ui.button("重新检查").outline().small().clicked() {
                        self.check_harness(&id);
                    }
                }
            }
        });
    }

    pub(crate) fn open_fleet_view(&mut self, view: FleetView) {
        self.open(Page::Agents);
        if view == FleetView::Harness {
            self.fleet.view = FleetView::Harness;
        }
    }

    pub(crate) fn open_harness_detail(&mut self, id: &str) {
        self.open_fleet_view(FleetView::Harness);
        let key = resolve_harness_key(&self.view.harnesses, id);
        self.fleet.detail = Some(FleetDetail::Harness(key));
    }

    pub(crate) fn focus_fleet_search(&mut self) {
        if self.fleet.view != FleetView::Harness {
            self.fleet.switch_view(FleetView::Harness);
        }
        self.fleet.detail = None;
        self.fleet.selection = None;
        self.fleet.search_focus = true;
    }

    pub fn agents(&mut self, ui: &mut Ui<'_>) {
        self.fleet_content(ui, false);
    }

    // Settings has its own selection, detail history and search. Harness jobs
    // still belong to the host and continue after the settings panel closes.
    fn swap_settings_fleet(&mut self) {
        let settings = &mut self.settings_scope.fleet;
        let active = &mut self.fleet;
        mem::swap(&mut settings.harness, &mut active.harness);
        mem::swap(&mut settings.offers, &mut active.offers);
        mem::swap(&mut settings.check_queue, &mut active.check_queue);
        mem::swap(settings, active);
    }

    pub(crate) fn settings_fleet(&mut self, ui: &mut Ui<'_>, view: FleetView, entering: bool) {
        self.swap_settings_fleet();
        if entering {
            self.fleet.reset_to_agents();
            self.fleet.view = view;
            self.dispatch(Action::Refresh);
        }
        self.fleet_content(ui, true);
        self.swap_settings_fleet();
    }

    fn fleet_content(&mut self, ui: &mut Ui<'_>, embedded: bool) {
        let admin = self.view.role.can_shell() && !self.offline;
        let local = self.provider_access().cloned();
        let can_add = local.is_some();
        let can_manage_harness = local.is_some();
        let local_host = !self.offline
            && self.local_agents.is_some()
            && self.managed_address.as_deref() == Some(self.address.as_str());
        let offline = self.offline;
        let can_run = !embedded && self.view.role.can_run();
        let mut command: Option<Action> = None;
        let mut configure: Option<Option<String>> = None;
        let mut new_session: Option<String> = None;
        let mut open_hosts = false;
        let mut rescan = false;
        let mut go_back = false;
        let mut clear_query = false;
        let mut check_all = false;
        let mut install_now: Option<String> = None;
        let mut switch_view: Option<FleetView> = None;
        // (target view, detail, whether opening it switches views and clears search)
        let mut next_detail: Option<(FleetView, FleetDetail, bool)> = None;
        let search_had_focus = self.fleet.search_focused;
        let mut draft_query = self.fleet.query.clone();
        let mut search_input: Option<cpui::Response> = None;
        let mut row_targets: Vec<(String, cpui::Response)> = Vec::new();

        let render = |ui: &mut Ui<'_>| {
            let t = ui.theme();
            if let Some(detail) = self.fleet.detail.clone() {
                if ui
                    .button("返回")
                    .icon(I::ArrowLeft)
                    .ghost()
                    .small()
                    .clicked()
                {
                    go_back = true;
                }
                match detail {
                    FleetDetail::Agent(name) => {
                        let found = self
                            .view
                            .agent_details
                            .iter()
                            .find(|agent| agent.name == name)
                            .cloned();
                        if let Some(agent) = found {
                            let harness = agent_harness(&agent, &self.view.harnesses).cloned();
                            let label = agent_label(&agent, harness.as_ref()).to_owned();
                            panel(ui, |ui| {
                                ui.row().w_fill().gap(10).items_center().children(|ui| {
                                    icon_tile(ui, &agent.protocol);
                                    ui.column().w_fill().gap(3).children(|ui| {
                                        ui.text(&label)
                                            .font_semibold()
                                            .text_size(18)
                                            .w_fill()
                                            .truncate();
                                        let mut sub = Vec::new();
                                        if agent.name != label {
                                            sub.push(agent.name.as_str());
                                        }
                                        sub.push(protocol_label(&agent.protocol));
                                        sub.push(if agent.discovered {
                                            "自动发现"
                                        } else {
                                            "配置文件"
                                        });
                                        ui.text(sub.join(" · "))
                                            .text_sm()
                                            .muted()
                                            .w_fill()
                                            .truncate();
                                    });
                                    if offline {
                                        badge(ui, "离线快照", t.muted_foreground);
                                    } else if let Some(s) = &agent.runtime {
                                        status(ui, s, false);
                                    } else {
                                        ui.text("未上报状态").text_sm().muted();
                                    }
                                });
                                ui.flow().w_fill().gap(8).items_center().children(|ui| {
                                    if can_run
                                        && self.view.agents.contains(&agent.name)
                                        && ui
                                            .button("新建会话")
                                            .icon(I::Plus)
                                            .primary()
                                            .small()
                                            .disabled(offline)
                                            .clicked()
                                    {
                                        new_session = Some(agent.name.clone());
                                    }
                                    if admin && let Some(s) = &agent.runtime {
                                        let (caption, glyph, hint, op) = if s.enabled {
                                            (
                                                "暂停",
                                                I::Pause,
                                                "允许当前任务结束，暂停领取新任务",
                                                Op::Drain,
                                            )
                                        } else {
                                            ("恢复", I::Play, "恢复排队任务的调度", Op::Resume)
                                        };
                                        if ui
                                            .button(caption)
                                            .icon(glyph)
                                            .outline()
                                            .small()
                                            .tooltip(hint)
                                            .clicked()
                                        {
                                            command = Some(Action::Run(Call::ControlAgent {
                                                agent: agent.name.clone(),
                                                revision: s.revision,
                                                action: op,
                                            }));
                                        }
                                    }
                                    if admin
                                        && local
                                            .as_ref()
                                            .is_some_and(|local| local.contains(&agent.name))
                                        && ui
                                            .button("编辑")
                                            .icon(I::Edit)
                                            .outline()
                                            .small()
                                            .tooltip("编辑本机 Agent 与模型配置")
                                            .clicked()
                                    {
                                        configure = Some(Some(agent.name.clone()));
                                    }
                                    if let Some(harness) = &harness
                                        && ui
                                            .button(format!(
                                                "查看 Harness：{}",
                                                harness_label(harness)
                                            ))
                                            .icon(I::Layers)
                                            .outline()
                                            .small()
                                            .clicked()
                                    {
                                        next_detail = Some((
                                            FleetView::Harness,
                                            FleetDetail::Harness(resolve_harness_key(
                                                &self.view.harnesses,
                                                &harness.id,
                                            )),
                                            true,
                                        ));
                                    }
                                });
                            });

                            panel(ui, |ui| {
                                ui.text("运行指标").font_semibold().text_size(14).w_fill();
                                if let Some(s) = &agent.runtime {
                                    usage(ui, s);
                                } else {
                                    ui.text("尚未收到此智能体的运行指标。")
                                        .text_sm()
                                        .muted()
                                        .w_fill();
                                }
                            });

                            panel(ui, |ui| {
                                ui.text("程序与配置").font_semibold().text_size(14).w_fill();
                                meta_row(ui, "协议", protocol_label(&agent.protocol), 1);
                                let model = agent_model_name(&agent);
                                meta_row(
                                    ui,
                                    "模型",
                                    if model.is_empty() {
                                        "使用程序默认配置"
                                    } else {
                                        &model
                                    },
                                    1,
                                );
                                if let Some(harness) = &harness {
                                    meta_row(ui, "版本", version_text(harness), 1);
                                    meta_row(ui, "路径", path_text(harness), 2);
                                    if !harness.path.trim().is_empty()
                                        && ui
                                            .button("复制路径")
                                            .icon(I::Copy)
                                            .outline()
                                            .small()
                                            .clicked()
                                    {
                                        ui.copy_text(&harness.path);
                                    }
                                }
                            });

                            if admin && let Some(latest) = agent.runtime.as_ref() {
                                panel(ui, |ui| {
                                    ui.text("并发与进程管理")
                                        .font_semibold()
                                        .text_size(14)
                                        .w_fill();
                                    if self
                                        .fleet
                                        .selection
                                        .as_ref()
                                        .is_none_or(|s| s.name != agent.name)
                                    {
                                        self.fleet.selection =
                                            Some(Selection::new(&agent.name, latest));
                                    }
                                    if let Some(selection) = self.fleet.selection.as_mut()
                                        && let Some(call) = selection.editor(ui, latest)
                                    {
                                        command = Some(Action::Run(call));
                                    }
                                });
                            } else if !admin {
                                ui.text("当前连接无法管理此 Agent。请重新连接并核对设备权限。")
                                    .text_sm()
                                    .muted()
                                    .w_fill();
                            }
                        } else {
                            ui.text("未找到此智能体，可能已被移除或尚未同步。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                    }
                    FleetDetail::Harness(id) => {
                        let groups = harness_groups(&self.view.harnesses);
                        if let Some(group) = find_harness_group(&groups, &self.view.harnesses, &id)
                        {
                            let info = self.view.harnesses[group.representative].clone();
                            let label = group.label.clone();
                            let mut protocols = Vec::new();
                            for &index in &group.members {
                                let member = &self.view.harnesses[index];
                                let transport = protocol_label(&member.protocol);
                                let text = if transport == member.protocol {
                                    transport.to_owned()
                                } else {
                                    format!("{}（{}）", transport, member.protocol)
                                };
                                if !protocols.contains(&text) {
                                    protocols.push(text);
                                }
                            }
                            let protocol_text = protocols.join("、");
                            panel(ui, |ui| {
                                ui.row().w_fill().gap(10).items_center().children(|ui| {
                                    icon_tile(ui, &info.protocol);
                                    ui.column().w_fill().gap(3).children(|ui| {
                                        ui.text(&label)
                                            .font_semibold()
                                            .text_size(18)
                                            .w_fill()
                                            .truncate();
                                        ui.text(if info.provider.trim().is_empty() {
                                            protocol_label(&info.protocol).to_owned()
                                        } else {
                                            format!(
                                                "{} · {}",
                                                info.provider,
                                                protocol_label(&info.protocol)
                                            )
                                        })
                                        .text_sm()
                                        .muted()
                                        .w_fill()
                                        .truncate();
                                    });
                                    if info.installed {
                                        if !info.supported {
                                            badge(ui, "不受支持", t.warning);
                                        } else {
                                            badge(
                                                ui,
                                                "已安装",
                                                if offline {
                                                    t.muted_foreground
                                                } else {
                                                    t.success
                                                },
                                            );
                                        }
                                    } else {
                                        ui.text("未安装").text_sm().muted();
                                    }
                                });
                                meta_row(ui, "程序", &info.command, 1);
                                meta_row(ui, "来源", &info.provider, 1);
                            });

                            panel(ui, |ui| {
                                ui.text("协议与版本").font_semibold().text_size(14).w_fill();
                                meta_row(ui, "协议", &protocol_text, 1);
                                meta_row(ui, "版本", version_text(&info), 1);
                                meta_row(ui, "路径", path_text(&info), 2);
                                if !info.path.trim().is_empty()
                                    && ui
                                        .button("复制路径")
                                        .icon(I::Copy)
                                        .outline()
                                        .small()
                                        .clicked()
                                {
                                    ui.copy_text(&info.path);
                                }
                                meta_row(
                                    ui,
                                    "支持",
                                    if info.supported {
                                        "受支持（supported=true）"
                                    } else {
                                        "不受支持（supported=false）"
                                    },
                                    1,
                                );
                                if !info.supported {
                                    ui.text("此 Harness 当前不受支持，仅供查看程序与安装信息。")
                                        .text_sm()
                                        .w_fill()
                                        .text_color(t.warning);
                                }
                            });

                            if can_manage_harness && info.supported {
                                self.harness_management(ui, &info);
                            }

                            panel(ui, |ui| {
                                ui.text("安装提示").font_semibold().text_size(14).w_fill();
                                let hint = if info.install_hint.trim().is_empty() {
                                    FALLBACK_INSTALL_HINT
                                } else {
                                    info.install_hint.as_str()
                                };
                                ui.text(hint).w_fill().line_clamp(8);
                                if offline {
                                    ui.text("当前为离线快照。重新连接后再重新检测安装结果。")
                                        .text_sm()
                                        .muted()
                                        .w_fill();
                                } else {
                                    ui.text(if local_host {
                                        "在系统中完成安装后，点击“重新加载环境”重新检测。"
                                    } else {
                                        "在服务器上完成安装后，点击“刷新状态”更新目录。"
                                    })
                                    .text_sm()
                                    .muted()
                                    .w_fill();
                                    if rescan_button(ui, local_host) {
                                        rescan = true;
                                    }
                                }
                            });

                            panel(ui, |ui| {
                                let related = associated_agents(
                                    &self.view.agent_details,
                                    &self.view.harnesses,
                                    group,
                                );
                                let labels: Vec<String> = related
                                    .iter()
                                    .map(|agent| {
                                        agent_label(
                                            agent,
                                            agent_harness(agent, &self.view.harnesses),
                                        )
                                        .to_owned()
                                    })
                                    .collect();
                                ui.row().w_fill().gap(8).items_center().children(|ui| {
                                    ui.text("关联 Agent").font_semibold().text_size(14);
                                    ui.text(format!("{} 个", related.len())).text_sm().muted();
                                });
                                if related.is_empty() {
                                    ui.text("暂无关联的已注册智能体实例。手工 Profile 不会自动关联到此程序。")
                                        .text_sm()
                                        .muted()
                                        .w_fill();
                                } else {
                                    for (agent, base_label) in related.iter().zip(&labels) {
                                        let caption = if labels
                                            .iter()
                                            .filter(|label| *label == base_label)
                                            .count()
                                            > 1
                                        {
                                            format!("{} · {}", base_label, agent.name)
                                        } else {
                                            base_label.clone()
                                        };
                                        if ui
                                            .button(caption)
                                            .icon_end(I::ChevronRight)
                                            .outline()
                                            .w_fill()
                                            .clicked()
                                        {
                                            next_detail = Some((
                                                FleetView::Agents,
                                                FleetDetail::Agent(agent.name.clone()),
                                                true,
                                            ));
                                        }
                                    }
                                }
                            });
                        } else {
                            ui.text("未找到此 Harness，可能已不在当前目录中。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                    }
                }
            } else {
                let view = self.fleet.view;
                let subtitle = match view {
                    FleetView::Agents => {
                        let list = &self.view.agent_details;
                        let paused = list
                            .iter()
                            .filter(|a| a.runtime.as_ref().is_some_and(|s| !s.enabled))
                            .count();
                        format!("{} 个已注册智能体实例 · {} 个暂停调度", list.len(), paused)
                    }
                    FleetView::Harness => {
                        "智能体依赖的底层程序。优先用你已装的，没有时再替你装。".to_owned()
                    }
                };
                let mut next_tab = view;
                if embedded {
                    crate::pages::settings_ui::tab_header(ui, view.title(), &subtitle);
                } else {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        ui.column().w_fill().children(|ui| {
                            heading(ui, view.title(), &subtitle);
                        });
                        ui.tabs(&mut next_tab, &FLEET_TABS);
                    });
                }
                if next_tab != view {
                    switch_view = Some(next_tab);
                }

                if view != FleetView::Agents || !self.view.agent_details.is_empty() {
                    ui.flow().w_fill().gap(8).items_center().children(|ui| {
                        if view == FleetView::Agents && can_add && add_agent_button(ui) {
                            configure = Some(None);
                        }
                        if !offline && rescan_button(ui, local_host) {
                            rescan = true;
                        }
                    });
                }

                if let Some(local) = &local
                    && local.skipped > 0
                {
                    ui.text(format!(
                        "有 {} 个本机配置未能载入，请检查程序、密钥文件和模型地址。",
                        local.skipped
                    ))
                    .text_sm()
                    .w_fill()
                    .text_color(t.warning);
                }

                if view == FleetView::Agents {
                    let list = &self.view.agent_details;
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text("智能体实例").font_semibold().text_size(16);
                        ui.text(format!("{} 个", list.len())).text_sm().muted();
                    });
                    if list.is_empty() {
                        if offline {
                            empty_state(
                                ui,
                                I::Alert,
                                "连接已断开",
                                "连接已断开，暂时没有可显示的智能体离线快照。请通过连接设置重新连接后查看。",
                                |ui| {
                                    if ui.button("连接设置").icon(I::Server).primary().clicked()
                                    {
                                        open_hosts = true;
                                    }
                                },
                            );
                        } else {
                            let description = if local_host {
                                "这台电脑还没有可调度的 Agent。可添加 Agent，或点击“重新加载环境”重新检测本机已安装的程序。"
                            } else {
                                "此服务器还没有可调度的 Agent。远程连接下请点击“刷新状态”更新服务器状态；程序需在服务器上安装。"
                            };
                            empty_state(ui, I::Cpu, "还没有智能体", description, |ui| {
                                if can_add {
                                    if add_agent_button(ui) {
                                        configure = Some(None);
                                    }
                                    if rescan_button(ui, local_host) {
                                        rescan = true;
                                    }
                                } else if ui
                                    .button(if local_host {
                                        "重新加载环境"
                                    } else {
                                        "刷新状态"
                                    })
                                    .icon(I::Refresh)
                                    .primary()
                                    .clicked()
                                {
                                    rescan = true;
                                }
                            });
                        }
                    } else {
                        ui.column().w_fill().gap(4).children(|ui| {
                            for agent in list {
                                let harness = agent_harness(agent, &self.view.harnesses);
                                let label = agent_label(agent, harness);
                                let can_session = can_run && self.view.agents.contains(&agent.name);
                                ui.key(&agent.name, |ui| {
                                    let (response, open, session) =
                                        agent_row(ui, agent, label, offline, can_session);
                                    row_targets.push((format!("agent:{}", agent.name), response));
                                    if open {
                                        next_detail = Some((
                                            FleetView::Agents,
                                            FleetDetail::Agent(agent.name.clone()),
                                            false,
                                        ));
                                    }
                                    if session {
                                        new_session = Some(agent.name.clone());
                                    }
                                });
                            }
                        });
                    }
                } else {
                    let harnesses = &self.view.harnesses;
                    if harnesses.is_empty() {
                        ui.text(if offline {
                            "连接后可查看 Harness 目录与安装提示。"
                        } else {
                            "当前服务器未返回 Harness 目录信息。可刷新状态或检查 Server 版本。"
                        })
                        .text_sm()
                        .muted()
                        .w_fill();
                    }
                    let groups = harness_groups(harnesses);
                    let q = draft_query.trim().to_lowercase();
                    let by_label = |a: &&HarnessGroup, b: &&HarnessGroup| {
                        a.label.cmp(&b.label).then_with(|| a.key.cmp(&b.key))
                    };
                    let mut installed: Vec<&HarnessGroup> = groups
                        .iter()
                        .filter(|group| harnesses[group.representative].installed)
                        .collect();
                    installed.sort_by(by_label);
                    let mut missing_all: Vec<&HarnessGroup> = groups
                        .iter()
                        .filter(|group| !harnesses[group.representative].installed)
                        .collect();
                    missing_all.sort_by(by_label);
                    let matched_missing: Vec<&HarnessGroup> = missing_all
                        .iter()
                        .copied()
                        .filter(|group| harness_group_matches(harnesses, group, &q))
                        .collect();

                    // Installed: one full-width row each, with the real check status.
                    ui.column().w_fill().gap(10).children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(format!("已安装 · {}", installed.len()))
                                .font_semibold()
                                .text_size(16);
                            ui.spacer();
                            if can_manage_harness {
                                let busy = self
                                    .fleet
                                    .harness
                                    .as_ref()
                                    .is_some_and(|operation| operation.running())
                                    || !self.fleet.check_queue.is_empty();
                                if ui
                                    .button(if busy { "检查中…" } else { "检查更新" })
                                    .icon(I::Refresh)
                                    .outline()
                                    .small()
                                    .disabled(busy || installed.is_empty())
                                    .tooltip("逐个检查已安装 Harness 的 npm 正式版")
                                    .clicked()
                                {
                                    check_all = true;
                                }
                            }
                        });
                        if installed.is_empty() {
                            ui.text("尚未检测到已安装的 Harness。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        } else {
                            ui.column().w_fill().gap(10).children(|ui| {
                                for group in &installed {
                                    let info = &harnesses[group.representative];
                                    let count = associated_agents(
                                        &self.view.agent_details,
                                        harnesses,
                                        group,
                                    )
                                    .len();
                                    let operation = self
                                        .fleet
                                        .harness
                                        .as_ref()
                                        .filter(|operation| operation.id == info.id);
                                    let status = if can_manage_harness {
                                        harness_status(
                                            ui.theme(),
                                            info,
                                            operation,
                                            self.fleet.offers.get(&info.id),
                                        )
                                    } else {
                                        None
                                    };
                                    ui.key(&group.key, |ui| {
                                        let (response, open) =
                                            installed_harness_row(ui, info, count, status);
                                        row_targets
                                            .push((format!("harness:{}", group.key), response));
                                        if open {
                                            next_detail = Some((
                                                FleetView::Harness,
                                                FleetDetail::Harness(group.key.clone()),
                                                false,
                                            ));
                                        }
                                    });
                                }
                            });
                        }
                    });

                    // Not installed: two columns of cards, each with a real install entry.
                    ui.column().w_fill().gap(10).children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(format!("未安装 · {}", missing_all.len()))
                                .font_semibold()
                                .text_size(16);
                            if !q.is_empty() {
                                ui.text(format!(
                                    "匹配 {} / {}",
                                    matched_missing.len(),
                                    missing_all.len()
                                ))
                                .text_sm()
                                .muted();
                            }
                            ui.spacer();
                            let search_width = if embedded {
                                (ui.available_width() - 184.).clamp(100., 260.)
                            } else {
                                260.
                            };
                            let input = ui
                                .text_input(&mut draft_query)
                                .icon(I::Search)
                                .placeholder("搜索 Harness")
                                .clearable()
                                .small()
                                .w(search_width)
                                .response();
                            search_input = Some(input);
                        });
                        if matched_missing.is_empty() {
                            if missing_all.is_empty() {
                                ui.text(if harnesses.is_empty() {
                                    "暂无未安装的目录项。"
                                } else {
                                    "所有 Harness 均已安装。"
                                })
                                .text_sm()
                                .muted()
                                .w_fill();
                            } else {
                                ui.row().w_fill().gap(10).items_center().children(|ui| {
                                    ui.text("没有匹配的 Harness").text_sm().muted().w_fill();
                                    if ui.button("清除搜索").small().outline().clicked() {
                                        clear_query = true;
                                    }
                                });
                            }
                        } else {
                            ui.grid(420).gap(12).children(|ui| {
                                for group in &matched_missing {
                                    let info = &harnesses[group.representative];
                                    let installable = can_manage_harness
                                        && info.supported
                                        && Package::for_id(&info.id).is_some();
                                    ui.key(&group.key, |ui| {
                                        let (response, open, install) =
                                            missing_harness_card(ui, info, installable);
                                        row_targets
                                            .push((format!("harness:{}", group.key), response));
                                        if open {
                                            next_detail = Some((
                                                FleetView::Harness,
                                                FleetDetail::Harness(group.key.clone()),
                                                false,
                                            ));
                                        }
                                        if install {
                                            install_now = Some(info.id.clone());
                                        }
                                    });
                                }
                            });
                        }
                    });
                }
            }

            // Policy note appears once per screen, in the footer rather than the subtitle.
            ui.column().w_fill().gap(4).pt(6).children(|ui| {
                match self.fleet.view {
                    FleetView::Agents => {
                        if ui
                            .button("要用别的程序，到 Harness 里查看")
                            .link()
                            .clicked()
                        {
                            switch_view = Some(FleetView::Harness);
                        }
                    }
                    FleetView::Harness => {
                        if ui.button("查看智能体实例").link().clicked() {
                            switch_view = Some(FleetView::Agents);
                        }
                    }
                }
                ui.text(if local_host {
                    LOCAL_INSTALL_POLICY
                } else {
                    INSTALL_POLICY
                })
                .text_sm()
                .muted()
                .w_fill();
            });
        };
        if embedded {
            crate::pages::settings_ui::settings_list(ui, render);
        } else {
            page(ui, render);
        }

        let picker = self
            .fleet
            .harness
            .as_ref()
            .filter(|operation| operation.stage == HarnessStage::Selecting)
            .map(|operation| operation.id.clone());
        if let Some(id) = picker {
            let paths = ui
                .file_dialog_result(("harness-executable", self.pane, &id))
                .map(<[PathBuf]>::to_vec);
            if let Some(paths) = paths {
                match paths.as_slice() {
                    [path] => {
                        let path = path.clone();
                        self.start_harness_action(
                            &id,
                            HarnessStage::Choosing,
                            Action::HarnessChoose {
                                id: id.clone(),
                                path,
                            },
                        );
                    }
                    _ => self.fleet.harness = None,
                }
            }
        }

        if draft_query != self.fleet.query {
            self.fleet.query = draft_query;
        }
        if clear_query {
            self.fleet.query.clear();
            self.fleet.search_focus = true;
        }
        if let Some(view) = switch_view {
            self.fleet.switch_view(view);
        }
        if go_back {
            if let Some(previous) = self.fleet.back.pop() {
                self.fleet.view = previous.view;
                self.fleet.detail = Some(previous.detail);
                self.fleet.query = previous.query;
                self.fleet.restore_focus = None;
            } else {
                let key = match self.fleet.detail.take() {
                    Some(FleetDetail::Agent(name)) => Some(format!("agent:{name}")),
                    Some(FleetDetail::Harness(id)) => Some(format!(
                        "harness:{}",
                        resolve_harness_key(&self.view.harnesses, &id)
                    )),
                    None => None,
                };
                self.fleet.restore_focus = key;
            }
            self.fleet.selection = None;
        }
        if let Some((view, detail, clears_search)) = next_detail {
            if clears_search {
                let previous = self.fleet.detail.clone().map(|detail| FleetReturn {
                    view: self.fleet.view,
                    detail,
                    query: self.fleet.query.clone(),
                });
                let history = std::mem::take(&mut self.fleet.back);
                self.fleet.switch_view(view);
                self.fleet.back = history;
                if let Some(previous) = previous {
                    self.fleet.back.push(previous);
                }
                self.fleet.query.clear();
            }
            self.fleet.selection = match &detail {
                FleetDetail::Agent(name) => self
                    .view
                    .agent_details
                    .iter()
                    .find(|agent| &agent.name == name)
                    .and_then(|agent| agent.runtime.as_ref())
                    .map(|state| Selection::new(name, state)),
                FleetDetail::Harness(_) => None,
            };
            self.fleet.view = view;
            self.fleet.detail = Some(detail);
            self.fleet.restore_focus = None;
        }
        let mut search_is_focused = false;
        if let Some(search) = &search_input {
            search_is_focused = search.focused();
            if self.fleet.search_focus {
                ui.focus(search);
                search_is_focused = true;
                self.fleet.search_focus = false;
            }
            if ui.key_pressed(cpui::Key::Escape) {
                let composing = ui
                    .ime_on(search)
                    .is_some_and(|ime| !ime.preedit().is_empty());
                if !composing && !self.fleet.query.is_empty() {
                    ui.take_key(cpui::Key::Escape);
                    self.fleet.query.clear();
                    if search_had_focus || search_is_focused {
                        ui.focus(search);
                        search_is_focused = true;
                    }
                }
            }
        }
        self.fleet.search_focused = search_is_focused;
        if let Some(key) = self.fleet.restore_focus.clone()
            && let Some((_, target)) = row_targets.iter().find(|(k, _)| k == &key)
        {
            ui.focus(target);
            self.fleet.restore_focus = None;
        }

        if let Some(item) = configure {
            self.local_agent_settings(ui, item.as_deref());
        }
        if check_all {
            self.check_all_installed_harnesses();
        }
        if let Some(id) = install_now {
            // The install entry opens the detail page, where the exact package
            // and version are confirmed before anything is downloaded.
            if embedded {
                self.fleet.switch_view(FleetView::Harness);
                let key = resolve_harness_key(&self.view.harnesses, &id);
                self.fleet.detail = Some(FleetDetail::Harness(key));
            } else {
                self.open_harness_detail(&id);
            }
            self.check_harness(&id);
        }
        if let Some(agent) = new_session {
            self.start_project_draft(ui, None, Some(&agent));
        }
        if open_hosts {
            self.open_computers();
        }
        if rescan && !self.offline {
            self.dispatch(if local_host {
                Action::Rescan
            } else {
                Action::Refresh
            });
        }
        if let Some(cmd) = command {
            self.dispatch(cmd);
        }
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    fn info(id: &str, installed: bool, version: &str, path: &str) -> HarnessInfo {
        HarnessInfo {
            id: id.into(),
            label: id.into(),
            command: id.into(),
            protocol: "acp".into(),
            provider: String::new(),
            supported: true,
            installed,
            version: version.into(),
            path: path.into(),
            install_hint: String::new(),
        }
    }

    #[test]
    fn installed_rows_report_the_real_source_and_install_method() {
        let system = info("pi", true, "1.12.0", "/usr/local/bin/pi");
        let summary = harness_summary(&system, 1);
        assert!(summary.starts_with("1.12.0 · 你自己装的"), "{summary}");
        assert!(summary.ends_with("1 个智能体"), "{summary}");
        assert_eq!(harness_source(&system), "你自己装的");

        let managed = info(
            "pi",
            true,
            "1.12.0",
            "/host/harnesses/pi/release-abc/entry.js",
        );
        assert_eq!(harness_source(&managed), "Aster 专用目录");

        let unknown = info("not-a-package", true, "2.0.0", "/opt/bin/tool");
        assert_eq!(harness_summary(&unknown, 0), "2.0.0 · 你自己装的");
        assert!(harness_install_method("not-a-package").is_none());
    }

    #[test]
    fn an_install_entry_only_exists_for_a_package_aster_can_install() {
        assert!(harness_install_method("pi").is_some());
        assert!(harness_install_method("codex-cli").is_some());
        assert!(harness_install_method("gemini").is_some());
        assert!(harness_install_method("definitely-not-a-harness").is_none());
    }

    #[test]
    fn harness_groups_collapse_transport_profiles_into_concise_products() {
        let mut items: Vec<HarnessInfo> = aster_runtime::HARNESSES
            .iter()
            .map(|profile| HarnessInfo {
                id: profile.id.into(),
                // Simulate an older server still sending transport-suffixed labels.
                label: format!("{} ACP", profile.label),
                command: profile.command.into(),
                protocol: profile.protocol.into(),
                provider: profile.provider.into(),
                supported: profile.supported,
                installed: profile.id == "pi",
                version: if profile.id == "pi" {
                    "1.12.0".into()
                } else {
                    String::new()
                },
                path: if profile.id == "pi" {
                    "/usr/local/bin/pi".into()
                } else {
                    String::new()
                },
                install_hint: profile.install_hint.into(),
            })
            .collect();
        let groups = harness_groups(&items);
        assert_eq!(groups.len(), 4);
        let find = |key: &str| {
            groups
                .iter()
                .find(|group| group.key == key)
                .unwrap_or_else(|| panic!("missing group {key}"))
        };
        assert_eq!(find("pi").label, "Pi");
        assert!(items[find("pi").representative].label.contains("ACP"));
        assert_eq!(find("claude").label, "Claude Code");
        assert_eq!(find("claude").members.len(), 2);
        assert_eq!(
            items[find("claude").representative].id,
            "claude-cli",
            "uninstalled Claude Code targets the official program, not its ACP adapter"
        );
        assert_eq!(find("codex").label, "Codex");
        assert_eq!(find("codex").members.len(), 3);
        let codex_rep = &items[find("codex").representative];
        assert_eq!(codex_rep.id, "codex-app");
        assert_eq!(
            Package::for_id(&codex_rep.id).unwrap().name(),
            "@openai/codex"
        );
        assert!(!harnesses_group_installed(&items, &groups, "codex"));
        assert_eq!(resolve_harness_key(&items, "codex-cli"), "codex");
        assert_eq!(resolve_harness_key(&items, "codex"), "codex");

        // Only the ACP adapter present: group reports installed and represents that copy.
        for item in &mut items {
            if item.id == "codex" {
                item.installed = true;
                item.version = "2.0.0".into();
            }
        }
        let groups = harness_groups(&items);
        let codex = groups.iter().find(|group| group.key == "codex").unwrap();
        assert!(harnesses_group_installed(&items, &groups, "codex"));
        assert_eq!(items[codex.representative].id, "codex");

        // When the primary `codex` binary is installed too, it represents the group.
        for item in &mut items {
            if item.id == "codex-app" {
                item.installed = true;
                item.version = "0.9.0".into();
            }
        }
        let groups = harness_groups(&items);
        let codex = groups.iter().find(|group| group.key == "codex").unwrap();
        assert_eq!(items[codex.representative].id, "codex-app");
        assert_eq!(items[codex.representative].version, "0.9.0");

        let mut agent = AgentInfo {
            name: "codex".into(),
            model: String::new(),
            provider: "OpenAI".into(),
            protocol: "acp".into(),
            discovered: true,
            runtime: None,
        };
        let agents = vec![
            agent.clone(),
            {
                agent.name = "codex-app".into();
                agent.protocol = "codex-app-server".into();
                agent.clone()
            },
            {
                agent.name = "codex-cli".into();
                agent.discovered = false;
                agent
            },
        ];
        assert_eq!(associated_agents(&agents, &items, codex).len(), 2);
    }

    fn harnesses_group_installed(
        items: &[HarnessInfo],
        groups: &[HarnessGroup],
        key: &str,
    ) -> bool {
        groups
            .iter()
            .find(|group| group.key == key)
            .is_some_and(|group| items[group.representative].installed)
    }

    #[test]
    fn nothing_is_claimed_about_a_version_before_a_check_answers() {
        let t = cpui::Theme::light();
        let row = info("pi", true, "1.12.0", "/usr/local/bin/pi");
        assert!(harness_status(t, &row, None, None).is_none());

        let mut operation = HarnessOperation::new("pi", HarnessStage::Checking);
        assert_eq!(
            harness_status(t, &row, Some(&operation), None).map(|(text, _)| text),
            Some("检查中…")
        );
        operation.stage = HarnessStage::Offer;
        operation.offer = None;
        assert!(harness_status(t, &row, Some(&operation), None).is_none());
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn selection_tracks_revision_and_active_ids_and_uses_snapshot_revision() {
        let state = AgentState {
            revision: 7,
            enabled: true,
            concurrency: None,
            workers: 4,
            sessions: 1,
            queued: 0,
            active: vec!["a".into()],
            cancelling: 0,
            approvals: 0,
        };
        let mut selection = Selection::new("pi", &state);
        assert!(!selection.changed(&state));
        let mut same_revision_new_active = state.clone();
        same_revision_new_active.active.push("b".into());
        assert!(selection.changed(&same_revision_new_active));

        let op = Op::Stop {
            active: selection.snapshot.active.clone(),
        };
        match selection.call(op) {
            Call::ControlAgent {
                agent,
                revision,
                action: Op::Stop { active },
            } => {
                assert_eq!(agent, "pi");
                assert_eq!(revision, 7);
                assert_eq!(active, vec!["a".to_owned()]);
            }
            other => panic!("unexpected call {other:?}"),
        }
        selection.limit = Some(2);
        assert!(matches!(
            selection.call(Op::Limit {
                concurrency: selection.limit
            }),
            Call::ControlAgent {
                revision: 7,
                action: Op::Limit {
                    concurrency: Some(2)
                },
                ..
            }
        ));
    }

    #[test]
    fn harness_cancel_result_before_progress_is_not_reported_as_failure() {
        let mut fleet = Fleet {
            harness: Some(HarnessOperation::new("pi", HarnessStage::Checking)),
            ..Fleet::default()
        };
        fleet.harness_progress("pi".into(), Phase::Cancelled);
        fleet.harness_checked("pi".into(), Err("操作已取消。".into()));
        assert_eq!(
            fleet.harness.as_ref().map(|operation| &operation.stage),
            Some(&HarnessStage::Cancelled)
        );

        fleet.harness = Some(HarnessOperation::new(
            "pi",
            HarnessStage::Running(Phase::Downloading),
        ));
        fleet.harness_progress("pi".into(), Phase::Cancelled);
        fleet.harness_finished("pi".into(), Err("操作已取消。".into()));
        assert_eq!(
            fleet.harness.as_ref().map(|operation| &operation.stage),
            Some(&HarnessStage::Cancelled)
        );
    }

    fn harness_info() -> HarnessInfo {
        HarnessInfo {
            id: "pi".into(),
            label: "Pi".into(),
            command: "pi".into(),
            protocol: "pi-rpc".into(),
            provider: "Pi".into(),
            supported: true,
            installed: false,
            version: String::new(),
            path: String::new(),
            install_hint: String::new(),
        }
    }

    fn harness_app(address: &str) -> (Desktop, tokio::sync::mpsc::Receiver<Action>) {
        let mut app = Desktop::new(Host::new(address, String::new()).unwrap(), address.into());
        app.host = None;
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        app.actions = sender;
        app.view.role = aster_protocol::Role::Admin;
        app.view.harnesses = vec![harness_info()];
        app.page = Page::Agents;
        app.fleet.view = FleetView::Harness;
        app.fleet.detail = Some(FleetDetail::Harness("pi".into()));
        (app, receiver)
    }

    #[test]
    fn harness_install_interaction_is_exclusive_to_embedded_admin() {
        use cpui_test::{Harness, Role, Setup};

        let (app, mut remote_actions) = harness_app("http://127.0.0.1:8787");
        let mut remote = Harness::with(Setup::new().size(1240, 900), app);
        remote.frame();
        assert!(remote.find(Role::Button, "检查安装").is_none());
        assert!(remote.find(Role::Button, "选择 PATH 外程序…").is_none());
        assert!(remote_actions.try_recv().is_err());

        let temp = tempfile::tempdir().unwrap();
        let host_root = temp.path().join("host");
        crate::managed::create_private_directory(&host_root).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let database =
            toml::Value::String(host_root.join("aster.sqlite3").to_str().unwrap().to_owned())
                .to_string();
        let cwd = toml::Value::String(temp.path().to_str().unwrap().to_owned()).to_string();
        std::fs::write(
            host_root.join("host.toml"),
            format!(
                "listen = \"127.0.0.1:{port}\"\ndatabase = {database}\nparallel = 2\n\n[discovery]\ncwd = {cwd}\nagents = [\"pi\"]\n"
            ),
        )
        .unwrap();
        let managed =
            crate::managed::ManagedHost::start_in(host_root, temp.path().to_path_buf()).unwrap();
        let address = managed.address().to_owned();
        let (mut app, mut actions) = harness_app(&address);
        app.managed_address = Some(address);
        app.local_agents = Some(managed.profiles.clone());
        let mut window = Harness::with(Setup::new().size(1240, 900), app);
        window.frame();
        window.click(Role::Button, "检查安装");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::HarnessCheck(id)) if id == "pi"
        ));
        window.frame();
        assert!(window.find(Role::Button, "检查安装").is_none());
        assert!(
            actions.try_recv().is_err(),
            "duplicate click submits nothing"
        );
        window.click(Role::Button, "取消");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::HarnessCancel(id)) if id == "pi"
        ));

        for role in [
            aster_protocol::Role::Viewer,
            aster_protocol::Role::Reviewer,
            aster_protocol::Role::Maintainer,
        ] {
            window.app.view.role = role;
            window.app.fleet.harness = None;
            window.frame();
            assert!(window.find(Role::Button, "检查安装").is_none());
            assert!(window.find(Role::Button, "选择 PATH 外程序…").is_none());
        }
        assert!(actions.try_recv().is_err());
    }
}
