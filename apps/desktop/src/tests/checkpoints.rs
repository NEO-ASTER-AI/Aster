use super::*;
use aster_protocol::{
    FileChange, FileChangeDirection, TurnFile, TurnFileConflict, TurnFiles, WorkspaceAction as Op,
};

fn checkpoint() -> TurnFiles {
    TurnFiles {
        task: "first".into(),
        direction: FileChangeDirection::Undo,
        recorded: 3,
        retained: 3,
        files: vec![
            TurnFile {
                path: "src/file.rs".into(),
                edits: 2,
                before_sha256: Some("a".repeat(64)),
                after_sha256: Some("b".repeat(64)),
                before_bytes: Some(6),
                after_bytes: Some(7),
                conflict: None,
                diff: Some("@@ -1 +1 @@\n-final\n+before\n".into()),
            },
            TurnFile {
                path: "新建.md".into(),
                edits: 1,
                before_sha256: Some("c".repeat(64)),
                after_sha256: None,
                before_bytes: Some(3),
                after_bytes: None,
                conflict: None,
                diff: Some("-hi\n".into()),
            },
        ],
        fingerprint: Some("d".repeat(64)),
    }
}

fn show_turn() -> (
    Harness<Desktop>,
    mpsc::Receiver<Action>,
    mpsc::Sender<Update>,
) {
    let (mut app, mut actions) = chat_pane("session");
    app.view.access.files = true;
    app.view.access.write_files = true;
    let (updates, inbox) = mpsc::channel(8);
    app.updates = inbox;
    let mut window = Harness::with(Setup::new().size(1240, 820), app);
    window.click(Role::Button, "更多操作");
    window.click(Role::Button, "文件变更历史");
    assert!(matches!(
        actions.try_recv(),
        Ok(Action::Run(Call::ListFileChanges { task: None, .. }))
    ));
    let row = |id: &str, path: &str| FileChange {
        id: id.into(),
        task: Some("first".into()),
        path: path.into(),
        side: 1,
        before_sha256: Some("a".repeat(64)),
        after_sha256: Some("b".repeat(64)),
        created: metrics::now(),
    };
    updates
        .try_send(Update::FileChanges(
            "session".into(),
            None,
            Ok(vec![row("a", "src/file.rs")]),
        ))
        .unwrap();
    window.frame();
    window.click(Role::Button, "仅此轮");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::ListFileChanges{task:Some(task),..})) if task=="first")
    );
    updates
        .try_send(Update::FileChanges(
            "session".into(),
            Some("first".into()),
            Ok(vec![
                row("a", "src/file.rs"),
                row("b", "新建.md"),
                row("c", "./src/file.rs"),
            ]),
        ))
        .unwrap();
    window.frame();
    assert_eq!(
        changes::turn_change_count(window.app.file_history.as_ref(), "session", "first"),
        Some(2)
    );
    (window, actions, updates)
}

fn inspect(actions: &mut mpsc::Receiver<Action>) -> Uuid {
    let Ok(Action::TurnPreview {
        request,
        session,
        task,
        direction,
    }) = actions.try_recv()
    else {
        panic!("missing preview")
    };
    assert_eq!(
        (session.as_str(), task.as_str(), direction),
        ("session", "first", FileChangeDirection::Undo)
    );
    request
}

#[test]
fn whole_turn_preview_rechecks_conflicts_and_dispatches_only_the_reviewed_checkpoint() {
    let (mut window, mut actions, updates) = show_turn();
    window.click(Role::Button, "预览整轮撤销");
    let initial = inspect(&mut actions);
    window.click(Role::Button, "返回记录");
    window.click(Role::Button, "预览整轮撤销");
    let current = inspect(&mut actions);
    assert_ne!(initial, current);
    updates
        .try_send(Update::TurnPreview(initial, Ok(checkpoint())))
        .unwrap();
    window.frame();
    assert!(window.find(Role::Button, "申请整轮撤销").is_none());
    let mut conflict = checkpoint();
    conflict.files[1].conflict = Some(TurnFileConflict::Modified);
    conflict.fingerprint = None;
    updates
        .try_send(Update::TurnPreview(current, Ok(conflict)))
        .unwrap();
    window.frame();
    assert!(window.get(Role::Button, "申请整轮撤销").node.is_disabled());
    assert!(has_label_containing(&window, "个文件存在冲突"));
    window.click(Role::Button, "重新核对");
    let retry = inspect(&mut actions);
    updates
        .try_send(Update::TurnPreview(retry, Ok(checkpoint())))
        .unwrap();
    window.frame();
    assert!(has_label(&window, "-final"));
    window.click(Role::Button, "收起差异");
    assert!(!has_label(&window, "-final"));
    window.resize(560, 480);
    window.frame();
    let button = window.get(Role::Button, "申请整轮撤销");
    let r = button.rect();
    assert!(
        r.x >= 0. && r.x + r.w <= 560.5 && r.y > 0. && r.y + r.h <= 480.5,
        "{r:?}"
    );
    assert!(!button.node.is_disabled());
    window.click(Role::Button, "申请整轮撤销");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::Workspace{session,action:Op::RestoreTurnFiles{task,direction: FileChangeDirection::Undo,fingerprint}}))
        if session=="session" && task=="first" && fingerprint=="d".repeat(64))
    );
    assert!(actions.try_recv().is_err());
    assert_eq!(window.app.draft, "draft session");
    assert!(window.app.file_history.is_none());
}

#[test]
fn expired_history_failed_preview_and_downgrade_never_offer_restore() {
    let (mut window, mut actions, updates) = show_turn();
    window.click(Role::Button, "预览整轮撤销");
    let request = inspect(&mut actions);
    updates
        .try_send(Update::TurnPreview(request, Err("主机不可用".into())))
        .unwrap();
    window.frame();
    assert!(has_label(&window, "主机不可用"));
    window.click(Role::Button, "重新核对");
    let request = inspect(&mut actions);
    let mut incomplete = checkpoint();
    incomplete.recorded = 5;
    incomplete.files.clear();
    incomplete.fingerprint = None;
    updates
        .try_send(Update::TurnPreview(request, Ok(incomplete)))
        .unwrap();
    window.frame();
    assert!(has_label_containing(&window, "只保留了 3 次"));
    assert!(window.get(Role::Button, "申请整轮撤销").node.is_disabled());
    window.click(Role::Button, "重新核对");
    let request = inspect(&mut actions);
    window.app.pick(View {
        role: aster_protocol::Role::Operator,
        active: window.app.view.active.clone(),
        access: window.app.view.access,
        ..Default::default()
    });
    updates
        .try_send(Update::TurnPreview(request, Ok(checkpoint())))
        .unwrap();
    window.frame();
    assert!(window.app.file_history.is_none());
    assert!(!has_label(&window, "-final"));
    assert!(actions.try_recv().is_err());
}

#[test]
fn approval_text_explains_all_files_and_never_turns_redaction_into_a_diff() {
    let request = Approval {
        id: "permission".into(),
        session: "session".into(),
        kind: "turn_restore".into(),
        details: serde_json::to_string(&checkpoint()).unwrap(),
        state: "pending".into(),
        decision: None,
    };
    let review = content::review(&request);
    assert!(review.contains("保留对话") && review.contains("2 个文件"));
    assert!(review.contains("修改  src/file.rs") && review.contains("+before"));
    assert!(review.contains("删除  新建.md"));
    assert!(
        content::review(&Approval {
            details: String::new(),
            ..request
        })
        .is_empty()
    );
}

#[test]
fn combined_checkpoint_requires_explicit_choice_at_matching_history_boundary() {
    let (mut window, mut actions, updates) = show_turn();
    window.app.view.rewind = Some(aster_protocol::RewindState {
        session: "session".into(),
        latest: Some("first".into()),
        redo: None,
        depth: 0,
    });
    window.click(Role::Button, "预览整轮撤销");
    updates
        .try_send(Update::TurnPreview(inspect(&mut actions), Ok(checkpoint())))
        .unwrap();
    window.frame();
    window.click(Role::CheckBox, "同时撤销本轮对话");
    window.frame();
    assert!(has_label_containing(&window, "同时变更对话"));
    window.app.view.rewind.as_mut().unwrap().latest = Some("other".into());
    window.frame();
    assert!(window.get(Role::Button, "申请联合撤销").node.is_disabled());
    // On a changed boundary the user can still uncheck and continue with file-only restore.
    window.click(Role::CheckBox, "同时撤销本轮对话");
    window.frame();
    assert!(!window.get(Role::Button, "申请整轮撤销").node.is_disabled());
    window.app.view.rewind.as_mut().unwrap().latest = Some("first".into());
    window.frame();
    window.click(Role::CheckBox, "同时撤销本轮对话");
    window.frame();
    window.frame();
    window.click(Role::Button, "申请联合撤销");
    assert!(
        matches!(actions.try_recv(),Ok(Action::Run(Call::Workspace{session,action:Op::RestoreTurnWithConversation{task,direction: FileChangeDirection::Undo,fingerprint}}))
        if session=="session" && task=="first" && fingerprint=="d".repeat(64))
    );
    assert_eq!(window.app.draft, "draft session");
}
