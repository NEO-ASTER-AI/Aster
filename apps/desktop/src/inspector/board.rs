use super::*;
use aster_protocol::Card;

enum BoardIntent {
    Chat,
    Refresh,
    Open(Tab),
    Select(String),
    Stop {
        session: String,
        task: String,
        title: String,
    },
    Reveal(String),
}

struct ActiveCard {
    session: String,
    title: String,
    state: String,
    queued: i64,
    pending: i64,
    questions: i64,
    paused: bool,
    running_task: Option<String>,
}

struct RecentTurn {
    index: usize,
    id: String,
    state: String,
    prompt: String,
    summary: String,
}

fn is_active_card(card: &Card) -> bool {
    !card.session.archived
        && (matches!(
            card.state.as_str(),
            "running" | "queued" | "cancelling" | "paused"
        ) || card.queued > 0
            || card.pending > 0
            || card.questions > 0
            || card.active_workflows > 0)
}

fn prompt_summary(prompt: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.is_empty() {
        return "（空提示）".into();
    }
    let count = line.chars().count();
    let mut summary: String = line.chars().take(28).collect();
    if count > 28 {
        summary.push('…');
    }
    summary
}

fn board_section(
    ui: &mut Ui<'_>,
    key: &'static str,
    title: &str,
    count: Option<usize>,
    collapsed: &mut std::collections::BTreeSet<&'static str>,
    body: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    let closed = collapsed.contains(key);
    let mut toggle = false;
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(10)
        .p(10)
        .gap(6)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text(title).text_size(13.5).font_semibold();
                if let Some(count) = count {
                    badge(ui, &count.to_string(), t.accent);
                }
                ui.spacer();
                if ui
                    .button(if closed {
                        format!("展开{title}")
                    } else {
                        format!("折叠{title}")
                    })
                    .small()
                    .ghost()
                    .icon(if closed {
                        I::ChevronRight
                    } else {
                        I::ChevronDown
                    })
                    .icon_only()
                    .tooltip(if closed { "展开分组" } else { "折叠分组" })
                    .clicked()
                {
                    toggle = true;
                }
            });
            let now_closed = if toggle {
                if closed {
                    collapsed.remove(key);
                    false
                } else {
                    collapsed.insert(key);
                    true
                }
            } else {
                closed
            };
            if !now_closed {
                body(ui);
            }
        });
}

impl Desktop {
    pub(super) fn inspector_board(&mut self, ui: &mut Ui<'_>, session: Option<&Session>) {
        let t = ui.theme();
        let can_manage =
            self.view.role.can_run() && session.is_none_or(|s| !s.archived) && !self.offline;
        let access = self.panel_access();
        let current_state = session.and_then(|session| {
            self.view
                .cards
                .iter()
                .find(|card| card.session.id == session.id)
                .map(|card| card.state.clone())
        });
        let project_filter = session
            .and_then(|s| s.project.clone())
            .or_else(|| (!self.project.is_empty()).then(|| self.project.clone()));
        let active: Vec<ActiveCard> = self
            .view
            .cards
            .iter()
            .filter(|card| is_active_card(card))
            .filter(|card| {
                project_filter
                    .as_ref()
                    .is_none_or(|pid| card.session.project.as_ref() == Some(pid))
            })
            .map(|card| ActiveCard {
                session: card.session.id.clone(),
                title: card.session.title.clone(),
                state: card.state.clone(),
                queued: card.queued,
                pending: card.pending,
                questions: card.questions,
                paused: card.paused,
                running_task: card.current_task.clone(),
            })
            .collect();
        let active_count = active.len();
        let recent: Vec<RecentTurn> = self
            .view
            .history
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                matches!(
                    task.state.as_str(),
                    "completed" | "failed" | "interrupted" | "cancelled"
                )
            })
            .rev()
            .take(6)
            .map(|(index, task)| RecentTurn {
                index: index + 1,
                id: task.id.clone(),
                state: task.state.clone(),
                prompt: task.prompt.clone(),
                summary: prompt_summary(&task.prompt),
            })
            .collect();
        let recent_count = recent.len();
        let artifact_count = self.shelf.artifacts.as_ref().map(Vec::len);
        let title = session.map(|s| s.title.clone());
        let agent = session.map(|s| s.agent.clone());
        let project = session
            .and_then(|s| s.project.clone())
            .or_else(|| project_filter.clone());
        let worktree = session.and_then(|s| s.worktree.clone());
        let archived = session.is_some_and(|s| s.archived);
        let summary = match (&project, &worktree) {
            (Some(project), Some(worktree)) => format!("项目 {project} · 工作树 {worktree}"),
            (Some(project), None) => format!("项目 {project}"),
            (None, Some(worktree)) => format!("工作树 {worktree}"),
            (None, None) => "当前项目默认工作区".into(),
        };
        let project_title = project
            .as_deref()
            .and_then(|pid| self.view.project(pid).map(|p| p.title.as_str()))
            .unwrap_or_else(|| project.as_deref().unwrap_or("全部项目"))
            .to_owned();
        let recent_sessions: Vec<(String, String)> = session
            .is_none()
            .then(|| {
                self.view
                    .sessions
                    .iter()
                    .filter(|s| !s.archived)
                    .filter(|s| {
                        project_filter
                            .as_ref()
                            .is_none_or(|pid| s.project.as_ref() == Some(pid))
                    })
                    .take(5)
                    .map(|s| (s.id.clone(), s.title.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut intents = Vec::new();

        ui.scroll().fill().p(8).gap(10).children(|ui| {
            if let (Some(_), Some(title), Some(agent)) =
                (session, title.as_ref(), agent.as_ref())
            {
                board_section(
                    ui,
                    "current",
                    "当前会话",
                    None,
                    &mut self.shelf.board_collapsed,
                    |ui| {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            ui.text(title)
                                .text_size(14.)
                                .font_semibold()
                                .w_fill()
                                .truncate()
                                .tooltip(title);
                            if archived {
                                badge(ui, "已归档", t.warning);
                            }
                            if let Some(state_value) = &current_state {
                                state(ui, state_value);
                            }
                        });
                        ui.text(format!("Agent · {agent}")).text_sm().muted().w_fill();
                        ui.text(&summary).text_sm().w_fill();
                        ui.row().w_fill().gap(6).children(|ui| {
                            if ui
                                .button("回到对话")
                                .small()
                                .outline()
                                .icon(I::MessageSquare)
                                .clicked()
                            {
                                intents.push(BoardIntent::Chat);
                            }
                            if ui.button("刷新").small().outline().icon(I::Refresh).clicked() {
                                intents.push(BoardIntent::Refresh);
                            }
                        });
                    },
                );
            } else {
                board_section(
                    ui,
                    "workspace-overview",
                    "工作区看板",
                    Some(active_count),
                    &mut self.shelf.board_collapsed,
                    |ui| {
                        ui.text(format!(
                            "当前项目：{project_title}"
                        ))
                        .text_sm()
                        .font_semibold()
                        .w_fill();
                        ui.text(format!("进行中的任务 {active_count} 项")).text_sm().muted().w_fill();
                    },
                );
            }
            board_section(
                ui,
                "active",
                "进行中",
                Some(active_count),
                &mut self.shelf.board_collapsed,
                |ui| {
                    if active.is_empty() {
                        ui.text("当前没有进行中的任务").text_sm().muted().w_fill();
                    } else {
                        for card in &active {
                            ui.column()
                                .w_fill()
                                .bg(t.muted)
                                .rounded(8)
                                .p(8)
                                .gap(4)
                                .children(|ui| {
                                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                                        let name = if card.title.is_empty() {
                                            &card.session
                                        } else {
                                            &card.title
                                        };
                                        if ui
                                            .button(name)
                                            .ghost()
                                            .small()
                                            .tooltip(name)
                                            .clicked()
                                        {
                                            intents.push(BoardIntent::Select(card.session.clone()));
                                        }
                                        ui.spacer();
                                        state(ui, &card.state);
                                    });
                                    let mut meta = Vec::new();
                                    if card.queued > 0 {
                                        meta.push(format!("{} 项排队", card.queued));
                                    }
                                    if card.pending > 0 {
                                        meta.push(format!("{} 项待确认", card.pending));
                                    }
                                    if card.questions > 0 {
                                        meta.push(format!("{} 个提问", card.questions));
                                    }
                                    if card.paused {
                                        meta.push("队列已暂停".into());
                                    }
                                    if !meta.is_empty() {
                                        ui.text(meta.join(" · ")).text_sm().muted().w_fill();
                                    }
                                    if can_manage
                                        && card.state == "running"
                                        && let Some(task) = &card.running_task
                                        && ui.button("停止").small().ghost().icon(I::Stop).clicked()
                                    {
                                        intents.push(BoardIntent::Stop {
                                            session: card.session.clone(),
                                            task: task.clone(),
                                            title: if card.title.is_empty() {
                                                card.session.clone()
                                            } else {
                                                card.title.clone()
                                            },
                                        });
                                    }
                                });
                        }
                    }
                    ui.row().w_fill().gap(6).children(|ui| {
                        if ui
                            .button("查看全部任务")
                            .small()
                            .outline()
                            .icon(I::Layers)
                            .clicked()
                        {
                            intents.push(BoardIntent::Open(Tab::Tasks));
                        }
                    });
                },
            );
            board_section(
                ui,
                "workspace",
                "工作区与 Git",
                None,
                &mut self.shelf.board_collapsed,
                |ui| {
                    ui.text(format!("项目：{project_title}")).text_sm().w_fill();
                    if session.is_some() {
                        ui.text(format!(
                            "工作树：{}",
                            worktree.as_deref().unwrap_or("主工作区")
                        ))
                        .text_sm()
                        .w_fill();
                        ui.text(format!(
                            "会话状态：{}",
                            if archived { "已归档" } else { "活跃" }
                        ))
                        .text_sm()
                        .muted()
                        .w_fill();
                    }
                    ui.row().w_fill().gap(6).children(|ui| {
                        if ui
                            .button("打开 Git 面板")
                            .small()
                            .outline()
                            .icon(I::GitBranch)
                            .disabled(!access.git)
                            .clicked()
                        {
                            intents.push(BoardIntent::Open(Tab::Git));
                        }
                        if ui
                            .button("打开文件")
                            .small()
                            .outline()
                            .icon(I::Folder)
                            .disabled(!access.files)
                            .clicked()
                        {
                            intents.push(BoardIntent::Open(Tab::Files));
                        }
                    });
                    let terminal = ui
                        .button("打开终端")
                        .small()
                        .outline()
                        .icon(I::Terminal)
                        .disabled(!access.terminal);
                    let terminal = if access.terminal {
                        terminal
                    } else {
                        terminal.tooltip("当前主机未开放终端权限。")
                    };
                    if terminal.clicked() {
                        intents.push(BoardIntent::Open(Tab::Terminal));
                    }
                },
            );
            if session.is_some() {
                board_section(
                    ui,
                    "artifacts",
                    "产物",
                    artifact_count,
                    &mut self.shelf.board_collapsed,
                    |ui| {
                        if let Some(count) = artifact_count {
                            ui.text(format!("本会话已有 {count} 个产物。")).text_sm().w_fill();
                        } else {
                            ui.text("尚未加载会话产物，打开产物面板查看。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                        if ui
                            .button("打开产物")
                            .small()
                            .outline()
                            .icon(I::Files)
                            .clicked()
                        {
                            intents.push(BoardIntent::Open(Tab::Artifacts));
                        }
                    },
                );
                board_section(
                    ui,
                    "recent",
                    "最近动态",
                    Some(recent_count),
                    &mut self.shelf.board_collapsed,
                    |ui| {
                        if recent.is_empty() {
                            ui.text("还没有已结束的轮次。").text_sm().muted().w_fill();
                        } else {
                            for turn in &recent {
                                ui.row().w_fill().items_center().gap(6).children(|ui| {
                                    label(ui, &format!("第 {} 轮", turn.index));
                                    state(ui, &turn.state);
                                    if ui
                                        .button(&turn.summary)
                                        .ghost()
                                        .small()
                                        .tooltip(&turn.prompt)
                                        .clicked()
                                    {
                                        intents.push(BoardIntent::Reveal(turn.id.clone()));
                                    }
                                });
                            }
                        }
                    },
                );
            } else {
                board_section(
                    ui,
                    "project-sessions",
                    "最近会话",
                    Some(recent_sessions.len()),
                    &mut self.shelf.board_collapsed,
                    |ui| {
                        if recent_sessions.is_empty() {
                            ui.text("该项目还没有会话，发送首条消息即可开始。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        } else {
                            for (id, title) in &recent_sessions {
                                if ui
                                    .button(title)
                                    .ghost()
                                    .small()
                                    .icon(I::MessageSquare)
                                    .tooltip(title)
                                    .clicked()
                                {
                                    intents.push(BoardIntent::Select(id.clone()));
                                }
                            }
                        }
                    },
                );
            }
        });

        for intent in intents {
            match intent {
                BoardIntent::Chat => self.open_tab(Tab::Chat),
                BoardIntent::Refresh => {
                    let _ = self.actions.try_send(Action::Refresh);
                }
                BoardIntent::Open(tab) => self.open_tab(tab),
                BoardIntent::Select(id) => self.select(id),
                BoardIntent::Stop {
                    session,
                    task,
                    title,
                } => {
                    self.board.confirm_stop(session, task, title);
                }
                BoardIntent::Reveal(task) => {
                    if let Some(session) = session {
                        self.panel.activate_chat();
                        self.reveal_turn = Some((session.id.clone(), task));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::Action;
    use aster_host::Host;
    use aster_protocol::{Capabilities, Role, Session, Task};
    use cpui_test::{Harness, Role as TestRole, Setup};
    use tokio::sync::mpsc;

    use crate::inspector::launcher::LauncherCard;

    fn session() -> Session {
        Session {
            id: "main".into(),
            title: "Main session".into(),
            agent: "cli".into(),
            archived: false,
            project: Some("demo".into()),
            worktree: Some("main-tree".into()),
        }
    }

    fn card(session: Session, state: &str, current_task: Option<&str>) -> Card {
        Card {
            session,
            parent: None,
            origin: "user".into(),
            state: state.into(),
            queued: 0,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: matches!(state, "idle" | "completed" | "failed" | "cancelled"),
            current_task: current_task.map(str::to_owned),
            updated: 0,
            preview: "preview".into(),
        }
    }

    fn task(id: &str, prompt: &str, state: &str) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: Vec::new(),
            questions: Vec::new(),
            progress: Default::default(),
            session: "main".into(),
            prompt: prompt.into(),
            output: String::new(),
            state: state.into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: Vec::new(),
            memories: Vec::new(),
        }
    }

    fn board_app(
        role: Role,
        cards: Vec<Card>,
        history: Vec<Task>,
    ) -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(32);
        app.actions = sender;
        app.view.role = role;
        app.view.version = "test".into();
        app.view.access = Capabilities {
            files: true,
            write_files: true,
            git: true,
            terminal: true,
            ..Default::default()
        };
        let active = session();
        app.view.active = Some(active.clone());
        app.view.sessions = vec![active];
        app.view.cards = cards;
        app.view.history = history;
        (app, receiver)
    }

    struct BoardPanel {
        app: Desktop,
        session: Session,
    }

    impl cpui::App for BoardPanel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.app.dark {
                ui.set_theme(crate::design::theme(true));
            }
            if self.app.panel.chat() && !self.app.browser.side {
                ui.text("对话");
                return;
            }
            self.app.show_right_inspector(ui, &self.session);
            self.app.board_dialogs(ui);
        }
    }

    fn board_window(app: Desktop) -> Harness<BoardPanel> {
        let session = app.view.active.clone().unwrap();
        Harness::with(Setup::new().size(480, 1000), BoardPanel { app, session })
    }

    #[test]
    fn launcher_appends_board_and_requests_with_unique_backgrounds() {
        assert_eq!(LauncherCard::ALL.len(), 10);
        assert_eq!(LauncherCard::ALL[0], LauncherCard::Terminal);
        assert_eq!(LauncherCard::ALL[7], LauncherCard::Device);
        assert_eq!(LauncherCard::ALL[8], LauncherCard::Board);
        assert_eq!(LauncherCard::ALL[8].title(), "看板");
        assert_eq!(LauncherCard::ALL[9], LauncherCard::Requests);
        assert_eq!(LauncherCard::ALL[9].title(), "请求");
        assert_eq!(
            LauncherCard::Terminal.background(false),
            cpui::Color::hex(0xf2f0fb)
        );
        assert_eq!(
            LauncherCard::Terminal.background(true),
            cpui::Color::hex(0x252232)
        );
        let mut dark = Vec::new();
        for card in LauncherCard::ALL {
            let light = card.background(false);
            assert!(
                !dark.contains(&light),
                "duplicate light background for {}",
                card.title()
            );
            let night = card.background(true);
            assert!(
                !dark.contains(&night),
                "duplicate dark background for {}",
                card.title()
            );
            dark.push(light);
            dark.push(night);
        }
    }

    #[test]
    fn board_card_opens_board_tab_in_launcher() {
        let (mut app, _actions) = board_app(Role::Operator, Vec::new(), Vec::new());
        app.open_launcher();
        app.activate_launcher_card(LauncherCard::Board);
        assert!(!app.shelf.launcher);
        assert_eq!(app.panel.tab(), Tab::Board);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Board]);
        assert_eq!(app.shelf.tab, Some(Tab::Board));
        let mut window = board_window(app);
        window.frame();
        assert!(window.find(TestRole::Button, "看板").is_some());
        assert!(window.find(TestRole::Label, "当前会话").is_some());
    }

    #[test]
    fn board_tab_is_kept_across_permission_cleanup() {
        let (mut app, _actions) = board_app(Role::Viewer, Vec::new(), Vec::new());
        app.open_tab(Tab::Board);
        app.view.access = Capabilities::default();
        app.sync_open_tabs();
        assert_eq!(app.shelf.open_tabs, vec![Tab::Board]);
        assert_eq!(app.panel.tab(), Tab::Board);
        assert_eq!(app.shelf.tab, Some(Tab::Board));
    }

    #[test]
    fn board_renders_sections_from_real_board_and_history_data() {
        let active = session();
        let other = Session {
            id: "side".into(),
            title: "Review session".into(),
            ..session()
        };
        let running = card(active.clone(), "running", Some("task-current"));
        let mut waiting = card(other, "queued", None);
        waiting.queued = 2;
        let cards = vec![running, waiting];
        let history = vec![
            task("t1", "first finished turn prompt", "completed"),
            task("t2", "still running turn", "running"),
            task(
                "t3",
                "failed turn with a much longer prompt summary beyond limit",
                "failed",
            ),
        ];
        let (mut app, _actions) = board_app(Role::Operator, cards, history);
        app.open_tab(Tab::Board);
        let mut window = board_window(app);
        window.frame();
        for title in ["当前会话", "进行中", "工作区与 Git", "产物", "最近动态"] {
            assert!(
                window.find(TestRole::Label, title).is_some(),
                "missing section {title}"
            );
        }
        assert!(window.find(TestRole::Button, "Main session").is_some());
        assert!(window.find(TestRole::Button, "Review session").is_some());
        assert!(
            window
                .find(TestRole::Label, "尚未加载会话产物，打开产物面板查看。")
                .is_some()
        );
        assert!(window.find(TestRole::Button, "打开 Git 面板").is_some());
        assert!(window.find(TestRole::Button, "打开文件").is_some());
        assert!(window.find(TestRole::Button, "打开终端").is_some());
        assert!(window.find(TestRole::Button, "打开产物").is_some());
        assert!(window.find(TestRole::Button, "查看全部任务").is_some());
        assert!(window.find(TestRole::Button, "回到对话").is_some());
        assert!(window.find(TestRole::Button, "刷新").is_some());
        assert!(window.find(TestRole::Label, "项目：demo").is_some());
        assert!(window.find(TestRole::Label, "工作树：main-tree").is_some());
        // Running turn is excluded from finished history, so only t1/t3 show.
        let expected = prompt_summary("failed turn with a much longer prompt summary beyond limit");
        assert!(window.find(TestRole::Button, &expected).is_some());
        assert!(
            window
                .find(TestRole::Button, "still running turn")
                .is_none()
        );
    }

    #[test]
    fn board_section_collapse_persists_within_session_and_resets_on_switch() {
        let active = session();
        let cards = vec![card(active.clone(), "running", Some("task-current"))];
        let (mut app, _actions) = board_app(Role::Operator, cards, Vec::new());
        app.open_tab(Tab::Board);
        let mut window = board_window(app);
        window.frame();
        assert!(window.find(TestRole::Button, "回到对话").is_some());
        window.click(TestRole::Button, "折叠当前会话");
        assert!(
            window.find(TestRole::Button, "回到对话").is_none(),
            "collapsed section body is hidden"
        );
        assert!(window.app.app.shelf.board_collapsed.contains("current"));
        window.frame();
        assert!(
            window.find(TestRole::Button, "回到对话").is_none(),
            "collapsed state persists across same-session frames"
        );
        window.click(TestRole::Button, "展开当前会话");
        assert!(window.find(TestRole::Button, "回到对话").is_some());

        window.app.app.view.active.as_mut().unwrap().id = "other".into();
        window.app.app.shelf.sync(&window.app.app.view);
        assert!(window.app.app.shelf.board_collapsed.is_empty());
    }

    #[test]
    fn board_stop_uses_existing_snapshot_confirmation_and_respects_permissions() {
        let active = session();
        let cards = vec![card(active, "running", Some("task-current"))];
        let (mut app, mut actions) = board_app(Role::Operator, cards.clone(), Vec::new());
        app.open_tab(Tab::Board);
        let mut window = board_window(app);
        window.frame();
        window.click(TestRole::Button, "停止");
        assert!(window.find(TestRole::Button, "确认停止").is_some());
        assert!(actions.try_recv().is_err());
        window.click(TestRole::Button, "确认停止");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Cancel { id })) if id == "task-current"
        ));

        let (mut viewer, _actions) = board_app(Role::Viewer, cards, Vec::new());
        viewer.open_tab(Tab::Board);
        let mut window = board_window(viewer);
        window.frame();
        assert!(
            window.find(TestRole::Button, "停止").is_none(),
            "viewer must not get a stop button"
        );
    }

    #[test]
    fn board_buttons_switch_tools_select_sessions_and_reveal_turns() {
        let active = session();
        let other = Session {
            id: "side".into(),
            title: "Review session".into(),
            ..session()
        };
        let cards = vec![
            card(active.clone(), "running", Some("task-current")),
            card(other, "queued", None),
        ];
        let history = vec![task("t1", "first finished turn prompt", "completed")];
        let (mut app, mut actions) = board_app(Role::Operator, cards, history);
        app.open_tab(Tab::Board);
        let mut window = board_window(app);
        window.frame();

        window.click(TestRole::Button, "打开 Git 面板");
        assert_eq!(window.app.app.panel.tab(), Tab::Git);
        assert!(window.app.app.shelf.open_tabs.contains(&Tab::Git));

        window.app.app.open_tab(Tab::Board);
        window.frame();
        window.click(TestRole::Button, "打开产物");
        assert_eq!(window.app.app.panel.tab(), Tab::Artifacts);
        // The release frame renders the newly active artifacts shelf and loads
        // its list from the host.
        assert!(matches!(actions.try_recv(), Ok(Action::Inspect(_))));

        window.app.app.open_tab(Tab::Board);
        window.frame();
        window.click(TestRole::Button, "查看全部任务");
        assert_eq!(window.app.app.panel.tab(), Tab::Tasks);

        window.app.app.open_tab(Tab::Board);
        window.frame();
        window.click(TestRole::Button, "刷新");
        assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));

        window.click(TestRole::Button, "Review session");
        assert!(matches!(actions.try_recv(), Ok(Action::Select(id)) if id == "side"));

        window.app.app.open_tab(Tab::Board);
        window.frame();
        window.click(TestRole::Button, "first finished turn prompt");
        assert!(window.app.app.panel.chat());
        assert_eq!(
            window.app.app.reveal_turn,
            Some(("main".into(), "t1".into()))
        );

        window.app.app.open_tab(Tab::Board);
        window.frame();
        window.click(TestRole::Button, "回到对话");
        assert!(window.app.app.panel.chat());
        assert!(!window.app.app.shelf.launcher);
    }
}
