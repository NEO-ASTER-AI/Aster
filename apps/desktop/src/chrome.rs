//! Window controls and the conversation inspector share the active session.
use super::*;
use crate::studio::Destination;
use crate::workspace::Tab;

impl Desktop {
    pub(crate) fn heading(&mut self, ui: &mut Ui<'_>, small: bool) {
        if self.split_active && self.page == Page::Thread {
            self.pane_header(ui, small);
            return;
        }
        if self.page == Page::Market {
            self.market_heading(ui, small);
            return;
        }
        let t = ui.theme();
        let insets = ui.title_bar_insets();
        let pad = if small { insets.left } else { 0. };
        ui.row()
            .w_fill()
            .h(insets.height.max(44.))
            .pl(pad + 14.)
            .pr(insets.right + 12.)
            .gap(6)
            .bg(design::sidebar_bg(t.is_dark()))
            .items_center()
            .drag_window()
            .children(|ui| {
                if small && self.pane == 0 {
                    self.sidebar_trigger(ui);
                }
                if self.page == Page::Thread {
                    ui.image(logo()).size(17, 17).alt("Aster");
                    let title = self.view.active.as_ref().map_or("新会话", |s| &s.title);
                    ui.text(title)
                        .text_size(15)
                        .font_semibold()
                        .w_fill()
                        .truncate()
                        .tooltip(title);
                    if self.view.active.is_some() && icon(ui, "更多操作", I::ChevronDown) {
                        ui.open_dialog(("session-actions", self.pane));
                    }
                } else {
                    if icon(ui, "返回会话", I::ArrowLeft) {
                        self.back_from_page();
                    }
                    let title = if self.page == Page::Bots {
                        self.bots_heading_title()
                            .unwrap_or_else(|| self.page.caption())
                    } else if self.page == Page::Agents {
                        self.fleet.title()
                    } else if self.page == Page::Studio {
                        match self.studio.destination() {
                            Destination::Workflows => "工作流",
                            Destination::Documents => "产物",
                            Destination::Extensions => "市场",
                            Destination::Automations => "定时任务",
                        }
                    } else {
                        self.page.caption()
                    };
                    ui.text(title)
                        .text_size(15)
                        .font_medium()
                        .w_fill()
                        .truncate();
                    if icon(ui, "刷新", I::Refresh) {
                        if self.page == Page::Agents {
                            self.dispatch(Action::Refresh);
                        } else {
                            self.dispatch(Action::Refresh);
                            self.open(self.page);
                        }
                    }
                }
                self.tools_button(ui);
                if self.page == Page::Thread
                    && !self.split_active
                    && self.pane == 0
                    && ui.window_size().0 >= 1060.
                    && self.view.active.is_some()
                    && icon(ui, "分屏", I::SplitView)
                {
                    self.add_pane(None);
                }
                if self.pane == 0 && !self.split_active {
                    self.dock_toolbar_icons(ui);
                    if self.page == Page::Thread
                        && icon(ui, "会话面板", I::PanelRightCollapsed)
                    {
                        self.toggle_inspector();
                    }
                }
            });
    }

    pub(crate) fn tools_button(&mut self, ui: &mut Ui<'_>) {
        let tools = ui
            .button("工具")
            .small()
            .ghost()
            .icon(I::Layers)
            .icon_only()
            .tooltip("更多工具")
            .response();
        ui.popover(&tools)
            .side(cpui::Side::Bottom)
            .align(cpui::Align::End)
            .w(220)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                self.tools_menu(ui);
            });
    }

    /// The title-bar back control walks the real history; only at the bottom of
    /// the trail does it fall back to the session page.
    fn back_from_page(&mut self) {
        let before = (self.page, self.studio.destination());
        self.travel(false);
        if (self.page, self.studio.destination()) == before {
            self.open(Page::Thread);
        }
    }

    fn open_workspace_tab(&mut self, tab: Tab) {
        self.open_tab(tab);
    }

    fn tools_menu(&mut self, ui: &mut Ui<'_>) {
        let active = self.view.active.is_some();
        let access = if active {
            self.view.access
        } else {
            self.panel_access_for_preview()
        };
        // Window-wide effects and pane creation belong to the main pane; a
        // secondary pane must not reach them through its own menu.
        let primary = self.pane == 0;
        let mut page = None;
        let mut fleet_view = None;
        let mut studio = None;
        let mut browser = false;
        let mut tab = None;
        let mut open_tab = None;
        let mut split = false;
        let mut new_window = false;
        let mut theme = false;
        let mut commands = false;
        if ui.menu_item("工作流").icon(I::Diagram).clicked() {
            studio = Some(Destination::Workflows);
        }
        if ui.menu_item("浏览器").icon(I::Globe).clicked() {
            browser = true;
        }
        if ui.menu_item("手机投屏").icon(I::Smartphone).clicked() {
            page = Some(Page::Phone);
        }
        if ui.menu_item("远程桌面").icon(I::Monitor).clicked() {
            page = Some(Page::Remote);
        }
        ui.menu_separator();
        if access.files || access.git || access.terminal {
            for (item_tab, name, symbol, allowed) in [
                (Tab::Files, "文件", I::Folder, access.files),
                (Tab::Git, "Git", I::GitBranch, access.git),
                (Tab::Terminal, "终端", I::Terminal, access.terminal),
            ] {
                if allowed && ui.menu_item(name).icon(symbol).clicked() {
                    tab = Some(item_tab);
                }
            }
            ui.menu_separator();
        }
        if active {
            for (item_tab, name, symbol) in [
                (Tab::Tasks, "任务面板", I::Layers),
                (Tab::Side, "侧聊", I::MessageSquare),
                (Tab::Artifacts, "本会话产物", I::Files),
            ] {
                if ui.menu_item(name).icon(symbol).clicked() {
                    open_tab = Some(item_tab);
                }
            }
            ui.menu_separator();
        }
        if ui.menu_item("设备与授权").icon(I::Shield).clicked() {
            page = Some(Page::Devices);
        }
        if ui.menu_item("智能体").icon(I::Sparkle).clicked() {
            fleet_view = Some(crate::agents::FleetView::Agents);
        }
        if ui.menu_item("Harness").icon(I::Cpu).clicked() {
            fleet_view = Some(crate::agents::FleetView::Harness);
        }
        ui.menu_separator();
        if active
            && primary
            && !self.split_active
            && ui.menu_item("分屏").icon(I::SplitView).clicked()
        {
            split = true;
        }
        if primary && ui.menu_item("新窗口").icon(I::FloatingWindow).clicked() {
            new_window = true;
        }
        ui.menu_separator();
        if primary
            && ui
                .menu_item(if self.dark {
                    "浅色模式"
                } else {
                    "深色模式"
                })
                .icon(if self.dark { I::Sun } else { I::Moon })
                .clicked()
        {
            theme = true;
        }
        if ui.menu_item("命令面板").icon(I::Keyboard).clicked() {
            commands = true;
        }
        if primary && ui.menu_item("偏好设置").icon(I::Settings).clicked() {
            page = Some(Page::Settings);
        }
        if browser {
            self.open_browser();
        }
        if let Some(destination) = studio {
            self.open_studio(destination);
        }
        if let Some(page) = page {
            self.open(page);
        }
        if let Some(view) = fleet_view {
            self.open_fleet_view(view);
        }
        if let Some(tab) = tab {
            self.open_workspace_tab(tab);
        }
        if let Some(tab) = open_tab {
            self.open_tab(tab);
        }
        if split {
            self.add_pane(None);
        }
        if new_window {
            self.detached = true;
        }
        if theme {
            self.toggle_theme(ui);
        }
        if commands {
            self.command.clear();
            self.command_index = 0;
            ui.open_dialog(("commands", self.pane));
        }
    }

    pub(crate) fn inspector_tools(&mut self, ui: &mut Ui<'_>) {
        if self.browser.side || !self.panel.chat() {
            if self.split_active && icon(ui, "关闭工作区面板", I::PanelRightCollapsed) {
                self.toggle_inspector();
            }
            return;
        }
        let Some(session) = self.view.active.as_ref() else {
            return;
        };
        let access = self.view.access;
        let mut requested = None;
        for (tab, name, symbol, allowed) in [
            (Tab::Files, "文件", I::Folder, access.files),
            (Tab::Git, "Git", I::GitBranch, access.git),
            (Tab::Terminal, "终端", I::Terminal, access.terminal),
        ] {
            if allowed && icon(ui, name, symbol) {
                requested = Some(tab);
            }
        }
        if let Some(tab) = requested
            && let Some(action) = self.panel.activate(tab, &session.id)
        {
            self.dispatch(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Capabilities, WorkspaceAction as Op};
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn pane_app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, rx) = mpsc::channel(12);
        app.actions = actions;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        app.view.active = Some(Session {
            id: "main".into(),
            title: "Main session".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        });
        app.view.sessions = app.view.active.clone().into_iter().collect();
        app.view.access = Capabilities {
            files: true,
            git: true,
            terminal: true,
            ..Default::default()
        };
        (app, rx)
    }

    #[test]
    fn secondary_pane_tools_menu_drops_main_pane_only_items() {
        let (mut app, _) = pane_app();
        app.pane = 1;
        app.page = Page::Overview;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "工具");
        for name in ["新窗口", "分屏", "深色模式", "偏好设置"] {
            assert!(
                window.find(TestRole::MenuItem, name).is_none(),
                "{name} must stay on the main pane"
            );
        }
        for name in ["工作流", "浏览器", "设备与授权", "命令面板"] {
            assert!(window.find(TestRole::MenuItem, name).is_some(), "{name}");
        }
        assert!(!window.app.detached);
        window.click(TestRole::MenuItem, "远程桌面");
        window.frame();
        assert!(window.app.page == Page::Remote);
        assert!(!window.app.detached);
    }

    #[test]
    fn title_bar_back_walks_history_before_falling_back_to_the_session() {
        let (mut app, _) = pane_app();
        app.page = Page::Overview;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.app.open(Page::Remote);
        window.frame();
        assert!(window.app.page == Page::Remote);
        window.click(TestRole::Button, "返回会话");
        window.frame();
        assert!(
            window.app.page == Page::Overview,
            "back returns to the previous page, not to the session"
        );
    }

    #[test]
    fn title_bar_back_falls_back_to_the_session_at_the_bottom_of_history() {
        let (mut app, _) = pane_app();
        app.page = Page::Remote;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "返回会话");
        window.frame();
        assert!(window.app.page == Page::Thread);
    }

    #[test]
    fn tools_menu_hosts_workspace_and_session_actions() {
        let (app, mut rx) = pane_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(TestRole::Button, "分屏").is_some());
        assert!(window.find(TestRole::Button, "会话面板").is_some());
        assert!(window.find(TestRole::Button, "工作流").is_none());

        window.click(TestRole::Button, "工具");
        for name in [
            "工作流",
            "浏览器",
            "手机投屏",
            "远程桌面",
            "文件",
            "Git",
            "终端",
            "任务面板",
            "侧聊",
            "本会话产物",
            "设备与授权",
            "Harness",
            "分屏",
            "新窗口",
            "深色模式",
            "命令面板",
            "偏好设置",
        ] {
            assert!(window.find(TestRole::MenuItem, name).is_some(), "{name}");
        }
        window.click(TestRole::MenuItem, "文件");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Workspace { session, action: Op::List { path } }))
                if session == "main" && path == "."
        ));
        assert!(window.app.panel.tab() == Tab::Files);
        assert!(window.app.page == Page::Thread);

        window.click(TestRole::Button, "工具");
        window.click(TestRole::MenuItem, "终端");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Workspace { session, action: Op::Terminals })) if session == "main"
        ));
        assert!(window.app.panel.tab() == Tab::Terminal);
    }

    #[test]
    fn tools_menu_respects_access() {
        let (mut app, _) = pane_app();
        app.view.access = Capabilities::default();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "工具");
        for name in ["文件", "Git", "终端"] {
            assert!(window.find(TestRole::MenuItem, name).is_none(), "{name}");
        }
        assert!(window.find(TestRole::MenuItem, "任务面板").is_some());
    }

    #[test]
    fn tools_menu_hides_session_items_without_active_session() {
        let (mut app, _) = pane_app();
        app.view.active = None;
        app.view.sessions.clear();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(TestRole::Button, "分屏").is_none());
        // The window-level right sidebar toggle is available on the home screen too,
        // while session-bound menu items stay hidden without an active session.
        assert!(window.find(TestRole::Button, "会话面板").is_some());
        window.click(TestRole::Button, "工具");
        for name in [
            "文件",
            "Git",
            "终端",
            "任务面板",
            "侧聊",
            "本会话产物",
            "分屏",
        ] {
            assert!(window.find(TestRole::MenuItem, name).is_none(), "{name}");
        }
        assert!(window.find(TestRole::MenuItem, "浏览器").is_some());
    }

    #[test]
    fn tools_menu_command_palette_resets_query_and_cursor() {
        let (mut app, _) = pane_app();
        app.command = "stale".into();
        app.command_index = 2;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "工具");
        window.click(TestRole::MenuItem, "命令面板");
        window.frame();
        assert!(window.app.command.is_empty());
        assert_eq!(window.app.command_index, 0);
        assert!(window.find(TestRole::Dialog, "命令面板").is_some());
    }

    #[test]
    fn tools_menu_toggles_theme_and_opens_pages() {
        let (mut app, _) = pane_app();
        app.page = Page::Overview;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "工具");
        window.click(TestRole::MenuItem, "深色模式");
        window.frame();
        assert!(window.app.dark);
        window.click(TestRole::Button, "工具");
        assert!(window.find(TestRole::MenuItem, "浅色模式").is_some());
        window.click(TestRole::MenuItem, "远程桌面");
        window.frame();
        assert!(window.app.page == Page::Remote);
    }
}
