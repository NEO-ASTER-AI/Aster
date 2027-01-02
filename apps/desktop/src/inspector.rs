//! Session-scoped, single-row tools. Side-thread requests are separate from
//! the primary reply path so they never select a session or empty its draft.
use super::*;
use crate::{
    content::Document,
    design::{empty, state},
    workspace::{Tab, Target},
};
use aster_protocol::{Artifact, ArtifactAction as Doc, BranchKind, Format, Revision};
mod artifacts;
mod board;
mod launcher;
pub(crate) mod requests;
mod side;
mod tasks;

enum SideCommand {
    Open,
    Empty,
    Send(String),
}

pub(crate) fn is_side_command(input: &str) -> bool {
    parse_side_command(input).is_some()
}

fn parse_side_command(input: &str) -> Option<SideCommand> {
    let trimmed = input.trim_start();
    let (open_only, rest) = match trimmed.strip_prefix("/side") {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix("/btw")?),
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let content = rest.trim();
    if content.is_empty() {
        Some(if open_only {
            SideCommand::Open
        } else {
            SideCommand::Empty
        })
    } else {
        Some(SideCommand::Send(content.to_owned()))
    }
}

fn side_title(prompt: &str) -> String {
    format!(
        "侧聊 · {}",
        prompt
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(48)
            .collect::<String>()
    )
}

pub(crate) struct Request {
    pub parent: String,
    pub(crate) id: Uuid,
    pub(crate) call: Call,
}
pub(crate) struct Response {
    parent: String,
    id: Uuid,
    value: Result<Answer, String>,
}

enum Answer {
    Child(String),
    Accepted,
    Rebound(Session, String),
    History(String, Vec<(Task, Document)>),
    Artifacts(Vec<Artifact>),
    Document(Revision, studio::Preview, bool),
}

impl Request {
    pub async fn execute(self, host: &Host) -> (Response, bool) {
        let Self { parent, id, call } = self;
        let changed = matches!(
            call,
            Call::Branch { .. }
                | Call::SetSideAgent { .. }
                | Call::Submit { .. }
                | Call::SubmitWithOptions { .. }
                | Call::Artifact {
                    action: Doc::Save { .. }
                }
        );
        let value = match host.call(call.clone()).await {
            Ok(reply) => Self::accept(&parent, call, reply),
            Err(e) => Err(connection::user_error(&e.to_string())),
        };
        (Response { parent, id, value }, changed)
    }

    fn accept(parent: &str, call: Call, reply: Reply) -> Result<Answer, String> {
        match (call, reply) {
            (
                Call::Branch {
                    kind: BranchKind::Side,
                    session,
                    ..
                },
                Reply::Session(s),
            ) if session == parent && s.id != parent => Ok(Answer::Child(s.id)),
            (
                Call::SetSideAgent {
                    session,
                    agent,
                    expected_agent,
                },
                Reply::Session(s),
            ) if s.id == session && s.agent == agent && s.id != parent => {
                Ok(Answer::Rebound(s, expected_agent))
            }
            (Call::Submit { session, id, .. }, Reply::Task(task))
                if task.session == session && task.id == id =>
            {
                Ok(Answer::Accepted)
            }
            (Call::SubmitWithOptions { session, id, .. }, Reply::Task(task))
                if task.session == session && task.id == id =>
            {
                Ok(Answer::Accepted)
            }
            (Call::History { session }, Reply::History(tasks))
                if tasks.iter().all(|t| t.session == session) =>
            {
                Ok(Answer::History(
                    session,
                    tasks
                        .into_iter()
                        .map(|t| {
                            let output = Document::parse(&t.output);
                            (t, output)
                        })
                        .collect(),
                ))
            }
            (
                Call::Artifact {
                    action: Doc::List { .. },
                },
                Reply::Artifacts(mut docs),
            ) => {
                docs.retain(|doc| doc.session == parent);
                Ok(Answer::Artifacts(docs))
            }
            (Call::Artifact { action }, Reply::Revision(rev))
                if rev.artifact.session == parent
                    && match action {
                        Doc::Read { ref id, .. } => rev.artifact.id == *id,
                        Doc::Save { .. } => true,
                        _ => false,
                    } =>
            {
                let preview = studio::Preview::new(&rev);
                Ok(Answer::Document(
                    rev,
                    preview,
                    matches!(action, Doc::Save { .. }),
                ))
            }
            _ => Err("主机返回的内容与当前会话不匹配。".into()),
        }
    }
}

#[derive(Default)]
pub(crate) struct Shelf {
    parent: String,
    pending: Option<Uuid>,
    problem: String,
    pub drafts: BTreeMap<String, String>,
    previous_agents: BTreeMap<String, String>,
    board_collapsed: std::collections::BTreeSet<&'static str>,
    child: String,
    agent: String,
    turns: Vec<(Task, Document)>,
    loaded_cursor: Option<i64>,
    artifacts: Option<Vec<Artifact>>,
    revision: Option<(Revision, studio::Preview)>,
    draft: Option<artifacts::Draft>,
    slide: usize,
    column: usize,
    anchor: String,
    raw: bool,
    dirty: bool,
    pub(crate) tab: Option<Tab>,
    pub(crate) launcher: bool,
    pub(crate) open_tabs: Vec<Tab>,
    pub(crate) open_browser_tab: bool,
}

impl Shelf {
    pub fn has_drafts(&self) -> bool {
        self.drafts.values().any(|text| !text.is_empty())
            || self
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.title.is_empty() || !draft.body.is_empty())
    }
    pub fn sync(&mut self, view: &View) {
        let parent = view.active.as_ref().map_or("", |s| s.id.as_str());
        if self.parent != parent {
            // Board section folding is per-session: switching sessions starts
            // from the default expanded board, while same-session frames keep it.
            *self = Self {
                parent: parent.to_owned(),
                drafts: mem::take(&mut self.drafts),
                previous_agents: mem::take(&mut self.previous_agents),
                ..Self::default()
            };
        }
        if !view.role.can_run() {
            self.drafts.clear();
            self.child.clear();
            self.turns.clear();
            self.draft = None;
            self.previous_agents.clear();
        }
    }
    pub fn invalidate_artifacts(&mut self) {
        self.dirty = true;
    }
    fn new_side_key(&self) -> String {
        format!("new:{}", self.parent)
    }
    fn side_key(&self) -> String {
        if self.child.is_empty() {
            self.new_side_key()
        } else {
            self.child.clone()
        }
    }
    fn choose_child(&mut self, id: String) {
        self.child = id;
        self.turns.clear();
        self.loaded_cursor = None;
        self.problem.clear();
    }
    pub fn receive(&mut self, reply: Response) -> Option<(String, String)> {
        if self.parent != reply.parent || self.pending != Some(reply.id) {
            return None;
        }
        self.pending = None;
        match reply.value {
            Err(s) => {
                self.problem = s;
                None
            }
            Ok(Answer::Child(id)) => {
                self.drafts.remove(&self.new_side_key());
                self.choose_child(id);
                None
            }
            Ok(Answer::Accepted) => {
                self.drafts.remove(&self.side_key());
                self.loaded_cursor = None;
                None
            }
            Ok(Answer::Rebound(session, previous)) if self.child == session.id => {
                self.problem.clear();
                if previous != session.agent {
                    self.previous_agents.insert(session.id.clone(), previous);
                } else {
                    self.previous_agents.remove(&session.id);
                }
                Some((session.id, session.agent))
            }
            Ok(Answer::Rebound(..)) => None,
            Ok(Answer::History(id, turns)) if self.child == id => {
                self.turns = turns;
                None
            }
            Ok(Answer::History(..)) => None,
            Ok(Answer::Artifacts(list)) => {
                if let Some((rev, _)) = self.revision.as_ref() {
                    if let Some(current) = list.iter().find(|a| a.id == rev.artifact.id) {
                        if current.version > rev.artifact.version {
                            self.dirty = true;
                        }
                    } else {
                        self.revision = None;
                    }
                }
                self.artifacts = Some(list);
                None
            }
            Ok(Answer::Document(rev, preview, saved)) => {
                if saved {
                    self.draft = None;
                }
                if let Some(items) = self.artifacts.as_mut() {
                    items.retain(|doc| doc.id != rev.artifact.id);
                    items.insert(0, rev.artifact.clone());
                }
                if self.revision.as_ref().is_none_or(|(prev, _)| {
                    prev.artifact.id != rev.artifact.id
                        || prev.artifact.version != rev.artifact.version
                }) {
                    self.anchor.clear();
                    self.raw = false;
                    self.slide = 0;
                    self.column = 0;
                }
                self.revision = Some((rev, preview));
                None
            }
        }
    }
    pub(crate) fn previous_agent(&self, child: &str) -> Option<&str> {
        self.previous_agents.get(child).map(String::as_str)
    }
}
#[cfg(test)]
pub(crate) fn error_response(parent: &str, id: Uuid, message: &str) -> Response {
    Response {
        parent: parent.to_owned(),
        id,
        value: Err(message.to_owned()),
    }
}

#[cfg(test)]
pub(crate) fn rebound_response(
    parent: &str,
    id: Uuid,
    session: Session,
    previous: &str,
) -> Response {
    Response {
        parent: parent.to_owned(),
        id,
        value: Ok(Answer::Rebound(session, previous.to_owned())),
    }
}

#[cfg(test)]
impl Shelf {
    pub(crate) fn queue_pending(&mut self, id: Uuid) {
        self.pending = Some(id);
    }
    pub(crate) fn receive_error(&mut self, message: &str) {
        let id = self.pending.expect("pending side request");
        let _ = self.receive(Response {
            parent: self.parent.clone(),
            id,
            value: Err(message.into()),
        });
    }
    pub(crate) fn receive_child(&mut self, child: &str) {
        let id = self.pending.expect("pending side request");
        let _ = self.receive(Response {
            parent: self.parent.clone(),
            id,
            value: Ok(Answer::Child(child.into())),
        });
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShelfTab {
    Browser,
    Tool(Tab),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabBarAction {
    OpenLauncher,
    Open(ShelfTab),
    Close(ShelfTab),
    Collapse,
}

pub(crate) fn tab_label(tab: Tab) -> (&'static str, I) {
    match tab {
        Tab::Files => ("文件", I::Folder),
        Tab::Git => ("Git", I::GitBranch),
        Tab::Terminal => ("终端", I::Terminal),
        Tab::Tasks => ("任务", I::Layers),
        Tab::Side => ("侧聊", I::MessageSquare),
        Tab::Artifacts => ("产物", I::Files),
        Tab::Board => ("看板", I::Table),
        Tab::Requests => ("请求", I::Layers),
        Tab::Chat => ("对话", I::ArrowLeft),
    }
}

fn tab_chip(
    ui: &mut Ui<'_>,
    label: &str,
    symbol: I,
    active: bool,
    icon_only: bool,
) -> (bool, bool) {
    let t = ui.theme();
    let dark = t.is_dark();
    let mut open = false;
    let mut close = false;
    ui.row()
        .h(28)
        .items_center()
        .gap(1)
        .pl(if icon_only { 2 } else { 6 })
        .pr(2)
        .rounded(7)
        .when(active, |c| {
            c.bg(design::active_bg(dark)).border(1, t.border)
        })
        .when(!active, |c| c.hover(|s| s.bg(design::hover_bg(dark))))
        .children(|ui| {
            let button = ui.button(label).small().ghost().icon(symbol).tooltip(label);
            let button = if icon_only {
                button.icon_only()
            } else {
                button
            };
            if button.clicked() {
                open = true;
            }
            if ui
                .button(format!("关闭{label}"))
                .small()
                .ghost()
                .icon(I::Close)
                .icon_only()
                .tooltip("关闭标签")
                .clicked()
            {
                close = true;
            }
        });
    (open, close)
}

fn new_tab_chip(ui: &mut Ui<'_>, icon_only: bool) -> bool {
    let t = ui.theme();
    let dark = t.is_dark();
    let mut clicked = false;
    ui.row()
        .h(28)
        .items_center()
        .rounded(7)
        .pl(if icon_only { 2 } else { 6 })
        .pr(if icon_only { 2 } else { 8 })
        .bg(design::active_bg(dark))
        .border(1, t.border)
        .children(|ui| {
            let button = ui
                .button("新标签页")
                .small()
                .ghost()
                .icon(I::Modules)
                .tooltip("新标签页");
            let button = if icon_only {
                button.icon_only()
            } else {
                button
            };
            if button.clicked() {
                clicked = true;
            }
        });
    clicked
}

impl Desktop {
    pub(crate) fn open_tab(&mut self, tab: Tab) {
        if tab == Tab::Chat {
            self.close_inspector();
            return;
        }
        if self.browser.side {
            self.shelf.open_browser_tab = true;
        }
        self.shelf.launcher = false;
        self.browser.side = false;
        if !self.shelf.open_tabs.contains(&tab) {
            self.shelf.open_tabs.push(tab);
        }
        self.shelf.tab = matches!(
            tab,
            Tab::Tasks | Tab::Side | Tab::Artifacts | Tab::Board | Tab::Requests
        )
        .then_some(tab);
        self.panel.project_pinned = false;
        let target = if let Some(session) = self.view.active.as_ref() {
            Target::Session(session.id.clone())
        } else {
            self.project_dock_target()
        };
        if let Some(action) = self.panel.activate_target(tab, target) {
            self.dispatch(action);
        }

    }

    pub(crate) fn open_launcher(&mut self) {
        self.shelf.launcher = true;
        self.browser.side = false;
        self.shelf.open_browser_tab = false;
        self.shelf.tab = None;
        if self.panel.chat() {
            let target = if let Some(session) = self.view.active.as_ref() {
                Target::Session(session.id.clone())
            } else {
                self.project_dock_target()
            };
            if let Some(action) = self.panel.activate_target(Tab::Tasks, target) {
                self.dispatch(action);
            }
        }
    }

    pub(crate) fn close_inspector(&mut self) {
        let project_terminal_active = matches!(
            self.panel.target,
            crate::workspace::Target::Project { .. }
        ) && !self.panel.terminal_id().is_empty();
        self.shelf.launcher = false;
        self.shelf.open_browser_tab = false;
        self.browser.side = false;
        self.shelf.tab = None;
        self.panel.activate_chat();
        if project_terminal_active {
            self.dispatch(Action::DetachProjectTerminal);
        }
    }

    pub(crate) fn toggle_inspector(&mut self) {
        if !self.panel.chat() || self.browser.side || self.shelf.launcher {
            self.close_inspector();
        } else {
            self.open_launcher();
        }
    }

    pub(crate) fn open_browser_tab(&mut self) {
        self.shelf.launcher = false;
        self.shelf.tab = None;
        self.open_browser();
        self.shelf.open_browser_tab = self.browser.side;
    }

    fn last_tab_closed(&mut self) {
        if self.experience().collapse_last_tab {
            self.close_inspector();
        } else {
            self.open_launcher();
        }
    }

    pub(crate) fn close_browser_tab(&mut self) {
        let was_active = self.browser.side;
        self.shelf.open_browser_tab = false;
        self.browser.side = false;
        if !was_active || self.shelf.launcher {
            return;
        }
        if let Some(&next) = self.shelf.open_tabs.last() {
            self.open_tab(next);
        } else {
            self.last_tab_closed();
        }
    }

    pub(crate) fn close_open_tab(&mut self, tab: Tab) {
        self.shelf.open_tabs.retain(|open| *open != tab);
        if self.shelf.tab == Some(tab) {
            self.shelf.tab = None;
        }
        let active = !self.shelf.launcher && !self.browser.side && self.panel.tab() == tab;
        if !active {
            return;
        }
        if let Some(&next) = self.shelf.open_tabs.last() {
            self.open_tab(next);
        } else if self.shelf.open_browser_tab {
            self.open_browser_tab();
        } else {
            self.last_tab_closed();
        }
    }

    pub(crate) fn sync_open_tabs(&mut self) {
        let access = self.panel_access();
        let can_run = self.view.role.can_run();
        self.shelf.open_tabs.retain(|tab| match tab {
            Tab::Files => access.files,
            Tab::Git => access.git,
            Tab::Terminal => access.terminal,
            Tab::Side => can_run,
            Tab::Tasks | Tab::Artifacts | Tab::Board | Tab::Requests => true,
            Tab::Chat => false,
        });
        if self.shelf.launcher {
            self.panel.restrict(access);
            if self.panel.chat() {
                let target = if let Some(session) = self.view.active.as_ref() {
                    Target::Session(session.id.clone())
                } else {
                    self.project_dock_target()
                };
                if let Some(action) = self.panel.activate_target(Tab::Tasks, target) {
                    self.dispatch(action);
                }
            }
            return;
        }
        let active = self.panel.tab();
        if active == Tab::Chat {
            return;
        }
        let allowed = match active {
            Tab::Files => access.files,
            Tab::Git => access.git,
            Tab::Terminal => access.terminal,
            Tab::Side => can_run,
            Tab::Tasks | Tab::Artifacts | Tab::Board | Tab::Chat | Tab::Requests => true,
        };
        if !allowed {
            self.panel.activate_chat();
            if self.shelf.tab == Some(active) {
                self.shelf.tab = None;
            }
        } else if !self.shelf.open_tabs.contains(&active) {
            self.shelf.open_tabs.push(active);
            self.shelf.tab = matches!(active, Tab::Tasks | Tab::Side | Tab::Artifacts | Tab::Board)
                .then_some(active);
        }
    }

    fn inspector_tab_bar(&mut self, ui: &mut Ui<'_>) -> bool {
        self.sync_open_tabs();
        let t = ui.theme();
        let dark = t.is_dark();
        let width = ui.available_width();
        let icon_only = width < 280.;
        let launcher = self.shelf.launcher;
        let browser_open = self.browser.side || self.shelf.open_browser_tab;
        let browser_active = self.browser.side && !launcher;
        let active_tab = if launcher || self.browser.side {
            None
        } else {
            Some(self.panel.tab())
        };
        let open_tabs = self.shelf.open_tabs.clone();
        let mut action: Option<TabBarAction> = None;
        ui.column().w_fill().gap(0).children(|ui| {
            ui.row()
                .w_fill()
                .h(36)
                .px(6)
                .gap(4)
                .items_center()
                .bg(design::app_bg(dark))
                .children(|ui| {
                    ui.scroll()
                        .flex_row()
                        .w_fill()
                        .h(36)
                        .gap(4)
                        .items_center()
                        .scrollbar(cpui::Scrollbar::Never)
                        .children(|ui| {
                            if launcher && new_tab_chip(ui, icon_only) {
                                action = Some(TabBarAction::OpenLauncher);
                            }
                            if browser_open {
                                let (open, close) =
                                    tab_chip(ui, "网页", I::Globe, browser_active, icon_only);
                                if open {
                                    action = Some(TabBarAction::Open(ShelfTab::Browser));
                                }
                                if close {
                                    action = Some(TabBarAction::Close(ShelfTab::Browser));
                                }
                            }
                            for &tab in &open_tabs {
                                let (label, symbol) = tab_label(tab);
                                let (open, close) =
                                    tab_chip(ui, label, symbol, active_tab == Some(tab), icon_only);
                                if open {
                                    action = Some(TabBarAction::Open(ShelfTab::Tool(tab)));
                                }
                                if close {
                                    action = Some(TabBarAction::Close(ShelfTab::Tool(tab)));
                                }
                            }
                        });
                    if icon(ui, "打开工具面板", I::Plus) {
                        action = Some(TabBarAction::OpenLauncher);
                    }
                    if icon(ui, "关闭侧边面板", I::PanelRightCollapsed) {
                        action = Some(TabBarAction::Collapse);
                    }
                });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
        });
        match action {
            Some(TabBarAction::OpenLauncher) => {
                self.open_launcher();
                false
            }
            Some(TabBarAction::Open(ShelfTab::Browser)) => {
                self.open_browser_tab();
                false
            }
            Some(TabBarAction::Open(ShelfTab::Tool(tab))) => {
                self.open_tab(tab);
                false
            }
            Some(TabBarAction::Close(ShelfTab::Browser)) => {
                self.close_browser_tab();
                self.inspector_closed()
            }
            Some(TabBarAction::Close(ShelfTab::Tool(tab))) => {
                self.close_open_tab(tab);
                self.inspector_closed()
            }
            Some(TabBarAction::Collapse) => {
                self.close_inspector();
                true
            }
            None => false,
        }
    }

    pub(crate) fn inspector_closed(&self) -> bool {
        self.panel.chat() && !self.browser.side && !self.shelf.launcher
    }

    pub(crate) fn dock_sheet(&mut self, ui: &mut Ui<'_>) {
        let key = ("inspector-sheet", self.pane);
        if self.inspector_closed() || self.dock_side_by_side(ui.window_size().0) {
            if ui.is_dialog_open(key) {
                ui.close_dialog(key);
            }
            return;
        }
        if !ui.is_dialog_open(key) {
            ui.open_dialog(key);
        }
        let size = (ui.window_size().0 - 72.).clamp(300., 560.);
        let mut back_to_chat = false;
        ui.sheet(key).size(size).children(|ui| {
            crate::navigation::PopupScope::open(ui);
            self.show_panel_content(ui, self.view.active.clone().as_ref(), Some(&mut back_to_chat));
        });
        if back_to_chat
            || ui.dialog_dismissed(key)
            || !ui.is_dialog_open(key)
            || self.inspector_closed()
        {
            if ui.is_dialog_open(key) {
                ui.close_dialog(key);
            }
            self.close_inspector();
        }
    }

    #[cfg(test)]
    pub(crate) fn show_right_inspector(&mut self, ui: &mut Ui<'_>, session: &Session) {
        self.show_panel_content(ui, Some(session), None);
    }

    pub(crate) fn show_panel_content(
        &mut self,
        ui: &mut Ui<'_>,
        session: Option<&Session>,
        sheet_back: Option<&mut bool>,
    ) {
        self.show_dock_body(ui, session, true, sheet_back);
    }

    pub(crate) fn show_dock_body(
        &mut self,
        ui: &mut Ui<'_>,
        session: Option<&Session>,
        draw_tab_bar: bool,
        mut sheet_back: Option<&mut bool>,
    ) {
        ui.column().w_fill().h_fill().gap(4).children(|ui| {
            if draw_tab_bar && self.inspector_tab_bar(ui) {
                if let Some(back) = sheet_back.as_deref_mut() {
                    *back = true;
                }
                return;
            }
            if sheet_back.is_some() {
                let has_session = self.view.active.is_some();
                let mut close_clicked = false;
                ui.row().w_fill().px(8).items_center().gap(6).children(|ui| {
                    if ui
                        .button(if has_session { "返回会话" } else { "关闭面板" })
                        .small()
                        .ghost()
                        .icon(I::ArrowLeft)
                        .tooltip("关闭面板（Esc）")
                        .clicked()
                    {
                        close_clicked = true;
                    }
                    ui.spacer();
                });
                if close_clicked {
                    if let Some(back) = sheet_back.as_deref_mut() {
                        *back = true;
                    }
                    return;
                }
            }
            self.sync_panel_context(session);
            if self.shelf.launcher {
                self.inspector_launcher(ui);
                return;
            }
            if self.browser.side {
                self.shelf.open_browser_tab = true;
                self.show_dock_browser(ui);
                if !self.browser.side {
                    self.shelf.open_browser_tab = false;
                }
                return;
            }
            if self.show_shelf(ui, session) {
                return;
            }
            let access = self.panel_access();
            let can_attach = session.is_some() || self.view.role.can_run();
            let output = self.panel.show_target(
                ui,
                access,
                can_attach,
                self.view.terminal_ctrl_copy_paste,
            );
            for action in output.actions {
                self.dispatch(action);
            }
            if let Some(text) = output.draft_insert {
                if !self.draft.is_empty() && !self.draft.ends_with(char::is_whitespace) {
                    self.draft.push(' ');
                }
                self.draft.push_str(&text);
                let focus_key: String = self
                    .view
                    .active
                    .as_ref()
                    .map_or_else(|| composer::NEW_SESSION.to_owned(), |s| s.id.clone());
                self.request_composer_focus(&focus_key);
                self.notice = "已插入到输入框，发送消息后即可让 Agent 处理。".into();
            }
            if self.panel.chat() {
                self.open_launcher();
                self.inspector_launcher(ui);
            }
        });
    }

    fn sync_panel_context(&mut self, session: Option<&Session>) {
        if self.panel.project_pinned {
            return;
        }
        let expected = match session {
            Some(s) => Target::Session(s.id.clone()),
            None => self.project_dock_target(),
        };
        let needs_align = match (&self.panel.target, &expected) {
            (Target::Session(current), Target::Session(want)) => current != want,
            (Target::Project { project, agent }, Target::Project { project: want_p, agent: want_a }) => {
                project != want_p || agent != want_a
            }
            (Target::Session(_), Target::Project { .. }) => true,
            // Keep an explicitly chosen project target while the session tab stays active.
            (Target::Project { .. }, Target::Session(_)) => false,
        };
        if needs_align
            && let Some(action) = self.panel.activate_target(self.panel.tab(), expected)
        {
            self.dispatch(action);
        }
    }

    fn inspect(&mut self, call: Call) -> bool {
        self.shelf.sync(&self.view);
        if self.shelf.pending.is_some() || self.offline {
            return false;
        }
        let id = Uuid::new_v4();
        let request = Request {
            parent: self.shelf.parent.clone(),
            id,
            call,
        };
        if self
            .actions
            .try_send(Action::Inspect(Box::new(request)))
            .is_ok()
        {
            self.shelf.pending = Some(id);
            self.shelf.problem.clear();
            true
        } else {
            self.shelf.problem = "请求队列繁忙，请稍后重试。".into();
            false
        }
    }

    pub(crate) fn handle_side_slash(&mut self, session: &Session) -> bool {
        let Some(command) = parse_side_command(&self.draft) else {
            return false;
        };
        if !self.view.role.can_run()
            || session.archived
            || session.agent.is_empty()
            || self.offline
            || !self.view.workspace_available(session)
        {
            return true;
        }
        self.shelf.sync(&self.view);
        if self.shelf.pending.is_some() {
            return true;
        }
        match command {
            SideCommand::Open => {
                self.open_tab(Tab::Side);
                self.shelf.choose_child(String::new());
                self.draft.clear();
                self.error.clear();
            }
            SideCommand::Empty => {
                self.error = "侧聊命令需要内容。".into();
            }
            SideCommand::Send(content) => {
                if content.len() > 65536 {
                    self.error = "侧聊内容超过 64 KiB，请缩短后发送。".into();
                    return true;
                }
                let key = self.shelf.new_side_key();
                let existing = self.shelf.drafts.get(&key).cloned().unwrap_or_default();
                if !existing.trim().is_empty() && existing.trim() != content {
                    self.open_tab(Tab::Side);
                    self.shelf.choose_child(String::new());
                    self.error = "侧聊已有未发送草稿，请先发送或清空后再试。".into();
                    return true;
                }
                if existing.trim().is_empty() {
                    self.shelf.drafts.insert(key, content.clone());
                }
                let call = Call::Branch {
                    session: session.id.clone(),
                    agent: session.agent.clone(),
                    title: side_title(&content),
                    kind: BranchKind::Side,
                    prompt: Some(content),
                };
                if self.inspect(call) {
                    self.open_tab(Tab::Side);
                    self.shelf.choose_child(String::new());
                    self.draft.clear();
                    self.error.clear();
                    self.notice.clear();
                } else {
                    self.error = "侧聊请求尚未派发，请检查连接并稍后重试；输入内容已保留。".into();
                }
            }
        }
        true
    }

    pub(crate) fn show_shelf(&mut self, ui: &mut Ui<'_>, session: Option<&Session>) -> bool {
        let tab = self.panel.tab();
        if !matches!(
            tab,
            Tab::Side | Tab::Tasks | Tab::Artifacts | Tab::Board | Tab::Requests
        ) {
            return false;
        }
        self.shelf.sync(&self.view);
        if tab == Tab::Side && !self.view.role.can_run() {
            self.open_launcher();
            return true;
        }
        ui.column().w_fill().h_fill().px(8).pt(2).children(|ui| {
            if !self.shelf.problem.is_empty() {
                let t = ui.theme();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text(&self.shelf.problem)
                        .text_sm()
                        .w_fill()
                        .line_clamp(3)
                        .text_color(t.danger);
                    if icon(ui, "关闭面板提示", I::Close) {
                        self.shelf.problem.clear();
                    }
                });
            }
            ui.key(tab as u8, |ui| match tab {
                Tab::Tasks => {
                    if let Some(session) = session {
                        self.inspector_tasks(ui, session);
                    } else {
                        empty(
                            ui,
                            I::Layers,
                            "选择会话查看任务队列",
                            "看板标签可查看所有项目正在进行的任务，点击即可跳转。",
                        );
                    }
                }
                Tab::Side => {
                    if let Some(session) = session {
                        self.inspector_side(ui, session);
                    } else {
                        empty(
                            ui,
                            I::MessageSquare,
                            "先发消息开始侧聊",
                            "侧聊依附于一段会话。发送首条消息后，可在右侧与 Agent 并行追问。",
                        );
                    }
                }
                Tab::Artifacts => {
                    if let Some(session) = session {
                        self.inspector_artifacts(ui, session);
                    } else {
                        empty(
                            ui,
                            I::Files,
                            "暂无本会话产物",
                            "发送消息后可在右侧查看本会话产物，或前往产物页浏览全部文件。",
                        );
                        if ui.button("打开全部产物").small().outline().icon(I::Files).clicked() {
                            self.open_studio(studio::Destination::Documents);
                        }
                    }
                }
                Tab::Board => self.inspector_board(ui, session),
                Tab::Requests => {
                    if let Some(session) = session {
                        self.model_requests_panel(ui, session);
                    } else {
                        empty(
                            ui,
                            I::Layers,
                            "先发消息查看模型请求",
                            "发起对话后，这里会展示本次会话的模型请求详情。",
                        );
                    }
                }
                _ => (),
            });
        });
        true
    }

    #[cfg(test)]
    pub(crate) fn select_side_child(&mut self, child: &str) {
        self.shelf.sync(&self.view);
        self.shelf.choose_child(child.to_owned());
        self.shelf.loaded_cursor = Some(self.view.cursor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(session: &str, id: &str) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: Vec::new(),
            questions: Vec::new(),
            progress: Default::default(),
            session: session.into(),
            prompt: "prompt".into(),
            output: String::new(),
            state: "queued".into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: Vec::new(),
            memories: Vec::new(),
        }
    }

    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn side_command_prefixes_are_not_silent_aliases() {
        assert!(is_side_command("/side"));
        assert!(is_side_command(" /btw details"));
        assert!(!is_side_command("/sidebar"));
        assert!(!is_side_command("/btwfoo"));
        assert!(!is_side_command("ordinary /side text"));
    }

    #[test]
    fn request_checks_submit_with_options_and_side_branch_replies() {
        let call = Call::SubmitWithOptions {
            session: "side".into(),
            id: "task-1".into(),
            prompt: "hello".into(),
            files: Vec::new(),
            memories: Vec::new(),
            options: aster_protocol::TurnOptions {
                model: Some("demo".into()),
                reasoning_effort: Some("high".into()),
                permission_mode: None,
            },
        };
        assert!(matches!(
            Request::accept("main", call.clone(), Reply::Task(task("side", "task-1"))),
            Ok(Answer::Accepted)
        ));
        assert!(
            Request::accept("main", call.clone(), Reply::Task(task("other", "task-1"))).is_err()
        );
        assert!(Request::accept("main", call, Reply::Task(task("side", "other"))).is_err());
        assert!(matches!(
            Request::accept(
                "main",
                Call::SubmitWithOptions {
                    session: "side".into(),
                    id: "task-2".into(),
                    prompt: "hello".into(),
                    files: Vec::new(),
                    memories: Vec::new(),
                    options: Default::default(),
                },
                Reply::Task(task("side", "task-2"))
            ),
            Ok(Answer::Accepted)
        ));
        let branch = Call::Branch {
            session: "main".into(),
            agent: "cli".into(),
            title: "侧聊".into(),
            kind: BranchKind::Side,
            prompt: Some("hello".into()),
        };
        assert!(matches!(
            Request::accept("main", branch.clone(), Reply::Session(session("side"))),
            Ok(Answer::Child(id)) if id == "side"
        ));
        assert!(Request::accept("main", branch.clone(), Reply::Session(session("main"))).is_err());
        assert!(Request::accept("main", branch, Reply::Ok).is_err());
    }

    #[test]
    fn side_branch_reply_clears_new_draft_and_preserves_child_draft() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf.child = "old-side".into();
        shelf
            .drafts
            .insert("new:main".into(), "new side draft".into());
        shelf
            .drafts
            .insert("old-side".into(), "old side draft".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Ok(Answer::Child("new-side".into())),
        });
        assert_eq!(shelf.child, "new-side");
        assert!(!shelf.drafts.contains_key("new:main"));
        assert_eq!(
            shelf.drafts.get("old-side").map(String::as_str),
            Some("old side draft")
        );
    }

    #[test]
    fn side_branch_error_preserves_new_draft_for_retry() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf
            .drafts
            .insert("new:main".into(), "side question".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Err("server failed".into()),
        });
        assert_eq!(shelf.problem, "server failed");
        assert_eq!(
            shelf.drafts.get("new:main").map(String::as_str),
            Some("side question")
        );
    }

    #[test]
    fn side_panel_branch_reply_clears_its_own_draft() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf
            .drafts
            .insert("new:main".into(), "side question".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Ok(Answer::Child("new-side".into())),
        });
        assert_eq!(shelf.child, "new-side");
        assert!(!shelf.drafts.contains_key("new:main"));
    }
}

#[cfg(test)]
mod side_rebind_tests {
    use super::*;

    fn session(id: &str, agent: &str) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: agent.into(),
            archived: false,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn request_checks_side_agent_rebind_replies() {
        let call = Call::SetSideAgent {
            session: "side".into(),
            agent: "new".into(),
            expected_agent: "old".into(),
        };
        assert!(matches!(
            Request::accept("main", call.clone(), Reply::Session(session("side", "new"))),
            Ok(Answer::Rebound(s, previous)) if s.agent == "new" && previous == "old"
        ));
        assert!(
            Request::accept(
                "main",
                call.clone(),
                Reply::Session(session("other", "new"))
            )
            .is_err()
        );
        assert!(
            Request::accept("main", call.clone(), Reply::Session(session("side", "old"))).is_err()
        );
        assert!(
            Request::accept("side", call.clone(), Reply::Session(session("side", "new"))).is_err()
        );
        assert!(Request::accept("main", call, Reply::Ok).is_err());
    }

    #[test]
    fn shelf_rebound_keeps_draft_and_history_and_tracks_previous_agent() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main", "cli")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf.choose_child("side".into());
        shelf.drafts.insert("side".into(), "keep draft".into());
        shelf
            .drafts
            .insert("new:main".into(), "keep new draft".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let changed = shelf.receive(rebound_response("main", id, session("side", "new"), "old"));
        assert_eq!(changed, Some(("side".into(), "new".into())));
        assert_eq!(shelf.child, "side");
        assert_eq!(
            shelf.drafts.get("side").map(String::as_str),
            Some("keep draft")
        );
        assert_eq!(
            shelf.drafts.get("new:main").map(String::as_str),
            Some("keep new draft")
        );
        assert_eq!(shelf.previous_agent("side"), Some("old"));
        // A stale reply for another child is ignored.
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let changed = shelf.receive(rebound_response(
            "main",
            id,
            session("other", "third"),
            "old",
        ));
        assert_eq!(changed, None);
        assert_eq!(shelf.previous_agent("other"), None);
        shelf.sync(&View {
            role: crate::Role::Viewer,
            active: Some(session("main", "cli")),
            ..Default::default()
        });
        assert_eq!(shelf.previous_agent("side"), None);
    }
}
