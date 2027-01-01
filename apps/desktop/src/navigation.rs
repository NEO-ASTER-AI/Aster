//! The sidebar keeps one virtual list for pinned and project sessions.
mod history;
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
}

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct SidebarLayout {
    collapsed: BTreeSet<String>,
    favorites: BTreeSet<String>,
    order: Order,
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

const LINKS: [(Entry, I, &str); 5] = [
    (Entry::Page(Page::Overview), I::Table, "总览"),
    (Entry::Studio(Destination::Documents), I::Files, "产物"),
    (
        Entry::Studio(Destination::Automations),
        I::Clock,
        "定时任务",
    ),
    (
        Entry::Studio(Destination::Extensions),
        I::ShoppingBag,
        "市场",
    ),
    (Entry::Page(Page::Usage), I::History, "用量"),
];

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
    },
    Session(&'a Session, Option<&'a Card>),
}

const FAVORITES: &str = "\0pinned";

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
    const WINDOW: [&str; 3] = ["nav", "tree-rename", "close-pane"];
    const PANED: [&str; 25] = [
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
        "reviews",
        "overview-stop",
        "overview-archive",
        "overview-archive-idle",
        "overview-stop-batch",
        "overview-archive-picked",
        "inbox-later-custom",
        "server-name",
        "delete-server",
        "invite",
        "device-auth",
        "session-bots",
        "file-history",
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

fn status(card: Option<&Card>, draft: bool, now: i64) -> (I, String) {
    let (symbol, stamp) = match card {
        Some(c) if c.pending > 0 => (I::Shield, "待审批".into()),
        Some(c) if c.questions > 0 => (I::Help, "待回答".into()),
        Some(c) if c.state == "running" => (I::Play, "执行中".into()),
        Some(c) if c.state == "cancelling" => (I::Stop, "停止中".into()),
        Some(c) if c.queued > 0 => (I::Clock, format!("排队 {}", c.queued)),
        Some(c) if c.paused => (I::Pause, "已暂停".into()),
        Some(c) => {
            let symbol = if c.pinned {
                I::Pin
            } else if c.session.worktree.is_some() {
                I::Worktree
            } else if c.parent.is_some() {
                I::GitFork
            } else if c.state == "failed" {
                I::Alert
            } else {
                I::MessageSquare
            };
            (symbol, age(c.updated, now))
        }
        None => (I::MessageSquare, String::new()),
    };
    if draft {
        (symbol, format!("草稿  {stamp}").trim().into())
    } else {
        (symbol, stamp)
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
            });
            if searching || !nav.layout.collapsed.contains(id) {
                rows.append(&mut sessions);
            }
        };
        push(FAVORITES, "已置顶", false);
        for project in self
            .projects
            .iter()
            .filter(|p| nav.layout.favorites.contains(&p.id))
        {
            push(&project.id, &project.title, true);
        }
        push("", "Agent 默认目录", false);
        for project in self
            .projects
            .iter()
            .filter(|p| !nav.layout.favorites.contains(&p.id))
        {
            push(&project.id, &project.title, true);
        }
        // A removed project must not make its old conversations unreachable.
        let mut unavailable: Vec<_> = groups.into_iter().collect();
        unavailable.sort_by_key(|(id, _)| *id);
        for (id, sessions) in unavailable {
            rows.push(TreeRow::Group {
                id,
                title: id,
                count: sessions.len(),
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
        if self.view.role.can_run() {
            let mut opening = self.on_draft_page();
            let draft = self.new_session_has_draft();
            if ui
                .sidebar_item(&mut opening, true, "新建会话")
                .icon(I::Edit)
                .badge(if draft {
                    "草稿"
                } else if cfg!(target_os = "macos") {
                    "⌘ N"
                } else {
                    "Ctrl+N"
                })
                .clicked()
                && !self.offline
            {
                ui.close_dialog("nav");
                self.open_new_session_entry(ui);
            }
        }
        let mut target = if self.page == Page::Studio {
            Entry::Studio(self.studio.destination())
        } else if self.page == Page::Inbox {
            Entry::Page(Page::Overview)
        } else {
            Entry::Page(self.page)
        };
        let mut chosen = None;
        if compact {
            let mut compact_target = if self.page == Page::Studio {
                Entry::Studio(self.studio.destination())
            } else {
                Entry::Page(self.page)
            };
            let mut options = vec![
                (Entry::Page(Page::Thread), "会话"),
                (Entry::Page(Page::Inbox), "收件箱"),
            ];
            options.extend(LINKS.map(|(entry, _, name)| (entry, name)));
            if self.view.role.can_run() && self.changes.is_some() {
                options.push((Entry::Page(Page::Bots), "机器人"));
            }
            options.push((Entry::Page(Page::Remote), "远程桌面"));
            options.push((Entry::Studio(Destination::Workflows), "工作流"));
            if crate::navigation::popup_select!(
                ui,
                ui.select(&mut compact_target, &options).w_fill()
            )
            .changed()
            {
                chosen = Some(compact_target);
            }
        } else {
            let (unread, later) = self.inbox_counts();
            let overview_badge = if unread > 0 {
                Some(unread.to_string())
            } else if later > 0 {
                Some(format!("稍后 {later}"))
            } else {
                None
            };
            for (entry, symbol, caption) in LINKS {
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

    fn decide_focused_pending(&mut self, allow: bool) {
        if self.page != Page::Inbox {
            return;
        }
        let Some((seq, id, decision)) = self.board.keyboard_decision(&self.view, allow) else {
            return;
        };
        self.submit_inbox_decide(seq, id, decision);
    }

    fn pending_shortcuts(&mut self, ui: &mut Ui<'_>) {
        let focused = self.keyboard_focus_pane();
        let popup = PopupScope::take(ui);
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
        if !(next || approve || reject) {
            return;
        }
        let target = self.shortcut_pane(focused);
        // An open find bar owns the focused pane until its existing close path
        // runs. Settings and IME composition are guarded at the window level.
        if target.thread_find_open || target.page == Page::Settings {
            return;
        }
        if next {
            target.focus_next_pending();
        }
        if approve {
            target.decide_focused_pending(true);
        }
        if reject {
            target.decide_focused_pending(false);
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
        let mut host_menu_register = false;
        let mut host_menu_filter = false;
        let mut host_menu_archive = false;
        ui.row()
            .w_fill()
            .h(38)
            .gap(3)
            .items_center()
            .children(|ui| {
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
                ui.icon(self.host_icon()).size(15);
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
                    .icon(I::Menu)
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
            });
        if host_menu_register {
            ui.close_dialog("nav");
            self.open_registration(ui);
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
        if self.nav.hide_host {
            ui.spacer();
            return;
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
        let rows = self
            .view
            .tree(&self.project, &self.filter, &self.nav, |id| {
                self.session_has_draft(id)
            });
        let now = metrics::now();
        let mut selected = (self.page == Page::Thread)
            .then_some(self.view.active.as_ref())
            .flatten()
            .map(|s| s.id.as_str());
        let mut toggle_group = None;
        let mut toggle_favorite = None;
        let mut open = None;
        let mut split = None;
        let mut project = None;
        let mut create = None;
        let mut titled = None;
        let mut access = None;
        let mut action = None;
        let mut rename = None;
        let mut archive = None;
        let mut stop = None;
        let filtering = self.nav.scope != SessionScope::All || !self.filter.trim().is_empty();
        if rows.is_empty() {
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
        ui.list(rows.len())
            .row_height(height)
            .fill()
            .show(|ui, index| match &rows[index] {
                TreeRow::Group { id, title, count } => {
                    let is_pinned = *id == FAVORITES;
                    let folded = self.nav.layout.collapsed.contains(*id) && !filtering;
                    let mut current = (!self.project.is_empty()).then_some(self.project.as_str());
                    let favorite = self.nav.layout.favorites.contains(*id);
                    let symbol = if is_pinned || favorite {
                        I::Pin
                    } else if folded {
                        I::Folder
                    } else {
                        I::FolderOpen
                    };
                    ui.row().w_fill().h(height).items_center().children(|ui| {
                        let mut palette = t;
                        palette.muted_foreground = if is_pinned { t.warning } else { t.accent };
                        let handle = ui.with_theme(palette, |ui| {
                            ui.column().w_fill().font_semibold().children(|ui| {
                                let item = ui
                                    .sidebar_item(&mut current, Some(*id), title)
                                    .icon(symbol)
                                    .tooltip(format!("{title} · {count} 个会话"));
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
                        if !is_pinned && self.view.project(id).is_some() {
                            ui.context_menu(&handle).children(|ui| {
                                crate::navigation::PopupScope::open(ui);
                                if ui.menu_item("项目设置").icon(I::Settings).clicked() {
                                    access = Some((*id).to_owned());
                                }
                                if ui
                                    .menu_item(if favorite {
                                        "取消置顶项目"
                                    } else {
                                        "置顶项目"
                                    })
                                    .icon(if favorite { I::PinOff } else { I::Pin })
                                    .clicked()
                                {
                                    toggle_favorite = Some((*id).to_owned());
                                }
                                if ui.menu_item("仅看此项目").icon(I::Filter).clicked() {
                                    project = Some((*id).to_owned());
                                }
                                if self.view.role.can_run()
                                    && ui.menu_item("在此项目新建会话").icon(I::Plus).clicked()
                                {
                                    create = Some((*id).to_owned());
                                }
                                if self.view.role.can_run()
                                    && ui.menu_item("指定标题新建会话…").icon(I::Edit).clicked()
                                {
                                    titled = Some((*id).to_owned());
                                }
                            });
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
                    let (symbol, stamp) = status(*card, draft, now);
                    ui.key(id, |ui| {
                        ui.row().w_fill().pl(20).children(|ui| {
                            let row = ui
                                .sidebar_item(&mut selected, Some(id), &session.title)
                                .icon(symbol)
                                .badge(stamp)
                                .tooltip(&session.title)
                                .response();
                            ui.drag_source(&row, || layout::DragSession {
                                host: self.address.clone(),
                                session: id.to_owned(),
                            });
                            if row.clicked() {
                                open = Some(id.to_owned());
                            }
                            ui.context_menu(&row).children(|ui| {
                                crate::navigation::PopupScope::open(ui);
                                if ui.menu_item("打开会话").icon(I::MessageSquare).clicked() {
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
                                    if ui.menu_item("归档会话").icon(I::Archive).clicked() {
                                        archive = Some((id.to_owned(), session.title.clone()));
                                    }
                                }
                                if ui.menu_item("复制会话 ID").icon(I::Copy).clicked() {
                                    ui.copy_text(id);
                                }
                            });
                        });
                    });
                }
            });
        if let Some(id) = toggle_favorite
            && !self.nav.layout.favorites.remove(&id)
        {
            self.nav.layout.favorites.insert(id);
        }
        if let Some(id) = toggle_group
            && !self.nav.layout.collapsed.remove(id)
        {
            self.nav.layout.collapsed.insert(id.into());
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
        if let Some(id) = project {
            self.select_project(id);
        }
        if let Some(id) = access {
            ui.close_dialog("nav");
            self.open_settings(ui, id, projects::SettingsTab::General);
        }
        if let Some(id) = create {
            self.start_project_draft(ui, Some(&id), None);
            ui.close_dialog("nav");
        }
        if let Some(id) = titled {
            self.open_new_session(ui, None);
            self.new_project = id;
            ui.close_dialog("nav");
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
        if let Some(value) = rename {
            self.nav.rename = Some(value);
            ui.close_dialog("nav");
            ui.open_dialog("tree-rename");
        }
    }

    pub(crate) fn tree_dialogs(&mut self, ui: &mut Ui<'_>) {
        self.pending_shortcuts(ui);
        ui.dialog("tree-rename").title("重命名会话").children(|ui| {
            PopupScope::open(ui);
            let Some((id, title)) = &mut self.nav.rename else {
                return;
            };
            let enter = ui.text_input(title).w_fill().autofocus().submitted();
            let valid = self.view.role.can_run() && !title.trim().is_empty() && title.len() <= 512;
            if (ui.button("保存名称").primary().disabled(!valid).clicked() || enter) && valid {
                let call = Call::Rename {
                    session: id.clone(),
                    title: title.trim().into(),
                };
                self.run(call);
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
        let mut target = None;
        ui.row()
            .w_fill()
            .h(39)
            .px(5)
            .gap(3)
            .items_center()
            .children(|ui| {
                let selector = ui
                    .button(&label)
                    .icon(self.host_icon())
                    .small()
                    .ghost()
                    .tooltip(&self.address)
                    .response();
                ui.popover(&selector)
                    .side(cpui::Side::Top)
                    .w(242)
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        for server in &self.account.saved {
                            if ui
                                .menu_item(server.label())
                                .icon(if server.address == self.address {
                                    I::Check
                                } else {
                                    I::Server
                                })
                                .clicked()
                            {
                                target = Some(server.address.clone());
                            }
                        }
                        if !self.account.saved.is_empty() {
                            ui.menu_separator();
                        }
                        if ui.menu_item("管理主机").icon(I::Settings).clicked() {
                            self.open(Page::Hosts);
                            ui.close_dialog("nav");
                        }
                    });
                ui.spacer();
                for (page, symbol) in [(Page::Remote, I::Monitor), (Page::Settings, I::Settings)] {
                    if icon(ui, page.caption(), symbol) {
                        self.open(page);
                        ui.close_dialog("nav");
                    }
                }
            });
        if let Some(address) = target {
            if address != self.address {
                self.choose_server(address);
            }
            ui.close_dialog("nav");
        }
    }

    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        PopupScope::enter(ui, self.pane);
        let t = ui.theme();
        let compact = ui.window_size().1 < 650.;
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
                if !compact && self.view.role.can_run() && self.changes.is_some() {
                    self.bot_link(ui);
                }
                self.session_tree(ui);
                ui.row().w_fill().h(8).children(|_| {});
                self.nav_footer(ui);
            });
        });
    }
}
