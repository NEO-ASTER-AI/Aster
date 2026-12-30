use super::*;

fn prompt(sid: &str, text: &str) -> Call {
    Call::Submit {
        session: sid.into(),
        id: Uuid::new_v4().to_string(),
        prompt: text.into(),
    }
}

fn steer(turn: &Task, text: &str) -> Call {
    Call::Steer {
        session: turn.session.clone(),
        task: turn.id.clone(),
        id: Uuid::new_v4().to_string(),
        text: text.into(),
    }
}

async fn start(server: &Server, prompt_text: &str) -> Task {
    let sid = server.session("steer").await;
    server.host().call(prompt(&sid, prompt_text)).await.unwrap();
    server.wait(&sid, |v| v[0].steerable).await.remove(0)
}

#[tokio::test]
async fn injects_in_order_with_interleaved_frames_and_recovers_context() {
    let server = Server::start().await;
    let host = server.host();
    let t = start(&server, "series").await;
    let sid = t.session.clone();
    let first = steer(&t, "注入的指令");
    assert!(!aster_protocol::Role::Viewer.permits(&first));
    assert!(aster_protocol::Role::Operator.permits(&first));
    host.call(first.clone()).await.unwrap();
    let other = server.host();
    other.call(first.clone()).await.unwrap();
    let mut wrong = first.clone();
    if let Call::Steer { text, .. } = &mut wrong {
        *text = "changed".into();
    }
    assert!(other.call(wrong).await.is_err());
    for text in ["延后请求", "拒绝追加", "未确认", "第二条"] {
        other.call(steer(&t, text)).await.unwrap();
    }
    let tasks = server.wait(&sid, |v| v[0].state == "completed").await;
    assert_eq!(tasks.len(), 1);
    assert!(!tasks[0].steerable);
    assert_eq!(tasks[0].output, "ready+acceptedaccepted");
    assert_eq!(
        tasks[0]
            .steering
            .iter()
            .map(|m| m.state.as_str())
            .collect::<Vec<_>>(),
        [
            "injected",
            "prompt_required",
            "rejected",
            "unknown",
            "injected"
        ]
    );
    host.call(first).await.unwrap(); // lost HTTP response after the turn ended
    assert!(host.call(steer(&t, "too late")).await.is_err());
    let Reply::Hits(hits) = host
        .call(Call::Search {
            query: "注入的指令".into(),
            archived: false,
            session: Some(sid.clone()),
            project: None,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (hits[0].source.as_str(), hits[0].task.as_ref()),
        ("steering", Some(&t.id))
    );
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(sid.clone()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    for kind in [
        "SteeringRequested",
        "SteeringDispatched",
        "SteeringResolved",
    ] {
        assert_eq!(events.iter().filter(|v| v.kind == kind).count(), 5);
    }
    let Reply::Session(fork) = host
        .call(Call::Fork {
            session: sid.clone(),
            title: "fork".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::History(copy) = host
        .call(Call::History {
            session: fork.id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(copy[0].steering.len(), 2);
    assert!(copy[0].steering.iter().all(|s| s.state == "injected"));
    for s in [fork.id, sid] {
        host.call(prompt(&s, "reconstruct")).await.unwrap();
        let history = server
            .wait(&s, |v| v.len() > 1 && v[1].state == "completed")
            .await;
        assert_eq!(history[1].output, "history verified");
    }
}

#[tokio::test]
async fn crash_distinguishes_unknown_from_unsent_and_never_replays() {
    let mut server = Server::start().await;
    let host = server.host();
    let t = start(&server, "no-receipt").await;
    let first = steer(&t, "first");
    let second = steer(&t, "second");
    host.call(first.clone()).await.unwrap();
    host.call(second.clone()).await.unwrap();
    let sid = t.session.clone();
    server
        .wait(&sid, |v| {
            v[0].output == "ready+" && v[0].steering.len() == 2
        })
        .await;
    let original = server.dir.path().join("runtime.sqlite");
    let backup = server.dir.path().join("online.sqlite");
    let restored = server.dir.path().join("restored.sqlite");
    aster_storage::copy_database(&original, &backup, false).unwrap();
    aster_storage::copy_database(&backup, &restored, true).unwrap();
    let copy = aster_storage::Store::open(&restored).unwrap();
    let Reply::History(saved) = copy
        .call(Call::History {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(saved[0].state, "interrupted");
    assert_eq!(saved[0].steering[0].state, "unknown");
    assert_eq!(saved[0].steering[1].state, "unsent");
    assert!(!saved[0].steerable);
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let host = server.host();
    host.call(first).await.unwrap();
    host.call(second).await.unwrap();
    let history = server.wait(&sid, |v| v[0].state == "interrupted").await;
    assert_eq!(history.len(), 1);
    assert!(!history[0].steerable);
    assert_eq!(history[0].steering[0].state, "unknown");
    assert_eq!(history[0].steering[1].state, "unsent");
    assert!(host.call(steer(&t, "late")).await.is_err());
}

#[tokio::test]
async fn steering_requires_a_live_capable_peer_and_exact_session() {
    let server = Server::start().await;
    let sid = server.session("acp").await;
    let host = server.host();
    host.call(submit(&sid)).await.unwrap();
    let normal = server.wait(&sid, |v| v[0].approval.is_some()).await;
    assert!(!normal[0].steerable);
    assert!(host.call(steer(&normal[0], "cannot")).await.is_err());
    let t = start(&server, "one").await;
    let mut wrong = steer(&t, "wrong");
    if let Call::Steer { session, .. } = &mut wrong {
        *session = sid.clone();
    }
    assert!(host.call(wrong).await.is_err());
    assert!(host.call(steer(&t, "  ")).await.is_err());
    assert!(host.call(steer(&t, &"x".repeat(16385))).await.is_err());
    host.call(steer(&t, "one")).await.unwrap();
    server.wait(&t.session, |v| v[0].state == "completed").await;
    host.call(Call::Decide {
        id: normal[0].approval.clone().unwrap(),
        allow: false,
    })
    .await
    .unwrap();
    server.wait(&sid, |v| v[0].state == "completed").await;
}

#[tokio::test]
async fn receiving_an_instruction_cannot_answer_a_pending_permission() {
    let server = Server::start().await;
    let sid = server.session("steer").await;
    let host = server.host();
    host.call(prompt(&sid, "approval")).await.unwrap();
    let tasks = server.wait(&sid, |v| v[0].approval.is_some()).await;
    assert!(!tasks[0].steerable);
    assert!(host.call(steer(&tasks[0], "not a decision")).await.is_err());
    host.call(Call::Decide {
        id: tasks[0].approval.clone().unwrap(),
        allow: false,
    })
    .await
    .unwrap();
    server.wait(&sid, |v| v[0].steerable).await;
    host.call(steer(&tasks[0], "a different instruction"))
        .await
        .unwrap();
    let done = server.wait(&sid, |v| v[0].state == "completed").await;
    assert_eq!(done[0].steering.len(), 1);
}
