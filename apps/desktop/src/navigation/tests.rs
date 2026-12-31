use super::*;
use cpui_test::{Harness, Role, Setup};
fn card(id: &str, state: &str, current_task: Option<&str>) -> Card {
    Card {
        session: Session {
            id: id.into(),
            title: format!("Session {id}"),
            agent: "CLI".into(),
            archived: false,
            project: None,
            worktree: None,
        },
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
        idle: state == "idle" || state == "completed" || state == "failed" || state == "cancelled",
        current_task: current_task.map(str::to_owned),
        updated: 0,
        preview: "preview".into(),
    }
}

fn sidebar_app(cards: Vec<Card>) -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (tx, rx) = mpsc::channel(8);
    app.actions = tx;
    app.page = Page::Thread;
    app.view.role = aster_protocol::Role::Operator;
    app.view.version = "test".into();
    app.view.sessions = cards.iter().map(|c| c.session.clone()).collect();
    app.view.cards = cards;
    (app, rx)
}

fn sidebar(cards: Vec<Card>) -> (Harness<Desktop>, mpsc::Receiver<Action>) {
    let (app, rx) = sidebar_app(cards);
    (Harness::with(Setup::new().size(1240, 820), app), rx)
}

#[test]
fn new_session_draft_badge_returns_directly_and_preserves_text() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.page = Page::Overview;
    app.draft = "keep this draft".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    assert_eq!(
        window.get(Role::Link, "新建会话").node.description(),
        Some("草稿")
    );
    window.click(Role::Link, "新建会话");
    window.frame();

    assert!(window.app.page == Page::Thread);
    assert_eq!(window.app.draft, "keep this draft");
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
}

#[test]
fn new_session_context_marks_draft_and_returns_without_losing_context() {
    use aster_protocol::{Memory, MemoryScope};

    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "添加文件、记忆或引用");
    window.click(Role::MenuItem, "记忆库引用…");
    window.frame();
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Run(Call::DraftMemory { .. }))
    ));
    let target = composer::MemoryTarget::Draft {
        agent: "cli".into(),
        project: None,
    };
    window.app.composer.receive_target(
        &target,
        Reply::Memories(vec![Memory {
            scope: MemoryScope::Host,
            id: "draft-note".into(),
            revision: 1,
            title: "Draft note".into(),
            text: "remember".into(),
            deleted: false,
            updated: 1,
        }]),
    );
    window.frame();
    window.click(Role::Button, "引用");
    window.click(Role::Button, "返回对话");
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    window.app.page = Page::Overview;
    window.frame();

    assert_eq!(
        window.get(Role::Link, "新建会话").node.description(),
        Some("草稿")
    );
    window.click(Role::Link, "新建会话");
    window.frame();

    assert!(window.app.page == Page::Thread);
    assert!(window.app.composer.has_context(composer::NEW_SESSION));
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
}

#[test]
fn new_session_without_draft_enters_blank_draft_without_dialog() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let shortcut = if cfg!(target_os = "macos") {
        "⌘ N"
    } else {
        "Ctrl+N"
    };
    assert_eq!(
        window.get(Role::Link, "新建会话").node.description(),
        Some(shortcut)
    );

    window.click(Role::Link, "新建会话");
    window.frame();

    assert!(window.app.page == Page::Thread);
    assert!(window.app.view.active.is_none());
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    assert!(rx.try_recv().is_err());
    assert_eq!(
        window.get(Role::Link, "新建会话").node.aria_current(),
        Some(cpui::accesskit::AriaCurrent::Page)
    );

    window.click(Role::Link, "新建会话");
    window.frame();
    assert!(window.app.page == Page::Thread);
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn draft_text_survives_leaving_and_returning_to_new_session() {
    let (mut app, mut rx) = sidebar_app(vec![card("first", "idle", None)]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.click(Role::Link, "新建会话");
    window.frame();
    let _ = rx.try_recv();
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("draft in progress");
    window.frame();
    assert_eq!(window.app.draft, "draft in progress");
    assert_eq!(
        window.get(Role::Link, "新建会话").node.description(),
        Some("草稿")
    );

    let session = window.app.view.sessions[0].clone();
    {
        let link = window
            .all(Role::Link)
            .into_iter()
            .filter(|node| node.name() == Some("Session first"))
            .min_by(|a, b| a.center().0.partial_cmp(&b.center().0).unwrap())
            .expect("sidebar Session first link");
        window.click_at(link.center());
    }
    window.frame();
    assert!(matches!(rx.try_recv(), Ok(Action::Select(id)) if id == "first"));
    window.app.pick(View {
        role: aster_protocol::Role::Operator,
        agents: vec!["cli".into()],
        sessions: vec![session.clone()],
        active: Some(session.clone()),
        ..View::default()
    });
    window.frame();
    assert_eq!(
        window
            .app
            .drafts
            .get(composer::NEW_SESSION)
            .map(String::as_str),
        Some("draft in progress")
    );
    assert!(window.app.draft.is_empty());

    window.click(Role::Link, "新建会话");
    window.frame();
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    window.app.pick(View {
        role: aster_protocol::Role::Operator,
        agents: vec!["cli".into()],
        sessions: vec![session],
        active: None,
        ..View::default()
    });
    window.frame();
    assert!(window.app.page == Page::Thread);
    assert_eq!(window.app.draft, "draft in progress");
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn unscoped_new_session_shortcut_enters_draft_without_dialog() {
    let mut row = card("project-session", "idle", None);
    row.session.project = Some("north".into());
    let (mut app, mut rx) = sidebar_app(vec![row.clone()]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.view.active = Some(row.session.clone());
    app.project = "north".into();
    app.draft = "keep the project draft".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command('n').shift());
    window.frame();
    assert!(window.app.new_project.is_empty());
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    assert!(rx.try_recv().is_err());
    window.app.pick(View {
        role: aster_protocol::Role::Operator,
        agents: vec!["cli".into()],
        projects: vec![Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        }],
        sessions: vec![row.session],
        active: None,
        ..View::default()
    });
    window.frame();
    assert_eq!(
        window.app.drafts.get("project-session").map(String::as_str),
        Some("keep the project draft")
    );
    assert!(window.app.draft.is_empty());
    let editor = window.only(Role::MultilineTextInput).center();
    window.click_at(editor);
    window.type_text("unscoped task");
    window.click(Role::Button, "发送");
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Run(Call::Create { project: None, .. }))
    ));
}

#[test]
fn unscoped_shortcut_preserves_existing_draft_and_target() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    app.draft = "North draft".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command('n').shift());
    window.frame();
    assert_eq!(window.app.new_project, "north");
    assert_eq!(window.app.draft, "North draft");
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    assert!(rx.try_recv().is_err());
}

#[test]
fn unscoped_shortcut_clears_project_on_blank_draft_page() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.new_project = "north".into();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command('n').shift());
    window.frame();
    assert!(window.app.new_project.is_empty());
    assert!(window.app.page == Page::Thread);
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
fn start_project_draft_selects_project_and_agent_without_dialog() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into(), "other".into()];
    app.agent = "cli".into();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["other".into()],
        },
    ];
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    let plus: Vec<_> = window
        .all(Role::Button)
        .into_iter()
        .filter(|node| node.name() == Some("在此项目新建会话"))
        .collect();
    assert_eq!(plus.len(), 2);
    window.click_at(plus[1].center());
    window.frame();
    assert!(window.app.page == Page::Thread);
    assert_eq!(window.app.new_project, "south");
    assert_eq!(window.app.agent, "other");
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
    assert!(rx.try_recv().is_err());

    window.app.page = Page::Overview;
    window.frame();
    window.secondary_click(Role::Link, "South");
    window.frame();
    window.click(Role::MenuItem, "指定标题新建会话…");
    window.frame();
    assert!(window.find(Role::Dialog, "新建会话").is_some());
    assert_eq!(window.app.new_project, "south");
    assert_eq!(window.app.agent, "other");
}

#[test]
fn overview_highlights_on_inbox_and_shows_unread_hint() {
    use aster_protocol::Notice;
    let (mut app, _) = sidebar_app(vec![]);
    app.page = Page::Inbox;
    app.view.notices = vec![Notice {
        seq: 1,
        session: "s".into(),
        title: "Waiting".into(),
        kind: "AgentQuestion".into(),
        created: 0,
        seen: false,
        waiting: true,
        reference: None,
        version: None,
        snooze_until: None,
    }];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let overview = window.get(Role::Link, "总览");
    assert_eq!(
        overview.node.aria_current(),
        Some(cpui::accesskit::AriaCurrent::Page)
    );
    assert_eq!(overview.node.description(), Some("1"));
    window.click(Role::Link, "总览");
    window.frame();
    assert!(window.app.page == Page::Overview);
}

#[test]
fn viewer_cannot_start_session_drafts() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.role = aster_protocol::Role::Viewer;
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Link, "新建会话").is_none());
    assert!(window.find(Role::Button, "在此项目新建会话").is_none());
    window.shortcut(Shortcut::command('n'));
    window.frame();
    assert!(window.app.page == Page::Overview);
    assert!(window.app.draft.is_empty());
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(rx.try_recv().is_err());
    window.shortcut(Shortcut::command('n').shift());
    window.frame();
    assert!(window.app.page == Page::Overview);
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert!(rx.try_recv().is_err());
    window.secondary_click(Role::Link, "North");
    window.frame();
    assert!(window.find(Role::MenuItem, "在此项目新建会话").is_none());
    assert!(window.find(Role::MenuItem, "指定标题新建会话…").is_none());
    assert!(window.find(Role::MenuItem, "仅看此项目").is_some());
}

#[test]
fn host_menu_groups_project_actions() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.view.project_registration = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "主机菜单");
    assert!(window.find(Role::MenuItem, "打开项目目录").is_some());
    assert!(window.find(Role::MenuItem, "筛选会话").is_some());
    window.click(Role::MenuItem, "归档与回收站");
    window.frame();
    assert!(window.app.page == Page::Archive);
    assert!(matches!(rx.try_recv(), Ok(Action::Run(Call::Trash))));
}

#[test]
fn adjacent_sessions_use_visible_sidebar_group_order() {
    let mut project_a = card("project-a", "idle", None);
    project_a.session.project = Some("a".into());
    let default = card("default", "idle", None);
    let mut pinned = card("pinned", "idle", None);
    pinned.session.project = Some("a".into());
    pinned.pinned = true;
    let mut project_b = card("project-b", "idle", None);
    project_b.session.project = Some("b".into());
    let mut removed = card("removed", "idle", None);
    removed.session.project = Some("removed-project".into());
    let (mut app, mut rx) = sidebar_app(vec![
        project_a.clone(),
        default.clone(),
        pinned,
        project_b.clone(),
        removed,
    ]);
    app.view.projects = vec![
        Project {
            id: "a".into(),
            title: "Project A".into(),
            agents: vec!["CLI".into()],
        },
        Project {
            id: "b".into(),
            title: "Project B".into(),
            agents: vec!["CLI".into()],
        },
    ];
    app.view.active = Some(default.session.clone());
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    window.shortcut(Shortcut::command(']').shift());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == "project-a"
    ));
    window.shortcut(Shortcut::command('[').shift());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == "pinned"
    ));

    window.app.nav.collapsed.insert("a".into());
    window.frame();
    window.shortcut(Shortcut::command(']').shift());
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == "project-b"
    ));
}

#[test]
fn sidebar_stop_keeps_current_page_and_targets_right_clicked_task() {
    let (mut window, mut rx) = sidebar(vec![card("run", "running", Some("t1"))]);
    window.secondary_click(Role::Link, "Session run");
    window.frame();
    window.click(Role::MenuItem, "停止任务");
    window.frame();
    assert!(rx.try_recv().is_err());
    window.click(Role::Button, "确认停止");
    assert!(matches!(rx.try_recv(),Ok(Action::Run(Call::Cancel{id})) if id=="t1"));
    assert!(window.app.page == Page::Thread);
}

#[test]
fn sidebar_archive_rechecks_busy_state() {
    let (mut window, mut rx) = sidebar(vec![card("idle", "idle", None)]);
    window.secondary_click(Role::Link, "Session idle");
    window.frame();
    window.click(Role::MenuItem, "归档会话");
    window.frame();
    assert!(rx.try_recv().is_err());
    window.app.view.cards[0].queued = 1;
    window.frame();
    window.click(Role::Button, "确认归档");
    assert!(rx.try_recv().is_err());
}

#[test]
fn sidebar_filters_expand_matches_and_restore_collapsed_groups() {
    let mut waiting = card("wait", "idle", None);
    waiting.questions = 1;
    let (mut window, _) = sidebar(vec![waiting, card("draft", "idle", None)]);
    window.app.nav.collapsed.insert(String::new());
    window.app.nav.hide_host = true;
    window.frame();
    window.click(Role::Button, "主机菜单");
    window.click(Role::MenuItem, "筛选会话");
    window.app.nav.scope = SessionScope::Waiting;
    window.frame();
    assert!(window.find(Role::Link, "Session wait").is_some());
    assert!(window.find(Role::Link, "Session draft").is_none());
    window.app.nav.scope = SessionScope::Draft;
    window.app.drafts.insert("draft".into(), "draft".into());
    window.frame();
    assert!(window.find(Role::Link, "Session draft").is_some());
    assert!(window.find(Role::Link, "Session wait").is_none());
    window.app.filter = "no match".into();
    window.frame();
    assert!(window.find(Role::Label, "没有匹配的会话").is_some());
    window.click(Role::Button, "主机菜单");
    window.click(Role::MenuItem, "筛选会话");
    window.frame();
    assert!(window.app.nav.scope == SessionScope::All);
    assert!(window.app.filter.is_empty());
    assert!(window.find(Role::Link, "Session draft").is_none());
}

#[test]
fn sidebar_search_opens_command_palette_and_resets_cursor() {
    let (mut app, _) = sidebar_app(vec![]);
    app.command = "stale".into();
    app.command_index = 3;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "命令面板");
    window.frame();
    assert!(window.app.command.is_empty());
    assert_eq!(window.app.command_index, 0);
    assert!(window.find(Role::Dialog, "命令面板").is_some());
}

#[test]
fn footer_host_popover_manages_hosts_and_remote_leaves_links() {
    let (app, _) = sidebar_app(vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Link, "远程桌面").is_none());
    window.click(Role::Button, "本地");
    assert!(window.find(Role::MenuItem, "管理主机").is_some());
    window.click(Role::MenuItem, "管理主机");
    window.frame();
    assert!(window.app.page == Page::Hosts);
}

#[test]
fn footer_quick_icons_open_remote_and_settings() {
    let (app, _) = sidebar_app(vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "远程桌面");
    window.frame();
    assert!(window.app.page == Page::Remote);
    window.click(Role::Button, "偏好设置");
    window.frame();
    assert!(window.app.page == Page::Settings);
}

struct StartDraft(Desktop, Option<String>, Option<String>);

impl cpui::App for StartDraft {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let project = self.1.clone();
        let agent = self.2.clone();
        self.0
            .start_project_draft(ui, project.as_deref(), agent.as_deref());
    }
}

#[test]
fn start_project_draft_handles_none_and_unscoped_targets() {
    let (mut app, mut rx) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into(), "other".into()];
    app.agent = "cli".into();
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["other".into()],
        },
    ];
    app.page = Page::Overview;
    let mut window = Harness::with(
        Setup::new().size(1240, 820),
        StartDraft(app, Some(String::new()), Some("other".into())),
    );
    window.frame();
    assert!(window.app.0.page == Page::Thread);
    assert!(window.app.0.new_project.is_empty());
    assert_eq!(window.app.0.agent, "other");
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));

    let mut app = window.app.0;
    app.page = Page::Overview;
    app.new_project = "south".into();
    app.agent = "cli".into();
    let mut window = Harness::with(
        Setup::new().size(1240, 820),
        StartDraft(app, None, Some("cli".into())),
    );
    window.frame();
    assert!(window.app.0.page == Page::Thread);
    assert_eq!(window.app.0.new_project, "south");
    assert_eq!(window.app.0.agent, "other");
    assert!(matches!(
        rx.try_recv(),
        Ok(Action::Select(id)) if id == composer::NEW_SESSION
    ));
}
