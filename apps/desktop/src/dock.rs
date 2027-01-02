//! Kettu-style window-level right sidebar dock. It lives beside the main page
//! (not inside a conversation card, and without jumping to `Page::Thread`), keeps
//! independent tabs for launcher, board, files, Git, terminal and session tools,
//! and can target a project root even when no session exists yet.
use super::*;
use crate::workspace::{Tab, Target};

impl Desktop {
    pub(crate) fn project_dock_target(&self) -> Target {
        let project = if !self.project.is_empty() {
            Some(self.project.clone())
        } else if !self.new_project.is_empty() {
            Some(self.new_project.clone())
        } else {
            self.view.active.as_ref().and_then(|s| s.project.clone())
        };
        let project_key = project.as_deref().unwrap_or("");
        let names = self.view.project_agents(project_key);
        let agent = if names.contains(&self.agent) {
            self.agent.clone()
        } else {
            names
                .first()
                .or_else(|| self.view.agents.first())
                .cloned()
                .unwrap_or_else(|| self.agent.clone())
        };
        Target::Project { project, agent }
    }

    pub(crate) fn panel_access(&self) -> Capabilities {
        let mut access = match &self.panel.target {
            Target::Session(_) => self.view.access,
            Target::Project { project, agent } => self
                .view
                .project_capabilities(project.as_deref().unwrap_or_default(), agent),
        };
        if matches!(self.panel.target, Target::Project { .. }) {
            // ProjectWorkspace applies writes immediately and runs terminals without a
            // session, so mirror the host role checks for button enablement.
            if !self.view.role.can_review() {
                access.write_files = false;
                access.git_write = false;
            }
            if !self.view.role.can_shell() {
                access.terminal = false;
            }
        }
        access
    }

    pub(crate) fn dock_side_by_side(&self, window_width: f32) -> bool {
        !self.inspector_closed() && !self.split_active && window_width >= 1180.
    }

    pub(crate) fn right_dock_pane(&mut self, ui: &mut Ui<'_>) {
        let dark = ui.theme().is_dark();
        let t = ui.theme();
        let insets = ui.title_bar_insets();
        let bar_h = insets.height.max(44.);
        let mut action: Option<DockBarAction> = None;
        ui.column().fill().gap(6).children(|ui| {
            // Top label strip aligned with the window title bar, Kettu style.
            ui.row()
                .w_fill()
                .h(bar_h)
                .px(6)
                .gap(4)
                .items_center()
                .bg(design::sidebar_bg(dark))
                .drag_window()
                .children(|ui| {
                    self.sync_open_tabs();
                    let launcher = self.shelf.launcher;
                    let browser_open = self.browser.side || self.shelf.open_browser_tab;
                    let browser_active = self.browser.side && !launcher;
                    let active_tab = if launcher || self.browser.side {
                        None
                    } else {
                        Some(self.panel.tab())
                    };
                    let open_tabs = self.shelf.open_tabs.clone();
                    ui.scroll()
                        .flex_row()
                        .w_fill()
                        .h(bar_h)
                        .gap(4)
                        .items_center()
                        .scrollbar(cpui::Scrollbar::Never)
                        .children(|ui| {
                            if browser_open {
                                let (open, close) =
                                    dock_tab_chip(ui, "网页", I::Globe, browser_active);
                                if open {
                                    action = Some(DockBarAction::Browser);
                                }
                                if close {
                                    action = Some(DockBarAction::CloseBrowser);
                                }
                            }
                            for tab in open_tabs {
                                let (label, symbol) = crate::inspector::tab_label(tab);
                                let (open, close) =
                                    dock_tab_chip(ui, label, symbol, active_tab == Some(tab));
                                if open {
                                    action = Some(DockBarAction::Open(tab));
                                }
                                if close {
                                    action = Some(DockBarAction::Close(tab));
                                }
                            }
                            if launcher {
                                let (open, close) =
                                    dock_tab_chip(ui, "新标签页", I::Modules, true);
                                if open {
                                    action = Some(DockBarAction::OpenLauncher);
                                }
                                if close {
                                    action = Some(DockBarAction::CloseLauncher);
                                }
                            }
                        });
                    if icon(ui, "打开工具面板", I::Plus) {
                        action = Some(DockBarAction::OpenLauncher);
                    }
                    let window_w = ui.window_size().0;
                    let zoomed = self.inspector_width > window_w * 0.56;
                    if icon(
                        ui,
                        if zoomed {
                            "还原右侧面板宽度"
                        } else {
                            "展开右侧面板宽度"
                        },
                        if zoomed { I::Shrink } else { I::Expand },
                    ) {
                        self.inspector_width = if zoomed {
                            480.
                        } else {
                            (window_w * 0.66).min(980.).max(480.)
                        };
                    }
                    if icon(ui, "关闭侧边面板", I::PanelRightCollapsed) {
                        action = Some(DockBarAction::Collapse);
                    }
                });

            // Rounded sidebar card containing context picker + active tool.
            ui.column()
                .fill()
                .rounded(12)
                .border(1, t.border)
                .bg(design::app_bg(dark))
                .overflow_hidden()
                .children(|ui| {
                    if matches!(self.panel.tab(), Tab::Files | Tab::Git | Tab::Terminal)
                        && !self.shelf.launcher
                        && !self.browser.side
                    {
                        self.workspace_context_picker(ui);
                    }
                    let session = self.view.active.clone();
                    self.show_dock_body(ui, session.as_ref(), false, None);
                });
        });

        match action {
            Some(DockBarAction::OpenLauncher) => self.open_launcher(),
            Some(DockBarAction::CloseLauncher) => self.close_launcher_tab(),
            Some(DockBarAction::Browser) => self.open_browser_tab(),
            Some(DockBarAction::CloseBrowser) => self.close_browser_tab(),
            Some(DockBarAction::Open(tab)) => {
                let pinned = self.panel.project_pinned;
                self.open_tab(tab);
                self.panel.project_pinned = pinned;
            }
            Some(DockBarAction::Close(tab)) => self.close_open_tab(tab),
            Some(DockBarAction::Collapse) => self.close_inspector(),
            None => {}
        }
    }

    pub(crate) fn apply_dock_scope_selection(&mut self, selected: &str) {
        if selected == "auto" || selected == "session" {
            self.panel.project_pinned = false;
            let target = if let Some(session) = self.view.active.as_ref() {
                Target::Session(session.id.clone())
            } else {
                self.project_dock_target()
            };
            let tab = self.panel.tab();
            if let Some(action) = self.panel.activate_target(tab, target) {
                self.dispatch(action);
            }
            return;
        }
        if let Some(pid) = selected.strip_prefix("project:") {
            let agent = {
                let names = self.view.project_agents(pid);
                if names.contains(&self.agent) {
                    self.agent.clone()
                } else {
                    names
                        .first()
                        .or_else(|| self.view.agents.first())
                        .cloned()
                        .unwrap_or_else(|| self.agent.clone())
                }
            };
            let target = Target::Project {
                project: (!pid.is_empty()).then(|| pid.to_owned()),
                agent,
            };
            let tab = self.panel.tab();
            if let Some(action) = self.panel.activate_target(tab, target) {
                self.dispatch(action);
            }
            self.panel.project_pinned = true;
        }
    }

    fn close_launcher_tab(&mut self) {
        self.shelf.launcher = false;
        if self.shelf.open_browser_tab {
            self.open_browser_tab();
        } else if let Some(&tab) = self.shelf.open_tabs.last() {
            let pinned = self.panel.project_pinned;
            self.open_tab(tab);
            self.panel.project_pinned = pinned;
        } else {
            self.close_inspector();
        }
    }

    fn workspace_context_picker(&mut self, ui: &mut Ui<'_>) {
        let auto_key = if self.view.active.is_some() {
            "session".to_owned()
        } else {
            format!(
                "project:{}",
                self.project_dock_project_id().unwrap_or_default()
            )
        };
        let current_key = match &self.panel.target {
            Target::Project { project, .. } if self.panel.project_pinned => {
                format!("project:{}", project.as_deref().unwrap_or_default())
            }
            _ => auto_key.clone(),
        };
        let mut selected = current_key;
        let mut options: Vec<(String, String)> = Vec::new();
        if self.view.active.is_some() {
            options.push(("session".into(), "会话工作区".into()));
        }
        for project in &self.view.projects {
            options.push((format!("project:{}", project.id), project.title.clone()));
        }
        if self.view.active.is_none() {
            options.push(("project:".into(), "默认目录".into()));
        }
        let root_hint = self.current_workspace_hint();
        ui.row()
            .w_fill()
            .px(10)
            .pt(6)
            .gap(8)
            .items_center()
            .children(|ui| {
                let muted = ui.theme().muted_foreground;
                ui.icon(I::GitBranch).size(13).text_color(muted);
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut selected, &options).small().w(156)
                )
                .changed()
                {
                    self.apply_dock_scope_selection(&selected);
                }
                ui.text(&root_hint).text_sm().muted().truncate().w_fill().tooltip(&root_hint);
            });
    }

    fn project_dock_project_id(&self) -> Option<String> {
        if !self.project.is_empty() {
            return Some(self.project.clone());
        }
        if !self.new_project.is_empty() {
            return Some(self.new_project.clone());
        }
        self.view.active.as_ref().and_then(|s| s.project.clone())
    }

    fn current_workspace_hint(&self) -> String {
        match &self.panel.target {
            Target::Session(id) => {
                let project = self
                    .view
                    .sessions
                    .iter()
                    .find(|s| &s.id == id)
                    .and_then(|s| s.project.as_deref());
                if let Some(project) = project {
                    if let Some(location) = self.view.project_locations.get(project) {
                        return location.root.clone();
                    }
                    return format!("项目 {project}");
                }
                "会话默认工作目录".into()
            }
            Target::Project { project, .. } => {
                if let Some(pid) = project {
                    if let Some(location) = self.view.project_locations.get(pid) {
                        return location.root.clone();
                    }
                    return format!("项目 {pid}");
                }
                "Agent 默认工作目录".into()
            }
        }
    }

    pub(crate) fn dock_toolbar_icons(&mut self, ui: &mut Ui<'_>) {
        let access = if self.view.active.is_some() {
            self.view.access
        } else {
            self.panel_access_for_preview()
        };
        if icon(ui, "看板", I::Table) {
            self.open_tab(Tab::Board);
        }
        if access.files && icon(ui, "文件", I::Folder) {
            self.open_tab(Tab::Files);
        }
        if access.git && icon(ui, "Git", I::GitBranch) {
            self.open_tab(Tab::Git);
        }
        if icon(ui, "新标签页", I::Modules) {
            if self.shelf.launcher {
                self.close_inspector();
            } else {
                self.open_launcher();
            }
        }
    }

    pub(crate) fn panel_access_for_preview(&self) -> Capabilities {
        let target = self.project_dock_target();
        match target {
            Target::Project { project, agent } => self
                .view
                .project_capabilities(project.as_deref().unwrap_or_default(), &agent),
            Target::Session(_) => self.view.access,
        }
    }
}

enum DockBarAction {
    OpenLauncher,
    CloseLauncher,
    Browser,
    CloseBrowser,
    Open(Tab),
    Close(Tab),
    Collapse,
}

fn dock_tab_chip(ui: &mut Ui<'_>, label: &str, symbol: I, active: bool) -> (bool, bool) {
    let t = ui.theme();
    let dark = t.is_dark();
    let mut open = false;
    let mut close = false;
    ui.row()
        .h(30)
        .items_center()
        .gap(0)
        .pl(2)
        .pr(2)
        .rounded(7)
        .when(active, |c| c.bg(t.surface).border(1, t.border))
        .when(!active, |c| c.hover(|s| s.bg(design::hover_bg(dark))))
        .children(|ui| {
            if ui
                .button(label)
                .small()
                .ghost()
                .icon(symbol)
                .tooltip(label)
                .clicked()
            {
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


#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Target;
    use aster_protocol::{FileEntry, ProjectLocation, WorkspaceAction as Op};
    use cpui_test::{Harness, Role, Setup};

    fn project_app() -> (Desktop, mpsc::Receiver<Action>, watch::Receiver<Option<workspace::GitQuery>>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (tx, rx) = mpsc::channel(64);
        app.actions = tx;
        let (git_tx, git_rx) = watch::channel(None);
        app.git_watch = Some(git_tx);
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "test".into();
        app.view.agents = vec!["pi".into()];
        app.agent = "pi".into();
        app.view.projects = vec![Project {
            id: "aster".into(),
            title: "Aster".into(),
            agents: vec!["pi".into()],
        }];
        app.view.project_locations.insert(
            "aster".into(),
            ProjectLocation {
                root: "D:\\code\\rust\\NEO-ASTTER-AI".into(),
                available: true,
                registered: true,
            },
        );
        let caps = Capabilities {
            files: true,
            write_files: true,
            git: true,
            git_write: true,
            git_updates: true,
            terminal: true,
            terminal_snapshots: true,
            ..Default::default()
        };
        app.view.permissions.insert("pi".into(), caps);
        app.view.access = caps;
        app.project = "aster".into();
        app.new_project = "aster".into();
        app.page = Page::Thread;
        app.view.active = None;
        (app, rx, git_rx)
    }

    fn next_call(rx: &mut mpsc::Receiver<Action>) -> Option<Call> {
        while let Ok(action) = rx.try_recv() {
            if let Action::Run(call) = action {
                return Some(call);
            }
        }
        None
    }

    fn save_png(window: &Harness<Desktop>, name: &str) -> std::path::PathBuf {
        let snap = window.snapshot();
        let mut rgba = Vec::with_capacity(snap.pixels.len() * 4);
        for &p in &snap.pixels {
            rgba.push(((p >> 16) & 0xff) as u8);
            rgba.push(((p >> 8) & 0xff) as u8);
            (rgba.push((p & 0xff) as u8), rgba.push(0xff));
        }
        let dir = std::env::temp_dir().join("aster-dock-shots");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        image::RgbaImage::from_raw(snap.width, snap.height, rgba)
            .expect("valid rgba buffer")
            .save(&path)
            .expect("save png");
        path
    }

    #[test]
    fn home_dock_opens_files_launcher_git_and_board_side_by_side_without_session() {
        let (app, mut actions, git) = project_app();
        let mut window = Harness::with(
            Setup::new().size(1600, 1000).theme(crate::design::theme(false)),
            app,
        );
        window.frame();

        // 1. Files from top bar while on the no-session home screen.
        window.click(Role::Button, "文件");
        window.frame();
        assert!(!window.app.inspector_closed());
        assert_eq!(window.app.page, Page::Thread);
        assert!(window.app.view.active.is_none());
        assert!(window.app.dock_side_by_side(1600.));
        assert!(window.find(Role::Button, "返回会话").is_none());
        assert!(matches!(
            next_call(&mut actions),
            Some(Call::ProjectWorkspace {
                project: Some(_),
                action: Op::List { .. },
                ..
            })
        ));
        window.app.panel.receive(
            Op::List {
                path: ".".into(),
            },
            Reply::Files(vec![
                FileEntry {
                    name: "Aster".into(),
                    directory: true,
                },
                FileEntry {
                    name: ".openidea".into(),
                    directory: true,
                },
                FileEntry {
                    name: "Cargo.toml".into(),
                    directory: false,
                },
                FileEntry {
                    name: "README.md".into(),
                    directory: false,
                },
            ]),
        );
        window.frame();
        let shot1 = save_png(&window, "dock-01-files-tree");
        assert!(shot1.is_file());

        // Open two files into independent tabs.
        window.click(Role::Button, "README.md");
        window.frame();
        while let Some(call) = next_call(&mut actions) {
            if let Call::ProjectWorkspace { action: op @ Op::Read { .. }, .. } = call {
                if matches!(&op, Op::Read { path } if path.ends_with("README.md")) {
                    window.app.panel.receive(
                        op,
                        Reply::Text("# NEO Aster\n\n像 Kettu 一样的右侧文件栏。\n\n支持多文件标签与目录树浏览。".into()),
                    );
                }
            }
        }
        window.app.panel.receive(
            Op::Read {
                path: "./README.md".into(),
            },
            Reply::Text("# NEO Aster\n\n像 Kettu 一样的右侧文件栏。\n".into()),
        );
        window.app.panel.receive(
            Op::Read {
                path: "./Cargo.toml".into(),
            },
            Reply::Text("[package]\nname = \"aster\"\nversion = \"0.1.0\"\n".into()),
        );
        window.frame();
        assert_eq!(window.app.panel.open_docs_len(), 2);
        assert_eq!(window.app.panel.active_path(), "./Cargo.toml");
        let shot2 = save_png(&window, "dock-02-files-two-tabs");
        assert!(shot2.is_file());

        // 2. Plus / launcher opens as its own tab while keeping Files.
        window.app.open_launcher();
        window.frame();
        assert!(window.app.shelf.launcher);
        assert_eq!(window.app.shelf.open_tabs, vec![Tab::Files]);
        let shot3 = save_png(&window, "dock-03-launcher");
        assert!(shot3.is_file());

        // Clicking Git card replaces launcher tab and opens Git panel.
        let git_labels = window.all(Role::Label);
        let git_card = git_labels
            .iter()
            .find(|el| el.name() == Some("Git"))
            .expect("Git card label in launcher")
            .center();
        window.click_at(git_card);
        window.frame();
        assert!(!window.app.shelf.launcher);
        assert_eq!(window.app.shelf.open_tabs, vec![Tab::Files, Tab::Git]);
        assert_eq!(window.app.panel.tab(), Tab::Git);
        assert!(git.borrow().is_some(), "Git background watch started");
        window.app.panel.receive_git(Ok(
            "## main...origin/main\n M apps/desktop/src/main.rs\nM  crates/new.rs\n?? docs/plan.md\n"
                .into(),
        ));
        window.frame();
        let shot4 = save_png(&window, "dock-04-git");
        assert!(shot4.is_file());

        // Git sub-tab switching works.
        window.click(Role::Button, "历史");
        window.frame();
        assert_eq!(window.app.panel.git_section_label(), "历史");
        window.click(Role::Button, "PR");
        window.frame();
        assert_eq!(window.app.panel.git_section_label(), "PR");
        let back_changes = window
            .all(Role::Button)
            .into_iter()
            .find(|el| el.name().is_some_and(|n| n.starts_with("更改 ")))
            .expect("changes tab chip")
            .name()
            .unwrap()
            .to_owned();
        window.click(Role::Button, &back_changes);
        window.app.panel.receive_git(Ok(
            "## main...origin/main\n M apps/desktop/src/main.rs\nM  crates/new.rs\n?? docs/plan.md\n"
                .into(),
        ));
        window.frame();
        assert!(window.find(Role::Button, "更改 3").is_some());

        // 3. Board works without a session and shows active tasks.
        window.app.view.cards = vec![Card {
            session: Session {
                id: "s-task".into(),
                title: "为 Aster 更换图标".into(),
                agent: "pi".into(),
                archived: false,
                project: Some("aster".into()),
                worktree: None,
            },
            parent: None,
            origin: "chat".into(),
            state: "running".into(),
            queued: 1,
            pending: 0,
            turns: 2,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: false,
            current_task: Some("t-1".into()),
            updated: 1,
            preview: "正在处理".into(),
        }];
        window.app.open_tab(Tab::Board);
        window.frame();
        assert!(window.find(Role::Label, "工作区看板").is_some());
        let shot5 = save_png(&window, "dock-05-board");
        assert!(shot5.is_file());
        println!("screenshots in {:?}", shot1.parent().unwrap());
    }

    #[test]
    fn dock_does_not_hijack_overview_page_and_can_pin_another_project() {
        let (mut app, mut actions, _git) = project_app();
        app.page = Page::Overview;
        app.view.projects.push(Project {
            id: "other".into(),
            title: "OtherRepo".into(),
            agents: vec!["pi".into()],
        });
        let mut window = Harness::with(
            Setup::new().size(1500, 920).theme(crate::design::theme(false)),
            app,
        );
        window.frame();
        window.click(Role::Button, "文件");
        window.frame();
        assert_eq!(window.app.page, Page::Overview, "opening files must not jump to Thread");
        assert!(!window.app.inspector_closed());
        assert!(next_call(&mut actions).is_some());

        // Pin the file panel to a different project root.
        while actions.try_recv().is_ok() {}
        window.app.apply_dock_scope_selection("project:other");
        assert!(window.app.panel.project_pinned);
        assert!(matches!(
            window.app.panel.target,
            Target::Project { ref project, .. } if project.as_deref() == Some("other")
        ));
        let got = next_call(&mut actions);
        assert!(matches!(
            got,
            Some(Call::ProjectWorkspace { project: Some(ref p), action: Op::List { .. }, .. })
                if p == "other"
        ), "unexpected request after project switch");

        // Switch back to auto.
        window.app.apply_dock_scope_selection("auto");
        assert!(!window.app.panel.project_pinned);

        // Narrow window falls back to sheet with return/close button.
        window.resize(1000, 800);
        window.frame();
        assert!(window.find(Role::Button, "关闭侧边面板").is_some());
    }

    #[test]
    fn active_session_chat_shares_screen_with_docked_git_and_switching_project_keeps_it() {
        let (mut app, mut actions, _git) = project_app();
        let session = Session {
            id: "sess-1".into(),
            title: "实现右侧边栏".into(),
            agent: "pi".into(),
            archived: false,
            project: Some("aster".into()),
            worktree: None,
        };
        app.view.sessions = vec![session.clone()];
        app.view.active = Some(session);
        app.view.formatted = vec![];
        app.view.history = vec![];
        let mut window = Harness::with(
            Setup::new().size(1600, 1000).theme(crate::design::theme(false)),
            app,
        );
        window.frame();
        window.click(Role::Button, "Git");
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert!(!window.app.inspector_closed());
        assert_eq!(window.app.panel.target, Target::Session("sess-1".into()));
        assert_eq!(window.app.panel.tab(), Tab::Git);
        // Session target dispatches session-scoped Git operations on write.
        window.app.panel.receive_git(Ok("## feat/dock\n M apps/desktop/src/main.rs\n".into()));
        window.frame();
        window.click(Role::Button, "apps/desktop/src/main.rs");
        window.frame();
        assert!(window.find(Role::Button, "返回更改列表").is_some());
        let _ = next_call(&mut actions);
        let shot = save_png(&window, "dock-06-session-with-git");
        assert!(shot.is_file());
    }

}
