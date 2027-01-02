#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod agent_icons;
mod agents;
mod background;
mod bot_picker_cache;
mod bots;
mod browser;
mod changes;
mod chrome;
mod composer;
mod connection;
mod content;
mod dashboard;
mod design;
mod desktop_integration;
mod dock;
mod device_panel;
mod experience;
mod feature_workbench;
mod glyph_icon;
mod home;
mod host_icon;
mod import_dialog;
mod inbox;
mod inspector;
mod layout;
mod market;
mod managed;
mod metrics;
mod navigation;
mod pages;
mod preferences;
mod projects;
mod providers;
mod question_form;
mod remote;
mod rewind;
mod studio;
mod terminal;
#[cfg(test)]
mod tests;
mod thread;
mod workspace;

use aster_host::{Host, HostRuntime, HostType};
use aster_protocol::{
    AgentInfo, Approval, Call, Capabilities, Card, HarnessInfo, Hit, Notice, Project, Reply, Role,
    Session, Task, Usage,
};
use background::{Action, Update};
use cpui::{App, AppControl, IconName as I, Options, Shortcut, Ui, Window};
use design::{badge, icon, label, logo, theme};
use preferences::{Preferences, Saver};
use std::{collections::BTreeMap, mem};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

#[derive(Default)]
struct View {
    role: Role,
    version: String,
    platform: String,
    cursor: i64,
    access: Capabilities,
    terminal_ctrl_copy_paste: bool,
    permissions: BTreeMap<String, Capabilities>,
    rewind: Option<aster_protocol::RewindState>,
    agents: Vec<String>,
    agent_details: Vec<AgentInfo>,
    harnesses: Vec<HarnessInfo>,
    projects: Vec<Project>,
    project_locations: BTreeMap<String, aster_protocol::ProjectLocation>,
    project_registration: bool,
    side_agent_switch: bool,
    fork_at: bool,
    managed_project_access: bool,
    project_access: BTreeMap<String, Capabilities>,
    project_grants: BTreeMap<String, aster_protocol::ProjectAccess>,
    configured_projects: std::collections::BTreeSet<String>,
    sessions: Vec<Session>,
    cards: Vec<Card>,
    active: Option<Session>,
    history: Vec<Task>,
    formatted: Vec<content::Document>,
    turn_usage: Option<thread::usage::TurnUsage>,
    approvals: Vec<Approval>,
    reviews: BTreeMap<String, String>,
    notices: Vec<Notice>,
    acp_permission_choices: bool,
    later: bool,
    later_loaded: bool,
    server_now: i64,
    snoozed: Vec<Notice>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Thread,
    Overview,
    Bots,
    Inbox,
    Search,
    Archive,
    Remote,
    Phone,
    Browser,
    Devices,
    Usage,
    Settings,
    Agents,
    Studio,
    Features,
    Market,
}
impl Page {
    fn caption(self) -> &'static str {
        match self {
            Self::Thread => "会话",
            Self::Overview => "总览",
            Self::Bots => "机器人",
            Self::Inbox => "收件箱",
            Self::Search => "搜索消息",
            Self::Archive => "归档与回收站",
            Self::Remote => "远程桌面",
            Self::Phone => "手机投屏",
            Self::Browser => "浏览器",
            Self::Devices => "设备与授权",
            Self::Usage => "模型用量",
            Self::Settings => "偏好设置",
            Self::Agents => "Harness",
            Self::Studio => "工作室",
            Self::Features => "需求",
            Self::Market => "市场",
        }
    }
}
#[derive(Default)]
pub(crate) struct MessageCountTracker {
    pub(crate) key: String,
    pub(crate) result: Option<(i64, bool)>,
    pub(crate) inflight: bool,
}

struct Desktop {
    host: Option<Host>,
    current: Host,
    address: String,
    managed_address: Option<String>,
    local_agents: Option<providers::Local>,
    provider_form: providers::Editor,
    registration: projects::Registration,
    access_editor: Option<projects::AccessEditor>,
    actions: mpsc::Sender<Action>,
    updates: mpsc::Receiver<Update>,
    git_watch: Option<watch::Sender<Option<workspace::GitQuery>>>,
    view: View,
    panel: workspace::Panel,
    file_history: Option<changes::History>,
    editors: BTreeMap<String, workspace::Panel>,
    page: Page,
    nav: navigation::Navigation,
    bots: bots::Editor,
    pub(crate) bot_picker_options: Vec<(String, String)>,
    pub(crate) skill_picker_options: Vec<(String, String)>,
    pub(crate) mcp_picker_options: Vec<String>,
    pub(crate) message_count_tracker: std::sync::Arc<std::sync::Mutex<MessageCountTracker>>,
    pub(crate) project_cfg_bg: std::sync::Arc<
        std::sync::Mutex<
            std::collections::BTreeMap<String, (i64, aster_protocol::ProjectFeatureConfig)>,
        >,
    >,
    market: market::MarketState,
    import_dialog: import_dialog::ImportDialogState,
    feature_workbench: feature_workbench::FeatureWorkbenchState,
    requests_panel: inspector::requests::RequestsPanelState,
    metrics: metrics::Summary,
    remote: remote::Viewer,
    phone: Option<device_panel::DevicePanel>,
    browser: browser::Browser,
    inspector_width: f32,
    shelf: inspector::Shelf,
    width: f32,
    fixed_sidebar: bool,
    zoom: u16,
    collapsed: bool,
    dark: bool,
    follow_system: bool,
    pane: u8,
    grid: layout::Grid,
    dense: bool,
    pane_rect: Option<cpui::Rect>,
    split_active: bool,
    companions: Vec<Desktop>,
    split_width: f32,
    initial: Option<String>,
    title: String,
    filter: String,
    query: String,
    settings_query: String,
    settings_search_focus: bool,
    settings_tab: String,
    settings_open: bool,
    settings_source: Option<Page>,
    settings_scope: pages::settings_ui::Scope,
    trash_confirm: Option<String>,
    shortcut_recording: Option<String>,
    shortcut_feedback: String,
    command_index: usize,
    command_scope: usize,
    command_archived: bool,
    palette: thread::palette::State,
    transcript: Option<Vec<u8>>,
    thread_find_open: bool,
    thread_find_query: String,
    thread_find_index: usize,
    composer: composer::Composer,
    composer_focus_target: Option<String>,
    draft: String,
    drafts: BTreeMap<String, String>,
    rewind_drafts: BTreeMap<String, rewind::RewindDraft>,
    project: String,
    new_project: String,
    agent: String,
    fleet: agents::Fleet,
    pending: Option<Call>,
    working_clocks: thread::working::Clocks,
    resume_submission: Option<Call>,
    launch_prompt: Option<String>,
    launch_session: Option<String>,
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
    search_marker: Option<thread::palette::Marker>,
    board: dashboard::Board,
    usage: dashboard::UsageView,
    account: connection::Account,
    studio: studio::Studio,
    detached: bool,
    review_index: usize,
    review_open: bool,
    pending_acp: Option<String>,
    seen: usize,
    changes: Option<Saver>,
    system_notifications: experience::SystemNotifications,
    desktop_status: std::sync::Arc<std::sync::Mutex<desktop_integration::DesktopIntegrationStatus>>,
    pending_desktop_action: Option<desktop_integration::DesktopUiAction>,
    dev_tools: pages::settings_ui::DevToolsState,
}
impl Desktop {
    fn new(host: Host, address: String) -> Self {
        let (actions, _) = mpsc::channel(1);
        let (_, updates) = mpsc::channel(1);
        Self {
            panel: workspace::Panel::default(),
            file_history: None,
            editors: Default::default(),
            current: host.clone(),
            host: Some(host),
            address,
            managed_address: None,
            local_agents: None,
            provider_form: Default::default(),
            registration: Default::default(),
            access_editor: None,
            actions,
            updates,
            git_watch: None,
            view: View::default(),
            page: Page::Thread,
            nav: Default::default(),
            bots: Default::default(),
            bot_picker_options: Vec::new(),
            skill_picker_options: Vec::new(),
            mcp_picker_options: Vec::new(),
            message_count_tracker: std::sync::Arc::new(std::sync::Mutex::new(
                MessageCountTracker::default(),
            )),
            project_cfg_bg: Default::default(),
            market: Default::default(),
            import_dialog: Default::default(),
            feature_workbench: Default::default(),
            requests_panel: Default::default(),
            metrics: Default::default(),
            remote: Default::default(),
            phone: None,
            browser: browser::Browser::default(),
            inspector_width: 440.,
            shelf: Default::default(),
            width: 272.,
            fixed_sidebar: false,
            zoom: 0,
            collapsed: false,
            dark: false,
            follow_system: false,
            pane: 0,
            grid: Default::default(),
            dense: false,
            pane_rect: None,
            split_active: false,
            companions: Vec::new(),
            split_width: 550.,
            initial: None,
            title: String::new(),
            filter: String::new(),
            query: String::new(),
            settings_query: String::new(),
            settings_search_focus: false,
            settings_tab: "general".into(),
            settings_open: false,
            settings_source: None,
            settings_scope: Default::default(),
            dev_tools: Default::default(),
            trash_confirm: None,
            shortcut_recording: None,
            shortcut_feedback: String::new(),
            command_index: 0,
            command_scope: 0,
            command_archived: false,
            palette: Default::default(),
            transcript: None,
            thread_find_open: false,
            thread_find_query: String::new(),
            thread_find_index: 0,
            composer: Default::default(),
            composer_focus_target: None,
            draft: String::new(),
            drafts: Default::default(),
            rewind_drafts: Default::default(),
            project: String::new(),
            new_project: String::new(),
            agent: String::new(),
            fleet: Default::default(),
            pending: None,
            working_clocks: Default::default(),
            resume_submission: None,
            launch_prompt: None,
            launch_session: None,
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
            search_marker: None,
            board: Default::default(),
            usage: Default::default(),
            account: connection::Account::default(),
            studio: studio::Studio::default(),
            detached: false,
            review_index: 0,
            review_open: false,
            pending_acp: None,
            seen: 0,
            changes: None,
            system_notifications: Default::default(),
            desktop_status: Default::default(),
            pending_desktop_action: None,
        }
    }
    fn dispatch(&mut self, action: Action) -> bool {
        let creating = matches!(&action, Action::Run(Call::Create { .. }));
        let comparison = match &action {
            Action::RunComparison(request, _) => Some(*request),
            _ => None,
        };
        self.error.clear();
        self.notice.clear();
        if self.actions.try_send(action).is_err() {
            if let Some(request) = comparison {
                self.studio.comparison_failed(request);
            }
            if creating {
                self.launch_prompt = None;
                self.composer.launch_workflow = None;
            }
            self.error = "请求队列暂不可用，请稍后重试。".into();
            return false;
        }
        true
    }
    fn run(&mut self, call: Call) {
        if let Call::DecideAcp { id, .. } = &call {
            if self.offline || self.pending_acp.is_some() || !self.view.role.permits(&call) {
                return;
            }
            let id = id.clone();
            if self.dispatch(Action::Run(call)) {
                self.pending_acp = Some(id);
            }
            return;
        }
        self.dispatch(Action::Run(call));
    }
    fn open(&mut self, page: Page) {
        if page == Page::Settings {
            if !self.settings_open && self.page != Page::Settings {
                self.settings_source = Some(self.page);
            }
            self.settings_open = true;
            self.settings_search_focus = true;
            self.shortcut_recording = None;
            self.shortcut_feedback.clear();
            return;
        }
        self.settings_source = None;
        if self.settings_open || self.page == Page::Settings {
            self.settings_scope = Default::default();
        }
        self.settings_open = false;
        self.show_main_pane();
        if page == Page::Agents {
            self.fleet.reset_to_agents();
        }
        let reopening_market = page == Page::Market && self.page == Page::Market;
        self.page = page;
        match page {
            Page::Market => self.market_opened(reopening_market),
            Page::Studio => self.reload_studio(),
            Page::Usage => self.request_usage(),
            Page::Archive => self.run(Call::Trash),
            Page::Devices if self.view.role == Role::Admin => {
                self.run(Call::Devices);
                self.run(Call::Audit);
            }
            Page::Inbox | Page::Agents => {
                self.dispatch(Action::Refresh);
            }
            _ => (),
        }
    }
    fn append_draft(&mut self, text: &str) {
        if !self.view.role.can_run()
            || self.view.active.as_ref().is_none_or(|s| s.archived)
            || text.trim().is_empty()
        {
            return;
        }
        let separator = if self.draft.is_empty() || self.draft.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        if self.draft.len() + separator.len() + text.len() > aster_plugin::MAX_INPUT {
            self.error = "加入后将超过草稿长度上限。请复制所需部分。".into();
            return;
        }
        self.draft.push_str(separator);
        self.draft.push_str(text);
        self.pending = None;
        self.panel.activate_chat();
        self.browser.side = false;
        self.open(Page::Thread);
    }
    fn reload_studio(&mut self) {
        for call in self.studio.refresh() {
            self.run(call)
        }
    }
    fn select(&mut self, id: String) {
        self.show_main_pane();
        self.reveal_turn = None;
        self.search_marker = None;
        self.page = Page::Thread;
        self.composer_focus_target = (id == composer::NEW_SESSION).then_some(id.clone());
        self.track_selection(&id);
        self.dispatch(Action::Select(id));
    }
    fn toggle_theme(&mut self, ui: &mut Ui<'_>) {
        self.apply_appearance(
            ui,
            if self.dark {
                cpui::Appearance::Light
            } else {
                cpui::Appearance::Dark
            },
        );
    }
    fn apply_appearance(&mut self, ui: &mut Ui<'_>, choice: cpui::Appearance) {
        self.follow_system = choice == cpui::Appearance::System;
        ui.set_themes(theme(false), theme(true));
        ui.set_appearance(choice);
        self.dark = match choice {
            cpui::Appearance::Light => false,
            cpui::Appearance::Dark => true,
            cpui::Appearance::System => ui.theme().is_dark(),
        };
    }
    fn park_session(&mut self, session: Option<&str>) {
        let id = session.unwrap_or(composer::NEW_SESSION);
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
            Call::Submit { session, id, .. }
            | Call::Compose { session, id, .. }
            | Call::SubmitWithOptions { session, id, .. } => (session, id),
            _ => return,
        };
        if !view.active.as_ref().is_some_and(|s| &s.id == session) {
            return;
        }
        if let Some(task) = view.history.iter().find(|task| &task.id == id) {
            let fresh = self.composer.sent(task);
            if fresh && self.draft == task.prompt {
                self.draft.clear();
                self.request_composer_focus(session);
            }
        } else {
            self.pending = Some(call);
        }
    }
    fn pick(&mut self, mut view: View) {
        if view.later && !view.later_loaded {
            view.snoozed.clone_from(&self.view.snoozed);
        }
        self.selection_finished(&view);
        if self.pending_acp.as_ref().is_some_and(|id| {
            self.view.role != view.role
                || !view
                    .history
                    .iter()
                    .any(|task| task.approval.as_ref() == Some(id) && task.decision.is_none())
        }) {
            self.pending_acp = None;
        }
        let old = self.view.active.as_ref().map(|s| s.id.clone());
        let new = view.active.as_ref().map(|s| &s.id);
        let launching = self
            .launch_session
            .as_ref()
            .is_some_and(|id| Some(id) == new);
        let pending = view
            .approvals
            .iter()
            .filter(|a| a.state == "pending")
            .count();
        if old.as_ref() != new
            || !changes::available(&view)
            || self.view.role.can_review() != view.role.can_review()
        {
            self.file_history = None;
        }
        if !view.role.can_run() {
            self.composer = Default::default();
            self.draft.clear();
            self.drafts.clear();
            self.rewind_drafts.clear();
            self.editors.clear();
            self.pending = None;
            self.resume_submission = None;
            self.launch_prompt = None;
            self.launch_session = None;
        }
        if old.as_ref() != new {
            self.browser.side = false;
            self.composer.switch();
            let keep_project_dock = !self.inspector_closed()
                && matches!(self.panel.target, workspace::Target::Project { .. });
            if !keep_project_dock {
                self.park_session(old.as_deref());
            }
            self.draft = self
                .drafts
                .remove(new.map_or(composer::NEW_SESSION, String::as_str))
                .unwrap_or_default();
            self.pending = None;
            if launching {
                self.drafts.remove(composer::NEW_SESSION);
                self.draft = self.launch_prompt.clone().unwrap_or_default();
            }
            if !keep_project_dock {
                self.panel = new
                    .and_then(|id| self.editors.remove(id))
                    .unwrap_or_default();
            }
            self.seen = 0;
            self.review_open = false;
        }
        self.reconcile_submission(&view);
        self.sync_rewind(&view);
        if pending > self.seen && self.experience().auto_review {
            self.review_open = true;
            self.review_index = 0;
        }
        self.seen = pending;
        if !self.project.is_empty() && view.project(&self.project).is_none() {
            self.project.clear();
            self.hits = None;
        }
        self.composer.sync_questions(&view);
        let mut rebound = Vec::new();
        for card in &view.cards {
            if card.origin != "side" {
                continue;
            }
            self.composer
                .bind_agent(&card.session.id, &card.session.agent);
            let previous = self
                .view
                .cards
                .iter()
                .find(|old| old.session.id == card.session.id)
                .map(|old| old.session.agent.as_str());
            if previous.is_some_and(|agent| agent != card.session.agent) {
                rebound.push((card.session.id.clone(), card.session.agent.clone()));
            }
        }
        for (session, agent) in rebound {
            self.rebind_models(&session, &agent);
        }
        self.shelf.sync(&view);
        self.panel.restrict(view.access);
        self.panel.sync_git_approval(&view.approvals);
        self.sync_inbox(&view, !self.offline && !view.version.is_empty());
        self.view = view;
        if launching {
            let launch = self.launch_session.take().zip(self.launch_prompt.take());
            if let Some((_, prompt)) = launch {
                let session = self.view.active.as_ref().unwrap().id.clone();
                self.composer.move_new_draft(&session);
                self.request_composer_focus(&session);
                if let Some(flow_id) = self.composer.take_launch_workflow() {
                    self.draft.clear();
                    self.drafts.remove(composer::NEW_SESSION);
                    self.pending = None;
                    let call = Call::Workflow {
                        action: aster_protocol::FlowAction::Start {
                            id: flow_id,
                            session,
                            input: prompt,
                            request_id: Uuid::new_v4().to_string(),
                        },
                    };
                    if self.dispatch(Action::Run(call)) {
                        self.notice = "工作流已启动。".into();
                    }
                } else {
                    let call = self.composer.submission(session, &prompt, None);
                    self.pending = Some(call.clone());
                    self.run(call);
                }
            }
        }
        if self.offline {
            self.error.clear();
        }
        self.offline = false;
    }
    fn update(&mut self, ui: &mut Ui<'_>) {
        if let Some(host) = self.host.take() {
            let (watch, git) = watch::channel(None);
            self.git_watch = Some(watch);
            let rescan = self
                .local_agents
                .as_ref()
                .filter(|_| self.managed_address.as_deref() == Some(self.address.as_str()))
                .map(providers::Local::desktop_agents);
            (self.actions, self.updates) =
                background::start(host, ui.waker(), self.initial.take(), git, rescan);
        }
        while let Ok(message) = self.updates.try_recv() {
            match message {
                Update::Snapshot(view) => {
                    self.announce(ui, &view);
                    self.pick(*view);
                }
                Update::BotList(items) => self.apply_bot_summaries(&items),
                Update::Inspect(message) => {
                    if let Some((session, agent)) = self.shelf.receive(*message) {
                        self.rebind_models(&session, &agent);
                    }
                }
                Update::Summary(metrics) => self.metrics = metrics,
                Update::Discovery(agent, data) => {
                    if self.view.role.can_run() {
                        self.composer.discovered(agent, data);
                    }
                }
                Update::FileChanges(session, task, result) => {
                    if let Some(history) = &mut self.file_history {
                        history.receive(&session, task.as_deref(), result);
                    }
                }
                Update::TurnPreview(request, result) => {
                    if let Some(history) = &mut self.file_history {
                        history.receive_preview(request, result);
                    }
                }
                Update::ProjectAccess(project, saving, result) => {
                    self.receive_access(ui, &project, saving, result);
                }
                Update::ProjectUpdated(project, result) => {
                    self.receive_project_update(&project, result);
                }
                Update::ProjectRemoved(project, removed) => {
                    self.receive_project_removal(ui, &project, removed);
                }
                Update::ProjectWorktrees(project, agent, result) => {
                    self.receive_project_worktrees(&project, &agent, result);
                }
                Update::ProjectWorktreeCreated(project, created) => {
                    self.receive_project_worktree_created(ui, &project, created);
                }
                Update::RegistrationFailed(id) => self.registration_failed(&id),
                Update::Reopened(id, project) => self.registered(ui, &id, project, true),
                Update::CreateFailed => {
                    self.launch_prompt = None;
                    self.launch_session = None;
                    self.composer.launch_workflow = None;
                }
                Update::UsageChanged if self.page == Page::Usage => self.request_usage(),
                Update::UsageChanged => (),
                Update::Usage(session, rows) => self.usage.receive_all(session, rows),
                Update::StudioChanged => {
                    self.shelf.invalidate_artifacts();
                    if self.page == Page::Studio {
                        for call in self.studio.changes() {
                            self.run(call)
                        }
                    }
                }
                Update::Studio(message) => {
                    self.receive_module_reply(message.reply_ref());
                    let market_call = message.call_ref().clone();
                    let market_reply = message.reply_ref().clone();
                    let mut calls = self.studio.receive(*message);
                    calls.extend(self.market_receive(&market_call, &market_reply));
                    for call in calls {
                        self.run(call)
                    }
                }
                Update::StudioComparisonFailed(request) => {
                    self.studio.comparison_failed(request);
                }
                Update::Workspace(session, op, data) => {
                    if (self.panel.target.key() == session
                        || self.view.active.as_ref().is_some_and(|s| {
                            s.id == session
                                && matches!(self.panel.target, workspace::Target::Session(_))
                        }))
                        && workspace::Panel::accepts(self.panel_access(), &op)
                    {
                        if matches!(
                            op,
                            aster_protocol::WorkspaceAction::RestoreFileChange { .. }
                                | aster_protocol::WorkspaceAction::RestoreTurnFiles { .. }
                                | aster_protocol::WorkspaceAction::RestoreTurnWithConversation { .. }
                        ) && matches!(data, Reply::Approval(_))
                        {
                            // Keep any unsaved editor open when submitting an
                            // independent restore request from the timeline.
                            self.review_open = true;
                            self.notice = "文件恢复请求已提交，等待审批。".into();
                        } else {
                            self.panel.receive(op, data);
                        }
                    }
                }
                Update::Preview(key, path, preview) => {
                    if self.panel_access().files && self.panel.target.key() == key {
                        self.panel.receive_preview(path, preview);
                    }
                }
                Update::Git(query, result) => {
                    if self.git_query().as_ref() == Some(&query) {
                        self.panel.receive_git(result);
                    }
                }
                Update::Screen(frame) => {
                    if self.view.access.terminal || self.panel_access().terminal {
                        self.panel.receive_terminal(frame);
                    }
                }
                Update::TerminalUnavailable(id) => self.panel.terminal_unavailable(&id),
                Update::Files(id, files) => {
                    if self.view.role.can_run()
                        && let Err(msg) = self.composer.stage(&id, files)
                    {
                        self.error = msg;
                    }
                }
                Update::Memory(target, reply) => {
                    self.sync_draft_memory();
                    if self.view.role.can_run()
                        && self.accepts_memory_target(&target)
                        && let Some(call) = self.composer.receive_target(&target, reply)
                    {
                        self.run(call)
                    }
                }
                Update::MemoryError(target, message) => {
                    self.sync_draft_memory();
                    if self.view.role.can_run() && self.accepts_memory_target(&target) {
                        self.composer.receive_error(message);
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
                    let fresh = self.composer.sent(&task);
                    let Task {
                        id: task_id,
                        session: id,
                        prompt,
                        ..
                    } = *task;
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|call| composer::call_id(call) == Some(task_id.as_str()))
                    {
                        self.pending = None;
                    }
                    if fresh {
                        if self.view.active.as_ref().is_some_and(|s| s.id == id) {
                            if self.draft == prompt {
                                self.draft.clear();
                            }
                            self.request_composer_focus(&id);
                        } else if self.drafts.get(&id) == Some(&prompt) {
                            self.drafts.remove(&id);
                        }
                    }
                }
                Update::Created(id) => {
                    if self.launch_prompt.is_some() {
                        self.launch_session = Some(id);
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
                Update::Error(message) => {
                    self.market_action_failed(&message);
                    let error = connection::user_error(&message);
                    self.bots_transport_error(&error);
                    self.error = error;
                }
                Update::AcpFailed(id) => {
                    if self.pending_acp.as_ref() == Some(&id) {
                        self.pending_acp = None;
                    }
                }
                Update::HarnessChecked(id, result) => {
                    self.fleet.harness_checked(id, result);
                    self.start_next_harness_check();
                }
                Update::HarnessChoice(id, result) => {
                    self.fleet.harness_choice(id, result);
                    self.start_next_harness_check();
                }
                Update::HarnessProgress(id, phase) => self.fleet.harness_progress(id, phase),
                Update::HarnessFinished(id, result) => {
                    self.fleet.harness_finished(id, result);
                    self.dispatch(Action::Refresh);
                    self.start_next_harness_check();
                }
                Update::Inbox(message) => self.receive_inbox(*message),
                Update::InboxAck => self.inbox_acknowledge(),
                Update::InboxFailed(message) => {
                    self.inbox_failed();
                    self.error = connection::user_error(&message);
                }
                Update::Offline(message) => {
                    self.pending_acp = None;
                    self.bots_offline(false);
                    if message.contains("401 ") || message.contains("403 ") {
                        self.account.invalidate(&self.address);
                        self.view = View::default();
                        self.nav = Default::default();
                        self.browser = Default::default();
                        self.registration = Default::default();
                        self.remote = Default::default();
                        self.metrics = Default::default();
                        self.panel = workspace::Panel::default();
                        self.editors.clear();
                        self.drafts.clear();
                        self.composer = Default::default();
                        self.draft.clear();
                        self.pending = None;
                        self.resume_submission = None;
                        self.launch_prompt = None;
                        self.launch_session = None;
                        self.hits = None;
                        self.palette = Default::default();
                        self.search_marker = None;
                        self.reveal_turn = None;
                        self.project.clear();
                        self.archive.clear();
                        self.usage = Default::default();
                        self.board = Default::default();
                        self.studio = studio::Studio::default();
                        self.bots_offline(true);
                        self.account.devices.clear();
                        self.account.audit.clear();
                        self.account.clear_invite();
                        self.companions.clear();
                        self.grid = Default::default();
                        self.page = Page::Thread;
                    }
                    self.offline = true;
                    self.error = connection::user_error(&message);
                }
                Update::DevTools(action, result) => self.receive_dev_tools(action, result),
                Update::Repo(action, result) => self.repo_dialog_receive(action, result),
                Update::Data(data) => {
                    self.receive_module_reply(&data);
                    match data {
                        Reply::WorktreeOptions {
                            agent,
                            project,
                            items,
                        } if self
                            .view
                            .active
                            .as_ref()
                            .is_some_and(|s| s.agent == agent && s.project == project)
                            && self.view.access.worktree_sessions =>
                        {
                            self.panel.receive_worktrees(items);
                        }
                        Reply::ProjectRegistered(project) => {
                            self.registered(ui, &project.id.clone(), project, false);
                        }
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
                    }
                }
            }
        }
        if self.remote.connected()
            && (self.page != Page::Remote || self.offline || !self.view.role.can_shell())
        {
            self.remote = Default::default();
        }
        if self.page != Page::Phone {
            self.phone = None;
        }
        self.connection_updates();
    }
    pub(crate) fn fetch_project_config_bg(&self, project: String) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let slot = std::sync::Arc::clone(&self.project_cfg_bg);
        let host = self.current.clone();
        handle.spawn(async move {
            let reply = host
                .call(Call::Extension {
                    action: aster_protocol::ExtensionAction::GetProjectConfig {
                        project: project.clone(),
                    },
                })
                .await;
            if let Ok(Reply::ProjectFeatureConfig(info)) = reply
                && let Ok(mut map) = slot.lock()
            {
                map.insert(project, (info.updated, info.config));
            }
        });
    }
    pub(crate) fn ensure_message_count(&mut self, query: &str) {
        let trimmed = query.trim();
        if trimmed.chars().count() < 2 {
            if let Ok(mut tracker) = self.message_count_tracker.lock() {
                tracker.key.clear();
                tracker.result = None;
                tracker.inflight = false;
            }
            self.palette.message_count = None;
            return;
        }
        let key = format!("{trimmed}|{}", self.command_archived);
        let mut should_fetch = false;
        if let Ok(mut tracker) = self.message_count_tracker.lock() {
            if tracker.key != key {
                tracker.key = key.clone();
                tracker.result = None;
                tracker.inflight = true;
                should_fetch = true;
            } else if !tracker.inflight {
                self.palette.message_count = tracker.result;
            }
        }
        if should_fetch {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let tracker = std::sync::Arc::clone(&self.message_count_tracker);
                let host = self.current.clone();
                let query_string = trimmed.to_owned();
                let request_key = key.clone();
                let archived = self.command_archived;
                handle.spawn(async move {
                    let reply = host
                        .call(aster_protocol::Call::Extension {
                            action: aster_protocol::ExtensionAction::SearchCount {
                                query: query_string,
                                archived,
                                project: None,
                            },
                        })
                        .await;
                    if let Ok(Reply::SearchCount { total, capped }) = reply
                        && let Ok(mut state) = tracker.lock()
                        && state.key == request_key
                    {
                        state.result = Some((total, capped));
                        state.inflight = false;
                    }
                });
            } else if let Ok(mut tracker) = self.message_count_tracker.lock()
                && tracker.key == key
            {
                tracker.inflight = false;
            }
        }
    }
    fn receive_module_reply(&mut self, reply: &Reply) {
        match reply {
            Reply::Bots(items) => self.apply_bot_summaries(items),
            Reply::Catalog(pkgs) => {
                self.skill_picker_options = pkgs
                    .iter()
                    .map(|p| (p.skill.name.clone(), p.skill.description.clone()))
                    .collect();
            }
            Reply::Services(svcs) => {
                self.mcp_picker_options = svcs.iter().map(|s| s.name.clone()).collect();
            }
            _ => {}
        }
        if let Reply::SearchCount { total, capped } = reply {
            self.palette.message_count = Some((*total, *capped));
        }
        self.bots_receive_reply(reply);
        self.market_receive_data(reply);
        self.import_dialog_receive(reply);
        self.feature_workbench_receive(reply);
        self.model_requests_receive(reply);
        self.project_feature_config_receive(reply);
    }
    fn surface(&mut self, ui: &mut Ui<'_>, small: bool) {
        self.composer.pane = self.pane;
        self.panel.pane = self.pane;
        let t = ui.theme();
        let side_dock = self.dock_side_by_side(ui.window_size().0);
        ui.column()
            .fill()
            .bg(design::sidebar_bg(t.is_dark()))
            .pr(if self.pane != 0 { 4 } else { 8 })
            .pb(8)
            .children(|ui| {
                if side_dock {
                    let mut width = self.inspector_width.max(420.);
                    ui.resizable(&mut width)
                        .size_second()
                        .min(400)
                        .min_rest(440)
                        .first(|ui| {
                            ui.column().fill().children(|ui| {
                                self.main_page_column(ui, small);
                            });
                        })
                        .second(|ui| {
                            ui.column().fill().pl(4).children(|ui| self.right_dock_pane(ui));
                        });
                    self.inspector_width = width;
                } else {
                    self.main_page_column(ui, small);
                }
            });
        if !side_dock
            && !self.inspector_closed()
            && !self.settings_open
            && self.page != Page::Settings
        {
            self.dock_sheet(ui);
        }
        self.dialogs(ui);
        self.board_dialogs(ui);
        self.registration_dialog(ui);
        self.project_access_dialog(ui);
        if !self.settings_open && self.page != Page::Settings {
            self.provider_dialog(ui);
        }
        self.context_dialogs(ui);
        self.import_dialog_overlay(ui);
        self.sync_git(true);
    }

    fn main_page_column(&mut self, ui: &mut Ui<'_>, small: bool) {
        let t = ui.theme();
        ui.column()
            .fill()
            .bg(design::sidebar_bg(t.is_dark()))
            .children(|ui| {
                if matches!(self.page, Page::Overview | Page::Inbox) && !self.split_active {
                    let insets = ui.title_bar_insets();
                    ui.row()
                        .w_fill()
                        .h(insets.height.max(44.))
                        .bg(design::sidebar_bg(t.is_dark()))
                        .pl(if small && self.pane == 0 {
                            insets.left
                        } else {
                            0.
                        })
                        .pr(insets.right + 8.)
                        .gap(6.)
                        .items_center()
                        .drag_window()
                        .children(|ui| {
                            if small && self.pane == 0 {
                                self.sidebar_trigger(ui);
                            }
                            self.overview_inbox_switcher(ui);
                            self.tools_button(ui);
                            if self.pane == 0 && !self.split_active {
                                self.dock_toolbar_icons(ui);
                            }
                        });
                } else {
                    self.heading(ui, small);
                }
                ui.column()
                    .fill()
                    .rounded(12)
                    .border(1, t.border)
                    .bg(design::app_bg(t.is_dark()))
                    .overflow_hidden()
                    .children(|ui| {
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
                                    if issue
                                        && self.offline
                                        && ui.button("连接设置").small().outline().clicked()
                                    {
                                        self.open_computers();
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
                            Page::Bots => self.bots_page(ui),
                            Page::Features => self.feature_workbench_page(ui),
                            Page::Market => self.market_page(ui),
                            Page::Inbox => self.inbox(ui),
                            Page::Search => self.search(ui),
                            Page::Remote => self.remote_desktop(ui),
                            Page::Phone => self.phone.get_or_insert_default().show(ui),
                            Page::Browser => self.show_browser(ui),
                            Page::Devices => self.devices(ui),
                            Page::Settings => {}
                            Page::Usage => self.usage(ui),
                            Page::Agents => self.agents(ui),
                            Page::Archive => self.archive(ui),
                            Page::Studio => {
                                let result = self.studio.show(ui, &self.view);
                                if let Some(destination) = result.destination {
                                    self.open_studio(destination);
                                }
                                for action in result.actions {
                                    self.dispatch(action);
                                }
                                if let Some(id) = result.session {
                                    self.select(id)
                                }
                                if let Some(text) = result.draft {
                                    self.append_draft(&text);
                                }
                                if let Some(error) = result.error {
                                    self.error = error
                                }
                                if let Some(run) = result.open_feature {
                                    self.open_feature_run(run);
                                }
                                if let Some(page) = result.open_page {
                                    self.open(page);
                                }
                            }
                        });
                    });
            });
    }
    fn git_query(&self) -> Option<workspace::GitQuery> {
        if self.offline || self.inspector_closed() {
            return None;
        }
        let access = self.panel_access();
        let key = self.panel.target.session_id().unwrap_or_default();
        self.panel.git_query(&key, access)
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
}
impl App for Desktop {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.follow_system {
            self.dark = ui.theme().is_dark();
        }
        self.update(ui);
        if let Some(action) = self.pending_desktop_action.take() {
            match action {
                desktop_integration::DesktopUiAction::NewSession => {
                    self.open_new_session_entry(ui);
                }
            }
        }
        self.browser.pump(ui, self.experience());
        self.notification_action(ui);
        if self.page != Page::Agents {
            self.fleet.leave_page();
        }
        self.observe_navigation();
        if self.account.login_required {
            self.welcome(ui);
            if let Some(saver) = &mut self.changes {
                saver.update(Preferences {
                    dark: self.dark,
                    follow_system: self.follow_system,
                    ..saver.last.clone()
                });
            }
            return;
        }
        let focused_pane = self.keyboard_focus_pane();
        let shortcut_overrides = self
            .changes
            .as_ref()
            .map(|s| s.last.shortcut_overrides.clone())
            .unwrap_or_default();
        let settings_modal_open = self.settings_open || self.page == Page::Settings;
        let recording_shortcut = self.shortcut_recording.is_some();
        let pressed = |ui: &Ui<'_>, action: pages::shortcuts::Action| {
            !recording_shortcut
                && (!settings_modal_open
                    || matches!(
                        action,
                        pages::shortcuts::Action::Settings
                            | pages::shortcuts::Action::FindInSession
                    ))
                && pages::shortcuts::pressed(ui, &shortcut_overrides, action)
        };
        if pressed(ui, pages::shortcuts::Action::CommandPalette) {
            self.command.clear();
            self.command_index = 0;
            ui.open_dialog(("commands", self.pane));
        }
        if pressed(ui, pages::shortcuts::Action::NewSession) {
            let target = self.shortcut_pane(focused_pane);
            if target.view.role.can_run() {
                target.open_new_session_entry(ui);
            }
        }
        if pressed(ui, pages::shortcuts::Action::NewUnscopedSession) {
            let target = self.shortcut_pane(focused_pane);
            if target.view.role.can_run() {
                target.open_unscoped_new_session(ui);
            }
        }
        if pressed(ui, pages::shortcuts::Action::OpenProject) {
            self.shortcut_pane(focused_pane).open_registration(ui);
        }
        if pressed(ui, pages::shortcuts::Action::PrevSession) {
            self.shortcut_pane(focused_pane)
                .select_adjacent_session(false);
        }
        if pressed(ui, pages::shortcuts::Action::NextSession) {
            self.shortcut_pane(focused_pane)
                .select_adjacent_session(true);
        }
        if pressed(ui, pages::shortcuts::Action::StashPrompt)
            && self.page == Page::Thread
            && self.view.role.can_run()
            && self.launch_prompt.is_none()
            && self
                .view
                .active
                .as_ref()
                .is_none_or(|session| !session.archived && self.view.workspace_available(session))
        {
            let (key, agent) = self.view.active.as_ref().map_or_else(
                || (composer::NEW_SESSION.to_owned(), self.agent.clone()),
                |session| (session.id.clone(), session.agent.clone()),
            );
            self.stash_current_prompt(&key, &agent);
        }
        if pressed(ui, pages::shortcuts::Action::FindInSession) {
            let target_page = self.shortcut_pane(focused_pane).page;
            if settings_modal_open || target_page == Page::Settings {
                self.settings_search_focus = true;
            } else if target_page == Page::Agents {
                self.shortcut_pane(focused_pane).focus_fleet_search();
            } else if target_page == Page::Browser {
                self.shortcut_pane(focused_pane).browser.open_find();
            } else if target_page == Page::Market {
                self.shortcut_pane(focused_pane).market_focus_search();
            } else if target_page == Page::Thread {
                self.shortcut_pane(focused_pane).open_find_in_session();
            } else {
                self.open(Page::Search);
            }
        }
        if pressed(ui, pages::shortcuts::Action::OpenBrowser) {
            self.open_browser();
        }
        if !settings_modal_open
            && pressed(ui, pages::shortcuts::Action::ToggleInspector)
        {
            self.toggle_inspector();
        }
        if pressed(ui, pages::shortcuts::Action::ToggleSidebar) {
            self.collapsed = !self.collapsed;
        }
        if pressed(ui, pages::shortcuts::Action::Settings) {
            self.open(Page::Settings);
        }
        if pressed(ui, pages::shortcuts::Action::Back) {
            self.travel(false);
        }
        if pressed(ui, pages::shortcuts::Action::Forward) {
            self.travel(true);
        }
        if pressed(ui, pages::shortcuts::Action::OpenInbox) {
            self.open(Page::Inbox);
        }
        if pressed(ui, pages::shortcuts::Action::OpenWorkflows) {
            self.open_studio(studio::Destination::Workflows);
        }
        let settings_modal_open = self.settings_open || self.page == Page::Settings;
        let small = self.collapsed || ui.window_size().0 < 875.;
        ui.column()
            .w_fill()
            .h_fill()
            .disabled(settings_modal_open)
            .children(|ui| {
                if small {
                    self.workspace(ui, true);
                } else {
                    if !self.fixed_sidebar {
                        self.width = 272.;
                    }
                    let mut width = self.width;
                    let previous = self.width;
                    ui.resizable(&mut width)
                        .min(224)
                        .max(400)
                        .min_rest(460)
                        .first(|ui| self.sidebar(ui))
                        .second(|ui| self.workspace(ui, false));
                    if (previous - width).abs() > 0.5 {
                        self.fixed_sidebar = true;
                        self.width = width;
                    }
                }
            });
        if settings_modal_open {
            ui.close_dialog("nav");
        } else {
            self.tree_dialogs(ui);
            ui.sheet("nav")
                .side(cpui::Side::Left)
                .size(284)
                .children(|ui| self.sidebar(ui));
        }
        self.settings_modal(ui);
        self.browser_overlays(ui);
        if settings_modal_open && !self.settings_open && self.page != Page::Settings {
            self.settings_scope = Default::default();
        }
        if (self.settings_open || self.page == Page::Settings) && self.settings_tab == "hosts" {
            self.host_dialogs(ui);
        } else {
            self.account.leave_computer_settings();
        }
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
            if let Some(server) = self
                .account
                .saved
                .iter_mut()
                .find(|s| s.address == self.address)
                && server.sidebar != self.nav.layout
            {
                server.sidebar.clone_from(&self.nav.layout);
            }
            saver.update(Preferences {
                dark: self.dark,
                follow_system: self.follow_system,
                start_blank: saver.last.start_blank,
                width: self.width,
                fixed_sidebar: self.fixed_sidebar,
                zoom: self.zoom,
                collapsed: self.collapsed,
                split_width: self.split_width,
                selected,
                host: self.address.clone(),
                project: self.project.clone(),
                servers: self.account.saved.clone(),
                send_on_enter: saver.last.send_on_enter,
                shortcut_overrides: saver.last.shortcut_overrides.clone(),
                bots: saver.last.bots.clone(),
                experience: saver.last.experience,
                tray_icon: saver.last.tray_icon,
                close_behavior: saver.last.close_behavior,
                global_shortcut: saver.last.global_shortcut.clone(),
            });
        }
    }
}
struct Shell {
    main: Desktop,
    others: Vec<(Window, Desktop)>,
    desktop_integration: desktop_integration::DesktopIntegration,
}
impl App for Shell {
    fn update(&mut self, app: &mut AppControl<'_>) {
        self.desktop_integration.update(app, &mut self.main);
        // Same rule as CPUI's default App::update: quitting when every window has closed.
        if app.windows().is_empty() {
            app.quit();
        }
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let window = ui.window();
        if window == Window::MAIN {
            self.desktop_integration
                .note_main_focus(ui.window_focused());
        }

        let active = if let Some((_, app)) = self.others.iter_mut().find(|(id, _)| *id == window) {
            app
        } else {
            &mut self.main
        };
        // CPUI keeps one zoom across native windows. Only the main window's
        // size drives automatic scaling so that two windows cannot oscillate.
        let primary = active.changes.is_some();
        if primary {
            let zoom = preferences::layout_zoom(active.zoom, ui.window_size(), ui.zoom());
            if (zoom - ui.zoom()).abs() > 0.001 {
                ui.set_zoom(zoom);
            }
        }
        active.ui(ui);
        if mem::take(&mut active.detached) {
            let mut other = Desktop::new(active.current.clone(), active.address.clone());
            other.account.saved.clone_from(&active.account.saved);
            other.account.remember(&other.address, &other.current);
            other.initial = active.view.active.as_ref().map(|s| s.id.clone());
            other.managed_address.clone_from(&active.managed_address);
            other.local_agents.clone_from(&active.local_agents);
            other.dark = active.dark;
            other.follow_system = active.follow_system;
            other.zoom = active.zoom;
            other.width = active.width;
            other.fixed_sidebar = active.fixed_sidebar;
            other.project = active.project.clone();
            let id = Window::named(Uuid::new_v4());
            ui.open_window(id, options(other.dark, other.follow_system));
            self.others.push((id, other));
        }
    }
    fn close_requested(&mut self, window: Window) -> bool {
        if window == Window::MAIN {
            let prefs = self
                .main
                .changes
                .as_ref()
                .map(|s| &s.last)
                .cloned()
                .unwrap_or_default();
            let behavior = desktop_integration::effective_close_behavior(
                prefs.close_behavior,
                self.desktop_integration.tray_active(),
                desktop_integration::is_wayland_session(),
            );
            if behavior != desktop_integration::CloseBehavior::Quit {
                self.desktop_integration.request_close(behavior);
                return false;
            }
        }
        self.others.retain(|(id, _)| *id != window);
        true
    }
}
fn options(dark: bool, follow_system: bool) -> Options {
    Options::new("Aster")
        .app_id(desktop_integration::desktop_app_id())
        .size(1240, 820)
        .min_size(560, 480)
        .integrated_title_bar(true)
        .themes(theme(false), theme(true))
        .appearance(if follow_system {
            cpui::Appearance::System
        } else if dark {
            cpui::Appearance::Dark
        } else {
            cpui::Appearance::Light
        })
        .icon(logo().clone())
}
fn main() -> anyhow::Result<()> {
    // Single instance first: a second launch hands its arguments to the running process and
    // exits before starting a second managed host or opening a window (CPUI desktop guide).
    let instance =
        match cpui_desktop::SingleInstance::acquire(desktop_integration::SINGLE_INSTANCE_ID) {
            Ok(cpui_desktop::Acquired::Held(instance)) => Some(instance),
            Ok(cpui_desktop::Acquired::Forwarded) => return Ok(()),
            Err(error) => {
                // Guide section 4: running without the guarantee beats refusing to start.
                eprintln!("Aster: single-instance check unavailable: {error}");
                None
            }
        };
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
    app.managed_address = managed.as_ref().map(|h| h.address().to_owned());
    app.local_agents = managed.as_ref().map(|h| h.profiles.clone());
    app.dark = prefs.dark;
    app.follow_system = prefs.follow_system;
    app.width = prefs.width;
    app.fixed_sidebar = prefs.fixed_sidebar;
    app.zoom = prefs.zoom;
    app.split_width = prefs.split_width;
    app.collapsed = prefs.collapsed;
    app.account.saved = prefs.servers.clone();
    if let Some(server) = prefs
        .servers
        .iter()
        .find(|server| server.address == address)
    {
        app.nav.layout.clone_from(&server.sidebar);
        app.initial.clone_from(&server.selected);
        app.project.clone_from(&server.project);
    } else if prefs.host == address {
        app.initial = prefs.selected.clone();
        app.project = prefs.project.clone();
    }
    if prefs.start_blank && !login {
        app.initial = Some(composer::NEW_SESSION.into());
    }
    app.account.url = address;
    if login {
        app.account.login_required = true;
        app.host = None;
    } else {
        app.account.remember(&app.address, &app.current);
        if managed.is_some()
            && let Some(server) = app
                .account
                .saved
                .iter_mut()
                .find(|server| server.address == app.address && server.name.is_empty())
        {
            server.name = "这台电脑".into();
        }
        app.account
            .save_position(&app.address, app.initial.clone(), &app.project);
    }
    app.changes = Some(Saver::new(prefs));
    let desktop_status = app.desktop_status.clone();
    cpui::run(
        options(app.dark, app.follow_system),
        Shell {
            main: app,
            others: Vec::new(),
            desktop_integration: desktop_integration::DesktopIntegration::new(
                instance,
                desktop_status,
            ),
        },
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
