#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod agents;
mod background;
mod composer;
mod connection;
mod content;
mod dashboard;
mod design;
mod managed;
mod pages;
mod preferences;
mod projects;
mod studio;
mod terminal;
#[cfg(test)]
mod tests;
mod thread;
mod workspace;

use aster_host::{Host, HostRuntime, HostType};
use aster_protocol::{
    AgentInfo, Approval, Call, Capabilities, Card, Hit, Notice, Project, Reply, Role, Session,
    Task, Usage,
};
use background::{Action, Update};
use cpui::{App, IconName as I, Options, Shortcut, Ui, Window};
use design::{badge, icon, label, logo, theme};
use preferences::{Preferences, Saver};
use std::{collections::BTreeMap, mem};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

#[derive(Default)]
struct View {
    role: Role,
    version: String,
    cursor: i64,
    access: Capabilities,
    agents: Vec<String>,
    agent_details: Vec<AgentInfo>,
    projects: Vec<Project>,
    sessions: Vec<Session>,
    cards: Vec<Card>,
    active: Option<Session>,
    history: Vec<Task>,
    formatted: Vec<content::Document>,
    approvals: Vec<Approval>,
    reviews: BTreeMap<String, String>,
    notices: Vec<Notice>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Thread,
    Overview,
    Inbox,
    Search,
    Archive,
    Hosts,
    Devices,
    Usage,
    Settings,
    Agents,
    Studio,
}
impl Page {
    fn caption(self) -> &'static str {
        match self {
            Self::Thread => "会话",
            Self::Overview => "工作台",
            Self::Inbox => "收件箱",
            Self::Search => "搜索消息",
            Self::Archive => "归档与回收站",
            Self::Hosts => "主机",
            Self::Devices => "设备与授权",
            Self::Usage => "模型用量",
            Self::Settings => "偏好设置",
            Self::Agents => "Agent 管理",
            Self::Studio => "工作室",
        }
    }
}
struct Desktop {
    host: Option<Host>,
    current: Host,
    address: String,
    actions: mpsc::Sender<Action>,
    updates: mpsc::Receiver<Update>,
    git_watch: Option<watch::Sender<Option<workspace::GitQuery>>>,
    view: View,
    panel: workspace::Panel,
    editors: BTreeMap<String, workspace::Panel>,
    page: Page,
    width: f32,
    collapsed: bool,
    dark: bool,
    focused: bool,
    split_active: bool,
    split: Option<Box<Desktop>>,
    split_width: f32,
    initial: Option<String>,
    title: String,
    filter: String,
    query: String,
    composer: composer::Composer,
    draft: String,
    drafts: BTreeMap<String, String>,
    project: String,
    new_project: String,
    agent: String,
    fleet: agents::Fleet,
    pending: Option<Call>,
    resume_submission: Option<Call>,
    error: String,
    notice: String,
    offline: bool,
    command: String,
    editing: String,
    edit_id: String,
    branch: usize,
    branch_agent: String,
    branch_prompt: String,
    archive: Vec<Session>,
    hits: Option<Vec<Hit>>,
    reveal_turn: Option<(String, String)>,
    board: dashboard::Board,
    usage: dashboard::UsageView,
    account: connection::Account,
    studio: studio::Studio,
    detached: bool,
    review_index: usize,
    review_open: bool,
    seen: usize,
    changes: Option<Saver>,
}
impl Desktop {
    fn new(host: Host, address: String) -> Self {
        let (actions, _) = mpsc::channel(1);
        let (_, updates) = mpsc::channel(1);
        Self {
            panel: workspace::Panel::default(),
            editors: Default::default(),
            current: host.clone(),
            host: Some(host),
            address,
            actions,
            updates,
            git_watch: None,
            view: View::default(),
            page: Page::Thread,
            width: 260.,
            collapsed: false,
            dark: false,
            focused: false,
            split_active: false,
            split: None,
            split_width: 550.,
            initial: None,
            title: String::new(),
            filter: String::new(),
            query: String::new(),
            composer: Default::default(),
            draft: String::new(),
            drafts: Default::default(),
            project: String::new(),
            new_project: String::new(),
            agent: String::new(),
            fleet: Default::default(),
            pending: None,
            resume_submission: None,
            error: String::new(),
            notice: String::new(),
            offline: false,
            command: String::new(),
            editing: String::new(),
            edit_id: String::new(),
            branch: 0,
            branch_agent: String::new(),
            branch_prompt: String::new(),
            archive: Vec::new(),
            hits: None,
            reveal_turn: None,
            board: Default::default(),
            usage: Default::default(),
            account: connection::Account::default(),
            studio: studio::Studio::default(),
            detached: false,
            review_index: 0,
            review_open: false,
            seen: 0,
            changes: None,
        }
    }
    fn dispatch(&mut self, action: Action) {
        self.error.clear();
        self.notice.clear();
        if self.actions.try_send(action).is_err() {
            self.error = "请求队列暂不可用，请稍后重试。".into();
        }
    }
    fn run(&mut self, call: Call) {
        self.dispatch(Action::Run(call));
    }
    fn open(&mut self, page: Page) {
        self.page = page;
        match page {
            Page::Studio => self.reload_studio(),
            Page::Usage => self.request_usage(),
            Page::Archive => self.run(Call::Trash),
            Page::Devices if self.view.role == Role::Admin => {
                self.run(Call::Devices);
                self.run(Call::Audit);
            }
            Page::Inbox | Page::Agents => self.dispatch(Action::Refresh),
            _ => (),
        }
    }
    fn reload_studio(&mut self) {
        for call in self.studio.refresh() {
            self.run(call)
        }
    }
    fn select(&mut self, id: String) {
        self.reveal_turn = None;
        self.page = Page::Thread;
        self.dispatch(Action::Select(id));
    }
    fn toggle_theme(&mut self, ui: &mut Ui<'_>) {
        self.dark = !self.dark;
        ui.set_theme(theme(self.dark));
    }
    fn park_session(&mut self, session: Option<&str>) {
        let Some(id) = session else { return };
        if self.draft.is_empty() {
            self.drafts.remove(id);
        } else {
            self.drafts.insert(id.into(), mem::take(&mut self.draft));
        }
        if self.panel.editing() {
            self.editors.insert(id.into(), mem::take(&mut self.panel));
        }
    }
    fn reconcile_submission(&mut self, view: &View) {
        let Some(call) = self.resume_submission.take() else {
            return;
        };
        let (session, id) = match &call {
            Call::Submit { session, id, .. } | Call::Compose { session, id, .. } => (session, id),
            _ => return,
        };
        if !view.active.as_ref().is_some_and(|s| &s.id == session) {
            return;
        }
        if let Some(task) = view.history.iter().find(|task| &task.id == id) {
            self.composer.sent(task);
            if self.draft == task.prompt {
                self.draft.clear();
            }
        } else {
            self.pending = Some(call);
        }
    }
    fn pick(&mut self, view: View) {
        let old = self.view.active.as_ref().map(|s| s.id.clone());
        let new = view.active.as_ref().map(|s| &s.id);
        let pending = view
            .approvals
            .iter()
            .filter(|a| a.state == "pending")
            .count();
        if !view.role.can_run() {
            self.composer = Default::default();
            self.pending = None;
            self.resume_submission = None;
        }
        if old.as_ref() != new {
            self.composer.switch();
            self.park_session(old.as_deref());
            self.draft = new
                .and_then(|id| self.drafts.remove(id))
                .unwrap_or_default();
            self.pending = None;
            self.panel = new
                .and_then(|id| self.editors.remove(id))
                .unwrap_or_default();
            self.seen = 0;
            self.review_open = false;
        }
        self.reconcile_submission(&view);
        if pending > self.seen {
            self.review_open = true;
            self.review_index = 0;
        }
        self.seen = pending;
        if !self.project.is_empty() && view.project(&self.project).is_none() {
            self.project.clear();
            self.hits = None;
        }
        self.composer.sync_questions(&view);
        self.panel.sync_git_approval(&view.approvals);
        self.view = view;
        if self.offline {
            self.error.clear();
        }
        self.offline = false;
    }
    fn update(&mut self, ui: &mut Ui<'_>) {
        if let Some(host) = self.host.take() {
            let (watch, git) = watch::channel(None);
            self.git_watch = Some(watch);
            (self.actions, self.updates) =
                background::start(host, ui.waker(), self.initial.take(), git);
        }
        while let Ok(message) = self.updates.try_recv() {
            match message {
                Update::Snapshot(view) => self.pick(*view),
                Update::UsageChanged if self.page == Page::Usage => self.request_usage(),
                Update::UsageChanged => (),
                Update::Usage(session, rows) => self.usage.receive_all(session, rows),
                Update::StudioChanged => {
                    if self.page == Page::Studio {
                        for call in self.studio.changes() {
                            self.run(call)
                        }
                    }
                }
                Update::Studio(message) => {
                    for call in self.studio.receive(*message) {
                        self.run(call)
                    }
                }
                Update::Workspace(session, op, data) => {
                    if self.view.active.as_ref().is_some_and(|s| s.id == session) {
                        self.panel.receive(op, data);
                    }
                }
                Update::Preview(session, path, preview) => {
                    if self.view.active.as_ref().is_some_and(|s| s.id == session) {
                        self.panel.receive_preview(path, preview);
                    }
                }
                Update::Git(query, result) => {
                    if self.git_query().as_ref() == Some(&query) {
                        self.panel.receive_git(result);
                    }
                }
                Update::Screen(frame) => self.panel.receive_terminal(frame),
                Update::TerminalUnavailable(id) => self.panel.terminal_unavailable(&id),
                Update::Files(id, files) => {
                    if self.view.role.can_run()
                        && let Err(msg) = self.composer.stage(&id, files)
                    {
                        self.error = msg;
                    }
                }
                Update::Memory(id, reply) => {
                    if self.view.role.can_run()
                        && self.view.active.as_ref().is_some_and(|s| s.id == id)
                        && let Some(call) = self.composer.receive(id, reply)
                    {
                        self.run(call)
                    }
                }
                Update::Instruction(session, id) => {
                    if let Some(text) = self.composer.accept_instruction(&session, &id) {
                        if self.view.active.as_ref().is_some_and(|s| s.id == session) {
                            if self.draft == text {
                                self.draft.clear();
                            }
                        } else if self.drafts.get(&session) == Some(&text) {
                            self.drafts.remove(&session);
                        }
                    }
                }
                Update::Sent(task) => {
                    self.composer.sent(&task);
                    let Task {
                        session: id,
                        prompt,
                        ..
                    } = *task;
                    if self.view.active.as_ref().is_some_and(|s| s.id == id) && self.draft == prompt
                    {
                        self.draft.clear();
                        self.pending = None;
                    } else if self.drafts.get(&id) == Some(&prompt) {
                        self.drafts.remove(&id);
                    }
                }
                Update::Selected => {
                    self.title.clear();
                    self.reveal_turn = None;
                    self.page = Page::Thread;
                }
                Update::Search {
                    query,
                    project,
                    hits,
                } => {
                    if self.query.trim() == query && self.project == project.unwrap_or_default() {
                        self.hits = Some(hits);
                    }
                }
                Update::Success(message) => self.notice = message,
                Update::Error(message) => self.error = connection::user_error(&message),
                Update::Offline(message) => {
                    if message.contains("401 ") || message.contains("403 ") {
                        self.account.invalidate(&self.address);
                        self.view = View::default();
                        self.panel = workspace::Panel::default();
                        self.editors.clear();
                        self.drafts.clear();
                        self.composer = Default::default();
                        self.draft.clear();
                        self.pending = None;
                        self.resume_submission = None;
                        self.hits = None;
                        self.reveal_turn = None;
                        self.project.clear();
                        self.archive.clear();
                        self.usage = Default::default();
                        self.board = Default::default();
                        self.studio = studio::Studio::default();
                        self.account.devices.clear();
                        self.account.audit.clear();
                        self.account.clear_invite();
                        self.split = None;
                        self.page = Page::Hosts;
                    }
                    self.offline = true;
                    self.error = connection::user_error(&message);
                }
                Update::Data(data) => match data {
                    Reply::Sessions(items) => self.archive = items,
                    Reply::UsageReport(report) => self.usage.receive(report),
                    Reply::Devices(items) => self.account.devices = items,
                    Reply::Audit(items) => self.account.audit = items,
                    Reply::Device(_) => {
                        self.run(Call::Devices);
                        self.run(Call::Audit);
                    }
                    Reply::Invitation(invitation) => self.account.invite(ui, invitation),
                    Reply::Ok if self.page == Page::Archive => self.run(Call::Trash),
                    _ => (),
                },
            }
        }
        self.connection_updates();
    }
    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.column()
            .fill()
            .px(15)
            .py(17)
            .gap(12)
            .bg(t.background.mix(t.muted, 0.27))
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.image(logo()).size(32, 32).alt("Aster");
                    ui.text("Aster").font_bold().text_size(21).w_fill();
                    if icon(ui, "命令面板", I::Keyboard) {
                        ui.open_dialog(("commands", self.focused));
                    }
                    if icon(ui, "收起侧栏", I::SidebarCollapsed) {
                        self.collapsed = true;
                        ui.close_dialog("nav");
                    }
                });
                let online = !self.view.version.is_empty() && !self.offline;
                let dot = if online {
                    t.success
                } else if self.offline {
                    t.danger
                } else {
                    t.warning
                };
                ui.row()
                    .w_fill()
                    .gap(9)
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded(13)
                    .shadow_sm()
                    .p(11)
                    .items_center()
                    .children(|ui| {
                        ui.icon(if self.current.kind() == HostType::Local {
                            I::Laptop
                        } else {
                            I::Server
                        })
                        .size(19)
                        .text_color(t.secondary_foreground);
                        ui.column().w_fill().gap(3).children(|ui| {
                            ui.row().gap(6).items_center().children(|ui| {
                                ui.text(self.account.name(&self.address).unwrap_or(
                                    if self.current.kind() == HostType::Local {
                                        "本机工作区"
                                    } else {
                                        "远程工作区"
                                    },
                                ))
                                .truncate()
                                .text_size(13)
                                .font_semibold();
                                ui.canvas(8, 8)
                                    .paint(|p| p.rounded(cpui::Rect::new(0., 0., 8., 8.), 4., dot));
                            });
                            ui.text(
                                self.address
                                    .trim_start_matches("http://")
                                    .trim_start_matches("https://"),
                            )
                            .muted()
                            .text_size(12)
                            .w_fill()
                            .truncate();
                        });
                        if icon(ui, "切换主机", I::ChevronUpDown) {
                            self.open(Page::Hosts);
                            ui.close_dialog("nav");
                        }
                    });
                if !self.view.projects.is_empty() {
                    self.project_picker(ui);
                }
                if self.view.role.can_run()
                    && !self.view.agents.is_empty()
                    && ui
                        .button("新建会话")
                        .icon(I::Plus)
                        .primary()
                        .w_fill()
                        .clicked()
                {
                    ui.close_dialog("nav");
                    self.open_new_session(ui, None);
                }
                ui.column().w_fill().gap(2).children(|ui| {
                    let unread = self.view.notices.iter().filter(|i| !i.seen).count();
                    for (page, symbol) in [
                        (Page::Overview, I::Home),
                        (Page::Inbox, I::Inbox),
                        (Page::Agents, I::Cpu),
                        (Page::Usage, I::History),
                        (Page::Studio, I::Layers),
                    ] {
                        let mut target = self.page;
                        let link = ui
                            .sidebar_item(&mut target, page, page.caption())
                            .icon(symbol);
                        let link = if page == Page::Inbox && unread > 0 {
                            link.badge(unread)
                        } else {
                            link
                        };
                        if link.clicked() {
                            self.open(page);
                            ui.close_dialog("nav");
                        }
                    }
                });
                ui.row().w_fill().gap(5).items_center().children(|ui| {
                    label(ui, "最近会话");
                    ui.spacer();
                    if icon(ui, "搜索消息", I::Search) {
                        self.open(Page::Search);
                        ui.close_dialog("nav");
                    }
                    if icon(ui, "归档与回收站", I::Archive) {
                        self.open(Page::Archive);
                        ui.close_dialog("nav");
                    }
                });
                ui.text_input(&mut self.filter)
                    .icon(I::Search)
                    .small()
                    .placeholder("按标题或 Agent 筛选")
                    .clearable()
                    .w_fill();
                let filter = self.filter.to_lowercase();
                let visible: Vec<_> = self
                    .view
                    .sessions
                    .iter()
                    .filter(|s| {
                        !s.archived
                            && projects::includes(&self.project, s)
                            && (s.title.to_lowercase().contains(&filter)
                                || s.agent.to_lowercase().contains(&filter))
                    })
                    .collect();
                let mut pick = None;
                if visible.is_empty() {
                    ui.text(if self.filter.is_empty() {
                        "还没有会话"
                    } else {
                        "没有匹配的会话"
                    })
                    .text_sm()
                    .muted();
                    ui.spacer();
                } else {
                    let mut selected = if self.page == Page::Thread {
                        self.view.active.as_ref().map(|s| s.id.as_str())
                    } else {
                        None
                    };
                    ui.list(visible.len()).row_height(36).fill().show(|ui, i| {
                        let s = visible[i];
                        let card = self.view.cards.iter().find(|c| c.session.id == s.id);
                        let symbol = match card
                            .map(|c| (c.origin.as_str(), c.state.as_str(), c.pending))
                        {
                            Some((_, _, n)) if n > 0 => I::Shield,
                            _ if card.is_some_and(|c| c.questions > 0) => I::Help,
                            Some((_, "running", _)) => I::Play,
                            _ if card.is_some_and(|c| c.pinned) => I::Pin,
                            Some(("subagent" | "handoff" | "side" | "fork", _, _)) => I::GitFork,
                            _ => I::MessageSquare,
                        };
                        if ui
                            .sidebar_item(&mut selected, Some(s.id.as_str()), &s.title)
                            .icon(symbol)
                            .tooltip(&s.title)
                            .clicked()
                        {
                            pick = Some(s.id.clone());
                        }
                    });
                }
                if let Some(id) = pick {
                    self.select(id);
                    ui.close_dialog("nav");
                }
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    if ui
                        .button("设置")
                        .icon(I::Settings)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        self.open(Page::Settings);
                        ui.close_dialog("nav");
                    }
                    ui.spacer();
                    if icon(ui, "设备与授权", I::Smartphone) {
                        self.open(Page::Devices);
                        ui.close_dialog("nav");
                    }
                    if icon(ui, "新窗口", I::FloatingWindow) {
                        self.detached = true;
                    }
                    if icon(
                        ui,
                        if self.dark {
                            "浅色模式"
                        } else {
                            "深色模式"
                        },
                        if self.dark { I::Sun } else { I::Moon },
                    ) {
                        self.toggle_theme(ui);
                    }
                });
            });
    }
    fn surface(&mut self, ui: &mut Ui<'_>, small: bool) {
        self.composer.secondary = self.focused;
        self.panel.secondary = self.focused;
        let t = ui.theme();
        let bg = if self.page == Page::Thread && self.panel.chat() {
            t.surface
        } else {
            t.background
        };
        ui.column().fill().bg(bg).children(|ui| {
            if !self.focused || self.page != Page::Thread {
                ui.row()
                    .w_fill()
                    .h(61)
                    .px(18)
                    .gap(9)
                    .bg(t.surface)
                    .items_center()
                    .children(|ui| {
                        if small && !self.focused && icon(ui, "展开侧栏", I::Sidebar) {
                            if ui.window_size().0 < 875. {
                                ui.open_dialog("nav");
                            } else {
                                self.collapsed = false;
                            }
                        }
                        if self.page == Page::Thread {
                            self.thread_header(ui);
                        } else {
                            if icon(ui, "返回会话", I::ArrowLeft) {
                                self.open(Page::Thread);
                            }
                            ui.text("Aster").muted().font_medium();
                            ui.icon(I::ChevronRight)
                                .size(14)
                                .text_color(t.muted_foreground);
                            ui.text(self.page.caption()).font_semibold().w_fill();
                            if icon(ui, "刷新", I::Refresh) {
                                self.dispatch(Action::Refresh);
                                self.open(self.page);
                            }
                        }
                    });
                ui.row().h(1).w_fill().bg(t.border).children(|_| {});
            }
            if !self.error.is_empty() || !self.notice.is_empty() {
                let issue = !self.error.is_empty();
                let color = if issue { t.danger } else { t.success };
                ui.row()
                    .w_fill()
                    .px(18)
                    .py(6)
                    .gap(8)
                    .items_center()
                    .bg(t.surface.mix(color, 0.08))
                    .children(|ui| {
                        ui.icon(if issue { I::Alert } else { I::Check })
                            .size(16)
                            .text_color(color);
                        ui.text(if issue { &self.error } else { &self.notice })
                            .text_sm()
                            .w_fill()
                            .line_clamp(2);
                        if issue && ui.button("连接设置").small().outline().clicked() {
                            self.open(Page::Hosts);
                        }
                        if icon(ui, "关闭提示", I::Close) {
                            self.error.clear();
                            self.notice.clear();
                        }
                    });
            }
            ui.key(self.page.caption(), |ui| match self.page {
                Page::Thread => self.thread(ui),
                Page::Overview => self.overview(ui),
                Page::Inbox => self.inbox(ui),
                Page::Search => self.search(ui),
                Page::Hosts => self.hosts(ui),
                Page::Devices => self.devices(ui),
                Page::Settings => self.settings(ui),
                Page::Usage => self.usage(ui),
                Page::Agents => self.agents(ui),
                Page::Archive => self.archive(ui),
                Page::Studio => {
                    let result = self.studio.show(ui, &self.view);
                    for action in result.actions {
                        self.dispatch(action)
                    }
                    if let Some(id) = result.session {
                        self.select(id)
                    }
                    if let Some(error) = result.error {
                        self.error = error
                    }
                }
            });
        });
        self.dialogs(ui);
        self.host_dialogs(ui);
        self.context_dialogs(ui);
        self.sync_git(true);
    }
    fn git_query(&self) -> Option<workspace::GitQuery> {
        if self.page == Page::Thread && !self.offline {
            let session = self.view.active.as_ref()?;
            self.panel.git_query(&session.id, self.view.access)
        } else {
            None
        }
    }
    fn sync_git(&self, visible: bool) {
        if let Some(watch) = &self.git_watch {
            let query = visible.then(|| self.git_query()).flatten();
            watch.send_if_modified(|previous| {
                if *previous == query {
                    return false;
                }
                *previous = query;
                true
            });
        }
    }
    fn workspace(&mut self, ui: &mut Ui<'_>, small: bool) {
        self.split_active = self.split.is_some() && ui.window_size().0 >= 1060.;
        if let Some(mut secondary) = self.split.take() {
            secondary.split_active = self.split_active;
            if ui.window_size().0 < 1060. {
                secondary.sync_git(false);
                self.surface(ui, small);
                if self.split.is_none() {
                    self.split = Some(secondary);
                }
                return;
            }
            let mut width = self.split_width;
            let mut close = false;
            ui.resizable(&mut width)
                .min(365)
                .min_rest(365)
                .first(|ui| {
                    self.surface(ui, small);
                })
                .second(|ui| {
                    ui.key("secondary", |ui| {
                        let t = ui.theme();
                        secondary.dark = self.dark;
                        secondary.update(ui);
                        ui.column().fill().gap(0).children(|ui| {
                            ui.row()
                                .w_fill()
                                .gap(6)
                                .px(12)
                                .h(61)
                                .bg(t.surface)
                                .items_center()
                                .children(|ui| {
                                    let options: Vec<_> = secondary
                                        .view
                                        .sessions
                                        .iter()
                                        .filter(|s| !s.archived)
                                        .map(|s| (s.id.clone(), s.title.clone()))
                                        .collect();
                                    let mut value = secondary
                                        .view
                                        .active
                                        .as_ref()
                                        .map(|s| s.id.clone())
                                        .unwrap_or_default();
                                    if !options.is_empty()
                                        && ui.select(&mut value, &options).w_fill().changed()
                                    {
                                        secondary.select(value);
                                    }
                                    if secondary.page == Page::Thread
                                        && icon(ui, "更多操作", I::More)
                                    {
                                        ui.open_dialog(("session-actions", true));
                                    }
                                    if icon(ui, "关闭分屏", I::Close) {
                                        close = true;
                                    }
                                });
                            ui.row().h(1).w_fill().bg(t.border).children(|_| {});
                            secondary.surface(ui, false);
                        });
                    });
                });
            self.split_width = width;
            if !close {
                self.split = Some(secondary);
            }
        } else {
            self.surface(ui, small);
        }
    }
}
impl App for Desktop {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.update(ui);
        if self.page == Page::Hosts && self.actions.is_closed() && self.view.version.is_empty() {
            self.welcome(ui);
            if let Some(saver) = &mut self.changes {
                saver.update(Preferences {
                    dark: self.dark,
                    ..saver.last.clone()
                });
            }
            return;
        }
        if ui.shortcut_pressed(Shortcut::command('k')) {
            self.command.clear();
            ui.open_dialog(("commands", self.focused));
        }
        if ui.shortcut_pressed(Shortcut::command('n')) && self.view.role.can_run() {
            self.open_new_session(ui, None);
        }
        if ui.shortcut_pressed(Shortcut::command('f')) {
            self.open(Page::Search);
        }
        if ui.shortcut_pressed(Shortcut::command('b')) {
            self.collapsed = !self.collapsed;
        }
        if ui.shortcut_pressed(Shortcut::command(',')) {
            self.open(Page::Settings);
        }
        let small = self.collapsed || ui.window_size().0 < 875.;
        if small {
            self.workspace(ui, true);
        } else {
            let mut width = self.width;
            ui.resizable(&mut width)
                .min(224)
                .max(400)
                .min_rest(460)
                .first(|ui| self.sidebar(ui))
                .second(|ui| self.workspace(ui, false));
            self.width = width;
        }
        ui.sheet("nav")
            .side(cpui::Side::Left)
            .size(284)
            .children(|ui| self.sidebar(ui));
        if let Some(saver) = &mut self.changes {
            let selected = self.view.active.as_ref().map(|s| s.id.clone()).or_else(|| {
                self.account
                    .saved
                    .iter()
                    .find(|s| s.address == self.address)
                    .and_then(|s| s.selected.clone())
            });
            self.account
                .save_position(&self.address, selected.clone(), &self.project);
            saver.update(Preferences {
                dark: self.dark,
                width: self.width,
                collapsed: self.collapsed,
                split_width: self.split_width,
                selected,
                host: self.address.clone(),
                project: self.project.clone(),
                servers: self.account.saved.clone(),
            });
        }
    }
}
struct Shell {
    main: Desktop,
    others: Vec<(Window, Desktop)>,
}
impl App for Shell {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let window = ui.window();
        let active = if let Some((_, app)) = self.others.iter_mut().find(|(id, _)| *id == window) {
            app
        } else {
            &mut self.main
        };
        active.ui(ui);
        if mem::take(&mut active.detached) {
            let mut other = Desktop::new(active.current.clone(), active.address.clone());
            other.initial = active.view.active.as_ref().map(|s| s.id.clone());
            other.dark = active.dark;
            other.project = active.project.clone();
            let id = Window::named(Uuid::new_v4());
            ui.open_window(id, options(other.dark));
            self.others.push((id, other));
        }
    }
    fn close_requested(&mut self, window: Window) -> bool {
        self.others.retain(|(id, _)| *id != window);
        true
    }
}
fn options(dark: bool) -> Options {
    Options::new("Aster")
        .size(1240, 820)
        .min_size(560, 480)
        .theme(theme(dark))
        .icon(logo().clone())
}
fn main() -> anyhow::Result<()> {
    let prefs = Preferences::load();
    let explicit = ["ASTER_URL", "ASTER_TOKEN", "ASTER_CA", "ASTER_IDENTITY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    let managed = (!explicit).then(managed::ManagedHost::start).transpose()?;
    let (address, token, login) = if let Some(host) = &managed {
        (host.address().to_owned(), Default::default(), false)
    } else {
        let token = std::env::var("ASTER_TOKEN").unwrap_or_default();
        let login = token.is_empty();
        let address = std::env::var("ASTER_URL").unwrap_or_else(|_| {
            if login
                && !prefs.host.is_empty()
                && std::env::var_os("ASTER_CA").is_none()
                && std::env::var_os("ASTER_IDENTITY").is_none()
                && Host::new(&prefs.host, String::new()).is_ok()
            {
                prefs.host.clone()
            } else {
                "http://127.0.0.1:8787".into()
            }
        });
        (address, token, login)
    };
    let host = if let Some(host) = &managed {
        host.host()?
    } else {
        match (
            std::env::var_os("ASTER_CA"),
            std::env::var_os("ASTER_IDENTITY"),
        ) {
            (Some(ca), Some(identity)) => Host::paired(
                &address,
                token,
                &std::fs::read(ca)?,
                &std::fs::read(identity)?,
            )?,
            (None, None) => Host::new(&address, token)?,
            _ => anyhow::bail!("configure ASTER_CA and ASTER_IDENTITY together"),
        }
    };
    let mut app = Desktop::new(host, address.clone());
    app.dark = prefs.dark;
    app.width = prefs.width;
    app.split_width = prefs.split_width;
    app.collapsed = prefs.collapsed;
    app.account.saved = prefs.servers.clone();
    if let Some(server) = prefs
        .servers
        .iter()
        .find(|server| server.address == address)
    {
        app.initial.clone_from(&server.selected);
        app.project.clone_from(&server.project);
    } else if prefs.host == address {
        app.initial = prefs.selected.clone();
        app.project = prefs.project.clone();
    }
    app.account.url = address;
    if login {
        app.page = Page::Hosts;
        app.host = None;
    } else {
        app.account.remember(&app.address, &app.current);
        if managed.is_some()
            && let Some(server) = app
                .account
                .saved
                .iter_mut()
                .find(|server| server.address == app.address)
        {
            server.name = "这台电脑".into();
        }
        app.account
            .save_position(&app.address, app.initial.clone(), &app.project);
    }
    app.changes = Some(Saver::new(prefs));
    cpui::run(
        options(app.dark),
        Shell {
            main: app,
            others: Vec::new(),
        },
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
