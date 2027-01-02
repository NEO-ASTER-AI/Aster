//! Window-local panes. Dialogs, file pickers, editors and shortcut focus
//! use stable IDs, independent of the visible ordering of the panes.
use super::*;
use std::collections::BTreeSet;

pub const MAX_PANES: usize = 9;

/// Distinguishes the automatic collapse of a window too small for the grid from
/// a pane the user zoomed by hand, so the pane row can say which one happened.
fn collapsed_note(auto: bool, hidden: usize) -> Option<String> {
    (hidden > 0).then(|| {
        if auto {
            format!("窗口过窄，已折叠其余 {hidden} 个窗格")
        } else {
            format!("已手动放大窗格，其余 {hidden} 个窗格已折叠")
        }
    })
}

#[derive(Clone)]
pub(crate) struct DragSession {
    pub host: String,
    pub session: String,
}

struct DragPane(u8);

enum Change {
    Add(Option<String>),
    Close(u8),
    Focus(u8),
    Swap(u8, u8),
}

#[derive(Default)]
pub(crate) struct Grid {
    order: Vec<u8>,
    single: Option<u8>,
    next: Option<Change>,
    count: usize,
    confirm_close: Option<u8>,
}

impl Grid {
    fn sync(&mut self, companions: &[Desktop]) {
        self.order
            .retain(|id| *id == 0 || companions.iter().any(|app| app.pane == *id));
        for id in std::iter::once(0).chain(companions.iter().map(|app| app.pane)) {
            if !self.order.contains(&id) {
                self.order.push(id);
            }
        }
        self.count = self.order.len();
        if self.count < 2 || self.single.is_some_and(|id| !self.order.contains(&id)) {
            self.single = None;
        }
    }

    fn columns(&self, w: f32, h: f32) -> usize {
        match self.count {
            0 | 1 => 1,
            2 => 2,
            3 if w >= 1215. || h < 670. => 3,
            3 | 4 => 2,
            5 | 6 if w < 985. && h >= 850. => 2,
            _ => 3,
        }
    }
    fn rearrange(&mut self, from: u8, to: u8) {
        if let (Some(a), Some(b)) = (
            self.order.iter().position(|x| *x == from),
            self.order.iter().position(|x| *x == to),
        ) {
            self.order.swap(a, b);
        }
    }
}

impl Desktop {
    pub(crate) fn keyboard_focus_pane(&self) -> u8 {
        self.companions
            .iter()
            .find(|app| {
                app.composer
                    .input
                    .as_ref()
                    .is_some_and(|input| input.focused())
            })
            .map_or(0, |app| app.pane)
    }

    pub(crate) fn shortcut_pane(&mut self, id: u8) -> &mut Desktop {
        if id != 0
            && let Some(index) = self.companions.iter().position(|app| app.pane == id)
        {
            return &mut self.companions[index];
        }
        self
    }

    pub(crate) fn pointer_in_pane(&self, ui: &Ui<'_>) -> bool {
        !self.split_active
            || self
                .pane_rect
                .zip(ui.pointer())
                .is_some_and(|(rect, (x, y))| rect.contains(x, y))
    }

    pub(crate) fn add_pane(&mut self, session: Option<String>) {
        self.grid.next = Some(Change::Add(session));
    }

    pub(crate) fn show_main_pane(&mut self) {
        if self.grid.single.is_some() {
            self.grid.single = Some(0);
        }
    }

    /// Session ids of conversation pages currently on screen in this window.
    pub(crate) fn visible_session_ids(&self) -> BTreeSet<&str> {
        fn active_id(pane: &Desktop) -> Option<&str> {
            if pane.page == Page::Thread {
                pane.view.active.as_ref().map(|s| s.id.as_str())
            } else {
                None
            }
        }
        let mut ids = BTreeSet::new();
        if self.companions.is_empty() || self.page != Page::Thread {
            ids.extend(active_id(self));
            return ids;
        }
        if let Some(active) = self.grid.single {
            if active == 0 {
                ids.extend(active_id(self));
            } else if let Some(pane) = self.companions.iter().find(|p| p.pane == active) {
                ids.extend(active_id(pane));
            }
            return ids;
        }
        ids.extend(active_id(self));
        ids.extend(self.companions.iter().filter_map(|p| active_id(p)));
        ids
    }

    fn unused_session(&self) -> Option<String> {
        let used: BTreeSet<_> = std::iter::once(self)
            .chain(self.companions.iter())
            .filter_map(|p| p.view.active.as_ref().map(|s| &s.id).or(p.initial.as_ref()))
            .collect();
        self.view
            .sessions
            .iter()
            .filter(|s| !s.archived && !used.contains(&s.id))
            .min_by_key(|s| !projects::includes(&self.project, s))
            .map(|s| s.id.clone())
            .or_else(|| {
                if self.view.role.can_run() {
                    Some(composer::NEW_SESSION.into())
                } else {
                    self.view.active.as_ref().map(|s| s.id.clone())
                }
            })
    }

    fn apply_layout(&mut self, ui: &mut Ui<'_>) {
        if let Some(change) = self.grid.next.take() {
            match change {
                Change::Add(session) if self.companions.len() + 1 < MAX_PANES => {
                    let Some(id) = (1..MAX_PANES as u8)
                        .find(|i| !self.companions.iter().any(|p| p.pane == *i))
                    else {
                        return;
                    };
                    let mut app = Desktop::new(self.current.clone(), self.address.clone());
                    app.pane = id;
                    app.initial = session.or_else(|| self.unused_session());
                    app.managed_address.clone_from(&self.managed_address);
                    app.local_agents.clone_from(&self.local_agents);
                    app.project.clone_from(&self.project);
                    app.new_project = self
                        .view
                        .active
                        .as_ref()
                        .and_then(|s| s.project.clone())
                        .unwrap_or_else(|| self.project.clone());
                    app.agent = self
                        .view
                        .active
                        .as_ref()
                        .map_or_else(|| self.agent.clone(), |s| s.agent.clone());
                    app.dark = self.dark;
                    self.companions.push(app);
                    self.grid.single = None;
                }
                Change::Add(_) => self.notice = "最多可同时打开 9 个窗格。".into(),
                Change::Close(id) => {
                    if let Some(app) = self.companions.iter().find(|p| p.pane == id) {
                        if app.has_local_edits() {
                            self.grid.confirm_close = Some(id);
                            ui.open_dialog("close-pane");
                        } else {
                            self.companions.retain(|app| app.pane != id);
                        }
                    }
                }
                Change::Swap(from, to) => self.grid.rearrange(from, to),
                Change::Focus(id) => {
                    self.grid.single = if self.grid.single == Some(id) {
                        None
                    } else {
                        Some(id)
                    };
                }
            }
        }
        ui.dialog("close-pane").title("关闭这个窗格？").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.text("此窗格有未发送的消息、附件或本地修改。关闭会丢弃这些内容，主机上的任务仍将继续。").w_fill();
            ui.row().w_fill().justify_end().gap(8).children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    self.grid.confirm_close = None;
                    ui.close_dialog("close-pane");
                }
                if ui.button("丢弃并关闭").danger().clicked() {
                    if let Some(id) = self.grid.confirm_close.take() {
                        self.companions.retain(|app| app.pane != id);
                    }
                    ui.close_dialog("close-pane");
                }
            });
        });
        self.grid.sync(&self.companions);
    }

    fn has_local_edits(&self) -> bool {
        !self.draft.is_empty()
            || !self.drafts.is_empty()
            || !self.editors.is_empty()
            || self.composer.any_drafts()
            || self.composer.any_stashed()
            || self.panel.editing()
            || self.shelf.has_drafts()
            || self.launch_prompt.is_some()
            || self.pending.is_some()
    }

    pub(crate) fn pane_header(&mut self, ui: &mut Ui<'_>, small: bool) {
        let t = ui.theme();
        let insets = ui.title_bar_insets();
        let primary = self.pane == 0;
        let narrow = ui.available_width() < 480.;
        ui.row()
            .w_fill()
            .px(4)
            .h(if self.dense {
                35.
            } else {
                insets.height.max(44.)
            })
            .items_center()
            .gap(4)
            .bg(design::app_bg(t.is_dark()))
            .children(|ui| {
                if primary && small {
                    self.sidebar_trigger(ui);
                }
                let handle = ui
                    .button(format!("移动窗格 {}", self.pane + 1))
                    .small()
                    .ghost()
                    .icon(I::GripVertical)
                    .icon_only()
                    .tooltip("拖动交换窗格位置")
                    .response();
                ui.drag_source(&handle, || DragPane(self.pane));
                let mut value = self
                    .view
                    .active
                    .as_ref()
                    .map(|s| s.id.clone())
                    .unwrap_or_else(|| composer::NEW_SESSION.to_owned());
                let mut options: Vec<_> = self
                    .view
                    .sessions
                    .iter()
                    .filter(|s| !s.archived || s.id == value)
                    .map(|s| (s.id.clone(), s.title.clone()))
                    .collect();
                if self.view.role.can_run() {
                    options.insert(0, (composer::NEW_SESSION.into(), "新会话".into()));
                }
                if options.is_empty() {
                    ui.text("新会话").truncate().w_fill();
                } else if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut value, &options).small().w_fill()
                )
                .changed()
                {
                    self.select(value);
                }
                if !narrow || !self.panel.chat() || self.browser.side {
                    self.inspector_tools(ui);
                } else if self.view.active.is_some() && icon(ui, "会话面板", I::PanelRightCollapsed)
                {
                    self.toggle_inspector();
                }
                if primary && self.grid.count < MAX_PANES && icon(ui, "添加窗格", I::SplitView)
                {
                    self.add_pane(None);
                }
                self.tools_button(ui);
                if icon(
                    ui,
                    if self.grid.single.is_some() {
                        "恢复布局"
                    } else {
                        "放大窗格"
                    },
                    if self.grid.single.is_some() {
                        I::Shrink
                    } else {
                        I::Expand
                    },
                ) {
                    self.grid.next = Some(Change::Focus(self.pane));
                }
                if self.view.active.is_some() && icon(ui, "更多操作", I::More) {
                    ui.open_dialog(("session-actions", self.pane));
                }
                if !primary && icon(ui, "关闭分屏", I::Close) {
                    self.grid.next = Some(Change::Close(self.pane));
                }
            });
    }

    fn pane_cell(&mut self, ui: &mut Ui<'_>, small: bool, dense: bool) {
        self.split_active = true;
        self.dense = dense;
        let (_, area) = ui
            .column()
            .fill()
            .children_with_response(|ui| self.surface(ui, small));
        self.pane_rect = Some(area.rect());
        if let Some(DragPane(source)) = ui.drop_target::<DragPane>(&area).drop() {
            self.grid.next = Some(Change::Swap(source, self.pane));
        }
        if let Some(drag) = ui.drop_target::<DragSession>(&area).drop()
            && self.address == drag.host
        {
            self.select(drag.session);
        }
    }

    fn render_cell(
        &mut self,
        ui: &mut Ui<'_>,
        panes: &mut [Desktop],
        id: u8,
        small: bool,
        dense: bool,
    ) {
        ui.key(("pane", id), |ui| {
            if id == 0 {
                self.pane_cell(ui, small, dense);
            } else if let Some(app) = panes.iter_mut().find(|app| app.pane == id) {
                app.grid.single = self.grid.single;
                app.grid.count = self.grid.count;
                app.pane_cell(ui, false, dense);
                if let Some(command) = app.grid.next.take() {
                    self.grid.next = Some(command);
                }
            }
        });
    }

    fn select_visible_pane(&mut self, ui: &mut Ui<'_>, active: u8, note: Option<&str>) {
        let mut selected = active;
        let choices = self
            .grid
            .order
            .iter()
            .filter_map(|&id| {
                let pane = if id == 0 {
                    &*self
                } else {
                    self.companions.iter().find(|p| p.pane == id)?
                };
                let label = pane.view.active.as_ref().map_or("新会话", |s| &s.title);
                Some((id, format!("窗格 {} · {label}", id + 1)))
            })
            .collect::<Vec<_>>();
        ui.row()
            .w_fill()
            .px(10)
            .gap(8)
            .items_center()
            .h(34)
            .children(|ui| {
                ui.icon(I::SplitView).size(15);
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut selected, &choices).w_fill().small()
                )
                .changed()
                {
                    self.grid.single = Some(selected);
                }
                if let Some(note) = note {
                    ui.text(note).text_sm().muted().truncate();
                }
                if icon(ui, "显示所有窗格", I::Shrink) {
                    self.grid.single = None;
                }
            });
    }

    pub(crate) fn workspace(&mut self, ui: &mut Ui<'_>, small: bool) {
        self.grid.sync(&self.companions);
        let overrides = self
            .changes
            .as_ref()
            .map(|saver| saver.last.shortcut_overrides.clone())
            .unwrap_or_default();
        if self.page == Page::Thread
            && self.view.active.is_some()
            && pages::shortcuts::pressed(ui, &overrides, pages::shortcuts::Action::SplitPane)
        {
            self.add_pane(None);
        }
        for pane in &mut self.companions {
            pane.dark = self.dark;
            pane.update(ui);
            if pane.page != Page::Remote && pane.remote.connected() {
                pane.remote = Default::default();
            }
        }
        if self.companions.is_empty() || self.page != Page::Thread {
            self.split_active = false;
            self.dense = false;
            self.pane_rect = None;
            for app in &mut self.companions {
                app.sync_git(false);
                app.remote = Default::default();
            }
            self.surface(ui, small);
            self.apply_layout(ui);
            return;
        }
        let (w, h) = (ui.available_width(), ui.window_size().1);
        let columns = self.grid.columns(w, h);
        let rows = self.grid.count.div_ceil(columns);
        let small_space = w < columns as f32 * 305. || h < rows as f32 * 238.;
        let auto = small_space && self.grid.single.is_none();
        let single = self.grid.single.or(small_space.then_some(0));
        let order = self.grid.order.clone();
        let dense = single.is_none() && h / (rows as f32) < 555.;
        let mut panes = mem::take(&mut self.companions);
        if let Some(id) = single {
            for app in &mut panes {
                if app.pane != id {
                    app.sync_git(false);
                    app.remote = Default::default();
                }
            }
            if id != 0 {
                self.sync_git(false);
            }
            ui.column().fill().children(|ui| {
                self.select_visible_pane(
                    ui,
                    id,
                    collapsed_note(auto, self.grid.count.saturating_sub(1)).as_deref(),
                );
                self.render_cell(ui, &mut panes, id, small, h < 580.);
            });
        } else if order.len() == 2 {
            let mut width = self.split_width;
            ui.resizable(&mut width)
                .min(302)
                .min_rest(302)
                .first(|ui| self.render_cell(ui, &mut panes, order[0], small, dense))
                .second(|ui| self.render_cell(ui, &mut panes, order[1], small, dense));
            self.split_width = width;
        } else {
            ui.column().fill().gap(1).children(|ui| {
                for row in order.chunks(columns) {
                    ui.row().fill().gap(3).children(|ui| {
                        for &id in row {
                            self.render_cell(ui, &mut panes, id, small, dense);
                        }
                    });
                }
            });
        }
        self.companions = panes;
        self.apply_layout(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role, Setup};

    fn pane_app(id: &str) -> Desktop {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, _) = mpsc::channel(12);
        app.actions = actions;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        let session = Session {
            id: id.into(),
            title: id.into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.sessions = vec![session.clone()];
        app.view.active = Some(session);
        app
    }

    #[test]
    fn visible_session_ids_tracks_screen_pages_and_split_panes() {
        let mut app = pane_app("left");
        assert_eq!(app.visible_session_ids(), BTreeSet::from(["left"]));
        app.page = Page::Inbox;
        assert!(app.visible_session_ids().is_empty());
        app.page = Page::Thread;
        let mut right = pane_app("right");
        right.pane = 1;
        app.companions.push(right);
        assert_eq!(app.visible_session_ids(), BTreeSet::from(["left", "right"]));
        app.grid.single = Some(1);
        assert_eq!(app.visible_session_ids(), BTreeSet::from(["right"]));
        app.grid.single = Some(0);
        assert_eq!(app.visible_session_ids(), BTreeSet::from(["left"]));
        app.grid.single = None;
        app.page = Page::Overview;
        assert!(app.visible_session_ids().is_empty());
    }

    #[test]
    fn collapsed_note_separates_auto_collapse_from_manual_zoom() {
        assert_eq!(
            collapsed_note(true, 3).as_deref(),
            Some("窗口过窄，已折叠其余 3 个窗格")
        );
        assert_eq!(
            collapsed_note(false, 3).as_deref(),
            Some("已手动放大窗格，其余 3 个窗格已折叠")
        );
        assert_eq!(collapsed_note(true, 0), None);
        assert_eq!(collapsed_note(false, 0), None);
    }

    #[test]
    fn pane_row_states_auto_collapse_and_manual_zoom() {
        let mut app = pane_app("left");
        let mut right = pane_app("right");
        right.pane = 1;
        app.companions.push(right);
        let mut window = Harness::with(Setup::new().size(560, 480), app);
        window.frame();
        assert!(
            window
                .find(Role::Label, "窗口过窄，已折叠其余 1 个窗格")
                .is_some()
        );
        assert!(
            window
                .find(Role::Label, "已手动放大窗格，其余 1 个窗格已折叠")
                .is_none()
        );

        window.resize(1240, 820);
        window.frame();
        assert!(
            window
                .find(Role::Label, "窗口过窄，已折叠其余 1 个窗格")
                .is_none()
        );
        let zoom = window
            .all(Role::Button)
            .into_iter()
            .find(|node| node.name() == Some("放大窗格"))
            .expect("a pane can be zoomed by hand")
            .center();
        window.click_at(zoom);
        window.frame();
        assert!(
            window
                .find(Role::Label, "已手动放大窗格，其余 1 个窗格已折叠")
                .is_some()
        );
        assert!(
            window
                .find(Role::Label, "窗口过窄，已折叠其余 1 个窗格")
                .is_none()
        );
    }

    #[test]
    fn split_shortcut_follows_the_editable_action_binding() {
        let mut app = pane_app("main");
        let mut prefs = Preferences::default();
        prefs.shortcut_overrides.insert(
            pages::shortcuts::Action::SplitPane.key().into(),
            pages::shortcuts::encode(Shortcut::command('d').alt()).unwrap(),
        );
        app.changes = Some(Saver::detached(prefs));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('d').shift());
        window.frame();
        assert!(
            window.app.companions.is_empty(),
            "the rebound default must no longer split"
        );
        window.shortcut(Shortcut::command('d').alt());
        window.frame();
        assert_eq!(window.app.companions.len(), 1);
    }

    #[test]
    fn pane_order_is_independent_of_slot_identity() {
        let mut grid = Grid {
            order: (0..9).collect(),
            count: 9,
            ..Default::default()
        };
        assert_eq!(grid.columns(1000., 800.), 3);
        grid.rearrange(0, 8);
        grid.rearrange(3, 4);
        assert_eq!(grid.order, [8, 1, 2, 4, 3, 5, 6, 7, 0]);
    }

    #[test]
    fn stash_counts_as_a_local_edit() {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = aster_protocol::Role::Admin;
        app.draft = "saved".into();
        assert_eq!(
            app.stash_current_prompt("s", "cli"),
            composer::StashOutcome::Stashed
        );
        assert!(app.draft.is_empty());
        assert!(app.composer.any_stashed());
        assert!(app.has_local_edits());
    }
}
