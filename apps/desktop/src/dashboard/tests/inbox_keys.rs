use super::*;
use crate::pages::shortcuts::{Action as Binding, default_shortcut};
use cpui::Key;
use std::time::Duration;

fn permission(seq: i64) -> Notice {
    let mut item = notice(
        seq,
        &format!("Approval {seq}"),
        "PermissionRequested",
        false,
        true,
    );
    item.reference = Some(format!("approval-{seq}"));
    item
}

fn permission_reply(seq: i64, epoch: u64) -> Update {
    inbox_update(
        seq,
        epoch,
        loaded(inbox::Loaded::Permission(Ok(inbox::PermissionView {
            approval: pending_approval(
                &format!("approval-{seq}"),
                &format!("session-{seq}"),
                "cargo test",
            ),
        }))),
    )
}

#[test]
fn arrows_follow_rendered_groups_and_stop_at_edges_including_later() {
    let mut later = notice(8, "Later", "TaskCompleted", false, false);
    later.snooze_until = Some(LATER_NOW + 3600);
    let (app, mut actions, _updates) = later_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![
            notice(7, "Seen", "TaskCompleted", true, false),
            notice(6, "New", "TaskCompleted", false, false),
            notice(5, "Waiting", "AgentQuestion", false, true),
        ],
        vec![later],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    for (key, expected) in [
        (Key::Down, 5),
        (Key::Up, 5),
        (Key::Down, 6),
        (Key::Down, 7),
        (Key::Down, 8),
        (Key::Down, 8),
        (Key::Up, 7),
        (Key::Home, 5),
        (Key::End, 8),
    ] {
        window.key(key);
        window.frame();
        assert_eq!(window.app.board.inbox.selected, Some(expected));
    }
    assert!(
        actions.try_recv().is_err(),
        "navigation must not mark anything read"
    );
}

#[test]
fn narrow_back_and_window_shrink_never_approve_hidden_details() {
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![permission(3)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(630, 600), app);
    window.key(Key::Down);
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(3));
    assert!(!window.app.board.inbox.detail);
    assert!(actions.try_recv().is_err());
    window.key(Key::Enter);
    window.frame();
    let load = recv_inbox(&mut actions);
    updates.try_send(permission_reply(3, load.epoch())).unwrap();
    window.frame();
    assert!(window.find(Role::Button, "允许一次").is_some());
    window.key(Key::Escape);
    window.frame();
    assert!(window.find(Role::Button, "允许一次").is_none());
    window.shortcut(default_shortcut(Binding::ApprovePending));
    window.shortcut(default_shortcut(Binding::RejectPending));
    assert!(actions.try_recv().is_err());
    window.resize(1240, 820);
    window.frame();
    assert!(window.find(Role::Button, "允许一次").is_some());
    window.resize(630, 600);
    window.frame();
    window.shortcut(default_shortcut(Binding::ApprovePending));
    assert!(actions.try_recv().is_err());
}

#[test]
fn a_held_key_does_not_approve_the_next_request_or_revisit_completed_ones() {
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![permission(6), permission(3)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    load_keyboard_permission(&mut window, &mut actions, &updates, 3, "cargo test");
    let approve = default_shortcut(Binding::ApprovePending);
    window.shortcut(approve);
    let request = recv_inbox(&mut actions);
    assert!(matches!(
        request,
        inbox::Request::Decide {
            seq: 3,
            allow: true,
            ..
        }
    ));
    updates
        .try_send(inbox_update(
            3,
            request.epoch(),
            inbox::Outcome::Written(Ok(())),
        ))
        .unwrap();
    window.frame();
    assert_eq!(
        window.app.board.pending_arrival_order(&window.app.view),
        vec![6]
    );
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 3, seen: true }))
    ));
    let load = recv_inbox(&mut actions);
    assert_eq!(load.seq(), 6);
    updates.try_send(permission_reply(6, load.epoch())).unwrap();
    window.frame();
    for _ in 0..15 {
        window.advance(Duration::from_millis(90));
        window.shortcut(approve);
    }
    assert!(actions.try_recv().is_err());
    window.advance(Duration::from_millis(900));
    window.shortcut(approve);
    assert!(matches!(
        recv_inbox(&mut actions),
        inbox::Request::Decide {
            seq: 6,
            allow: true,
            ..
        }
    ));
}

#[test]
fn pending_queue_matches_active_project_and_excludes_stale_and_snoozed_rows() {
    let (mut app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![permission(9), permission(6), permission(3), permission(1)],
        vec![
            project_card("session-9", Some("north")),
            project_card("session-6", Some("north")),
            project_card("session-3", Some("north")),
            project_card("session-1", Some("south")),
        ],
    );
    app.view.projects = vec![Project {
        id: "north".into(),
        title: "North".into(),
        agents: vec![],
    }];
    app.board.inbox_project = "north".into();
    app.view.later = true;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    load_keyboard_permission(&mut window, &mut actions, &updates, 3, "cargo test");
    window.shortcut(default_shortcut(Binding::ApprovePending));
    let request = recv_inbox(&mut actions);
    assert_eq!(request.seq(), 3);
    window
        .app
        .view
        .notices
        .iter_mut()
        .find(|n| n.seq == 6)
        .unwrap()
        .waiting = false;
    window
        .app
        .view
        .notices
        .iter_mut()
        .find(|n| n.seq == 9)
        .unwrap()
        .snooze_until = Some(LATER_NOW + 3600);
    window.frame();
    updates
        .try_send(inbox_update(
            3,
            request.epoch(),
            inbox::Outcome::Written(Ok(())),
        ))
        .unwrap();
    window.frame();
    assert!(
        window
            .app
            .board
            .pending_arrival_order(&window.app.view)
            .is_empty()
    );
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 3, seen: true }))
    ));
    assert!(actions.try_recv().is_err());
}

fn keyboard_question(fields: Vec<Field>) -> (Harness<Desktop>, mpsc::Receiver<Action>) {
    let mut item = notice(5, "Question", "AgentQuestion", false, true);
    item.reference = Some("q5".into());
    let (app, mut actions, updates) = inbox_app_with_updates(
        aster_protocol::Role::Operator,
        true,
        vec![item, notice(4, "News", "TaskCompleted", false, false)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Question");
    let request = recv_inbox(&mut actions);
    updates
        .try_send(inbox_update(
            5,
            request.epoch(),
            loaded(inbox::Loaded::AgentQuestion(Ok(inbox::AgentQuestionView {
                session: "session-5".into(),
                task: "task-5".into(),
                question: agent_question("q5", "Choose", fields),
            }))),
        ))
        .unwrap();
    window.frame();
    (window, actions)
}

#[test]
fn number_keys_change_only_one_field_and_never_auto_send() {
    let mut select = select_field();
    select.options.push(Choice {
        value: "second".into(),
        label: "Other".into(),
        hint: String::new(),
    });
    let (mut window, mut actions) = keyboard_question(vec![select]);
    for key in ['2', '2', '9'] {
        window.shortcut(Shortcut::new(key));
        window.frame();
    }
    assert!(actions.try_recv().is_err());
    assert_eq!(
        window.get(Role::RadioButton, "Other").node.toggled(),
        Some(cpui::accesskit::Toggled::True)
    );
    window.shortcut(Shortcut::command(Key::Enter));
    assert!(matches!(recv_inbox(&mut actions),
        inbox::Request::AnswerQuestion { seq: 5, action: QuestionAction::Accept, values, .. }
        if values["scope"] == ["second"]));
    let (mut window, mut actions) = keyboard_question(vec![select_field(), text_field()]);
    window.shortcut(Shortcut::new('1'));
    window.shortcut(Shortcut::command(Key::Enter));
    assert!(actions.try_recv().is_err());
    assert_eq!(
        window.get(Role::RadioButton, "Both").node.toggled(),
        Some(cpui::accesskit::Toggled::True)
    );
}

#[test]
fn reply_key_focuses_input_and_editing_keys_never_drive_the_list() {
    let (mut window, mut actions) = keyboard_question(vec![text_field()]);
    window.shortcut(Shortcut::new('r'));
    window.frame();
    assert_eq!(
        window
            .focused()
            .and_then(|e| e.name().map(str::to_owned))
            .as_deref(),
        Some("Answer")
    );
    for key in ['1', 'm', 's', 'r'] {
        window.shortcut(Shortcut::new(key));
    }
    window.key(Key::Down);
    window.frame();
    assert_eq!(window.app.board.inbox.selected, Some(5));
    assert!(actions.try_recv().is_err());
    window.shortcut(Shortcut::command(Key::Enter));
    assert!(matches!(recv_inbox(&mut actions),
        inbox::Request::AnswerQuestion {seq: 5, values, ..} if values["answer"] == ["1msr"]));
}

#[test]
fn workflow_reply_chord_targets_current_step_without_appending_a_newline() {
    let mut item = notice(8, "Workflow", "WorkflowQuestion", false, true);
    item.reference = Some("run-8".into());
    let (app, mut actions, updates) =
        inbox_app_with_updates(aster_protocol::Role::Operator, true, vec![item], vec![]);
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    click_label(&mut window, "Workflow");
    let load = recv_inbox(&mut actions);
    let mut run = flow_run(
        "run-8",
        "session-8",
        "question",
        false,
        Some("ask"),
        Some("Continue?"),
    );
    run.question_step = Some(42);
    updates
        .try_send(inbox_update(
            8,
            load.epoch(),
            loaded(inbox::Loaded::WorkflowQuestion(Ok(
                inbox::WorkflowQuestionView { run },
            ))),
        ))
        .unwrap();
    window.frame();
    window.shortcut(Shortcut::new('r'));
    window.frame();
    window.type_text("yes");
    window.frame();
    window.shortcut(Shortcut::command(Key::Enter));
    assert!(matches!(recv_inbox(&mut actions),
        inbox::Request::AnswerWorkflow {seq:8,step:Some(42),node,text,..} if text == "yes" && node == "ask"));
}

#[test]
fn read_and_snooze_keys_use_the_existing_undo_and_confirmation_paths() {
    let (app, mut actions, _updates) = later_app_with_updates(
        aster_protocol::Role::Reviewer,
        true,
        vec![notice(4, "New", "TaskCompleted", false, false)],
        vec![],
    );
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.key(Key::Down);
    window.frame();
    window.shortcut(Shortcut::new('s'));
    window.frame();
    assert!(window.find(Role::Dialog, "自定义稍后时间").is_some());
    window.shortcut(Shortcut::new('m'));
    assert!(actions.try_recv().is_err());
    window.key(Key::Escape);
    window.frame();
    window.shortcut(Shortcut::new('m'));
    window.frame();
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::SetNotice { seq: 4, seen: true }))
    ));
    assert!(window.find(Role::Button, "撤销阅读状态").is_some());
}
