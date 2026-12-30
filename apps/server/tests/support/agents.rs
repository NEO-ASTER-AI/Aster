use super::*;
use aster_protocol::{AgentAction as Op, AgentState, Event, Role};

fn control(agent: &str, revision: i64, action: Op) -> Call {
    Call::ControlAgent {
        agent: agent.into(),
        revision,
        action,
    }
}

async fn status(host: &Host, name: &str) -> (i64, AgentState) {
    let Reply::Status {
        agent_details,
        cursor,
        ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    let state = agent_details
        .into_iter()
        .find(|v| v.name == name)
        .unwrap()
        .runtime
        .unwrap();
    (cursor, state)
}

async fn events(host: &Host, session: Option<String>, after: i64) -> Vec<Event> {
    let Reply::Events(items) = host
        .call(Call::Events {
            session,
            after,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    items
}

#[tokio::test]
async fn admission_updates_are_atomic_audited_and_replayable_without_a_session() {
    let server = Server::start().await;
    let a = server.host();
    let b = server.host();
    let change = control("acp", 0, Op::Drain);
    for role in [Role::Viewer, Role::Operator, Role::Reviewer] {
        assert!(!role.permits(&change));
    }
    for role in [Role::Maintainer, Role::Admin] {
        assert!(role.permits(&change));
    }
    for invalid in [
        control("unknown", 0, Op::Drain),
        control(
            "acp",
            0,
            Op::Limit {
                concurrency: Some(0),
            },
        ),
        control(
            "acp",
            0,
            Op::Limit {
                concurrency: Some(3),
            },
        ),
    ] {
        assert!(a.call(invalid).await.is_err());
    }
    let (before, state) = status(&a, "acp").await;
    assert_eq!(
        (state.revision, state.sessions, state.effective_limit()),
        (0, 0, 2)
    );
    let (one, two) = tokio::join!(a.call(change.clone()), b.call(change));
    assert_ne!(one.is_ok(), two.is_ok());
    let (after, state) = status(&b, "acp").await;
    assert!(!state.enabled);
    assert_eq!(state.revision, 1);
    let replay = events(&a, None, before).await;
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].seq, after);
    assert!(replay[0].session.is_empty());
    assert_eq!(replay[0].kind, "AgentControlChanged");
    assert!(replay[0].text.contains("acp"));
    let sid = server.session("acp").await;
    a.call(control("acp", 1, Op::Resume)).await.unwrap();
    let scoped = events(&b, Some(sid), before).await;
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].kind, "SessionCreated");
    let Reply::Audit(log) = a.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert_eq!(
        log.iter()
            .filter(|v| v.action == "agent_drain" && v.target == "acp")
            .count(),
        1
    );
}

#[tokio::test]
async fn limit_and_drain_persist_across_restart_and_do_not_starve_other_agents() {
    let mut server = Server::start().await;
    let host = server.host();
    host.call(control(
        "acp",
        0,
        Op::Limit {
            concurrency: Some(1),
        },
    ))
    .await
    .unwrap();
    let a = server.session("acp").await;
    let b = server.session("acp").await;
    host.call(submit(&a)).await.unwrap();
    let running = server.wait(&a, |v| v[0].approval.is_some()).await;
    host.call(submit(&b)).await.unwrap();
    let other = server.session("text").await;
    host.call(submit(&other)).await.unwrap();
    server.wait(&other, |v| v[0].state == "completed").await;
    let (_, state) = status(&host, "acp").await;
    assert_eq!((state.sessions, state.approvals, state.queued), (2, 1, 1));
    assert_eq!(state.active, vec![running[0].id.clone()]);
    host.call(control("acp", 1, Op::Drain)).await.unwrap();
    host.call(Call::Decide {
        id: running[0].approval.clone().unwrap(),
        allow: true,
    })
    .await
    .unwrap();
    server.wait(&a, |v| v[0].state == "completed").await;
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let host = server.host();
    let (_, paused) = status(&host, "acp").await;
    assert_eq!(
        (
            paused.enabled,
            paused.revision,
            paused.queued,
            paused.concurrency
        ),
        (false, 2, 1, Some(1))
    );
    host.call(control("acp", 2, Op::Limit { concurrency: None }))
        .await
        .unwrap();
    let (_, limited) = status(&host, "acp").await;
    assert_eq!(limited.effective_limit(), 2);
    assert!(!limited.enabled);
    host.call(control("acp", 3, Op::Resume)).await.unwrap();
    let next = server.wait(&b, |v| v[0].approval.is_some()).await;
    assert_eq!(next.len(), 1);
    host.call(Call::Decide {
        id: next[0].approval.clone().unwrap(),
        allow: false,
    })
    .await
    .unwrap();
    server.wait(&b, |v| v[0].state == "completed").await;
}

#[tokio::test]
async fn stop_checks_the_whole_active_set_and_restart_does_not_resubmit_cancelled_turns() {
    let server = Server::start().await;
    let host = server.host();
    let a = server.session("acp").await;
    let b = server.session("acp").await;
    for sid in [&a, &b, &a] {
        host.call(submit(sid)).await.unwrap();
    }
    let first = server.wait(&a, |v| v[0].approval.is_some()).await;
    let second = server.wait(&b, |v| v[0].approval.is_some()).await;
    let id = first[0].id.clone();
    for active in [vec![], vec![id.clone()], vec![id.clone(), id.clone()]] {
        assert!(
            host.call(control("acp", 0, Op::Stop { active }))
                .await
                .is_err()
        );
    }
    let (_, state) = status(&host, "acp").await;
    assert_eq!((state.approvals, state.queued, state.revision), (2, 1, 0));
    host.call(control(
        "acp",
        0,
        Op::Stop {
            active: vec![second[0].id.clone(), id.clone()],
        },
    ))
    .await
    .unwrap();
    assert!(
        host.call(Call::Decide {
            id: first[0].approval.clone().unwrap(),
            allow: true
        })
        .await
        .is_err()
    );
    for sid in [&a, &b] {
        server.wait(sid, |v| v[0].state == "cancelled").await;
    }
    let (_, paused) = status(&host, "acp").await;
    assert!(!paused.enabled);
    assert_eq!((paused.approvals, paused.queued), (0, 1));
    host.call(control("acp", 1, Op::Resume)).await.unwrap();
    let pending = server.wait(&a, |v| v[1].approval.is_some()).await;
    host.call(submit(&a)).await.unwrap();
    assert!(
        host.call(control("acp", 2, Op::Restart { active: vec![id] }))
            .await
            .is_err()
    );
    host.call(control(
        "acp",
        2,
        Op::Restart {
            active: vec![pending[1].id.clone()],
        },
    ))
    .await
    .unwrap();
    let next = server.wait(&a, |v| v[2].approval.is_some()).await;
    assert_eq!(next.len(), 3);
    assert!(
        next[..2]
            .iter()
            .all(|t| t.state == "cancelled" && t.approval.is_none())
    );
    host.call(Call::Decide {
        id: next[2].approval.clone().unwrap(),
        allow: true,
    })
    .await
    .unwrap();
    server.wait(&a, |v| v[2].state == "completed").await;
    assert!(status(&host, "acp").await.1.enabled);
}
