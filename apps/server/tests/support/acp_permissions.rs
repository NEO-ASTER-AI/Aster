use super::*;
use aster_protocol::{AcpDecision, AcpPermissionKind as Kind, Role};

async fn start() -> Server {
    Server::start_with(|root, _| {
        std::fs::write(
            root.join("agent.py"),
            include_str!("../../../../tests/acp_permissions.py"),
        )
        .unwrap();
    })
    .await
}

async fn send(server: &Server, prompt: &str) -> String {
    let session = server.session("acp").await;
    server
        .host()
        .call(Call::Submit {
            id: Uuid::new_v4().to_string(),
            session: session.clone(),
            prompt: prompt.to_owned(),
        })
        .await
        .unwrap();
    session
}

async fn pending(server: &Server, sid: &str, previous: Option<&str>) -> String {
    let history = server
        .wait(sid, |tasks| {
            tasks[0].approval.is_some() && tasks[0].approval.as_deref() != previous
        })
        .await;
    assert!(
        history[0]
            .approval_details
            .as_deref()
            .unwrap()
            .contains("example.txt")
    );
    let id = history[0].approval.clone().unwrap();
    let Reply::Inbox(notices) = server.host().call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert!(notices.iter().any(|notice| notice.session == sid
        && notice.reference.as_ref() == Some(&id)
        && notice.waiting));
    id
}

fn choose(id: &str, kind: Kind, option_id: &str) -> Call {
    Call::DecideAcp {
        id: id.to_owned(),
        choice: AcpDecision::Select {
            kind,
            option_id: option_id.into(),
        },
    }
}

async fn result(server: &Server, sid: &str, expected: &str) {
    let tasks = server
        .wait(sid, |tasks| {
            matches!(tasks[0].state.as_str(), "completed" | "failed")
        })
        .await;
    assert_eq!(tasks[0].state, "completed", "{:?}", tasks[0].error);
    assert_eq!(tasks[0].output, expected);
    assert!(tasks[0].approval.is_none());
    let Reply::Inbox(notices) = server.host().call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert!(!notices.iter().any(|n| n.session == sid && n.waiting));
}

#[tokio::test]
async fn exact_choice_is_scoped_to_one_request_redacted_and_audited() {
    let server = start().await;
    let admin = server.host();
    let reviewer = super::context::device(&server, Role::Reviewer).await;
    let operator = super::context::device(&server, Role::Operator).await;
    let viewer = super::context::device(&server, Role::Viewer).await;
    assert!(matches!(
        admin.call(Call::Status).await.unwrap(),
        Reply::Status {
            acp_permission_choices: true,
            ..
        }
    ));
    let sid = send(&server, "ALL_CHOICES TWO_REQUESTS").await;
    let id = pending(&server, &sid, None).await;
    let lasting = choose(&id, Kind::AllowAlways, "tool");
    for host in [&operator, &viewer] {
        assert!(host.call(lasting.clone()).await.is_err());
        assert!(
            host.call(choose(&id, Kind::AllowOnce, "once"))
                .await
                .is_err()
        );
        let Reply::History(tasks) = host
            .call(Call::History {
                session: sid.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(tasks[0].approval_details.is_none());
    }
    assert!(reviewer.call(lasting.clone()).await.is_err());
    // An allowed kind with a persistent ID must not bypass the role check.
    assert!(
        reviewer
            .call(choose(&id, Kind::AllowOnce, "tool"))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(choose(&id, Kind::RejectAlways, "tool"))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(choose(&id, Kind::AllowAlways, "unknown"))
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(admin.call(lasting.clone()), admin.call(lasting.clone()));
    assert_ne!(a.is_ok(), b.is_ok());
    let next = pending(&server, &sid, Some(&id)).await;
    assert!(admin.call(lasting).await.is_err());
    reviewer
        .call(choose(&next, Kind::RejectOnce, "no"))
        .await
        .unwrap();
    result(&server, &sid, "tool,no").await;
    let Reply::Audit(log) = admin.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert_eq!(
        log.iter()
            .filter(|row| row.target == id
                && row.action == "acp_allow_always"
                && row.actor == "admin")
            .count(),
        1
    );
    assert!(
        log.iter().any(|row| row.target == next
            && row.action == "acp_reject_once"
            && row.actor != "admin")
    );
    let events = Call::Events {
        session: Some(sid),
        after: 0,
        wait_ms: 0,
    };
    let Reply::Events(rows) = admin.call(events.clone()).await.unwrap() else {
        panic!()
    };
    let choices: Vec<_> = rows
        .iter()
        .filter(|row| row.kind == "AcpPermissionDecided")
        .collect();
    assert_eq!(choices.len(), 2);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&choices[0].text).unwrap()["choice"]["option_id"],
        "tool"
    );
    let Reply::Events(rows) = viewer.call(events).await.unwrap() else {
        panic!()
    };
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == "Redacted" && row.text.is_empty())
            .count(),
        4
    );
}

#[tokio::test]
async fn explicit_reject_always_cancel_and_duplicate_ids_are_distinct() {
    let server = start().await;
    let admin = server.host();
    let sid = send(&server, "DUPLICATE_IDS").await;
    let id = pending(&server, &sid, None).await;
    for kind in [Kind::AllowOnce, Kind::AllowAlways] {
        assert!(admin.call(choose(&id, kind, "server")).await.is_err());
    }
    admin
        .call(choose(&id, Kind::RejectAlways, "never"))
        .await
        .unwrap();
    result(&server, &sid, "never").await;
    let sid = send(&server, "PERSISTENT_ONLY").await;
    let id = pending(&server, &sid, None).await;
    admin
        .call(Call::DecideAcp {
            id,
            choice: AcpDecision::Cancel,
        })
        .await
        .unwrap();
    result(&server, &sid, "cancelled").await;
    let sid = send(&server, "TWO_ONCE").await;
    let id = pending(&server, &sid, None).await;
    admin
        .call(choose(&id, Kind::AllowOnce, "second"))
        .await
        .unwrap();
    result(&server, &sid, "second").await;
    let sid = send(&server, "INVALID_OPTIONS").await;
    result(&server, &sid, "cancelled").await;
}

#[tokio::test]
async fn legacy_decide_only_sends_an_unambiguous_once_option() {
    let server = start().await;
    for (prompt, allow, expected) in [
        ("ALL_CHOICES", true, "once"),
        ("ALL_CHOICES", false, "no"),
        ("PERSISTENT_ONLY", true, "cancelled"),
        ("PERSISTENT_ONLY", false, "cancelled"),
        ("TWO_ONCE", true, "cancelled"),
    ] {
        let sid = send(&server, prompt).await;
        let id = pending(&server, &sid, None).await;
        server
            .host()
            .call(Call::Decide { id, allow })
            .await
            .unwrap();
        result(&server, &sid, expected).await;
    }
}

#[tokio::test]
async fn explicit_choices_cannot_decide_workspace_approvals_or_cancelled_tasks() {
    let server = start().await;
    let admin = server.host();
    let sid = server.session("text").await;
    let Reply::Approval(request) = admin
        .call(workspace(
            &sid,
            Action::CreateFile {
                path: "unrelated.txt".into(),
                content: "data".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        admin
            .call(choose(&request.id, Kind::AllowAlways, "server"))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(Call::DecideAcp {
                id: request.id.clone(),
                choice: AcpDecision::Cancel
            })
            .await
            .is_err()
    );
    assert_eq!(approvals(&admin, &sid).await[0].state, "pending");
    admin
        .call(Call::Decide {
            id: request.id,
            allow: false,
        })
        .await
        .unwrap();
    let sid = send(&server, "ALL_CHOICES").await;
    let id = pending(&server, &sid, None).await;
    let Reply::History(tasks) = admin
        .call(Call::History {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    admin
        .call(Call::Cancel {
            id: tasks[0].id.clone(),
        })
        .await
        .unwrap();
    assert!(
        admin
            .call(choose(&id, Kind::AllowAlways, "server"))
            .await
            .is_err()
    );
    server.wait(&sid, |t| t[0].state == "cancelled").await;
}
