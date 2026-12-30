use super::*;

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
