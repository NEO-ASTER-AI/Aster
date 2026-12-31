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
    window.click(Role::Button, "记忆库");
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
fn new_session_without_draft_keeps_existing_dialog() {
    let (mut app, _) = sidebar_app(vec![]);
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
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

    assert!(window.find(Role::Dialog, "新建会话").is_some());
    assert!(window.find(Role::Button, "直接开始").is_some());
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
    window.click(Role::Button, "筛选会话");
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
    window.click(Role::Button, "筛选会话");
    window.frame();
    assert!(window.app.nav.scope == SessionScope::All);
    assert!(window.app.filter.is_empty());
    assert!(window.find(Role::Link, "Session draft").is_none());
}
