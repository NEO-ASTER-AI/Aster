use super::*;
use aster_protocol::{Enrollment, MemoryAction, MemoryScope, Role, TurnOptions};

#[tokio::test]
async fn model_choices_limits_and_turn_options_round_trip_through_real_server() {
    let server = Server::start_with(|dir, source| {
        let log = dir.join("options.jsonl");
        let script = dir.join("app_options.py");
        std::fs::write(
            &script,
            include_str!("../../../../tests/codex_app_options.py"),
        )
        .unwrap();
        source.push_str(&format!(
            r#"
[agents.options]
program="/usr/bin/python3"
args=["{}","{}"]
protocol="codex-app-server"
model="fixture-small"
provider="fixture"
model_allowlist=["fixture-small","fixture-large"]
reasoning_efforts=["low","high"]
cwd="{}"
timeout_secs=20
"#,
            script.display(),
            log.display(),
            dir.join("project").display()
        ));
    })
    .await;
    let host = server.host();
    let Reply::Invitation(invite) = host
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!("expected viewer invitation")
    };
    let key = host
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "options viewer".into(),
        })
        .await
        .unwrap();
    host.call(Call::AuthorizeDevice {
        id: key.id.clone(),
        fingerprint: key.fingerprint,
    })
    .await
    .unwrap();
    let viewer = Host::new(&server.url, key.token).unwrap();
    assert!(
        viewer
            .call(Call::TurnChoices {
                agent: "options".into(),
            })
            .await
            .is_err()
    );
    assert!(
        viewer
            .call(Call::RateLimits {
                agent: "options".into(),
            })
            .await
            .is_err()
    );
    let Reply::TurnChoices(choices) = host
        .call(Call::TurnChoices {
            agent: "options".into(),
        })
        .await
        .unwrap()
    else {
        panic!("expected model choices")
    };
    assert_eq!(choices.models.len(), 2);
    let large = choices
        .models
        .iter()
        .find(|choice| choice.model == "fixture-large")
        .unwrap();
    assert_eq!(large.reasoning_efforts, ["high"]);
    let Reply::RateLimits(limits) = host
        .call(Call::RateLimits {
            agent: "options".into(),
        })
        .await
        .unwrap()
    else {
        panic!("expected rate limits")
    };
    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.windows[0].used_percent, 37);
    assert_eq!(limits.windows[0].window_duration_mins, Some(300));
    assert_eq!(limits.windows[0].resets_at, Some(1_900_000_000));

    let session = server.session("options").await;
    let Reply::Memory(memory) = host
        .call(Call::Memory {
            session: session.clone(),
            action: MemoryAction::Save {
                scope: MemoryScope::Session,
                previous: None,
                title: "Fixture note".into(),
                text: "MEMORY-LINE".into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected saved memory")
    };
    let file = aster_context::prepare("fixture.txt".into(), b"ATTACHMENT-LINE").unwrap();
    let id = Uuid::new_v4().to_string();
    let options = TurnOptions {
        model: Some("fixture-large".into()),
        reasoning_effort: Some("high".into()),
        permission_mode: None,
    };
    assert!(
        host.call(Call::SubmitWithOptions {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "Use the selected context".into(),
            files: Vec::new(),
            memories: Vec::new(),
            options: TurnOptions {
                model: Some("unlisted-model".into()),
                reasoning_effort: None,
                permission_mode: None,
            },
        })
        .await
        .is_err()
    );
    assert!(
        host.call(Call::SubmitWithOptions {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "Use the selected context".into(),
            files: Vec::new(),
            memories: Vec::new(),
            options: TurnOptions {
                model: Some("fixture-large".into()),
                reasoning_effort: Some("low".into()),
                permission_mode: None,
            },
        })
        .await
        .is_err()
    );
    let Reply::Task(queued) = host
        .call(Call::SubmitWithOptions {
            session: session.clone(),
            id: id.clone(),
            prompt: "Use the selected context".into(),
            files: vec![file],
            memories: vec![memory.reference()],
            options,
        })
        .await
        .unwrap()
    else {
        panic!("expected queued task")
    };
    assert_eq!(queued.files.len(), 1);
    assert_eq!(queued.memories.len(), 1);
    let completed = server
        .wait(&session, |items| {
            items
                .iter()
                .any(|item| item.id == id && item.state == "completed")
        })
        .await;
    assert_eq!(completed[0].output, "options accepted");
    let log: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(server.dir.path().join("options.jsonl")).unwrap(),
    )
    .unwrap();
    assert_eq!(log["model"], "fixture-large");
    assert_eq!(log["effort"], "high");
    assert!(log["prompt"].as_str().unwrap().contains("MEMORY-LINE"));
    assert!(log["prompt"].as_str().unwrap().contains("ATTACHMENT-LINE"));
    let Reply::Usage(usage) = host
        .call(Call::Usage {
            session: Some(session.clone()),
            since: 0,
        })
        .await
        .unwrap()
    else {
        panic!("expected usage report")
    };
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].model, "fixture-large");
    let Reply::Board(board) = host.call(Call::Board).await.unwrap() else {
        panic!("expected board")
    };
    assert_eq!(
        board
            .iter()
            .find(|card| card.session.id == session)
            .unwrap()
            .turns,
        1
    );

    let Reply::Rewound(state) = host
        .call(Call::Rewind {
            session: session.clone(),
            task: id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected rewind state")
    };
    assert!(state.latest.is_none());
    assert_eq!(state.redo.as_ref().unwrap().id, id);
    let Reply::Board(board) = host.call(Call::Board).await.unwrap() else {
        panic!("expected board")
    };
    assert_eq!(
        board
            .iter()
            .find(|card| card.session.id == session)
            .unwrap()
            .turns,
        0
    );
    let (first, second) = tokio::join!(
        host.call(Call::Redo {
            session: session.clone(),
            task: state.redo.as_ref().unwrap().id.clone(),
        }),
        host.call(Call::Redo {
            session: session.clone(),
            task: state.redo.as_ref().unwrap().id.clone(),
        }),
    );
    assert_ne!(
        first.is_ok(),
        second.is_ok(),
        "concurrent redo has one winner"
    );
    let Reply::History(history) = host
        .call(Call::History {
            session: session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected restored history")
    };
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].files.len(), 1);
    assert_eq!(history[0].memories.len(), 1);
    let Reply::Board(board) = host.call(Call::Board).await.unwrap() else {
        panic!("expected restored board")
    };
    assert_eq!(
        board
            .iter()
            .find(|card| card.session.id == session)
            .unwrap()
            .turns,
        1
    );
}

async fn start(server: &Server, agent: &str, prompt: &str) -> (String, String) {
    let session = server.session(agent).await;
    let id = send(server, &session, prompt).await;
    (session, id)
}

async fn send(server: &Server, session: &str, prompt: &str) -> String {
    let id = Uuid::new_v4().to_string();
    server
        .host()
        .call(Call::Submit {
            session: session.into(),
            id: id.clone(),
            prompt: prompt.into(),
        })
        .await
        .unwrap();
    id
}

async fn done(server: &Server, sid: &str) -> Task {
    let task = server
        .wait(sid, |v| {
            matches!(v.last().unwrap().state.as_str(), "failed" | "completed")
        })
        .await
        .pop()
        .unwrap();
    assert_eq!(task.state, "completed", "{:?}", task.error);
    task
}

async fn review(server: &Server, sid: &str, previous: &str) -> Task {
    let task = server
        .wait(sid, |v| {
            v[0].approval.as_deref().is_some_and(|id| id != previous)
                || matches!(v[0].state.as_str(), "failed" | "completed")
        })
        .await
        .remove(0);
    assert!(task.approval_details.is_some(), "{:?}", task.error);
    assert!(!task.steerable);
    task
}

async fn decide(server: &Server, task: &Task, allow: bool) {
    let decision = Call::Decide {
        id: task.approval.clone().unwrap(),
        allow,
    };
    server.host().call(decision.clone()).await.unwrap();
    assert!(server.host().call(decision).await.is_err());
}

#[tokio::test]
async fn streaming_steer_and_resume_do_not_mix_ids_or_duplicate_usage() {
    let server = Server::start().await;
    let (session, task) = start(&server, "app", "steer").await;
    server.wait(&session, |items| items[0].steerable).await;
    for text in ["accepted", "rejected", "unknown"] {
        let action = Call::Steer {
            session: session.clone(),
            task: task.clone(),
            id: Uuid::new_v4().to_string(),
            text: text.into(),
        };
        server.host().call(action.clone()).await.unwrap();
        server.host().call(action).await.unwrap();
    }
    let first = done(&server, &session).await;
    assert_eq!(first.output, "beginning!");
    assert_eq!(first.progress.plan[0].text, "Review");
    assert_eq!(
        first.progress.plan[0].state,
        aster_protocol::ActivityState::Completed
    );
    assert_eq!(first.progress.tools.len(), 1);
    assert_eq!(first.progress.tools[0].kind, "edit");
    assert_eq!(
        first.progress.tools[0].state,
        aster_protocol::ActivityState::Declined
    );
    let states: Vec<_> = first.steering.iter().map(|s| s.state.as_str()).collect();
    assert_eq!(states, ["injected", "rejected", "unknown"]);
    send(&server, &session, "follow").await;
    assert_eq!(done(&server, &session).await.output, "begin\nsecond");
    let host = server.host();
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(session.clone()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        events
            .iter()
            .any(|e| e.kind == "PlanUpdated" && e.text.contains("Review"))
    );
    assert!(events.iter().all(|e| !e.text.contains("do not store")));
    let Reply::Usage(rows) = host
        .call(Call::Usage {
            session: Some(session),
            since: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (row.input, row.cached, row.output, row.turns),
        (12, 6, 6, 2)
    );
    assert_eq!(row.model, "effective");
    assert_eq!(row.provider, "test");
}

#[tokio::test]
async fn scoped_decisions_reach_only_the_originating_item() {
    let server = Server::start().await;
    let project = server.dir.path().join("project");
    let (session, id) = start(&server, "app", "approval").await;
    let command = review(&server, &session, "").await;
    assert!(
        command
            .approval_details
            .as_deref()
            .unwrap()
            .contains("printf verified")
    );
    assert!(
        server
            .host()
            .call(Call::Steer {
                session: session.clone(),
                task: id,
                id: Uuid::new_v4().to_string(),
                text: "wrong".into()
            })
            .await
            .is_err()
    );
    decide(&server, &command, true).await;
    let patch = review(&server, &session, command.approval.as_deref().unwrap()).await;
    let details = patch.approval_details.as_deref().unwrap();
    assert!(details.contains("approved.txt") && details.contains("+new text"));
    assert!(!project.join("approved.txt").exists());
    decide(&server, &patch, true).await;
    let next = review(&server, &session, patch.approval.as_deref().unwrap()).await;
    assert!(
        next.approval_details
            .as_deref()
            .unwrap()
            .contains("refused.txt")
    );
    decide(&server, &next, false).await;
    assert_eq!(done(&server, &session).await.output, "begin-reviewed");
    assert_eq!(
        std::fs::read_to_string(project.join("approved.txt")).unwrap(),
        "new text"
    );
    assert!(!project.join("refused.txt").exists());
    let Reply::Events(events) = server
        .host()
        .call(Call::Events {
            session: Some(session),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "PermissionRequested")
            .count(),
        3
    );
    assert!(events.iter().all(|e| !e.text.contains("do not store")));
}

#[tokio::test]
async fn scope_disabled_policy_mismatch_and_stale_patch_are_denied() {
    let server = Server::start().await;
    let (sid, _) = start(&server, "restricted", "disabled").await;
    assert_eq!(done(&server, &sid).await.output, "begin-reviewed");
    let (sid, _) = start(&server, "mismatch", "should never reach the CLI").await;
    let failed = server.wait(&sid, |v| v[0].state == "failed").await;
    assert!(
        failed[0]
            .error
            .as_deref()
            .unwrap()
            .contains("review policy")
    );
    let file = server.dir.path().join("project/approved.txt");
    assert!(!server.dir.path().join("project/unexpected-input").exists());
    let (sid, _) = start(&server, "app", "stale").await;
    let patch = review(&server, &sid, "").await;
    std::fs::write(&file, "external").unwrap();
    decide(&server, &patch, true).await;
    assert_eq!(done(&server, &sid).await.output, "begin-reviewed");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "external");
}

#[tokio::test]
async fn cancellation_requests_a_native_interrupt_before_reaping() {
    let server = Server::start().await;
    let (sid, id) = start(&server, "app", "cancel").await;
    server.wait(&sid, |v| v[0].steerable).await;
    server.host().call(Call::Cancel { id }).await.unwrap();
    server.wait(&sid, |v| v[0].state == "cancelled").await;
    assert!(server.dir.path().join("project/interrupted").exists());
}
