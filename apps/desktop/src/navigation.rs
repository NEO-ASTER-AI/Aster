//! The sidebar keeps one virtual list for pinned and project sessions.
mod history;
mod project_menu;
#[cfg(test)]
mod tests;
use super::*;
use crate::studio::Destination;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

/// Window- and pane-local overlay input ownership. Explicit popup bodies mark
/// themselves only while CPUI builds them; selects conservatively own input
/// while their composite control has focus because CPUI does not expose their
/// open state. The root shortcut dispatcher drains these marks every pass.
pub(crate) struct PopupScope;

#[derive(Default)]
struct PopupFrame {
    pane: u8,
    open: u16,
}

thread_local! {
    static POPUP_FRAMES: RefCell<HashMap<cpui::Window, PopupFrame>> = RefCell::default();
}

impl PopupScope {
    pub(crate) fn enter(ui: &Ui<'_>, pane: u8) {
        POPUP_FRAMES.with(|frames| {
            frames.borrow_mut().entry(ui.window()).or_default().pane = pane;
        });
    }

    pub(crate) fn open(ui: &Ui<'_>) {
        POPUP_FRAMES.with(|frames| {
            let mut frames = frames.borrow_mut();
            let frame = frames.entry(ui.window()).or_default();
            frame.open |= 1 << frame.pane.min(15);
        });
    }

    pub(crate) fn select(ui: &Ui<'_>, response: &cpui::Response) {
        if response.focused() {
            Self::open(ui);
        }
    }

    fn take(ui: &Ui<'_>) -> u16 {
        POPUP_FRAMES
            .with(|frames| frames.borrow_mut().remove(&ui.window()))
            .map_or(0, |frame| frame.open)
    }
}

macro_rules! popup_select {
    ($ui:expr, $widget:expr) => {{
        let response = $widget.response();
        $crate::navigation::PopupScope::select($ui, &response);
        response
    }};
}
pub(crate) use popup_select;

#[derive(Default)]
pub struct Navigation {
    trail: history::Trail,
    pub(crate) layout: SidebarLayout,
    hide_host: bool,
    filtering: bool,
    scope: SessionScope,
    rename: Option<(String, String)>,
    pending_cursor: Option<i64>,
    inbox_owner: Option<u8>,
    followed_active: Option<String>,
    multi_mode: bool,
    selected_many: BTreeSet<String>,
    project_remove: Option<project_menu::ProjectRemoveDraft>,
    folder_change: Option<String>,
    folder_update: Option<String>,
}

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct SidebarLayout {
    collapsed: BTreeSet<String>,
    favorites: BTreeSet<String>,
    archived_projects: BTreeSet<String>,
    order: Order,
}

impl SidebarLayout {
    pub(crate) fn project_archived(&self, id: &str) -> bool {
        self.archived_projects.contains(id)
    }

    pub(crate) fn set_project_archived(&mut self, id: &str, archived: bool) -> bool {
        if archived {
            self.archived_projects.insert(id.to_owned())
        } else {
            self.archived_projects.remove(id)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    #[default]
    Recent,
    Title,
    Priority,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Page(Page),
    Studio(Destination),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MultiAction {
    Archive,
    Stop,
    Clear,
}

fn multi_archive_ids(sessions: &[Session], selected: &BTreeSet<String>) -> Vec<String> {
    sessions
        .iter()
        .filter(|session| selected.contains(&session.id) && !session.archived)
        .map(|session| session.id.clone())
        .collect()
}

fn multi_stop_task_ids(cards: &[Card], selected: &BTreeSet<String>) -> Vec<String> {
    cards
        .iter()
        .filter(|card| selected.contains(&card.session.id))
        .filter_map(|card| {
            matches!(card.state.as_str(), "running" | "cancelling" | "queued")
                .then(|| card.current_task.clone())
                .flatten()
        })
        .collect()
}

fn link_visible(options: &experience::Experience, entry: Entry) -> bool {
    match entry {
        Entry::Page(Page::Overview) => options.show_overview,
        Entry::Studio(Destination::Documents) => options.show_documents,
        Entry::Studio(Destination::Automations) => options.show_automations,
        Entry::Studio(Destination::Extensions) | Entry::Page(Page::Market) => {
            options.show_extensions
        }
        Entry::Page(Page::Usage) => options.show_usage,
        Entry::Page(Page::Remote) => options.show_remote,
        _ => true,
    }
}

// Indices are persisted in Experience.page_order. Append new entries at the end.
const LINKS: [(Entry, I, &str); 6] = [
    (Entry::Page(Page::Overview), I::Table, "总览"),
    (Entry::Studio(Destination::Documents), I::Files, "产物"),
    (
        Entry::Studio(Destination::Automations),
        I::Clock,
        "定时任务",
    ),
    (Entry::Page(Page::Market), I::ShoppingBag, "市场"),
    (Entry::Page(Page::Usage), I::History, "用量"),
    (Entry::Page(Page::Remote), I::Monitor, "远程桌面"),
];

pub(crate) fn sidebar_page(index: usize) -> (I, &'static str) {
    let (_, icon, label) = LINKS[index];
    (icon, label)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum SessionScope {
    #[default]
    All,
    Waiting,
    Busy,
    Draft,
    Failed,
    Pinned,
}

const SESSION_SCOPES: [(SessionScope, &str); 6] = [
    (SessionScope::All, "全部会话"),
    (SessionScope::Waiting, "待审批或回答"),
    (SessionScope::Busy, "执行中或排队中"),
    (SessionScope::Draft, "有草稿"),
    (SessionScope::Failed, "失败或中断"),
    (SessionScope::Pinned, "已置顶"),
];

impl SessionScope {
    fn matches(self, card: Option<&Card>, draft: impl FnOnce() -> bool) -> bool {
        match self {
            Self::All => true,
            Self::Draft => draft(),
            Self::Waiting => card.is_some_and(|c| c.pending > 0 || c.questions > 0),
            Self::Busy => card.is_some_and(|c| {
                matches!(c.state.as_str(), "running" | "cancelling") || c.queued > 0
            }),
            Self::Failed => {
                card.is_some_and(|c| matches!(c.state.as_str(), "failed" | "interrupted"))
            }
            Self::Pinned => card.is_some_and(|c| c.pinned),
        }
    }
}

enum TreeRow<'a> {
    Group {
        id: &'a str,
        title: &'a str,
        count: usize,
        /// The project is gone from the host; only its old sessions remain.
        removed: bool,
    },
    Session(&'a Session, Option<&'a Card>),
}

const FAVORITES: &str = "\0pinned";

/// Sidebar width below which the links render as an activity bar.
const COMPACT_SIDEBAR_WIDTH: f32 = 240.;

/// Longest session title a rename may submit, in bytes of the trimmed title.
pub(crate) const RENAME_TITLE_LIMIT: usize = 512;

/// The title a rename submits, or `None` when the raw input cannot be used.
/// Both rename dialogs share this so they trim and cap the same way.
pub(crate) fn rename_title(raw: &str) -> Option<&str> {
    let title = raw.trim();
    (!title.is_empty() && title.len() <= RENAME_TITLE_LIMIT).then_some(title)
}

fn next_pending_in_order(order: &[i64], current: Option<i64>) -> Option<i64> {
    if order.is_empty() {
        return None;
    }
    let Some(current) = current else {
        return order.first().copied();
    };
    if let Some(index) = order.iter().position(|seq| *seq == current) {
        return order.get((index + 1) % order.len()).copied();
    }
    order
        .iter()
        .find(|seq| **seq > current)
        .or_else(|| order.first())
        .copied()
}

/// Application dialogs own their keyboard chords before the global pending
/// queue. Keep the same pane-aware dialog coverage as command submission and
/// include the board confirmations rendered just before this check.
fn pending_overlay_open(ui: &Ui<'_>) -> bool {
    const WINDOW: [&str; 4] = ["nav", "tree-rename", "close-pane", "project-remove"];
    const PANED: &[&str] = &[
        "progress",
        "new",
        "commands",
        "edit-queued",
        "rename",
        "branch",
        "session-actions",
        "questions",
        "send-model",
        "register-project",
        "project-access",
        "local-provider",
        "local-agent",
        "reviews",
        "overview-stop",
        "overview-archive",
        "overview-archive-idle",
        "overview-stop-batch",
        "overview-archive-picked",
        "overview-delete",
        "inbox-later-custom",
        "server-name",
        "delete-server",
        "invite",
        "device-auth",
        "session-bots",
        "file-history",
        "archive-trash",
        "clear-browser-data",
    ];
    WINDOW.iter().any(|id| ui.is_dialog_open(*id))
        || PANED
            .iter()
            .any(|id| (0..9u8).any(|pane| ui.is_dialog_open((*id, pane))))
}

pub(super) fn age(created: i64, now: i64) -> String {
    if created <= 0 {
        return String::new();
    }
    match now.saturating_sub(created) {
        n if n < 60 => "刚刚".into(),
        n if n < 3600 => format!("{}m", n / 60),
        n if n < 86400 => format!("{}h", n / 3600),
        n if n < 604800 => format!("{}d", n / 86400),
        n => format!("{}w", n / 604800),
    }
}

/// What sits at the right end of a session row, Kettu-style: a live status mark while work is
/// active, otherwise the compact activity time (and the draft tag when present).
enum SessionEnd {
    Spinner(&'static str),
    Symbol(I, &'static str),
    Text(String),
}

fn session_end(card: Option<&Card>, draft: bool, show_activity_time: bool, now: i64) -> SessionEnd {
    let text = |stamp: String| {
        let joined = match (draft, stamp.is_empty()) {
            (true, false) => format!("草稿  {stamp}"),
            (true, true) => "草稿".into(),
            (false, _) => stamp,
        };
        SessionEnd::Text(joined)
    };
    match card {
        Some(c) if c.pending > 0 => SessionEnd::Symbol(I::Shield, "待审批"),
        Some(c) if c.questions > 0 => SessionEnd::Symbol(I::Help, "待回答"),
        Some(c) if c.state == "running" => SessionEnd::Spinner("执行中"),
        Some(c) if c.state == "cancelling" => SessionEnd::Spinner("停止中"),
        Some(c) if c.queued > 0 => text(format!("排队 {}", c.queued)),
        Some(c) if c.paused => SessionEnd::Symbol(I::Pause, "已暂停"),
        Some(c) if c.state == "failed" => SessionEnd::Symbol(I::Alert, "失败"),
        Some(c) => text(if show_activity_time {
            age(c.updated, now)
        } else {
            String::new()
        }),
        None => text(String::new()),
    }
}

impl View {
    fn tree<'a>(
        &'a self,
        selected: &str,
        filter: &str,
        nav: &Navigation,
        draft: impl Fn(&str) -> bool,
    ) -> Vec<TreeRow<'a>> {
        let cards: HashMap<_, _> = self
            .cards
            .iter()
            .map(|c| (c.session.id.as_str(), c))
            .collect();
        let filter = filter.trim().to_lowercase();
        let searching = !filter.is_empty() || nav.scope != SessionScope::All;
        let mut groups = HashMap::<&str, Vec<_>>::new();
        for session in self
            .sessions
            .iter()
            .filter(|s| !s.archived && projects::includes(selected, s))
        {
            let project = session.project.as_deref().unwrap_or_default();
            if !filter.is_empty()
                && !session.title.to_lowercase().contains(&filter)
                && !session.agent.to_lowercase().contains(&filter)
                && !self
                    .project(project)
                    .is_some_and(|p| p.title.to_lowercase().contains(&filter))
            {
                continue;
            }
            let card = cards.get(session.id.as_str()).copied();
            if !nav.scope.matches(card, || draft(&session.id)) {
                continue;
            }
            let group = if card.is_some_and(|c| c.pinned) {
                FAVORITES
            } else {
                project
            };
            groups
                .entry(group)
                .or_default()
                .push(TreeRow::Session(session, card));
        }
        for group in groups.values_mut() {
            match nav.layout.order {
                Order::Recent => {}
                Order::Title => group.sort_by_cached_key(|row| match row {
                    TreeRow::Session(s, _) => s.title.to_lowercase(),
                    _ => String::new(),
                }),
                Order::Priority => group.sort_by_key(|row| match row {
                    TreeRow::Session(_, Some(card)) if card.pending + card.questions > 0 => 0,
                    TreeRow::Session(_, Some(card))
                        if matches!(card.state.as_str(), "running" | "cancelling")
                            || card.queued > 0 =>
                    {
                        1
                    }
                    TreeRow::Session(_, Some(card))
                        if matches!(card.state.as_str(), "failed" | "interrupted") =>
                    {
                        2
                    }
                    _ => 3,
                }),
            }
        }
        let mut rows = Vec::new();
        let mut push = |id: &'a str, title: &'a str, even_empty: bool| {
            let mut sessions = groups.remove(id).unwrap_or_default();
            if sessions.is_empty() && (!even_empty || searching) {
                return;
            }
            rows.push(TreeRow::Group {
                id,
                title,
                count: sessions.len(),
                removed: false,
            });
            if searching || !nav.layout.collapsed.contains(id) {
                rows.append(&mut sessions);
            }
        };
        push(FAVORITES, "已置顶", false);
        for project in self
            .projects
            .iter()
            .filter(|p| !nav.layout.project_archived(&p.id) && nav.layout.favorites.contains(&p.id))
        {
            push(&project.id, &project.title, true);
        }
        push("", "Agent 默认目录", false);
        for project in self.projects.iter().filter(|p| {
            !nav.layout.project_archived(&p.id) && !nav.layout.favorites.contains(&p.id)
        }) {
            push(&project.id, &project.title, true);
        }
        // A removed project must not make its old conversations unreachable.
        let mut unavailable: Vec<_> = groups.into_iter().collect();
        unavailable.sort_by_key(|(id, _)| *id);
        for (id, sessions) in unavailable {
            if self.project(id).is_some() && nav.layout.project_archived(id) {
                continue;
            }
            rows.push(TreeRow::Group {
                id,
                title: id,
                count: sessions.len(),
                removed: true,
            });
            if searching || !nav.layout.collapsed.contains(id) {
                rows.extend(sessions);
            }
        }
        rows
    }
}

impl Desktop {
    pub(crate) fn open_studio(&mut self, destination: Destination) {
        self.studio.open(destination);
        self.open(Page::Studio);
    }

    pub(crate) fn host_name(&self) -> &str {
        self.account.name(&self.address).unwrap_or_else(|| {
            if self.current.kind() == HostType::Local {
                "这台电脑"
            } else {
                &self.address
            }
        })
    }

    pub(crate) fn host_icon(&self) -> I {
        if self.current.kind() == HostType::Local {
            I::Laptop
        } else {
            I::Server
        }
    }

    fn host_platform(&self) -> &str {
        if !self.view.platform.is_empty() {
            &self.view.platform
        } else if self.current.kind() == HostType::Local {
            std::env::consts::OS
        } else {
            ""
        }
    }

    fn host_os_icon(&self, ui: &mut Ui<'_>) {
        crate::host_icon::show(ui, self.host_platform(), self.host_icon(), 15.);
    }

    pub(crate) fn sidebar_trigger(&mut self, ui: &mut Ui<'_>) {
        let trigger = ui
            .button("展开侧栏")
            .tooltip("展开侧栏")
            .icon(I::Sidebar)
            .icon_only()
            .ghost()
            .small()
            .response();
        if trigger.clicked() {
            if ui.window_size().0 < 875. {
                ui.open_dialog("nav");
            } else {
                self.collapsed = false;
            }
        } else if self.experience().hover_sidebar
            && !ui.is_dialog_open("nav")
            // Tabbing past the button should not move focus into the preview.
            && (trigger.hovered() || !trigger.focused())
        {
            let height = (ui.window_size().1 - 88.).max(160.);
            ui.hover_card(&trigger).w(self.width + 24.).children(|ui| {
                ui.column()
                    .w_fill()
                    .h(height)
                    .children(|ui| self.sidebar(ui));
            });
        }
    }

    fn nav_tools(&mut self, ui: &mut Ui<'_>) {
        let bar = ui.title_bar_insets();
        ui.row()
            .w_fill()
            .h(44)
            .pl(bar.left)
            .gap(1)
            .items_center()
            .drag_window()
            .children(|ui| {
                if icon(ui, "收起侧栏", I::Sidebar) {
                    self.collapsed = true;
                    ui.close_dialog("nav");
                }
                for (forward, name, symbol) in [
                    (false, "后退", I::ChevronLeft),
                    (true, "前进", I::ChevronRight),
                ] {
                    if ui
                        .button(name)
                        .small()
                        .ghost()
                        .icon(symbol)
                        .icon_only()
                        .tooltip(name)
                        .disabled(!self.nav.trail.can_move(forward))
                        .clicked()
                    {
                        self.travel(forward);
                        ui.close_dialog("nav");
                    }
                }
                if self.view.role.can_run()
                    && let Some(session) = self.view.active.as_ref().filter(|s| !s.archived)
                {
                    let pinned = self
                        .view
                        .cards
                        .iter()
                        .any(|c| c.session.id == session.id && c.pinned);
                    if icon(
                        ui,
                        if pinned {
                            "取消置顶"
                        } else {
                            "置顶会话"
                        },
                        if pinned { I::PinOff } else { I::Pin },
                    ) {
                        self.run(Call::Pin {
                            session: session.id.clone(),
                            pinned: !pinned,
                        });
                    }
                }
                ui.spacer();
                if icon(ui, "打开收件箱", I::Inbox) {
                    ui.close_dialog("nav");
                    self.open(Page::Inbox);
                }
                if icon(ui, "命令面板", I::Search) {
                    ui.close_dialog("nav");
                    self.command.clear();
                    self.command_index = 0;
                    ui.open_dialog(("commands", self.pane));
                }
            });
    }

    fn new_session_has_draft(&self) -> bool {
        self.view.role.can_run()
            && ((self.view.active.is_none() && !self.draft.trim().is_empty())
                || self
                    .drafts
                    .get(composer::NEW_SESSION)
                    .is_some_and(|text| !text.trim().is_empty())
                || self.composer.has_context(composer::NEW_SESSION))
    }

    fn on_draft_page(&self) -> bool {
        self.page == Page::Thread && self.view.active.is_none()
    }

    fn enter_draft(&mut self) {
        self.request_composer_focus(composer::NEW_SESSION);
        if self.on_draft_page() {
            return;
        }
        self.select(composer::NEW_SESSION.into());
    }

    fn session_default_project(&self) -> String {
        if !self.project.is_empty() {
            self.project.clone()
        } else if self.page == Page::Thread {
            self.view
                .active
                .as_ref()
                .filter(|s| self.view.workspace_available(s))
                .and_then(|s| s.project.clone())
                .unwrap_or_default()
        } else {
            String::new()
        }
    }

    fn select_agent_for_project(&mut self, agent: Option<&str>) {
        let agents = self.view.project_agents(&self.new_project);
        let chosen = agent
            .filter(|name| agents.iter().any(|a| a == name))
            .or_else(|| agents.contains(&self.agent).then_some(self.agent.as_str()))
            .or_else(|| {
                agents
                    .iter()
                    .find(|a| *a == "codex-app")
                    .map(String::as_str)
            })
            .or_else(|| agents.first().map(String::as_str));
        if let Some(name) = chosen {
            self.agent = name.to_owned();
        }
    }

    /// Opens the titled new-session dialog. The default project comes from the one
    /// `session_default_project` source unless the caller names a project.
    #[cfg(test)]
    pub(crate) fn open_new_session_dialog(&mut self, ui: &mut Ui<'_>, project: Option<&str>) {
        if !self.view.role.can_run() {
            return;
        }
        self.new_project = match project {
            Some(id) => id.to_owned(),
            None => self.session_default_project(),
        };
        self.select_agent_for_project(None);
        ui.open_dialog(("new", self.pane));
    }

    /// Validates and submits a session rename; returns whether it was submitted.
    pub(crate) fn rename_session(&mut self, session: &str, raw: &str) -> bool {
        if !self.view.role.can_run() {
            return false;
        }
        let Some(title) = rename_title(raw) else {
            return false;
        };
        self.run(Call::Rename {
            session: session.to_owned(),
            title: title.to_owned(),
        });
        true
    }

    pub(crate) fn open_new_session_entry(&mut self, ui: &mut Ui<'_>) {
        if !self.view.role.can_run() {
            return;
        }
        ui.close_dialog(("new", self.pane));
        if self.new_session_has_draft() {
            self.select(composer::NEW_SESSION.into());
        } else {
            if !self.on_draft_page() {
                self.new_project = self.session_default_project();
                self.select_agent_for_project(None);
            }
            self.enter_draft();
        }
    }

    pub(crate) fn open_unscoped_new_session(&mut self, ui: &mut Ui<'_>) {
        if self.launch_prompt.is_some() || !self.view.role.can_run() {
            return;
        }
        if self.new_session_has_draft() {
            self.open_new_session_entry(ui);
            return;
        }
        // Keep the target explicit on the unscoped draft instead of creating
        // or submitting a session under the active project filter.
        self.new_project.clear();
        self.select_agent_for_project(None);
        ui.close_dialog(("new", self.pane));
        self.enter_draft();
    }

    pub(crate) fn start_project_draft(
        &mut self,
        ui: &mut Ui<'_>,
        project: Option<&str>,
        agent: Option<&str>,
    ) {
        if !self.view.role.can_run() {
            return;
        }
        self.new_project = match project {
            Some("") => String::new(),
            Some(id) if self.view.project(id).is_some() => id.to_owned(),
            Some(_) => self.session_default_project(),
            None if !self.new_project.is_empty()
                && self.view.project(&self.new_project).is_some() =>
            {
                self.new_project.clone()
            }
            None => self.session_default_project(),
        };
        self.select_agent_for_project(agent);
        ui.close_dialog(("new", self.pane));
        self.enter_draft();
    }

    fn nav_links(&mut self, ui: &mut Ui<'_>, compact: bool) {
        let experience = self.experience();
        let mut target = if self.page == Page::Studio {
            Entry::Studio(self.studio.destination())
        } else if self.page == Page::Inbox {
            Entry::Page(Page::Overview)
        } else {
            Entry::Page(self.page)
        };
        let mut chosen = None;
        let mut new_session = false;
        if compact {
            ui.column().w_fill().gap(2).children(|ui| {
                if self.view.role.can_run() {
                    let draft = self.new_session_has_draft();
                    let selected = self.on_draft_page();
                    let tooltip = if self.offline {
                        "主机未连接，恢复连接后才能新建会话"
                    } else if draft {
                        "新建会话（草稿）"
                    } else {
                        "新建会话"
                    };
                    let button = ui
                        .button("新建会话")
                        .icon(I::Edit)
                        .icon_only()
                        .small()
                        .tooltip(tooltip);
                    let button = if selected {
                        button.primary()
                    } else {
                        button.ghost()
                    };
                    let button = button.when(self.offline, |button| {
                        button.disabled(true).focusable_when_disabled(true)
                    });
                    if button.clicked() && !self.offline {
                        new_session = true;
                    }
                }
                for (entry, symbol, caption) in experience.sidebar_order().map(|i| LINKS[i]) {
                    if !link_visible(&experience, entry) {
                        continue;
                    }
                    let button = ui
                        .button(caption)
                        .icon(symbol)
                        .icon_only()
                        .small()
                        .tooltip(caption);
                    let button = if entry == target {
                        button.primary()
                    } else {
                        button.ghost()
                    };
                    if button.clicked() {
                        chosen = Some(entry);
                    }
                }
            });
        } else {
            if self.view.role.can_run() {
                let mut opening = self.on_draft_page();
                let draft = self.new_session_has_draft();
                // Offline cannot start a session: say so on the entry instead of ignoring the click.
                let clicked = ui
                    .sidebar_item(&mut opening, true, "新建会话")
                    .icon(I::Edit)
                    .badge(if draft {
                        "草稿"
                    } else if cfg!(target_os = "macos") {
                        "⌘ N"
                    } else {
                        "Ctrl+N"
                    })
                    .when(self.offline, |item| {
                        item.disabled(true)
                            .tooltip("主机未连接，恢复连接后才能新建会话")
                    })
                    .clicked();
                if clicked && !self.offline {
                    new_session = true;
                }
            }
            let (unread, later) = self.inbox_counts();
            let overview_badge = if unread > 0 {
                Some(unread.to_string())
            } else if later > 0 {
                Some(format!("稍后 {later}"))
            } else {
                None
            };
            for (entry, symbol, caption) in experience.sidebar_order().map(|i| LINKS[i]) {
                if !link_visible(&experience, entry) {
                    continue;
                }
                let mut link = ui.sidebar_item(&mut target, entry, caption).icon(symbol);
                if entry == Entry::Page(Page::Overview)
                    && let Some(hint) = &overview_badge
                {
                    link = link.badge(hint);
                } else if entry == Entry::Page(Page::Usage)
                    && let Some(value) = self.metrics.total
                {
                    link = link.badge(metrics::tokens(value));
                }
                if link.clicked() {
                    chosen = Some(entry);
                }
            }
        }
        if new_session {
            ui.close_dialog("nav");
            self.open_new_session_entry(ui);
        }
        if let Some(entry) = chosen {
            match entry {
                Entry::Page(page) => self.open(page),
                Entry::Studio(destination) => self.open_studio(destination),
            }
            ui.close_dialog("nav");
        }
    }

    fn session_has_draft(&self, id: &str) -> bool {
        self.view.role.can_run()
            && ((!self.draft.trim().is_empty()
                && self.view.active.as_ref().is_some_and(|s| s.id == id))
                || self
                    .drafts
                    .get(id)
                    .is_some_and(|text| !text.trim().is_empty())
                || self.composer.has_context(id))
    }

    fn focus_next_pending(&mut self) {
        let order = self.board.pending_arrival_order(&self.view);
        let current = self.board.selected_pending().or(self.nav.pending_cursor);
        let Some(next) = next_pending_in_order(&order, current) else {
            return;
        };
        self.nav.pending_cursor = Some(next);
        self.board.select_pending_in_order(next, order);
        self.open(Page::Inbox);
    }

    fn pending_shortcuts(&mut self, ui: &mut Ui<'_>) {
        let popup = PopupScope::take(ui);
        // A companion may keep its previous composer focus when its surface
        // disappears. Only a pane that actually built an Inbox can act on it.
        let focus_pane = self.keyboard_focus_pane();
        let primary_built = self.board.take_inbox_frame().is_some();
        let primary_focus = !self.split_active
            || focus_pane == 0
            || (ui.input().pressed && self.pointer_in_pane(ui));
        let mut inbox_owner = (primary_built && primary_focus).then_some(0);
        for app in &mut self.companions {
            if let Some(reply_focused) = app.board.take_inbox_frame()
                && !primary_built
                && self.split_active
                && app.page == Page::Inbox
                && (reply_focused
                    || if ui.input().pressed {
                        app.pointer_in_pane(ui)
                    } else {
                        self.nav.inbox_owner == Some(app.pane) && focus_pane == app.pane
                    })
            {
                inbox_owner = Some(app.pane);
            }
        }
        self.nav.inbox_owner = inbox_owner;
        if self.settings_open
            || self.page == Page::Settings
            || self.shortcut_recording.is_some()
            || !ui.input().preedit.is_empty()
            || pending_overlay_open(ui)
            // A window has one keyboard owner. A popup in any pane owns the
            // chord even when the last composer-focused pane was the other one.
            || popup != 0
        {
            return;
        }
        let overrides = self
            .changes
            .as_ref()
            .map(|saver| saver.last.shortcut_overrides.clone())
            .unwrap_or_default();
        let pressed = |action| pages::shortcuts::pressed(ui, &overrides, action);
        let next = pressed(pages::shortcuts::Action::NextPending);
        let approve = pressed(pages::shortcuts::Action::ApprovePending);
        let reject = pressed(pages::shortcuts::Action::RejectPending);
        if !next && inbox_owner.is_none() {
            return;
        }
        let focused = inbox_owner.unwrap_or_else(|| {
            if self.split_active {
                self.keyboard_focus_pane()
            } else {
                0
            }
        });
        let target = self.shortcut_pane(focused);
        // An open find bar owns the focused pane until its existing close path
        // runs. Settings and IME composition are guarded at the window level.
        if target.thread_find_open || target.page == Page::Settings {
            return;
        }
        if next {
            target.focus_next_pending();
            if target.page == Page::Inbox {
                self.nav.inbox_owner = Some(focused);
            }
        } else if target.page == Page::Inbox && !(approve && reject) {
            target.inbox_keys(ui, (approve || reject).then_some(approve));
        }
    }

    pub(crate) fn select_adjacent_session(&mut self, next: bool) {
        let rows = self
            .view
            .tree(&self.project, &self.filter, &self.nav, |id| {
                self.session_has_draft(id)
            });
        let sessions: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                TreeRow::Session(session, _) => Some(*session),
                TreeRow::Group { .. } => None,
            })
            .collect();
        let current = self
            .view
            .active
            .as_ref()
            .and_then(|active| sessions.iter().position(|session| session.id == active.id));
        let target = match current {
            Some(index) if next => sessions.get(index + 1),
            Some(index) => index.checked_sub(1).and_then(|index| sessions.get(index)),
            None => sessions.first(),
        };
        if let Some(id) = target.map(|session| session.id.clone()) {
            self.select(id);
        }
    }

    fn session_tree(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let online = !self.view.version.is_empty() && !self.offline;
        let flat = self.experience().flat_sidebar;
        let bots = self.view.role.can_run();
        if flat && bots {
            self.bot_link(ui);
        }
        let mut host_menu_register = false;
        let mut host_menu_github = false;
        let mut host_menu_filter = false;
        let mut host_menu_archive = false;
        let mut add_new_session = false;
        let mut add_new_bot = false;
        let mut add_import = false;
        ui.row()
            .w_fill()
            .h(38)
            .gap(3)
            .items_center()
            .children(|ui| {
                if flat {
                    ui.text("项目").font_medium().w_fill();
                } else {
                    if icon(
                        ui,
                        if self.nav.hide_host {
                            "展开此电脑"
                        } else {
                            "收起此电脑"
                        },
                        if self.nav.hide_host {
                            I::ChevronRight
                        } else {
                            I::ChevronDown
                        },
                    ) {
                        self.nav.hide_host = !self.nav.hide_host;
                    }
                    self.host_os_icon(ui);
                    ui.text(self.host_name())
                        .font_semibold()
                        .w_fill()
                        .truncate()
                        .tooltip(&self.address);
                    let color = if online {
                        t.success
                    } else {
                        t.muted_foreground
                    };
                    let status = ui
                        .canvas(6, 6)
                        .aria_label(if online { "在线" } else { "未连接" })
                        .paint(|p| p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., color));
                    ui.tooltip(&status, if online { "在线" } else { "未连接" });
                }
                if icon(
                    ui,
                    if self.nav.filtering {
                        "关闭筛选"
                    } else {
                        "快速筛选"
                    },
                    if self.nav.filtering {
                        I::Close
                    } else {
                        I::Filter
                    },
                ) {
                    host_menu_filter = true;
                }
                let menu = ui
                    .button("主机菜单")
                    .icon(I::More)
                    .icon_only()
                    .tooltip("主机菜单")
                    .small()
                    .ghost()
                    .response();
                ui.popover(&menu)
                    .side(cpui::Side::Bottom)
                    .align(cpui::Align::End)
                    .w(200)
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        if self.can_register()
                            && ui.menu_item("打开项目目录").icon(I::FolderPlus).clicked()
                        {
                            host_menu_register = true;
                        }
                        if self.can_register()
                            && ui
                                .menu_item("从 GitHub 拉取...")
                                .icon(I::GitBranch)
                                .clicked()
                        {
                            host_menu_github = true;
                        }
                        if ui.menu_item("筛选会话").icon(I::Filter).clicked() {
                            host_menu_filter = true;
                        }
                        if ui.menu_item("归档与回收站").icon(I::Archive).clicked() {
                            host_menu_archive = true;
                        }
                        ui.menu_separator();
                        ui.menu_label("会话排序");
                        for (order, title) in [
                            (Order::Recent, "最近活动"),
                            (Order::Priority, "待处理优先"),
                            (Order::Title, "按标题排序"),
                        ] {
                            let item = ui.menu_item(title);
                            let item = if self.nav.layout.order == order {
                                item.icon(I::Check)
                            } else {
                                item
                            };
                            if item.clicked() {
                                self.nav.layout.order = order;
                            }
                        }
                    });
                let add = ui
                    .button("新建菜单")
                    .icon(I::Plus)
                    .icon_only()
                    .tooltip("新建")
                    .small()
                    .ghost()
                    .disabled(!online)
                    .response();
                ui.popover(&add)
                    .side(cpui::Side::Bottom)
                    .align(cpui::Align::End)
                    .w(220)
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        let header = if self.current.kind() == HostType::Local {
                            "在本机上".to_owned()
                        } else {
                            format!("在 {} 上", self.host_name())
                        };
                        ui.menu_label(&header);
                        let can_run = online && self.view.role.can_run();
                        if ui
                            .menu_item("新建会话")
                            .icon(I::Edit)
                            .disabled(!can_run)
                            .clicked()
                        {
                            add_new_session = true;
                        }
                        if ui
                            .menu_item("新建 Bot...")
                            .icon(I::Cpu)
                            .disabled(!online || self.view.role != Role::Admin)
                            .clicked()
                        {
                            add_new_bot = true;
                        }
                        if ui
                            .menu_item("打开项目...")
                            .icon(I::FolderPlus)
                            .disabled(!self.can_register())
                            .clicked()
                        {
                            host_menu_register = true;
                        }
                        if ui
                            .menu_item("从 GitHub 拉取...")
                            .icon(I::GitBranch)
                            .disabled(!self.can_register())
                            .clicked()
                        {
                            host_menu_github = true;
                        }
                        if ui
                            .menu_item("导入会话...")
                            .icon(I::Download)
                            .disabled(!can_run)
                            .clicked()
                        {
                            add_import = true;
                        }
                    });
            });
        if add_new_session && online && self.view.role.can_run() {
            ui.close_dialog("nav");
            self.open_new_session_entry(ui);
        }
        if add_new_bot && online && self.view.role.can_run() {
            ui.close_dialog("nav");
            self.start_server_bot_create();
        }
        if host_menu_register {
            ui.close_dialog("nav");
            self.open_registration(ui);
        }
        if host_menu_github {
            ui.close_dialog("nav");
            self.open_github_registration(ui);
        }
        if add_import && online && self.view.role.can_run() {
            ui.close_dialog("nav");
            self.open_import_for_project(None);
        }
        if host_menu_filter {
            self.nav.filtering = !self.nav.filtering;
            if !self.nav.filtering {
                self.filter.clear();
                self.nav.scope = SessionScope::All;
            } else {
                self.nav.hide_host = false;
            }
        }
        if host_menu_archive {
            self.open(Page::Archive);
            ui.close_dialog("nav");
        }
        if !flat && self.nav.hide_host {
            ui.spacer();
            return;
        }
        if !flat && bots {
            self.bot_link(ui);
        }
        if self.nav.filtering {
            let _ = crate::navigation::popup_select!(
                ui,
                ui.select(&mut self.nav.scope, &SESSION_SCOPES).w_fill()
            );
            ui.text_input(&mut self.filter)
                .icon(I::Search)
                .small()
                .placeholder("筛选标题、项目或 Agent")
                .autofocus()
                .clearable()
                .w_fill();
        }
        if !self.project.is_empty() {
            ui.row().w_fill().items_center().px(6).children(|ui| {
                let title = self
                    .view
                    .project(&self.project)
                    .map_or(&self.project, |p| &p.title);
                ui.text(format!("仅显示  {title}"))
                    .muted()
                    .text_sm()
                    .w_fill()
                    .truncate();
                if icon(ui, "清除项目筛选", I::Close) {
                    self.select_project(String::new());
                }
            });
        }
        let follow_active = self.experience().auto_follow_session;
        let active_id = self.view.active.as_ref().map(|session| session.id.clone());
        let rows = self
            .view
            .tree(&self.project, &self.filter, &self.nav, |id| {
                self.session_has_draft(id)
            });
        let follow_row = (follow_active
            && active_id.is_some()
            && active_id != self.nav.followed_active)
            .then(|| {
                let id = active_id.as_deref().unwrap_or_default();
                rows.iter()
                    .position(|row| matches!(row, TreeRow::Session(session, _) if session.id == id))
            })
            .flatten();
        let show_activity_time = self.experience().show_activity_time;
        let now = metrics::now();
        let selected = (self.page == Page::Thread)
            .then_some(self.view.active.as_ref())
            .flatten()
            .map(|s| s.id.as_str());
        let mut toggle_group = None;
        let mut open = None;
        let mut split = None;
        let mut create = None;
        let mut project_menu_action = None;
        let mut reopen = false;
        let mut action = None;
        let mut rename = None;
        let mut archive = None;
        let mut stop = None;
        let mut multi_toggle: Option<(String, bool)> = None;
        let mut multi_enter: Option<String> = None;
        let mut multi_exit = false;
        let mut delete: Option<(String, String)> = None;
        let filtering = self.nav.scope != SessionScope::All || !self.filter.trim().is_empty();
        if rows.is_empty() {
            if follow_active {
                self.nav.followed_active = active_id;
            }
            ui.column()
                .w_fill()
                .py(12)
                .items_center()
                .gap(5)
                .children(|ui| {
                    ui.text(if !filtering {
                        "还没有会话"
                    } else {
                        "没有匹配的会话"
                    })
                    .text_sm()
                    .muted();
                });
            ui.spacer();
            return;
        }
        ui.request_repaint_after(std::time::Duration::from_secs(60));
        let height = t.row_height;
        let list = ui
            .list(rows.len())
            .row_height(height)
            .fill()
            .show(|ui, index| match &rows[index] {
                TreeRow::Group {
                    id,
                    title,
                    count,
                    removed,
                } => {
                    let is_pinned = *id == FAVORITES;
                    let folded = self.nav.layout.collapsed.contains(*id) && !filtering;
                    let mut current = (!self.project.is_empty()).then_some(self.project.as_str());
                    let favorite = self.nav.layout.favorites.contains(*id);
                    let symbol = if is_pinned {
                        I::Pin
                    } else if favorite {
                        // Projects are fixed to the top, not pinned like a session.
                        I::ArrowUp
                    } else if folded {
                        I::Folder
                    } else {
                        I::FolderOpen
                    };
                    // A removed project has no title left: say what happened instead of
                    // showing a bare internal id.
                    let label = if *removed {
                        format!("已移除的项目 · {id}")
                    } else {
                        (*title).to_owned()
                    };
                    let selected_group = current == Some(*id);
                    let row_hover = design::sidebar_row_hover_bg(&t);
                    ui.row()
                        .w_fill()
                        .h(height)
                        .items_center()
                        .rounded(t.radius_sm)
                        .when(selected_group, |c| c.bg(t.muted))
                        .when(!selected_group, |c| c.hover(|s| s.bg(row_hover)))
                        .children(|ui| {
                            let mut palette = t;
                            palette.muted_foreground = if is_pinned { t.warning } else { t.accent };
                            // `Style::item` re-applies `muted.alpha(lit)` (replacing alpha), so feed
                            // the row's exact fill color: same color over same color stays uniform.
                            palette.muted = if selected_group { t.muted } else { row_hover };
                            let handle = ui.with_theme(palette, |ui| {
                                ui.column().w_fill().font_semibold().children(|ui| {
                                    let item = ui
                                        .sidebar_item(&mut current, Some(*id), &label)
                                        .icon(symbol)
                                        .tooltip(format!("{label} · {count} 个会话"));
                                    if folded {
                                        item.badge(count).response()
                                    } else {
                                        item.response()
                                    }
                                })
                            });
                            if !filtering && handle.clicked() {
                                toggle_group = Some(*id);
                            }
                            if *removed {
                                ui.context_menu(&handle).children(|ui| {
                                    crate::navigation::PopupScope::open(ui);
                                    let allowed = self.can_register();
                                    if ui
                                        .menu_item("重新打开项目目录")
                                        .icon(I::FolderPlus)
                                        .disabled(!allowed)
                                        .clicked()
                                    {
                                        reopen = true;
                                    }
                                    if !allowed {
                                        ui.text("需要管理员权限并连接主机后才能重新打开项目目录。")
                                            .muted()
                                            .text_sm()
                                            .w_fill();
                                    }
                                });
                            } else if !is_pinned && self.view.project(id).is_some() {
                                if let Some(action) = self.project_menu(ui, &handle, id) {
                                    project_menu_action = Some(action);
                                }
                                // Keep the row's one-click draft entry alongside the menu.
                                // Native ghost hover uses opaque `muted`, a step darker than the row.
                                if self.view.role.can_run() && icon(ui, "在此项目新建会话", I::Plus)
                                {
                                    create = Some((*id).to_owned());
                                }
                            }
                        });
                }
                TreeRow::Session(session, card) => {
                    let id = session.id.as_str();
                    let draft = self.session_has_draft(id);
                    let end = session_end(*card, draft, show_activity_time, now);
                    let agent_icon = crate::agent_icons::icon(&session.agent, t.is_dark());
                    let in_multi = self.nav.multi_mode;
                    let picked = self.nav.selected_many.contains(id);
                    let row_selected = if in_multi {
                        picked
                    } else {
                        selected == Some(id)
                    };
                    let row_hover = design::sidebar_row_hover_bg(&t);
                    ui.key(id, |ui| {
                        // Paint hover/selection on the row so the left indent shares one fill
                        // (Kettu pads the text, not the hover box).
                        ui.row()
                            .w_fill()
                            .h(height)
                            .rounded(t.radius_sm)
                            .when(row_selected, |c| c.bg(t.muted))
                            .when(!row_selected, |c| c.hover(|s| s.bg(row_hover)))
                            .items_center()
                            .pl(if in_multi { 14 } else { 20 })
                            .gap(if in_multi { 6 } else { 0 })
                            .children(|ui| {
                                let mut multi_clicked = false;
                                if in_multi {
                                    let mut checked = picked;
                                    let control = ui
                                        .checkbox(&mut checked, "")
                                        .aria_label(format!("选择会话 {}", session.title));
                                    if control.changed() {
                                        multi_toggle = Some((id.to_owned(), checked));
                                        multi_clicked = true;
                                    }
                                }
                                let mut highlight: Option<&str> = if in_multi {
                                    if picked { Some(id) } else { None }
                                } else {
                                    selected
                                };
                                let mut item_palette = t;
                                // `Style::item` re-applies `muted.alpha(lit)`; match the row fill.
                                item_palette.muted = if row_selected { t.muted } else { row_hover };
                                let (row, trailing_clicked) = match &end {
                                    SessionEnd::Text(stamp) => {
                                        let row = ui.with_theme(item_palette, |ui| {
                                            ui.sidebar_item(
                                                &mut highlight,
                                                Some(id),
                                                &session.title,
                                            )
                                            .icon(agent_icon.clone())
                                            .badge(stamp)
                                            .tooltip(&session.title)
                                            .response()
                                        });
                                        (row, false)
                                    }
                                    _ => ui.stack().w_fill().h(height).children(|ui| {
                                        let row = ui.with_theme(item_palette, |ui| {
                                            // Blank badge text reserves the trailing icon
                                            // slot so long titles truncate before it.
                                            ui.sidebar_item(
                                                &mut highlight,
                                                Some(id),
                                                &session.title,
                                            )
                                            .icon(agent_icon)
                                            .badge(if draft { "草稿      " } else { "      " })
                                            .aria_description(match &end {
                                                SessionEnd::Spinner(label)
                                                | SessionEnd::Symbol(_, label) => *label,
                                                SessionEnd::Text(_) => "",
                                            })
                                            .tooltip(&session.title)
                                            .response()
                                        });
                                        let clicked = match &end {
                                            SessionEnd::Spinner(_) => ui
                                                .spinner()
                                                .size(13)
                                                .absolute()
                                                .right(10.)
                                                .top((height - 13.) / 2.)
                                                .clicked(),
                                            SessionEnd::Symbol(symbol, _) => {
                                                let color = match symbol {
                                                    I::Shield | I::Help => t.warning,
                                                    I::Alert => t.danger,
                                                    _ => t.muted_foreground,
                                                };
                                                ui.icon(*symbol)
                                                    .size(14.)
                                                    .text_color(color)
                                                    .absolute()
                                                    .right(9.5)
                                                    .top((height - 14.) / 2.)
                                                    .clicked()
                                            }
                                            SessionEnd::Text(_) => false,
                                        };
                                        (row, clicked)
                                    }),
                                };
                                ui.drag_source(&row, || layout::DragSession {
                                    host: self.address.clone(),
                                    session: id.to_owned(),
                                });
                                if (row.clicked() || trailing_clicked) && !multi_clicked {
                                    if in_multi {
                                        multi_toggle = Some((id.to_owned(), !picked));
                                    } else {
                                        open = Some(id.to_owned());
                                    }
                                }
                                ui.context_menu(&row).children(|ui| {
                                    crate::navigation::PopupScope::open(ui);
                                    let host_label = if self.current.kind() == HostType::Local {
                                        "本机".to_owned()
                                    } else {
                                        self.host_name().to_owned()
                                    };
                                    ui.row()
                                        .w_fill()
                                        .items_center()
                                        .gap(12)
                                        .px(4)
                                        .py(2)
                                        .children(|ui| {
                                            ui.text(&session.title)
                                                .text_sm()
                                                .muted()
                                                .w_fill()
                                                .truncate();
                                            ui.text(host_label).text_sm().muted().truncate();
                                        });
                                    ui.menu_separator();
                                    if ui.menu_item("打开会话").icon(I::MessageSquare).clicked()
                                    {
                                        open = Some(id.to_owned());
                                    }
                                    if ui
                                        .menu_item("在新窗格中打开")
                                        .icon(I::SplitView)
                                        .disabled(self.companions.len() + 1 >= layout::MAX_PANES)
                                        .clicked()
                                    {
                                        split = Some(id.to_owned());
                                    }
                                    if online && self.view.role.can_run() {
                                        let pinned = card.is_some_and(|c| c.pinned);
                                        if ui
                                            .menu_item(if pinned {
                                                "取消置顶"
                                            } else {
                                                "置顶会话"
                                            })
                                            .icon(I::Pin)
                                            .clicked()
                                        {
                                            action = Some(Call::Pin {
                                                session: id.into(),
                                                pinned: !pinned,
                                            });
                                        }
                                        if ui.menu_item("重命名").icon(I::Edit).clicked() {
                                            rename = Some((id.to_owned(), session.title.clone()));
                                        }
                                        if let Some(card) = card
                                            && card.state == "running"
                                            && let Some(task) = &card.current_task
                                            && ui.menu_item("停止任务").icon(I::Stop).clicked()
                                        {
                                            stop = Some((
                                                id.to_owned(),
                                                task.clone(),
                                                session.title.clone(),
                                            ));
                                        }
                                    }
                                    ui.menu_separator();
                                    if ui.menu_item("复制会话 ID").icon(I::Copy).clicked() {
                                        ui.copy_text(id);
                                    }
                                    if self.nav.multi_mode {
                                        if ui.menu_item("退出多选").icon(I::Check).clicked() {
                                            multi_exit = true;
                                        }
                                    } else if ui.menu_item("加入多选").icon(I::Plus).clicked() {
                                        multi_enter = Some(id.to_owned());
                                    }
                                    if online && self.view.role.can_run() {
                                        ui.menu_separator();
                                        if ui.menu_item("归档会话").icon(I::Archive).clicked() {
                                            archive = Some((id.to_owned(), session.title.clone()));
                                        }
                                        if self.view.role == aster_protocol::Role::Admin {
                                            ui.menu_separator();
                                            if ui
                                                .menu_item("删除...")
                                                .icon(I::Trash)
                                                .danger()
                                                .clicked()
                                            {
                                                delete =
                                                    Some((id.to_owned(), session.title.clone()));
                                            }
                                        }
                                    }
                                });
                            });
                    });
                }
            });
        if let Some(row) = follow_row {
            ui.scroll_to_row(&list, row);
        }
        if follow_active {
            self.nav.followed_active = active_id;
        }
        if let Some(id) = toggle_group
            && !self.nav.layout.collapsed.remove(id)
        {
            self.nav.layout.collapsed.insert(id.into());
        }
        if let Some((id, checked)) = multi_toggle {
            if checked {
                self.nav.selected_many.insert(id);
            } else {
                self.nav.selected_many.remove(&id);
            }
            if self.nav.selected_many.is_empty() {
                self.nav.multi_mode = false;
            }
        }
        if let Some(id) = multi_enter {
            self.nav.multi_mode = true;
            self.nav.selected_many.insert(id);
        }
        if multi_exit {
            self.nav.multi_mode = false;
            self.nav.selected_many.clear();
        }
        if let Some(id) = open {
            self.select(id);
            ui.close_dialog("nav");
        }
        if let Some(id) = split {
            self.open(Page::Thread);
            self.add_pane(Some(id));
            ui.close_dialog("nav");
        }
        if let Some(id) = create {
            self.start_project_draft(ui, Some(&id), None);
            ui.close_dialog("nav");
        }
        if let Some(action) = project_menu_action {
            self.run_project_menu_action(ui, action);
        }
        if reopen {
            ui.close_dialog("nav");
            self.open_registration(ui);
        }
        if let Some(call) = action {
            self.run(call);
        }
        if let Some((id, task, title)) = stop {
            ui.close_dialog("nav");
            self.board.confirm_stop(id, task, title);
        }
        if let Some((id, title)) = archive {
            ui.close_dialog("nav");
            self.board.confirm_archive(id, title);
        }
        if let Some((id, title)) = delete {
            self.nav.selected_many.remove(&id);
            if self.nav.selected_many.is_empty() {
                self.nav.multi_mode = false;
            }
            ui.close_dialog("nav");
            self.board.confirm_delete(id, title);
        }
        if let Some(value) = rename {
            self.nav.rename = Some(value);
            ui.close_dialog("nav");
            ui.open_dialog("tree-rename");
        }
    }

    pub(crate) fn tree_dialogs(&mut self, ui: &mut Ui<'_>) {
        self.pending_shortcuts(ui);
        self.project_menu_dialogs(ui);
        ui.dialog("tree-rename").title("重命名会话").children(|ui| {
            PopupScope::open(ui);
            let Some((id, title)) = &mut self.nav.rename else {
                return;
            };
            let enter = ui.text_input(title).w_fill().autofocus().submitted();
            let raw = title.clone();
            let id = id.clone();
            let valid = self.view.role.can_run() && rename_title(&raw).is_some();
            if (ui.button("保存名称").primary().disabled(!valid).clicked() || enter) && valid {
                self.rename_session(&id, &raw);
                ui.close_dialog("tree-rename");
            }
        });
    }

    fn nav_footer(&mut self, ui: &mut Ui<'_>) {
        let local = self.current.kind() == HostType::Local;
        let label = if local {
            "本地".to_owned()
        } else {
            self.host_name().chars().take(16).collect()
        };
        ui.row()
            .w_fill()
            .h(39)
            .px(10)
            .gap(8)
            .items_center()
            .children(|ui| {
                self.host_os_icon(ui);
                ui.text(label).text_sm().truncate().w_fill();
                if icon(ui, "设置", I::Gear) {
                    self.open(Page::Settings);
                    ui.close_dialog("nav");
                }
            });
    }

    fn multi_select_overlay(&mut self, ui: &mut Ui<'_>) {
        if !self.nav.multi_mode && self.nav.selected_many.is_empty() {
            return;
        }
        let count = self.nav.selected_many.len();
        let t = ui.theme();
        let (_, height) = ui.window_size();
        let y = (height - 104.0).max(120.0);
        let mut action = None;
        ui.overlay(cpui::Place::At(8.0, y))
            .w(250.0)
            .p(8.0)
            .bg(t.surface)
            .rounded(10)
            .border(1, t.border)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    ui.text(format!("已选 {count}")).text_sm().w_fill();
                    if ui.button("归档").small().ghost().clicked() {
                        action = Some(MultiAction::Archive);
                    }
                    if ui.button("停止").small().ghost().clicked() {
                        action = Some(MultiAction::Stop);
                    }
                    if ui.button("取消选择").small().ghost().clicked() {
                        action = Some(MultiAction::Clear);
                    }
                });
            });
        if let Some(action) = action {
            self.run_multi_action(action);
        }
    }

    fn run_multi_action(&mut self, action: MultiAction) {
        match action {
            MultiAction::Archive => {
                let ids = multi_archive_ids(&self.view.sessions, &self.nav.selected_many);
                for id in ids {
                    self.run(Call::Archive {
                        session: id,
                        archived: true,
                    });
                }
                self.nav.selected_many.clear();
                self.nav.multi_mode = false;
            }
            MultiAction::Stop => {
                let ids = multi_stop_task_ids(&self.view.cards, &self.nav.selected_many);
                for id in ids {
                    self.run(Call::Cancel { id });
                }
                self.nav.selected_many.clear();
                self.nav.multi_mode = false;
            }
            MultiAction::Clear => {
                self.nav.selected_many.clear();
                self.nav.multi_mode = false;
            }
        }
    }

    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        PopupScope::enter(ui, self.pane);
        let t = ui.theme();
        // The sidebar folds by the width it actually has, not by the window height.
        let compact =
            self.experience().compact_sidebar || ui.available_width() < COMPACT_SIDEBAR_WIDTH;
        let mut nav = t;
        nav.row_height = if compact { 28. } else { 30. };
        nav.radius_sm = 8.;
        nav.muted = t
            .background
            .mix(t.foreground, if self.dark { 0.10 } else { 0.065 });
        let bg = design::sidebar_bg(t.is_dark());
        ui.with_theme(nav, |ui| {
            ui.column().fill().px(11).pb(7).bg(bg).children(|ui| {
                self.nav_tools(ui);
                self.nav_links(ui, compact);
                ui.row().w_fill().h(8).children(|_| {});
                self.session_tree(ui);
                ui.row().w_fill().h(8).children(|_| {});
                self.nav_footer(ui);
            });
        });
        self.multi_select_overlay(ui);
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;
    use crate::experience::Experience;
    use cpui_test::{Element, Harness, Role, Setup};

    fn card(id: &str, project: Option<&str>) -> Card {
        Card {
            session: Session {
                id: id.into(),
                title: format!("Session {id}"),
                agent: "CLI".into(),
                archived: false,
                project: project.map(str::to_owned),
                worktree: None,
            },
            parent: None,
            origin: "user".into(),
            state: "idle".into(),
            queued: 0,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: true,
            current_task: None,
            updated: 0,
            preview: "preview".into(),
        }
    }

    fn sidebar_app(role: aster_protocol::Role) -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.offline = false;
        let (tx, rx) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Overview;
        app.view.role = role;
        app.view.version = "test".into();
        app.view.agents = vec!["CLI".into()];
        app.agent = "CLI".into();
        (app, rx)
    }

    fn project(id: &str, title: &str) -> Project {
        Project {
            id: id.into(),
            title: title.into(),
            agents: vec!["CLI".into()],
        }
    }

    #[test]
    fn removed_project_group_names_the_loss_and_offers_to_reopen_the_directory() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.project_registration = true;
        let gone = card("gone", Some("north"));
        app.view.sessions = vec![gone.session.clone()];
        app.view.cards = vec![gone];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        assert!(window.find(Role::Link, "已移除的项目 · north").is_some());
        assert!(window.find(Role::Link, "north").is_none());

        window.secondary_click(Role::Link, "已移除的项目 · north");
        window.frame();
        window.click(Role::MenuItem, "重新打开项目目录");
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_some());
    }

    #[test]
    fn removed_project_reopen_is_disabled_without_registration_rights() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.project_registration = true;
        let gone = card("gone", Some("north"));
        app.view.sessions = vec![gone.session.clone()];
        app.view.cards = vec![gone];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "已移除的项目 · north");
        window.frame();
        assert!(
            window
                .get(Role::MenuItem, "重新打开项目目录")
                .node
                .is_disabled()
        );
    }

    #[test]
    fn projects_are_fixed_to_the_top_while_sessions_keep_their_pin_entry() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North")];
        let session = card("s1", Some("north"));
        app.view.sessions = vec![session.session.clone()];
        app.view.cards = vec![session];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        assert!(window.find(Role::MenuItem, "置顶").is_some());
        assert!(window.find(Role::MenuItem, "固定到顶部").is_none());
        window.click(Role::MenuItem, "置顶");
        window.frame();
        window.click(Role::MenuItemCheckBox, "全局置顶");
        window.frame();
        assert!(window.app.nav.layout.favorites.contains("north"));

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "置顶");
        window.frame();
        assert!(window.find(Role::MenuItem, "取消置顶").is_some());
        window.click(Role::MenuItem, "取消置顶");
        window.frame();
        assert!(!window.app.nav.layout.favorites.contains("north"));

        window.secondary_click(Role::Link, "Session s1");
        window.frame();
        assert!(window.find(Role::MenuItem, "置顶会话").is_some());
    }

    #[test]
    fn project_row_keeps_a_single_new_session_entry() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North"), project("south", "South")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        let plus: Vec<_> = window
            .all(Role::Button)
            .into_iter()
            .filter(|node| node.name() == Some("在此项目新建会话"))
            .collect();
        assert_eq!(plus.len(), 2);

        window.secondary_click(Role::Link, "North");
        window.frame();
        assert!(window.find(Role::MenuItem, "新建会话").is_some());
        assert!(window.find(Role::MenuItem, "指定标题新建会话…").is_none());
    }

    #[test]
    fn project_menu_follows_kettu_groups_and_host_header() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North")];
        app.view.project_locations.insert(
            "north".into(),
            aster_protocol::ProjectLocation {
                root: "/workspace/north".into(),
                available: true,
                registered: true,
            },
        );
        app.view.project_registration = true;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["CLI".into()];
        let mut finished = card("done", Some("north"));
        finished.state = "completed".into();
        let mut running = card("running", Some("north"));
        running.state = "running".into();
        running.idle = false;
        running.current_task = Some("task-1".into());
        app.view.sessions = vec![finished.session.clone(), running.session.clone()];
        app.view.cards = vec![finished, running];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        for label in [
            "新建会话",
            "新建定时任务…",
            "置顶",
            "打开方式",
            "导入会话…",
            "显示已归档",
            "项目设置…",
            "更换文件夹…",
            "归档项目",
            "移除项目…",
        ] {
            assert!(
                window.find(Role::MenuItem, label).is_some(),
                "missing {label}"
            );
        }
        assert!(window.find(Role::MenuItem, "归档已完成会话  1").is_some());
        assert!(window.find(Role::MenuItem, "仅看此项目").is_none());
        assert!(window.find(Role::MenuItem, "指定标题新建会话…").is_none());
        assert!(window.find(Role::Label, "在这台电脑上").is_some());
        assert!(!window.get(Role::MenuItem, "移除项目…").node.is_disabled());
    }

    #[test]
    fn project_menu_open_with_archive_finished_and_show_archived() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North")];
        app.view.project_locations.insert(
            "north".into(),
            aster_protocol::ProjectLocation {
                root: "/workspace/north".into(),
                available: true,
                registered: false,
            },
        );
        let mut done = card("done", Some("north"));
        done.state = "completed".into();
        let mut running = card("running", Some("north"));
        running.state = "running".into();
        running.idle = false;
        running.current_task = Some("task-1".into());
        app.view.sessions = vec![done.session.clone(), running.session.clone()];
        app.view.cards = vec![done, running];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "打开方式");
        window.frame();
        window.click(Role::MenuItem, "复制路径");
        window.frame();
        assert_eq!(window.app.notice, "已复制路径");

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "归档已完成会话  1");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::ArchiveBatch(items)) if items == vec![("done".into(), "Session done".into())]
        ));

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "显示已归档");
        window.frame();
        assert_eq!(window.app.page, Page::Archive);
        assert_eq!(window.app.project, "north");
    }

    #[test]
    fn project_archive_is_local_to_sidebar_and_restorable_from_archive_page() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North")];
        let session = card("s1", Some("north"));
        app.view.sessions = vec![session.session.clone()];
        app.view.cards = vec![session];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "归档项目");
        window.frame();
        assert!(window.app.nav.layout.project_archived("north"));
        assert!(window.app.view.project("north").is_some());
        assert!(!window.app.view.sessions[0].archived);
        assert!(window.find(Role::Link, "North").is_none());

        window.app.open(Page::Archive);
        window.frame();
        window.click(Role::Button, "恢复项目 North");
        window.frame();
        assert!(!window.app.nav.layout.project_archived("north"));
        assert!(window.find(Role::Link, "North").is_some());
    }

    #[test]
    fn remove_project_menu_opens_confirmation_before_sending_call() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North")];
        app.view.project_registration = true;
        app.view.agents = vec!["CLI".into()];
        app.view.project_locations.insert(
            "north".into(),
            aster_protocol::ProjectLocation {
                root: "/workspace/north".into(),
                available: true,
                registered: true,
            },
        );
        let (updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "移除项目…");
        window.frame();
        assert!(window.find(Role::Dialog, "移除「North」？").is_some());
        assert!(rx.try_recv().is_err());

        window.click(Role::Button, "移除");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::RemoveProject { project, expected_root }))
                if project == "north" && expected_root == "/workspace/north"
        ));

        updates
            .try_send(Update::ProjectRemoved("north".into(), false))
            .unwrap();
        window.frame();
        assert!(window.find(Role::Dialog, "移除「North」？").is_some());
        assert!(!window.get(Role::Button, "移除").node.is_disabled());

        updates
            .try_send(Update::ProjectRemoved("north".into(), true))
            .unwrap();
        window.frame();
        assert!(window.find(Role::Dialog, "移除「North」？").is_none());
        assert!(window.app.view.project("north").is_none());
    }

    #[test]
    fn offline_new_session_is_disabled_instead_of_ignoring_the_click() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Operator);
        app.offline = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        assert!(window.get(Role::Link, "新建会话").node.is_disabled());
        window.click(Role::Link, "新建会话");
        window.frame();
        assert_eq!(window.app.page, Page::Overview);
        assert!(window.app.view.active.is_none());
        assert!(rx.try_recv().is_err());
    }

    fn sidebar_button(window: &Harness<Desktop>, name: &str, edge: f32) -> Option<Element> {
        window
            .all(Role::Button)
            .into_iter()
            .find(|node| node.name() == Some(name) && node.rect().x < edge)
    }

    fn experience_app(experience: Experience) -> (Desktop, mpsc::Receiver<Action>) {
        let (mut app, rx) = sidebar_app(aster_protocol::Role::Operator);
        app.changes = Some(Saver::detached(Preferences {
            experience,
            ..Preferences::default()
        }));
        (app, rx)
    }

    #[test]
    fn sidebar_hover_preview_respects_preference_and_keeps_collapsed_state() {
        for hover_sidebar in [false, true] {
            let (mut app, _rx) = experience_app(Experience {
                hover_sidebar,
                ..Experience::default()
            });
            app.collapsed = true;
            let mut window = Harness::with(Setup::new().size(1240, 820), app);
            window.hover(Role::Button, "展开侧栏");
            window.advance(std::time::Duration::from_millis(750));
            window.settle();
            assert_eq!(window.find(Role::Link, "机器人").is_some(), hover_sidebar);
            assert!(window.app.collapsed);
            if hover_sidebar {
                window.hover(Role::Link, "机器人");
                window.advance(std::time::Duration::from_millis(500));
                assert!(window.find(Role::Link, "机器人").is_some());
            }
            window.move_to((1100., 600.));
            window.advance(std::time::Duration::from_millis(750));
            window.settle();
            assert!(window.find(Role::Link, "机器人").is_none());
            assert!(window.app.collapsed);
        }
    }

    #[test]
    fn sidebar_order_and_grouping_apply_to_navigation() {
        let (mut app, _rx) = experience_app(Experience {
            page_order: [5, 0, 1, 2, 3, 4],
            ..Experience::default()
        });
        app.nav.hide_host = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(
            window.get(Role::Link, "远程桌面").center().1
                < window.get(Role::Link, "总览").center().1
        );
        assert!(window.find(Role::Link, "机器人").is_none());
        window
            .app
            .changes
            .as_mut()
            .unwrap()
            .last
            .experience
            .flat_sidebar = true;
        window.frame();
        assert!(window.find(Role::Link, "机器人").is_some());
        assert!(window.find(Role::Button, "展开此电脑").is_none());
        window
            .app
            .changes
            .as_mut()
            .unwrap()
            .last
            .experience
            .page_order = [99; 6];
        window.frame();
        assert!(
            window.get(Role::Link, "远程桌面").center().1
                > window.get(Role::Link, "总览").center().1
        );
    }

    #[test]
    fn sidebar_classic_and_activity_bar_keep_the_same_entries() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.fixed_sidebar = true;
        app.width = 272.;
        app.changes = Some(Saver::detached(Preferences::default()));
        let window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Link, "机器人").is_some());
        assert!(window.find(Role::Link, "新建会话").is_some());
        for (_, _, name) in LINKS {
            assert!(window.find(Role::Link, name).is_some(), "{name}");
        }

        // Choosing the activity bar draws real icon buttons, each with its name as tooltip
        // and accessible label.
        for (entry, _, name) in LINKS {
            let (mut app, _rx) = experience_app(Experience {
                compact_sidebar: true,
                ..Experience::default()
            });
            app.fixed_sidebar = true;
            app.width = 272.;
            app.page = Page::Thread;
            let mut window = Harness::with(Setup::new().size(1240, 820), app);
            assert!(window.find(Role::Link, "机器人").is_some());
            assert!(window.find(Role::Link, "新建会话").is_none());
            assert!(window.find(Role::Link, name).is_none(), "{name}");
            assert!(sidebar_button(&window, "新建会话", 272.).is_some());
            let entry_button = sidebar_button(&window, name, 272.)
                .unwrap_or_else(|| panic!("missing activity button {name}"));
            assert!(window.all(Role::ComboBox).is_empty());
            window.click_at(entry_button.center());
            window.frame();
            match entry {
                Entry::Page(page) => assert_eq!(window.app.page, page),
                Entry::Studio(destination) => {
                    assert_eq!(window.app.page, Page::Studio);
                    assert!(window.app.studio.destination() == destination);
                }
            }
        }

        // Narrow sidebars still fall back to the activity bar and the new-session button works.
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.fixed_sidebar = true;
        app.width = 230.;
        app.page = Page::Overview;
        app.changes = Some(Saver::detached(Preferences::default()));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        for (_, _, name) in LINKS {
            assert!(window.find(Role::Link, name).is_none(), "{name}");
            assert!(sidebar_button(&window, name, 230.).is_some(), "{name}");
        }
        let new_session =
            sidebar_button(&window, "新建会话", 230.).expect("activity bar new-session button");
        window.click_at(new_session.center());
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert!(window.app.view.active.is_none());
    }

    #[test]
    fn hidden_sidebar_pages_stay_reachable_from_command_palette() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.changes = Some(Saver::detached(Preferences {
            experience: Experience {
                show_overview: false,
                show_documents: false,
                show_automations: false,
                show_extensions: false,
                show_usage: false,
                show_remote: false,
                ..Experience::default()
            },
            ..Preferences::default()
        }));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Link, "新建会话").is_some());
        for (_, _, name) in LINKS {
            assert!(window.find(Role::Link, name).is_none(), "{name}");
        }
        assert!(window.find(Role::Link, "新建会话").is_some());
        assert!(sidebar_button(&window, "新建会话", 272.).is_none());

        window
            .app
            .changes
            .as_mut()
            .unwrap()
            .last
            .experience
            .compact_sidebar = true;
        window.frame();
        assert!(sidebar_button(&window, "新建会话", 272.).is_some());
        for (_, _, name) in LINKS {
            assert!(sidebar_button(&window, name, 272.).is_none(), "{name}");
        }

        window.shortcut(Shortcut::command('k'));
        window.frame();
        window.type_text("打开市场");
        window.frame();
        assert!(window.find(Role::Label, "打开市场").is_some());
        window.key(cpui::Key::Enter);
        window.frame();
        assert_eq!(window.app.page, Page::Market);
    }

    #[test]
    fn activity_time_shows_only_when_enabled() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        let mut row = card("s1", None);
        row.updated = metrics::now() - 120;
        app.view.sessions = vec![row.session.clone()];
        app.view.cards = vec![row];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert_eq!(
            window.get(Role::Link, "Session s1").node.description(),
            Some("2m")
        );
        window.app.changes = Some(Saver::detached(Preferences {
            experience: Experience {
                show_activity_time: false,
                ..Experience::default()
            },
            ..Preferences::default()
        }));
        window.frame();
        assert!(
            window
                .get(Role::Link, "Session s1")
                .node
                .description()
                .is_none_or(str::is_empty)
        );
    }

    #[test]
    fn auto_follow_scrolls_sidebar_to_active_session_and_respects_toggle() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.sessions = (0..40)
            .map(|i| card(&format!("s{i}"), None).session)
            .collect();
        app.view.active = app.view.sessions.get(35).cloned();
        app.page = Page::Thread;
        app.changes = Some(Saver::detached(Preferences::default()));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.frame();
        assert!(
            window.find(Role::Link, "Session s35").is_some(),
            "the active session row should be scrolled into view"
        );
        assert!(window.find(Role::Link, "Session s0").is_none());

        window.app.view.active = window.app.view.sessions.first().cloned();
        window.frame();
        window.frame();
        assert!(window.find(Role::Link, "Session s0").is_some());
        assert!(window.find(Role::Link, "Session s35").is_none());

        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.sessions = (0..40)
            .map(|i| card(&format!("s{i}"), None).session)
            .collect();
        app.view.active = app.view.sessions.first().cloned();
        app.page = Page::Thread;
        app.changes = Some(Saver::detached(Preferences {
            experience: Experience {
                auto_follow_session: false,
                ..Experience::default()
            },
            ..Preferences::default()
        }));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.frame();
        assert!(window.find(Role::Link, "Session s0").is_some());
        window.app.view.active = window.app.view.sessions.get(35).cloned();
        window.frame();
        window.frame();
        assert!(
            window.find(Role::Link, "Session s35").is_none(),
            "switching sessions must not scroll while following is off"
        );
        assert!(window.find(Role::Link, "Session s0").is_some());
    }

    #[test]
    fn rename_title_trims_and_caps_the_same_way_everywhere() {
        assert_eq!(rename_title("  新名字  "), Some("新名字"));
        assert_eq!(rename_title("   "), None);
        assert_eq!(rename_title(""), None);
        assert!(rename_title(&"x".repeat(RENAME_TITLE_LIMIT)).is_some());
        assert_eq!(rename_title(&"x".repeat(RENAME_TITLE_LIMIT + 1)), None);
        let padded = format!("  {}  ", "x".repeat(RENAME_TITLE_LIMIT));
        assert!(rename_title(&padded).is_some());
    }

    #[test]
    fn sidebar_rename_submits_the_trimmed_title_and_refuses_an_overlong_one() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Operator);
        let session = card("s1", None);
        app.view.sessions = vec![session.session.clone()];
        app.view.cards = vec![session];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "Session s1");
        window.frame();
        window.click(Role::MenuItem, "重命名");
        window.frame();

        window.app.nav.rename = Some(("s1".into(), "  新名字  ".into()));
        window.frame();
        window.click(Role::Button, "保存名称");
        assert!(
            matches!(rx.try_recv(), Ok(Action::Run(Call::Rename { session, title }))
                if session == "s1" && title == "新名字")
        );

        // The dialog closed on save: open it again for the rejected input.
        window.secondary_click(Role::Link, "Session s1");
        window.frame();
        window.click(Role::MenuItem, "重命名");
        window.frame();
        window.app.nav.rename = Some(("s1".into(), "x".repeat(RENAME_TITLE_LIMIT + 1)));
        window.frame();
        assert!(window.get(Role::Button, "保存名称").node.is_disabled());
        window.click(Role::Button, "保存名称");
        assert!(rx.try_recv().is_err());
    }

    struct OpenDialog(Desktop, Option<String>);

    impl cpui::App for OpenDialog {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let project = self.1.clone();
            self.0.open_new_session_dialog(ui, project.as_deref());
        }
    }

    #[test]
    fn titled_new_session_dialog_takes_its_default_project_from_one_place() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North")];
        app.project = "north".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), OpenDialog(app, None));
        window.frame();
        assert_eq!(window.app.0.new_project, "north");
        assert_eq!(window.app.0.agent, "CLI");

        let mut app = window.app.0;
        app.project = String::new();
        app.page = Page::Overview;
        let mut window = Harness::with(
            Setup::new().size(1240, 820),
            OpenDialog(app, Some("north".to_owned())),
        );
        window.frame();
        assert_eq!(window.app.0.new_project, "north");
    }

    #[test]
    fn admin_project_menu_creates_routine_draft_for_that_projects_session() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North"), project("south", "South")];
        let south = card("south-session", Some("south"));
        let north = card("north-session", Some("north"));
        app.view.active = Some(south.session.clone());
        app.view.sessions = vec![south.session.clone(), north.session.clone()];
        app.view.cards = vec![south, north];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        assert!(window.find(Role::MenuItem, "新建定时任务…").is_some());
        window.click(Role::MenuItem, "新建定时任务…");
        window.frame();

        assert_eq!(window.app.page, Page::Studio);
        assert!(window.app.studio.destination() == studio::Destination::Automations);
        let (id, _, session, seconds) = window
            .app
            .studio
            .extensions
            .editing_draft()
            .expect("routine form opens");
        assert_eq!(id, None);
        assert_eq!(session, "north-session");
        assert_eq!(seconds, 86_400);
        assert!(
            !matches!(
                rx.try_recv(),
                Ok(Action::Run(Call::Extension {
                    action: aster_protocol::ExtensionAction::Create { .. }
                        | aster_protocol::ExtensionAction::Trigger { .. }
                }))
            ),
            "opening the project draft must not create or trigger a routine"
        );
    }

    #[test]
    fn admin_project_menu_prefers_the_active_session_from_the_same_project() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North")];
        let idle = card("north-idle", Some("north"));
        let active = card("north-active", Some("north"));
        app.view.active = Some(active.session.clone());
        app.view.sessions = vec![idle.session.clone(), active.session.clone()];
        app.view.cards = vec![idle, active];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "新建定时任务…");
        window.frame();

        assert_eq!(window.app.page, Page::Studio);
        let (id, _, session, _) = window
            .app
            .studio
            .extensions
            .editing_draft()
            .expect("routine form opens");
        assert_eq!(id, None);
        assert_eq!(session, "north-active");
    }

    #[test]
    fn admin_project_menu_refuses_to_borrow_sessions_from_other_projects() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North"), project("south", "South")];
        let south = card("south-session", Some("south"));
        app.view.sessions = vec![south.session.clone()];
        app.view.cards = vec![south];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "新建定时任务…");
        window.frame();

        assert_eq!(window.app.page, Page::Overview);
        assert!(window.app.studio.extensions.editing_draft().is_none());
        assert_eq!(
            window.app.error,
            "该项目还没有未归档会话，请先在此项目新建会话。"
        );
        assert!(window.find(Role::MenuItem, "新建定时任务…").is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn admin_project_menu_reports_an_unfinished_routine_draft() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North")];
        let north = card("north-session", Some("north"));
        app.view.sessions = vec![north.session.clone()];
        app.view.cards = vec![north];
        assert!(app.studio.extensions.prepare_schedule(
            "已有草稿".into(),
            "north-session".into(),
            "prompt".into(),
        ));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        window.click(Role::MenuItem, "新建定时任务…");
        window.frame();

        assert_eq!(window.app.page, Page::Overview);
        assert_eq!(window.app.error, "请先保存或取消当前未完成的定时任务编辑");
        assert_eq!(
            window
                .app
                .studio
                .extensions
                .editing_draft()
                .map(|draft| draft.1),
            Some("已有草稿")
        );
    }

    #[test]
    fn project_routine_entry_is_admin_only() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Operator);
        app.view.projects = vec![project("north", "North")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "North");
        window.frame();
        assert!(window.find(Role::MenuItem, "项目设置…").is_some());
        assert!(window.find(Role::MenuItem, "新建定时任务…").is_none());
    }

    #[test]
    fn sidebar_multi_select_menu_checkbox_and_archive_action() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Admin);
        let first = card("a", None);
        let second = card("b", None);
        app.view.sessions = vec![first.session.clone(), second.session.clone()];
        app.view.cards = vec![first, second];
        app.page = Page::Inbox;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "Session a");
        window.frame();
        assert!(window.find(Role::MenuItem, "加入多选").is_some());
        assert!(window.find(Role::MenuItem, "多选模式").is_none());
        assert!(window.find(Role::MenuItem, "删除...").is_some());
        assert!(window.find(Role::Label, "本机").is_some());
        window.click(Role::MenuItem, "加入多选");
        window.frame();
        assert!(window.app.nav.multi_mode);
        assert!(window.app.nav.selected_many.contains("a"));
        assert!(window.find(Role::Label, "已选 1").is_some());
        assert!(window.find(Role::Button, "归档").is_some());
        assert!(window.find(Role::Button, "恢复").is_none());
        assert!(window.find(Role::Button, "停止").is_some());
        assert!(window.find(Role::Button, "取消选择").is_some());

        window.click(Role::Button, "归档");
        assert!(window.app.nav.selected_many.is_empty());
        assert!(!window.app.nav.multi_mode);
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Archive {
                session,
                archived: true
            })) if session == "a"
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn sidebar_multi_mode_row_click_toggles_and_auto_exits() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        let first = card("a", None);
        let second = card("b", None);
        app.view.sessions = vec![first.session.clone(), second.session.clone()];
        app.view.cards = vec![first, second];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.secondary_click(Role::Link, "Session b");
        window.click(Role::MenuItem, "加入多选");
        window.frame();
        assert!(window.app.nav.multi_mode);
        assert!(window.app.nav.selected_many.contains("b"));
        assert!(window.find(Role::CheckBox, "选择会话 Session a").is_some());

        // Clicking the row itself toggles selection instead of opening the session.
        window.click(Role::Link, "Session a");
        window.frame();
        assert!(window.app.nav.selected_many.contains("a"));
        assert!(window.app.nav.selected_many.contains("b"));
        assert_eq!(window.app.page, Page::Overview);
        assert!(window.find(Role::Label, "已选 2").is_some());

        // Deselecting via row click then the last checkbox clears mode cleanly.
        window.click(Role::Link, "Session b");
        window.frame();
        assert!(!window.app.nav.selected_many.contains("b"));
        assert!(window.app.nav.selected_many.contains("a"));
        window.click(Role::CheckBox, "选择会话 Session a");
        window.frame();
        assert!(window.app.nav.selected_many.is_empty());
        assert!(!window.app.nav.multi_mode);
        assert!(window.find(Role::Label, "已选 1").is_none());

        // Exit via context menu item and via overlay cancel button.
        window.secondary_click(Role::Link, "Session a");
        window.click(Role::MenuItem, "加入多选");
        window.frame();
        window.secondary_click(Role::Link, "Session b");
        assert!(window.find(Role::MenuItem, "退出多选").is_some());
        window.click(Role::MenuItem, "退出多选");
        window.frame();
        assert!(!window.app.nav.multi_mode);

        window.secondary_click(Role::Link, "Session a");
        window.click(Role::MenuItem, "加入多选");
        window.click(Role::Button, "取消选择");
        assert!(window.app.nav.selected_many.is_empty());
        assert!(!window.app.nav.multi_mode);
    }

    #[test]
    fn sidebar_purge_confirm_deletes_irreversibly_and_guards_busy_and_role() {
        let (mut app, mut rx) = sidebar_app(aster_protocol::Role::Admin);
        app.page = Page::Inbox;
        let active = card("a", None);
        app.view.sessions = vec![active.session.clone()];
        app.view.cards = vec![active];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.secondary_click(Role::Link, "Session a");
        window.frame();
        window.click(Role::MenuItem, "删除...");
        window.frame();
        assert!(rx.try_recv().is_err(), "must not purge before confirmation");
        assert!(
            window
                .find(Role::Label, "永久删除「Session a」？")
                .is_some()
        );
        assert!(
            window
                .all(Role::Label)
                .iter()
                .any(|l| l.name().is_some_and(|n| n.contains("不可恢复")))
        );
        window.click(Role::Button, "永久删除");
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Purge { session })) if session == "a"
        ));
        assert!(rx.try_recv().is_err(), "purge emits exactly one call");

        let mut busy = card("busy", None);
        busy.queued = 1;
        window.app.view.sessions.push(busy.session.clone());
        window.app.view.cards.push(busy);
        window
            .app
            .board
            .confirm_delete("busy".into(), "Session busy".into());
        window.frame();
        assert!(window.find(Role::Button, "永久删除").is_some());
        window.click(Role::Button, "永久删除");
        assert!(rx.try_recv().is_err(), "busy session must not emit purge");
        window.click(Role::Button, "取消");

        window.app.view.role = aster_protocol::Role::Maintainer;
        window.frame();
        window.secondary_click(Role::Link, "Session a");
        window.frame();
        assert!(window.find(Role::MenuItem, "删除...").is_none());
        assert!(window.find(Role::MenuItem, "归档会话").is_some());
        window.key(cpui::Key::Escape);
        window
            .app
            .board
            .confirm_delete("a".into(), "Session a".into());
        window.frame();
        window.click(Role::Button, "永久删除");
        assert!(rx.try_recv().is_err(), "non-admin must not emit purge");
    }

    #[test]
    fn multi_archive_and_stop_targets_skip_archived_and_idle_sessions() {
        let mut selected = BTreeSet::new();
        selected.insert("archived".to_owned());
        selected.insert("active".to_owned());
        let mut archived = card("archived", None);
        archived.session.archived = true;
        let active = card("active", None);
        assert_eq!(
            multi_archive_ids(
                &[archived.session.clone(), active.session.clone()],
                &selected
            ),
            vec!["active"]
        );
        let mut running = active.clone();
        running.state = "running".into();
        running.current_task = Some("task-1".into());
        let mut idle = card("archived", None);
        idle.current_task = Some("task-2".into());
        assert_eq!(
            multi_stop_task_ids(&[running, idle], &selected),
            vec!["task-1"]
        );
    }

    #[test]
    fn host_add_menu_exposes_create_bot_open_project_and_import() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.project_registration = true;
        app.page = Page::Overview;
        app.project = String::new();
        app.new_project = String::new();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.click(Role::Button, "新建菜单");
        window.frame();
        assert!(window.find(Role::Label, "在本机上").is_some());
        assert!(window.find(Role::MenuItem, "新建会话").is_some());
        assert!(window.find(Role::MenuItem, "新建 Bot...").is_some());
        assert!(window.find(Role::MenuItem, "打开项目...").is_some());
        assert!(window.find(Role::MenuItem, "导入会话...").is_some());
        window.click(Role::MenuItem, "新建会话");
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert!(window.app.view.active.is_none());

        window.click(Role::Button, "新建菜单");
        window.frame();
        window.click(Role::MenuItem, "打开项目...");
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_some());
        window.key(cpui::Key::Escape);
        window.frame();

        window.click(Role::Button, "新建菜单");
        window.frame();
        window.click(Role::MenuItem, "导入会话...");
        window.frame();
        assert!(window.find(Role::Dialog, "导入会话").is_some());
        window.key(cpui::Key::Escape);
        window.frame();

        window.click(Role::Button, "新建菜单");
        window.frame();
        window.click(Role::MenuItem, "新建 Bot...");
        window.frame();
        assert_eq!(window.app.page, Page::Bots);
        assert!(
            window.find(Role::TextInput, "名字").is_some(),
            "Kettu-style bot create form should be visible"
        );

        // Non-admin keeps 新建会话/导入会话 but cannot open project registration.
        window.app.view.role = aster_protocol::Role::Operator;
        window.frame();
        window.click(Role::Button, "新建菜单");
        window.frame();
        assert!(window.find(Role::MenuItem, "打开项目...").is_some());
        assert!(
            window.get(Role::MenuItem, "新建 Bot...").node.is_disabled(),
            "creating server Bots is Admin-only"
        );
        window.click(Role::MenuItem, "打开项目...");
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_none());
    }

    #[test]
    fn project_context_menu_has_direct_new_session_entry() {
        let (mut app, _rx) = sidebar_app(aster_protocol::Role::Admin);
        app.view.projects = vec![project("north", "North")];
        let item = card("p1", Some("north"));
        app.view.sessions = vec![item.session.clone()];
        app.view.cards = vec![item];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.secondary_click(Role::Link, "North");
        window.frame();
        assert!(window.find(Role::MenuItem, "新建会话").is_some());
        window.click(Role::MenuItem, "新建会话");
        window.frame();
        assert_eq!(window.app.new_project, "north");
        assert_eq!(window.app.page, Page::Thread);
    }
}
