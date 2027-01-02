//! CPUI controls for server-owned work. Network and document preparation run off the UI thread.
mod documents;
pub(crate) use documents::Preview;
pub(crate) mod extensions;
pub(crate) mod mcp;
pub(crate) mod plugins;
use aster_protocol::ExtensionAction as Op;
mod flows;
use super::*;
use crate::design::{empty, heading, panel, state};
use aster_protocol::{
    Artifact, ArtifactAction as Doc, FlowAction as Flow, FlowRun, Format, Revision, RunStep, Share,
    Workflow,
};

fn flow(action: Flow) -> Call {
    Call::Workflow { action }
}
fn doc(action: Doc) -> Call {
    Call::Artifact { action }
}
#[derive(Default)]
pub struct Changes {
    pub actions: Vec<Action>,
    pub error: Option<String>,
    pub session: Option<String>,
    pub draft: Option<String>,
    pub destination: Option<Destination>,
    pub open_feature: Option<String>,
    pub open_page: Option<crate::Page>,
}
impl Changes {
    fn call(&mut self, call: Call) {
        self.actions.push(Action::Run(call))
    }
    fn comparison_call(&mut self, request: u64, call: Call) {
        self.actions.push(Action::RunComparison(request, call))
    }
}
pub struct Message {
    call: Call,
    reply: Reply,
    preview: documents::Preview,
    run_output: Option<crate::content::Document>,
    mcp: Option<mcp::Update>,
    comparison: Option<u64>,
}
impl Message {
    pub fn reply_ref(&self) -> &Reply {
        &self.reply
    }
    pub(crate) fn call_ref(&self) -> &Call {
        &self.call
    }
    pub fn prepare(call: Call, reply: Reply) -> Self {
        Self::prepare_with(call, reply, None)
    }
    pub fn prepare_comparison(request: u64, call: Call, reply: Reply) -> Self {
        Self::prepare_with(call, reply, Some(request))
    }
    fn prepare_with(call: Call, reply: Reply, comparison: Option<u64>) -> Self {
        let preview = match &reply {
            Reply::Revision(item) => documents::Preview::new(item),
            _ => documents::Preview::default(),
        };
        let run_output = match &reply {
            Reply::RunDetail { run, .. } | Reply::Run(run) if !run.output.is_empty() => {
                Some(crate::content::Document::parse(&run.output))
            }
            _ => None,
        };
        Self {
            mcp: mcp::Update::prepare(&call, &reply),
            call,
            reply,
            preview,
            run_output,
            comparison,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Workflows,
    Runs,
    Documents,
    Skills,
    Bots,
    Mcp,
    Plugins,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Workflows,
    Documents,
    Automations,
    Extensions,
}

#[derive(Default)]
pub struct Studio {
    tab: Tab,
    flows: flows::Designer,
    docs: documents::Library,
    pub(crate) extensions: extensions::Extensions,
    mcp: mcp::Browser,
    plugins: plugins::Plugins,
}
impl Destination {
    fn tab(self) -> Tab {
        match self {
            Self::Workflows => Tab::Workflows,
            Self::Documents => Tab::Documents,
            Self::Automations => Tab::Bots,
            Self::Extensions => Tab::Skills,
        }
    }
}

impl Studio {
    pub fn destination(&self) -> Destination {
        match self.tab {
            Tab::Workflows | Tab::Runs => Destination::Workflows,
            Tab::Documents => Destination::Documents,
            Tab::Bots => Destination::Automations,
            Tab::Skills | Tab::Mcp | Tab::Plugins => Destination::Extensions,
        }
    }

    pub fn open(&mut self, destination: Destination) {
        self.tab = destination.tab();
    }

    /// Project settings link to the existing server-scoped MCP catalog rather
    /// than pretending that a project has an isolated MCP installation.
    pub(crate) fn open_mcp(&mut self) {
        self.tab = Tab::Mcp;
    }

    pub fn workflow_catalog(&self) -> Vec<(String, String)> {
        self.flows.catalog()
    }

    pub fn run_history(&self) -> &[FlowRun] {
        self.flows.run_history()
    }

    pub fn workflows(&self) -> &[Workflow] {
        self.flows.list()
    }

    pub(crate) fn skills(&self) -> &[aster_protocol::Package] {
        self.extensions.catalog()
    }

    pub(crate) fn mcp_services(&self) -> &[aster_protocol::McpService] {
        self.mcp.services()
    }

    pub(crate) fn plugin_manager(&self) -> &plugins::Plugins {
        &self.plugins
    }

    pub(crate) fn plugin_manager_mut(&mut self) -> &mut plugins::Plugins {
        &mut self.plugins
    }

    pub(crate) fn workflow_templates(agent: &str, agents: &[String]) -> Vec<Workflow> {
        flows::Designer::builtin_templates(agent, agents)
    }

    pub(crate) fn open_market_workflow(&mut self, id: &str) -> bool {
        self.tab = Tab::Workflows;
        self.flows.reveal(id)
    }

    pub(crate) fn open_market_skills(&mut self) {
        self.tab = Tab::Skills;
    }

    pub(crate) fn open_market_mcp_service(&mut self, name: &str) {
        self.tab = Tab::Mcp;
        self.mcp.select_service(name);
    }


    pub fn artifacts(&self) -> &[Artifact] {
        self.docs.list()
    }

    pub fn routines(&self) -> &[aster_protocol::Routine] {
        self.extensions.routines()
    }

    pub fn reveal_workflow(&mut self, id: &str) -> bool {
        self.flows.reveal(id)
    }

    pub fn reveal_routine(&mut self, id: &str) -> bool {
        self.extensions.reveal_routine(id)
    }

    #[cfg(test)]
    pub fn selected_workflow(&self) -> &str {
        self.flows.selected()
    }

    #[cfg(test)]
    pub fn is_active(&self, destination: Destination) -> bool {
        match destination {
            Destination::Workflows => matches!(self.tab, Tab::Workflows | Tab::Runs),
            Destination::Documents => self.tab == Tab::Documents,
            Destination::Automations => self.tab == Tab::Bots,
            Destination::Extensions => matches!(self.tab, Tab::Skills | Tab::Mcp | Tab::Plugins),
        }
    }

    pub fn inspection(&mut self, id: &str) -> Option<Call> {
        let call = self.flows.inspect(id)?;
        self.tab = Tab::Runs;
        Some(call)
    }
    pub fn revision(&mut self, id: &str, version: Option<u32>) -> Option<Call> {
        if !self.docs.can_navigate() {
            return None;
        }
        self.tab = Tab::Documents;
        Some(doc(Doc::Read {
            id: id.into(),
            version,
        }))
    }
    pub fn changes(&self) -> Vec<Call> {
        match self.tab {
            Tab::Runs => self.flows.history(),
            Tab::Documents => vec![doc(Doc::List { session: None })],
            Tab::Bots => vec![Call::Extension {
                action: Op::Routines,
            }],
            _ => vec![],
        }
    }
    pub fn refresh(&self) -> Vec<Call> {
        match self.tab {
            Tab::Workflows => vec![flow(Flow::List)],
            Tab::Skills => vec![
                Call::Extension {
                    action: Op::Catalog,
                },
                flow(Flow::List),
            ],
            Tab::Mcp => vec![Call::Extension {
                action: Op::Services,
            }],
            _ => self.changes(),
        }
    }
    pub fn comparison_failed(&mut self, request: u64) {
        self.docs.comparison_failed(request);
    }
    pub fn receive(&mut self, message: Message) -> Vec<Call> {
        let Message {
            call,
            reply,
            preview,
            run_output,
            mcp,
            comparison,
        } = message;
        if let Some(update) = mcp {
            return self.mcp.receive(update);
        }
        match call {
            Call::Workflow { action } => {
                self.flows.receive(action, reply, run_output, &mut self.tab)
            }
            Call::Artifact { action } => self.docs.receive(action, reply, preview, comparison),
            Call::Extension { action } => self.extensions.receive(action, reply),
            _ => vec![],
        }
    }
    pub fn show(&mut self, ui: &mut Ui<'_>, view: &View) -> Changes {
        let mut changes = Changes::default();
        ui.column().fill().gap(0).children(|ui| {
            let destination = self.destination();
            if !matches!(
                destination,
                Destination::Documents | Destination::Automations
            ) {
                ui.row()
                    .w_fill()
                    .px(24)
                    .py(8)
                    .gap(8)
                    .items_center()
                    .children(|ui| {
                        let tabs: Vec<(Tab, &str)> = match destination {
                            Destination::Workflows => {
                                vec![(Tab::Workflows, "工作流"), (Tab::Runs, "运行记录")]
                            }
                            Destination::Extensions => {
                                vec![
                                    (Tab::Skills, "技能"),
                                    (Tab::Mcp, "MCP 服务器"),
                                    (Tab::Plugins, "插件"),
                                ]
                            }
                            _ => Vec::new(),
                        };
                        let changed = if ui.available_width() < 520. {
                            let mut selected = self.tab;
                            if crate::navigation::popup_select!(
                                ui,
                                ui.select(&mut selected, &tabs).w_fill()
                            )
                            .changed()
                            {
                                self.tab = selected;
                                true
                            } else {
                                false
                            }
                        } else {
                            ui.tabs(&mut self.tab, &tabs).changed()
                        };
                        if changed {
                            for call in self.refresh() {
                                changes.call(call);
                            }
                        }
                        ui.spacer();
                        if destination == Destination::Extensions {
                            if ui
                                .button("工作流模板")
                                .small()
                                .ghost()
                                .icon(I::Diagram)
                                .clicked()
                            {
                                changes.destination = Some(Destination::Workflows);
                            }
                        } else if icon(ui, "刷新", I::Refresh) {
                            for call in self.refresh() {
                                changes.call(call);
                            }
                        }
                    });
            }
            ui.key(self.tab as u8, |ui| {
                let padding = if ui.window_size().0 < 720. { 14 } else { 24 };
                ui.scroll()
                    .fill()
                    .px(padding)
                    .py(12)
                    .gap(16)
                    .children(|ui| match self.tab {
                        Tab::Workflows => self.flows.show(ui, view, &mut changes),
                        Tab::Runs => self.flows.runs(ui, view, &mut changes),
                        Tab::Documents => self.docs.show(ui, view, &mut changes),
                        Tab::Skills => {
                            self.extensions
                                .skills(ui, view, self.flows.list(), &mut changes)
                        }
                        Tab::Bots => self.extensions.bots(ui, view, &mut changes),
                        Tab::Mcp => self.mcp.show(ui, view, &mut changes),
                        Tab::Plugins => self.plugins.show(ui, view, &mut changes),
                    });
            });
        });
        changes
    }
}

const FORMATS: [Format; 6] = [
    Format::Markdown,
    Format::Text,
    Format::Html,
    Format::Sheet,
    Format::Slides,
    Format::Canvas,
];
const NAMES: [&str; 6] = [
    "Markdown",
    "纯文本",
    "HTML 源码",
    "表格 · CSV",
    "幻灯片",
    "画布",
];
fn format_index(value: Format) -> usize {
    FORMATS.iter().position(|v| *v == value).unwrap_or_default()
}
fn format_select(ui: &mut Ui<'_>, format: &mut Format) {
    let mut i = format_index(*format);
    if crate::navigation::popup_select!(ui, ui.select(&mut i, &options_for(&NAMES)).w_fill())
        .changed()
    {
        *format = FORMATS[i]
    }
}
fn named(ui: &mut Ui<'_>, text: &str, sub: &str, icon: I) {
    let t = ui.theme();
    ui.row().w_fill().gap(12).items_center().children(|ui| {
        ui.row().p(10).rounded(11).bg(t.secondary).children(|ui| {
            ui.icon(icon).size(19).text_color(t.secondary_foreground);
        });
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(text).font_semibold().w_fill().line_clamp(1);
            ui.text(sub).muted().text_sm().w_fill().line_clamp(1);
        });
    });
}

fn options_for<'a>(labels: &[&'a str]) -> Vec<(usize, &'a str)> {
    labels.iter().copied().enumerate().collect()
}
