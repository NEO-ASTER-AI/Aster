//! The sidebar keeps one virtual list for pinned and project sessions.
mod history;
#[cfg(test)]
mod tests;
use super::*;
use crate::studio::Destination;
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub struct Navigation {
    trail: history::Trail,
    collapsed: BTreeSet<String>,
    hide_host: bool,
    filtering: bool,
    scope: SessionScope,
    rename: Option<(String, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Page(Page),
    Studio(Destination),
}

const LINKS: [(Entry, I, &str); 6] = [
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
    (Entry::Page(Page::Remote), I::Monitor, "远程桌面"),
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
            if searching || !nav.collapsed.contains(id) {
                rows.append(&mut sessions);
            }
        };
        push(FAVORITES, "已置顶", false);
        push("", "Agent 默认目录", false);
        for project in &self.projects {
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
            if searching || !nav.collapsed.contains(id) {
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
        let (unread, later) = self.inbox_counts();
        let tip = match (unread, later) {
            (0, 0) => "收件箱".to_owned(),
            (unread, 0) => format!("收件箱 · {unread} 条未读"),
            (0, later) => format!("收件箱 · {later} 条稍后"),
            (unread, later) => format!("收件箱 · {unread} 条未读 · {later} 条稍后"),
        };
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
                if icon(ui, "搜索消息", I::Search) {
                    self.open(Page::Search);
                    ui.close_dialog("nav");
                }
                if ui
                    .button("收件箱")
                    .icon(I::Inbox)
                    .icon_only()
                    .tooltip(tip)
                    .small()
                    .ghost()
                    .clicked()
                {
                    self.open(Page::Inbox);
                    ui.close_dialog("nav");
                }
                if unread > 0 || later > 0 {
                    let color = if unread > 0 {
                        ui.theme().warning
                    } else {
                        ui.theme().accent
                    };
                    ui.canvas(6, 6)
                        .paint(|p| p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., color));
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

    pub(crate) fn open_new_session_entry(&mut self, ui: &mut Ui<'_>) {
        if self.new_session_has_draft() {
            self.select(composer::NEW_SESSION.into());
        } else {
            self.open_new_session(ui, None);
        }
    }

    pub(crate) fn open_unscoped_new_session(&mut self, ui: &mut Ui<'_>) {
        if self.launch_prompt.is_some() {
            return;
        }
        if self.new_session_has_draft() {
            self.open_new_session_entry(ui);
            return;
        }
        self.open_new_session(ui, None);
        // Keep the target explicit in the existing dialog instead of creating
        // or submitting a session under the active project filter.
        self.new_project.clear();
    }

    fn nav_links(&mut self, ui: &mut Ui<'_>, compact: bool) {
        if self.view.role.can_run() {
            let mut opening = false;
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
        } else {
            Entry::Page(self.page)
        };
        let mut chosen = None;
        if compact {
            let mut options = vec![
                (Entry::Page(Page::Thread), "会话"),
                (Entry::Page(Page::Inbox), "收件箱"),
            ];
            options.extend(LINKS.map(|(entry, _, name)| (entry, name)));
            options.push((Entry::Studio(Destination::Workflows), "工作流"));
            if ui.select(&mut target, &options).w_fill().changed() {
                chosen = Some(target);
            }
        } else {
            for (entry, symbol, caption) in LINKS {
                let link = ui.sidebar_item(&mut target, entry, caption).icon(symbol);
                let link = if entry == Entry::Page(Page::Usage)
                    && let Some(value) = self.metrics.total
                {
                    link.badge(metrics::tokens(value))
                } else {
                    link
                };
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
                if self.can_register() && icon(ui, "打开项目目录", I::FolderPlus) {
                    ui.close_dialog("nav");
                    self.open_registration(ui);
                }
                if icon(ui, "筛选会话", I::Filter) {
                    self.nav.filtering = !self.nav.filtering;
                    if !self.nav.filtering {
                        self.filter.clear();
                        self.nav.scope = SessionScope::All;
                    } else {
                        self.nav.hide_host = false;
                    }
                }
                if icon(ui, "归档与回收站", I::Archive) {
                    self.open(Page::Archive);
                    ui.close_dialog("nav");
                }
                let color = if online {
                    t.success
                } else {
                    t.muted_foreground
                };
                let status = ui
                    .canvas(8, 8)
                    .aria_label(if online { "在线" } else { "未连接" })
                    .paint(|p| p.rounded(cpui::Rect::new(0., 0., 8., 8.), 4., color));
                ui.tooltip(&status, if online { "在线" } else { "未连接" });
            });
        if self.nav.hide_host {
            ui.spacer();
            return;
        }
        if self.nav.filtering {
            ui.select(&mut self.nav.scope, &SESSION_SCOPES).w_fill();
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
        let mut open = None;
        let mut split = None;
        let mut project = None;
        let mut create = None;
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
        let height = t.row_height + 2.;
        ui.list(rows.len())
            .row_height(height)
            .fill()
            .show(|ui, index| match &rows[index] {
                TreeRow::Group { id, title, count } => {
                    let is_pinned = *id == FAVORITES;
                    let folded = self.nav.collapsed.contains(*id) && !filtering;
                    let mut current = (!self.project.is_empty()).then_some(self.project.as_str());
                    let symbol = if is_pinned {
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
                            let item = ui
                                .sidebar_item(&mut current, Some(*id), title)
                                .icon(symbol)
                                .tooltip(format!("{title} · {count} 个会话"));
                            if folded {
                                item.badge(count).response()
                            } else {
                                item.response()
                            }
                        });
                        if !filtering && handle.clicked() {
                            toggle_group = Some(*id);
                        }
                        if !is_pinned && self.view.project(id).is_some() {
                            ui.context_menu(&handle).children(|ui| {
                                if !self.offline
                                    && self.view.can_edit_access(id)
                                    && ui.menu_item("项目权限").icon(I::Shield).clicked()
                                {
                                    access = Some((*id).to_owned());
                                }
                                if ui.menu_item("仅看此项目").icon(I::Filter).clicked() {
                                    project = Some((*id).to_owned());
                                }
                                if self.view.role.can_run()
                                    && ui.menu_item("在此项目新建会话").icon(I::Plus).clicked()
                                {
                                    create = Some((*id).to_owned());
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
                        ui.row().w_fill().pl(16).children(|ui| {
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
        if let Some(id) = toggle_group
            && !self.nav.collapsed.remove(id)
        {
            self.nav.collapsed.insert(id.into());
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
            self.edit_access(ui, id, false);
        }
        if let Some(id) = create {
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
        ui.dialog("tree-rename").title("重命名会话").children(|ui| {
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
        let t = ui.theme();
        let mut page = self.page;
        let servers = self.account.saved.len().max(1);
        let selector = ui
            .sidebar_item(&mut page, Page::Hosts, "全部电脑")
            .icon(I::Layers)
            .badge(format!("{servers} 台  ↕"))
            .response();
        let mut target = None;
        ui.popover(&selector)
            .side(cpui::Side::Top)
            .w(242)
            .children(|ui| {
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
                ui.menu_separator();
                if ui.menu_item("管理主机").icon(I::Settings).clicked() {
                    self.open(Page::Hosts);
                    ui.close_dialog("nav");
                }
            });
        if let Some(address) = target {
            if address != self.address {
                self.choose_server(address);
            }
            ui.close_dialog("nav");
        }
        ui.row()
            .w_fill()
            .h(39)
            .px(5)
            .gap(3)
            .items_center()
            .children(|ui| {
                ui.image(logo()).size(23, 23).alt("Aster");
                ui.text("Aster").font_semibold().w_fill().truncate();
                let live = self
                    .view
                    .cards
                    .iter()
                    .filter(|c| c.state == "running")
                    .count();
                if live > 0 {
                    ui.text(live.to_string())
                        .text_color(t.success)
                        .text_sm()
                        .tooltip("进行中的会话");
                }
                for (target, symbol) in [
                    (Page::Agents, I::Cpu),
                    (Page::Devices, I::Smartphone),
                    (Page::Settings, I::Settings),
                ] {
                    if icon(ui, target.caption(), symbol) {
                        self.open(target);
                        ui.close_dialog("nav");
                    }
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
    }

    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let compact = ui.window_size().1 < 650.;
        let mut nav = t;
        nav.row_height = if compact { 28. } else { 32. };
        nav.radius_sm = 8.;
        nav.muted = t
            .background
            .mix(t.foreground, if self.dark { 0.10 } else { 0.065 });
        ui.with_theme(nav, |ui| {
            ui.column()
                .fill()
                .px(11)
                .pb(7)
                .bg(t.background)
                .children(|ui| {
                    self.nav_tools(ui);
                    self.nav_links(ui, compact);
                    ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                    self.session_tree(ui);
                    ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                    self.nav_footer(ui);
                });
        });
    }
}
