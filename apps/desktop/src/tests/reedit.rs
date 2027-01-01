use super::*;
use aster_protocol::{Approval, RewindState};
use cpui_test::Setup;

fn task(id: &str, prompt: &str) -> Task {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "session": "s1",
        "prompt": prompt,
        "output": format!("Answer {id}"),
        "state": "completed"
    }))
    .unwrap()
}

fn reedit_app() -> (Desktop, mpsc::Receiver<Action>) {
    let url = "http://127.0.0.1:8787";
    let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
    app.host = None;
    let (sender, receiver) = mpsc::channel(16);
    app.actions = sender;
    app.view.role = aster_protocol::Role::Admin;
    app.view.agents = vec!["cli".into()];
    app.agent = "cli".into();
    let session = Session {
        id: "s1".into(),
        title: "Alpha".into(),
        agent: "cli".into(),
        archived: false,
        project: None,
        worktree: None,
    };
    app.view.active = Some(session.clone());
    app.view.sessions = vec![session];
    app.view.history = vec![
        task("t1", "Question 1"),
        task("t2", "Question 2"),
        task("t3", "Question 3"),
        task("t4", "Question 4"),
    ];
    app.view.rewind = Some(RewindState {
        session: "s1".into(),
        latest: Some("t4".into()),
        redo: None,
        depth: 0,
    });
    (app, receiver)
}

fn reedit_buttons(window: &Harness<Desktop>) -> Vec<cpui_test::Element> {
    let mut buttons: Vec<_> = window
        .all(Role::Button)
        .into_iter()
        .filter(|button| button.name() == Some("从这里重新编辑"))
        .collect();
    buttons.sort_by(|a, b| a.rect().y.total_cmp(&b.rect().y));
    buttons
}

fn reedit_button_for_turn(window: &Harness<Desktop>, index: usize) -> cpui_test::Element {
    let buttons = reedit_buttons(window);
    assert_eq!(buttons.len(), 4, "one reedit action per visible turn");
    buttons[index].clone()
}

#[test]
fn rewind_turn_click_dispatches_exact_call_immediately_without_modal() {
    let (app, mut actions) = reedit_app();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();

    let button = reedit_button_for_turn(&window, 1);
    assert!(!button.node.is_disabled());
    window.click_at(button.center());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::RewindTurns { session, task }))
            if session == "s1" && task == "t2"
    ));
    window.frame();
    assert!(window.find(Role::Dialog, "从这里重新编辑？").is_none());
    assert!(actions.try_recv().is_err());
}

#[test]
fn session_actions_reedit_dispatches_latest_turn_directly() {
    let (app, mut actions) = reedit_app();
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    window.click(Role::Button, "更多操作");
    window.frame();
    let dialog = window.get(Role::Dialog, "会话操作").rect();
    let item = window
        .all(Role::Button)
        .into_iter()
        .find(|button| {
            button.name() == Some("从这里重新编辑") && {
                let (x, y) = button.center();
                x >= dialog.x
                    && x <= dialog.x + dialog.w
                    && y >= dialog.y
                    && y <= dialog.y + dialog.h
            }
        })
        .expect("session menu reedit item");
    window.click_at(item.center());
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::RewindTurns { session, task }))
            if session == "s1" && task == "t4"
    ));
    window.frame();
    assert!(window.find(Role::Dialog, "从这里重新编辑？").is_none());
}

#[test]
fn rewind_turns_result_fills_draft_requests_focus_and_keeps_manual_draft() {
    let (mut app, _actions) = reedit_app();
    app.draft.clear();
    let next = View {
        role: aster_protocol::Role::Admin,
        active: app.view.active.clone(),
        history: vec![task("t1", "Question 1")],
        rewind: Some(RewindState {
            session: "s1".into(),
            latest: Some("t1".into()),
            redo: Some(task("t2", "Question 2")),
            depth: 3,
        }),
        ..View::default()
    };
    app.sync_rewind(&next);
    assert_eq!(app.draft, "Question 2");
    assert_eq!(app.composer_focus_target.as_deref(), Some("s1"));

    let (mut app, _actions) = reedit_app();
    app.draft = "manual draft".into();
    app.sync_rewind(&next);
    assert_eq!(app.draft, "manual draft");
}

#[test]
fn rewind_turn_actions_disable_without_dispatch_for_unavailable_states() {
    let (mut app, mut actions) = reedit_app();
    app.offline = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.frame();
    assert!(reedit_buttons(&window).iter().all(|b| b.node.is_disabled()));

    window.app.offline = false;
    window.frame();
    assert!(
        reedit_buttons(&window)
            .iter()
            .all(|b| !b.node.is_disabled())
    );

    window.app.view.role = aster_protocol::Role::Viewer;
    window.frame();
    assert!(reedit_buttons(&window).iter().all(|b| b.node.is_disabled()));

    window.app.view.role = aster_protocol::Role::Admin;
    window.app.view.approvals.push(Approval {
        id: "approval-1".into(),
        session: "s1".into(),
        kind: "file_write".into(),
        details: "{}".into(),
        state: "pending".into(),
        decision: None,
    });
    window.frame();
    assert!(reedit_buttons(&window).iter().all(|b| b.node.is_disabled()));
    for b in reedit_buttons(&window) {
        window.click_at(b.center());
    }

    window.app.view.approvals.clear();
    window.app.view.history[1].state = "running".into();
    window.frame();
    assert!(reedit_buttons(&window).iter().all(|b| b.node.is_disabled()));
    assert!(actions.try_recv().is_err());
}
