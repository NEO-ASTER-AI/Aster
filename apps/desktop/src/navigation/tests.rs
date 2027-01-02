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

fn waiting_notice(seq: i64, session: &str) -> Notice {
    Notice {
        seq,
        session: session.into(),
        title: format!("Approval {session}"),
        kind: "PermissionRequested".into(),
        created: seq,
        seen: false,
        waiting: true,
        reference: Some(format!("approval-{seq}")),
        version: None,
        snooze_until: None,
    }
}

fn sidebar_app(cards: Vec<Card>) -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    app.offline = false;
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
fn pending_shortcut_cycles_three_threads_in_arrival_order_and_focuses_detail() {
    let (mut app, _actions) = sidebar_app(vec![]);
    app.view.notices = vec![
        waiting_notice(30, "third"),
        waiting_notice(10, "first"),
        waiting_notice(20, "second"),
        notice_for_noise(15),
    ];
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    let shortcut = pages::shortcuts::default_shortcut(pages::shortcuts::Action::NextPending);
    for expected in [10, 20, 30, 10] {
        window.shortcut(shortcut);
        assert_eq!(
            window.app.board.selected_pending(),
            Some(expected),
            "expected pending sequence {expected}"
        );
        assert!(window.app.board.pending_detail());
        assert_eq!(window.app.page, Page::Inbox);
    }
}

fn notice_for_noise(seq: i64) -> Notice {
    Notice {
        seq,
        session: "noise".into(),
        title: "Completed".into(),
        kind: "TaskCompleted".into(),
        created: seq,
        seen: false,
        waiting: false,
        reference: None,
        version: None,
        snooze_until: None,
    }
}

#[test]
fn pending_shortcut_uses_the_focused_split_pane() {
    let (mut left, _left_actions) = sidebar_app(vec![card("left", "idle", None)]);
    left.view.agents = vec!["CLI".into()];
    left.view.active = left.view.sessions.first().cloned();
    left.view.notices = vec![waiting_notice(10, "left")];
    left.collapsed = true;
    let (mut right, _right_actions) = sidebar_app(vec![card("right", "idle", None)]);
    right.pane = 1;
    right.view.agents = vec!["CLI".into()];
    right.view.active = right.view.sessions.first().cloned();
    right.view.notices = vec![waiting_notice(20, "right")];
    left.companions.push(right);
    let mut window = Harness::with(Setup::new().size(1240, 820), left);
    let mut inputs: Vec<_> = window
        .all(Role::MultilineTextInput)
        .into_iter()
        .map(|node| node.center())
        .collect();
    inputs.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(inputs.len(), 2);
    window.click_at(inputs[1]);

    window.shortcut(pages::shortcuts::default_shortcut(
        pages::shortcuts::Action::NextPending,
    ));
    assert_eq!(window.app.board.selected_pending(), None);
    let right = &window.app.companions[0];
    assert_eq!(right.board.selected_pending(), Some(20));
    assert_eq!(right.page, Page::Inbox);
}

#[test]
fn next_pending_wraps_and_keeps_arrival_position_after_removal() {
    assert_eq!(next_pending_in_order(&[10, 20, 30], None), Some(10));
    assert_eq!(next_pending_in_order(&[10, 20, 30], Some(10)), Some(20));
    assert_eq!(next_pending_in_order(&[10, 20, 30], Some(30)), Some(10));
    assert_eq!(next_pending_in_order(&[10, 30], Some(20)), Some(30));
    assert_eq!(next_pending_in_order(&[10, 30], Some(40)), Some(10));
    assert_eq!(next_pending_in_order(&[], Some(10)), None);
}

struct PopupProbe {
    mark: bool,
    seen: Vec<u16>,
}

impl cpui::App for PopupProbe {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        PopupScope::enter(ui, 0);
        if self.mark {
            PopupScope::open(ui);
        }
        PopupScope::enter(ui, 1);
        self.seen.push(PopupScope::take(ui));
    }
}

#[test]
fn popup_scope_is_pane_local_and_cleared_after_each_pass() {
    let mut window = Harness::with(
        Setup::new().size(320, 200),
        PopupProbe {
            mark: true,
            seen: Vec::new(),
        },
    );
    assert!(window.app.seen.iter().all(|open| *open == 0b01));
    window.app.mark = false;
    window.frame();
    assert_eq!(window.app.seen.last(), Some(&0));

    struct Both;
    impl cpui::App for Both {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            PopupScope::enter(ui, 0);
            PopupScope::open(ui);
            PopupScope::enter(ui, 1);
            PopupScope::open(ui);
            assert_eq!(PopupScope::take(ui), 0b11);
        }
    }
    let _ = Harness::with(Setup::new().size(320, 200), Both);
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
    window.click(Role::MenuItem, "新建会话");
    window.frame();
    assert!(window.find(Role::Dialog, "新建会话").is_none());
    assert_eq!(window.app.page, Page::Thread);
    assert_eq!(window.app.new_project, "south");
    assert_eq!(window.app.agent, "other");
}

#[test]
fn project_row_shares_hover_fill_and_deepens_under_plus() {
    let (mut app, _rx) = sidebar_app(vec![]);
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.page = Page::Overview;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    let pixel = |window: &Harness<Desktop>, at: (f32, f32)| {
        let snap = window.snapshot();
        let (x, y) = (at.0 as usize, at.1 as usize);
        snap.pixels[y * snap.width as usize + x] & 0xff_ffff
    };

    let link = window.get(Role::Link, "North").rect();
    let plus = window.get(Role::Button, "在此项目新建会话").rect();
    // Inside the row's top edge above the link/"+" row content, clear of text and glyphs.
    let row_point = (plus.x + plus.w / 2.0, (link.y + plus.y) / 2.0);
    // Inside the "+" button's background, clear of its glyph and rounded corners.
    let plus_point = (plus.x + plus.w / 2.0, plus.y + 3.0);

    window.leave();
    window.settle();
    let idle = pixel(&window, row_point);

    window.hover(Role::Link, "North");
    window.settle();
    let on_link_row = pixel(&window, row_point);
    assert_ne!(on_link_row, idle, "hovering the label tints the row");
    assert_eq!(
        pixel(&window, plus_point),
        on_link_row,
        "without hovering + itself, the whole row has one fill"
    );

    window.hover(Role::Button, "在此项目新建会话");
    window.settle();
    let on_plus_row = pixel(&window, row_point);
    assert_eq!(
        on_plus_row, on_link_row,
        "hovering + keeps the whole row tinted"
    );
    let on_plus_tool = pixel(&window, plus_point);
    assert!(
        on_plus_tool < on_plus_row,
        "+ should be greyer than the row: {on_plus_tool:#08x} vs {on_plus_row:#08x}"
    );
}

#[test]
fn session_row_shares_project_hover_fill_over_left_indent() {
    let mut card = card("s1", "idle", None);
    card.session.project = Some("north".into());
    let (mut app, _rx) = sidebar_app(vec![card]);
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.page = Page::Thread;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);

    let pixel = |window: &Harness<Desktop>, at: (f32, f32)| {
        let snap = window.snapshot();
        let (x, y) = (at.0 as usize, at.1 as usize);
        snap.pixels[y * snap.width as usize + x] & 0xff_ffff
    };

    let proj = window.get(Role::Link, "North").rect();
    let sess = window.get(Role::Link, "Session s1").rect();
    // Project item padding and the session row's 20px left indent: both pure row background.
    let proj_bg_point = (proj.x + 4.0, proj.y + proj.h / 2.0);
    let sess_indent_point = (sess.x - 10.0, sess.y + sess.h / 2.0);

    window.leave();
    window.settle();
    let idle_indent = pixel(&window, sess_indent_point);

    window.hover(Role::Link, "North");
    window.settle();
    let proj_hover = pixel(&window, proj_bg_point);

    window.hover(Role::Link, "Session s1");
    window.settle();
    let sess_indent_hover = pixel(&window, sess_indent_point);
    assert_ne!(
        sess_indent_hover, idle_indent,
        "session left indent is covered by the row hover fill"
    );
    assert_eq!(
        sess_indent_hover, proj_hover,
        "session and project rows share the same hover color"
    );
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
    assert!(window.find(Role::MenuItem, "新建会话").is_none());
    assert!(window.find(Role::MenuItem, "仅看此项目").is_none());
    assert!(window.find(Role::MenuItem, "项目设置…").is_some());
    assert!(window.find(Role::MenuItem, "显示已归档").is_some());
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

    window.app.nav.layout.collapsed.insert("a".into());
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
    window.app.nav.layout.collapsed.insert(String::new());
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
fn footer_opens_computer_settings_without_leaving_the_workspace() {
    let (app, _) = sidebar_app(vec![]);
    let page = app.page;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    assert!(window.find(Role::Button, "本地").is_none());
    window.click(Role::Button, "设置");
    window.click(Role::Link, "电脑");
    window.frame();
    assert!(window.find(Role::Button, "添加电脑").is_some());
    assert!(window.find(Role::Label, "服务地址").is_none());
    window.click(Role::Button, "关闭设置");
    window.frame();
    assert!(!window.app.settings_open);
    assert_eq!(window.app.page, page);
}

#[test]
fn remote_link_and_footer_settings_preserve_page() {
    let (app, _) = sidebar_app(vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Link, "远程桌面");
    window.frame();
    assert!(window.app.page == Page::Remote);
    window.click(Role::Button, "设置");
    window.frame();
    assert!(window.app.page == Page::Remote);
    assert!(window.app.settings_open);
    assert!(window.find(Role::Dialog, "设置").is_some());
    window.click(Role::Button, "关闭设置");
    window.frame();
    assert!(window.app.page == Page::Remote);
    assert!(!window.app.settings_open);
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

#[test]
fn sidebar_order_and_pinned_folders_survive_settings_roundtrip() {
    let mut project = card("project", "idle", None);
    project.session.project = Some("web".into());
    let mut pending = card("z", "idle", None);
    pending.questions = 1;
    let (mut app, _) = sidebar_app(vec![
        card("b", "idle", None),
        pending,
        card("a", "running", None),
        project,
    ]);
    app.view.projects.push(Project {
        id: "web".into(),
        title: "Web".into(),
        agents: vec!["CLI".into()],
    });
    app.nav.layout.favorites.insert("web".into());
    app.nav.layout.collapsed.insert(FAVORITES.into());
    app.nav.layout.order = Order::Priority;
    let saved = preferences::SavedServer {
        address: app.address.clone(),
        sidebar: app.nav.layout.clone(),
        ..Default::default()
    };
    let settings: preferences::SavedServer =
        toml::from_str(&toml::to_string(&saved).unwrap()).unwrap();
    assert!(settings.sidebar == app.nav.layout);
    let order = |nav: &Navigation| {
        app.view
            .tree("", "", nav, |_| false)
            .into_iter()
            .filter_map(|r| match r {
                TreeRow::Session(s, _) => Some(s.id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&app.nav), ["project", "z", "a", "b"]);
    app.nav.layout.order = Order::Title;
    assert_eq!(order(&app.nav), ["project", "a", "b", "z"]);
    app.nav.layout.collapsed.insert("web".into());
    assert_eq!(order(&app.nav), ["a", "b", "z"]);
}

#[test]
fn project_settings_viewer_sees_invalid_root_and_cached_grants_without_write_actions() {
    let (mut app, mut actions) = sidebar_app(vec![]);
    app.view.role = aster_protocol::Role::Viewer;
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.view.project_locations.insert(
        "north".into(),
        aster_protocol::ProjectLocation {
            root: "/missing/north".into(),
            available: false,
            registered: true,
        },
    );
    app.view
        .project_access
        .insert("north".into(), Capabilities::default());
    app.view.project_grants.insert(
        "north".into(),
        aster_protocol::ProjectAccess {
            read_files: true,
            git_read: true,
            ..Default::default()
        },
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.secondary_click(Role::Link, "North");
    window.click(Role::MenuItem, "项目设置…");
    window.frame();
    assert!(window.find(Role::Dialog, "North 的设置").is_some());
    assert!(window.find(Role::Button, "保存通用设置").is_none());
    assert!(window.get(Role::Button, "移除…").node.is_disabled());
    assert!(window.find(Role::Button, "文件夹 1").is_none());
    // The tab no longer advertises a fake folder count; it flags the unusable root.
    window.click(Role::Button, "文件夹 ⚠");
    window.frame();
    assert!(
        window
            .get(Role::CheckBox, "读取项目文件")
            .node
            .is_disabled()
    );
    assert!(
        window
            .get(Role::CheckBox, "查看 Git 状态、差异和历史")
            .node
            .is_disabled()
    );
    assert!(window.find(Role::Button, "保存项目权限").is_none());
    window.click(Role::Button, "工作树");
    window.frame();
    assert!(window.find(Role::Button, "创建会话").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn project_settings_failed_path_update_keeps_general_draft_and_project_id() {
    let (mut app, mut actions) = sidebar_app(vec![]);
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.view.project_registration = true;
    app.view.projects = vec![
        Project {
            id: "north".into(),
            title: "North".into(),
            agents: vec!["cli".into()],
        },
        Project {
            id: "south".into(),
            title: "South".into(),
            agents: vec!["cli".into()],
        },
    ];
    for (id, root) in [("north", "/srv/north"), ("south", "/srv/south")] {
        app.view.project_locations.insert(
            id.into(),
            aster_protocol::ProjectLocation {
                root: root.into(),
                available: true,
                registered: true,
            },
        );
    }
    let (updates, receiver) = mpsc::channel(8);
    app.updates = receiver;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.secondary_click(Role::Link, "North");
    window.click(Role::MenuItem, "项目设置…");
    window.frame();
    assert!(window.app.can_register());
    assert!(window.app.can_edit_project("north"));
    let inputs = window.all(Role::TextInput);
    assert_eq!(inputs.len(), 2);
    assert!(!inputs[0].node.is_disabled());
    assert!(!inputs[1].node.is_disabled());
    window.click_at(inputs[0].center());
    window.key(cpui::Key::End);
    window.type_text(" draft");
    window.click_at(inputs[1].center());
    window.key(cpui::Key::End);
    window.type_text("-moved");
    let inputs = window.all(Role::TextInput);
    assert_eq!(inputs[0].node.value(), Some("North draft"));
    assert_eq!(inputs[1].node.value(), Some("/srv/north-moved"));
    assert!(!window.get(Role::Button, "保存通用设置").node.is_disabled());
    window.click(Role::Button, "保存通用设置");
    match actions.try_recv() {
        Ok(Action::Run(Call::UpdateProject {
            project,
            title,
            root,
            expected_root,
        })) if project == "north"
            && title == "North draft"
            && root == "/srv/north-moved"
            && expected_root == "/srv/north" => {}
        Ok(Action::Run(call)) => panic!("unexpected call: {call:?}"),
        Ok(_) => panic!("unexpected non-call action"),
        Err(error) => panic!("missing project update: {error}"),
    }
    updates
        .try_send(Update::ProjectUpdated("north".into(), None))
        .unwrap();
    window.frame();
    let inputs = window.all(Role::TextInput);
    assert_eq!(inputs[0].node.value(), Some("North draft"));
    assert_eq!(inputs[1].node.value(), Some("/srv/north-moved"));
    assert!(window.find(Role::Dialog, "North 的设置").is_some());
    assert_eq!(
        window.app.view.project_locations["south"].root,
        "/srv/south"
    );
}

#[test]
fn project_worktrees_reuse_scoped_options_and_keep_failed_creation_draft() {
    let (mut app, mut actions) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.view.project_locations.insert(
        "north".into(),
        aster_protocol::ProjectLocation {
            root: "/srv/north".into(),
            available: true,
            registered: true,
        },
    );
    let (updates, receiver) = mpsc::channel(8);
    app.updates = receiver;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.secondary_click(Role::Link, "North");
    window.click(Role::MenuItem, "项目设置…");
    window.click(Role::Button, "工作树");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::WorktreeOptions { agent, project }))
            if agent == "cli" && project.as_deref() == Some("north")
    ));
    updates
        .try_send(Update::ProjectWorktrees(
            "north".into(),
            "cli".into(),
            Some(vec![aster_protocol::WorktreeOption {
                id: "tree-id".into(),
                name: "review".into(),
                branch: Some("review".into()),
            }]),
        ))
        .unwrap();
    window.frame();
    let input = window.only(Role::TextInput);
    assert_eq!(input.node.value(), Some("review"));
    window.click_at(input.center());
    window.shortcut(Shortcut::command('a'));
    window.type_text("Review worktree");
    window.click(Role::Button, "创建会话");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::CreateInWorktree { title, agent, project, worktree }))
            if title == "Review worktree" && agent == "cli"
                && project.as_deref() == Some("north") && worktree == "tree-id"
    ));
    updates
        .try_send(Update::ProjectWorktreeCreated("north".into(), false))
        .unwrap();
    window.frame();
    assert_eq!(
        window.only(Role::TextInput).node.value(),
        Some("Review worktree")
    );
    assert!(window.find(Role::Dialog, "North 的设置").is_some());
}

#[test]
fn project_mcp_link_opens_existing_server_scoped_catalog() {
    let (mut app, mut actions) = sidebar_app(vec![]);
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.view.project_locations.insert(
        "north".into(),
        aster_protocol::ProjectLocation {
            root: "/srv/north".into(),
            available: true,
            registered: true,
        },
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.secondary_click(Role::Link, "North");
    window.click(Role::MenuItem, "项目设置…");
    window.click(Role::Button, "MCP 服务器");
    window.click(Role::Button, "前往 Server 级 MCP 目录");
    assert_eq!(window.app.page, Page::Studio);
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::Extension {
            action: aster_protocol::ExtensionAction::Services,
        }))
    ));
}

#[test]
fn project_settings_permission_save_preserves_unsaved_general_draft() {
    let (mut app, mut actions) = sidebar_app(vec![]);
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.view.project_registration = true;
    app.view.managed_project_access = true;
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec!["cli".into()],
    }];
    app.view.project_locations.insert(
        "north".into(),
        aster_protocol::ProjectLocation {
            root: "/srv/north".into(),
            available: true,
            registered: true,
        },
    );
    app.view
        .project_access
        .insert("north".into(), Capabilities::default());
    let (updates, receiver) = mpsc::channel(8);
    app.updates = receiver;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.secondary_click(Role::Link, "North");
    window.click(Role::MenuItem, "项目设置…");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::ProjectAccess { project })) if project == "north"
    ));
    updates
        .try_send(Update::ProjectAccess(
            "north".into(),
            false,
            Some(aster_protocol::ProjectAccess::default()),
        ))
        .unwrap();
    window.frame();
    let input = window.all(Role::TextInput)[0].center();
    window.click_at(input);
    window.key(cpui::Key::End);
    window.type_text(" draft");
    window.click(Role::Button, "文件夹");
    window.click(Role::CheckBox, "读取项目文件");
    window.click(Role::Button, "保存项目权限");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetProjectAccess { project, access }))
            if project == "north" && access.read_files
    ));
    let access = aster_protocol::ProjectAccess {
        read_files: true,
        ..Default::default()
    };
    updates
        .try_send(Update::ProjectAccess("north".into(), true, Some(access)))
        .unwrap();
    window.frame();
    assert!(window.app.access_editor.is_some());
    window.click(Role::Button, "通用");
    assert_eq!(
        window.all(Role::TextInput)[0].node.value(),
        Some("North draft")
    );
}

#[test]
fn host_platform_uses_server_status_and_local_fallback() {
    let local = Host::new("http://127.0.0.1:8787", String::new()).unwrap();
    let mut app = Desktop::new(local, "http://127.0.0.1:8787".into());
    // Loopback host with no status platform yet falls back to this machine's OS.
    assert_eq!(app.host_platform(), std::env::consts::OS);
    // Status reported by Server wins.
    app.view.platform = "windows".into();
    assert_eq!(app.host_platform(), "windows");

    // Remote host on an older server without `platform` falls back to the generic icon.
    let remote = Host::new("https://remote.example", String::new()).unwrap();
    let mut remote_app = Desktop::new(remote, "https://remote.example".into());
    assert_eq!(remote_app.host_platform(), "");
    remote_app.view.platform = "windows".into();
    assert_eq!(remote_app.host_platform(), "windows");
}

#[test]
fn session_end_shows_compact_time_or_running_indicator() {
    let now = metrics::now();
    let mut idle = card("idle", "completed", None);
    idle.updated = now - 7200;
    assert!(matches!(
        session_end(Some(&idle), false, true, now),
        SessionEnd::Text(ref text) if text == "2h"
    ));
    assert!(matches!(
        session_end(Some(&idle), true, true, now),
        SessionEnd::Text(ref text) if text == "草稿  2h"
    ));
    assert!(matches!(
        session_end(Some(&idle), false, false, now),
        SessionEnd::Text(ref text) if text.is_empty()
    ));

    let running = card("run", "running", Some("task"));
    assert!(matches!(
        session_end(Some(&running), true, true, now),
        SessionEnd::Spinner("执行中")
    ));
    let mut approval = idle.clone();
    approval.pending = 1;
    assert!(matches!(
        session_end(Some(&approval), false, true, now),
        SessionEnd::Symbol(I::Shield, "待审批")
    ));
}

#[test]
fn session_rows_render_trailing_indicator_without_breaking_link() {
    let mut running = card("run", "running", Some("task"));
    running.session.agent = "pi".into();
    let mut idle = card("idle", "completed", None);
    idle.updated = metrics::now() - 3600;
    let (mut window, mut rx) = sidebar(vec![running, idle]);
    window.frame();

    assert_eq!(
        window.get(Role::Link, "Session run").node.description(),
        Some("执行中")
    );
    let indicators = window.all(Role::ProgressIndicator);
    assert_eq!(indicators.len(), 1);
    let row_rect = window.get(Role::Link, "Session run").rect();
    let dot = indicators[0].rect();
    assert!(dot.w > 0. && dot.x >= row_rect.x && dot.x + dot.w <= row_rect.x + row_rect.w + 1.);
    assert_eq!(
        window.get(Role::Link, "Session idle").node.description(),
        Some("1h")
    );

    window.click(Role::Link, "Session run");
    window.frame();
    assert!(matches!(rx.try_recv(), Ok(Action::Select(id)) if id == "run"));
}
