use super::*;
use aster_protocol::{Answers, Enrollment, QuestionAction as Action, Role};

async fn ask(server: &Server, agent: &str, prompt: &str) -> Task {
    let session = server.session(agent).await;
    server
        .host()
        .call(Call::Submit {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: prompt.into(),
        })
        .await
        .unwrap();
    let task = server
        .wait(&session, |v| {
            !v[0].questions.is_empty() || v[0].state == "failed"
        })
        .await
        .remove(0);
    assert_eq!(task.questions.len(), 1, "{:?}", task.error);
    assert!(!task.steerable);
    task
}

fn answer(task: &Task, action: Action, values: Answers) -> Call {
    Call::AnswerQuestion {
        session: task.session.clone(),
        task: task.id.clone(),
        id: task.questions.last().unwrap().id.clone(),
        action,
        values,
    }
}

async fn end(server: &Server, task: &Task) -> Task {
    let done = server
        .wait(&task.session, |v| {
            matches!(v[0].state.as_str(), "failed" | "completed")
        })
        .await
        .remove(0);
    assert_eq!(done.state, "completed", "{:?}", done.error);
    done
}

#[tokio::test]
async fn acp_typed_form_one_winner_no_persisted_answers() {
    let server = Server::start().await;
    let host = server.host();
    let task = ask(&server, "ask", "typed").await;
    let question = &task.questions[0];
    assert_eq!(question.agent, "ask");
    assert_eq!(
        question
            .form
            .fields
            .iter()
            .find(|f| f.key == "merge")
            .unwrap()
            .initial,
        ["false"]
    );
    let Reply::Board(cards) = host.call(Call::Board).await.unwrap() else {
        panic!()
    };
    assert_eq!(cards[0].questions, 1);
    assert!(cards[0].question_run.is_none());
    let Reply::Inbox(inbox) = host.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert_eq!(inbox[0].kind, "AgentQuestion");
    assert!(
        host.call(Call::Steer {
            session: task.session.clone(),
            task: task.id.clone(),
            id: Uuid::new_v4().to_string(),
            text: "while waiting".into()
        })
        .await
        .is_err()
    );
    let values: Answers = serde_json::from_value(serde_json::json!({
        "scope":["both"],"merge":["false"],"quantity":["7"],"scale":["-0.25"],
        "tags":["Y","Z"],"title":["transient-user-input"]
    }))
    .unwrap();
    for (name, samples) in [
        ("quantity", vec!["1.0"]),
        ("quantity", vec!["10"]),
        ("tags", vec!["X", "X"]),
        ("tags", vec!["X", "Y", "Z"]),
        ("tags", vec!["unlisted"]),
        ("merge", vec!["yes"]),
        ("scale", vec!["NaN"]),
        ("scope", vec!["docs", "both"]),
        ("scope", vec!["other"]),
        ("scope", vec![]),
        ("unknown", vec!["x"]),
        ("title", vec!["password=unsafe-sample"]),
    ] {
        let mut bad = values.clone();
        bad.insert(name.into(), samples.into_iter().map(String::from).collect());
        assert!(
            host.call(answer(&task, Action::Accept, bad)).await.is_err(),
            "{name}"
        );
    }
    for idx in 0..3 {
        let mut stale = answer(&task, Action::Accept, values.clone());
        if let Call::AnswerQuestion {
            session, task, id, ..
        } = &mut stale
        {
            [session, task, id][idx].clear();
        }
        assert!(host.call(stale).await.is_err());
    }
    assert!(
        host.call(answer(&task, Action::Cancel, values.clone()))
            .await
            .is_err()
    );
    let good = answer(&task, Action::Accept, values);
    let other = server.host();
    let (left, right) = tokio::join!(host.call(good.clone()), other.call(good));
    assert_ne!(left.is_ok(), right.is_ok());
    let done = end(&server, &task).await;
    assert_eq!(done.questions[0].state, "accepted");
    assert_eq!(done.output, "answer verified");
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(task.session),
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
            .filter(|e| e.kind == "AgentQuestionResolved")
            .count(),
        1
    );
    assert!(
        events
            .iter()
            .all(|e| !e.text.contains("transient-user-input"))
    );
    let path = server.dir.path();
    aster_storage::copy_database(&path.join("runtime.sqlite"), &path.join("backup"), false)
        .unwrap();
    for file in ["runtime.sqlite", "runtime.sqlite-wal", "backup"] {
        let bytes = std::fs::read(path.join(file)).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains("transient-user-input"),
            "{file}"
        );
    }
}

#[tokio::test]
async fn viewer_cannot_see_form_or_reply_and_operator_can_dismiss() {
    let server = Server::start().await;
    let admin = server.host();
    let Reply::Invitation(invite) = admin
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!()
    };
    let key = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "reader".into(),
        })
        .await
        .unwrap();
    admin
        .call(Call::AuthorizeDevice {
            id: key.id.clone(),
            fingerprint: key.fingerprint,
        })
        .await
        .unwrap();
    let client = Host::new(&server.url, key.token).unwrap();
    for (prompt, action, state) in [
        ("decline", Action::Decline, "declined"),
        ("cancel", Action::Cancel, "cancelled"),
    ] {
        let task = ask(&server, "ask", prompt).await;
        let dismiss = answer(&task, action, Answers::new());
        if action == Action::Decline {
            let Reply::History(items) = client
                .call(Call::History {
                    session: task.session.clone(),
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            assert!(items[0].questions.is_empty());
            assert!(client.call(dismiss.clone()).await.is_err());
            admin
                .call(Call::DeviceRole {
                    id: key.id.clone(),
                    role: Role::Operator,
                })
                .await
                .unwrap();
        }
        client.call(dismiss.clone()).await.unwrap();
        assert_eq!(end(&server, &task).await.questions[0].state, state);
        assert!(client.call(dismiss).await.is_err());
    }
}

#[tokio::test]
async fn cancellation_and_restart_expire_pending_questions() {
    let mut server = Server::start().await;
    for restart in [false, true] {
        let task = ask(&server, "ask", "review").await;
        if restart {
            server.process.kill().unwrap();
            server.process.wait().unwrap();
            server.process = Server::spawn(&server.dir, &server.token);
            server.ready().await;
        } else {
            server
                .host()
                .call(Call::Cancel {
                    id: task.id.clone(),
                })
                .await
                .unwrap();
        }
        let stopped = server
            .wait(&task.session, |v| {
                matches!(v[0].state.as_str(), "interrupted" | "cancelled")
            })
            .await;
        assert_eq!(stopped[0].questions[0].state, "interrupted");
        assert!(
            server
                .host()
                .call(answer(&task, Action::Cancel, Answers::new()))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn codex_questions_free_text_and_skip_only_in_current_turn() {
    let server = Server::start().await;
    let task = ask(&server, "app", "questions").await;
    assert!(task.questions[0].form.fields[0].free_text);
    let submit = answer(
        &task,
        Action::Accept,
        Answers::from([("project".into(), vec!["new".into()])]),
    );
    server.host().call(submit).await.unwrap();
    let second = server
        .wait(&task.session, |v| {
            v[0].questions.len() == 2 || v[0].state == "failed"
        })
        .await
        .remove(0);
    assert_eq!(second.questions.len(), 2, "{:?}", second.error);
    server
        .host()
        .call(answer(&second, Action::Decline, Answers::new()))
        .await
        .unwrap();
    assert_eq!(end(&server, &task).await.output, "begin-reviewed");
}

#[tokio::test]
async fn acp_progress_replays_while_blocked_then_survives_restart_and_fork() {
    use aster_protocol::ActivityState::*;
    let mut server = Server::start().await;
    let task = ask(&server, "ask", "progress").await;
    assert_eq!(task.progress.plan.len(), 4);
    assert_eq!(task.progress.plan[1].state, Running);
    assert_eq!(task.progress.plan[1].priority.as_deref(), Some("high"));
    assert_eq!(
        task.progress
            .tools
            .iter()
            .map(|t| (t.kind.as_str(), t.state))
            .collect::<Vec<_>>(),
        [
            ("search", Completed),
            ("read", Completed),
            ("exec", Running)
        ]
    );
    let sid = task.session.clone();
    let events = |after| Call::Events {
        session: Some(sid.clone()),
        after,
        wait_ms: 0,
    };
    let Reply::Events(before) = server.host().call(events(0)).await.unwrap() else {
        panic!()
    };
    // Option B keeps compact tool notifications in `events`; raw toolCallIds and
    // rawInput never land there, while titles/details live in the snapshot items.
    assert!(
        before
            .iter()
            .all(|e| !e.text.contains("internal-marker-") && !e.text.contains("rawInput"))
    );
    assert!(
        before
            .iter()
            .any(|e| e.kind == "ToolCallUpdated" && e.text.contains("running"))
    );
    let cursor = before.last().unwrap().seq;
    let values = Answers::from([("scope".into(), vec!["both".into()])]);
    server
        .host()
        .call(answer(&task, Action::Accept, values))
        .await
        .unwrap();
    let done = end(&server, &task).await;
    assert!(done.progress.plan.iter().all(|s| s.state == Completed));
    assert!(done.progress.tools.iter().all(|t| t.state == Completed));
    // Plan _meta is still excluded, whereas Option B persists tool names and args
    // in Progress.items. Raw external toolCallIds are hashed and stay absent.
    assert!(
        done.progress
            .plan
            .iter()
            .all(|s| !s.text.contains("internal-marker"))
    );
    assert_eq!(done.progress.items.len(), 3);
    assert!(done.progress.items.iter().all(|item| matches!(
        item,
        aster_protocol::ProgressItem::Tool { name, input, .. }
            if name.as_deref() == Some("internal-marker")
                && input.as_deref().unwrap_or_default().contains("cmd")
    )));
    let expected = serde_json::to_string(&done.progress).unwrap();
    assert!(!expected.contains("internal-marker-"));
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let Reply::Events(after) = server.host().call(events(cursor)).await.unwrap() else {
        panic!()
    };
    assert!(after.iter().all(|e| e.seq > cursor
        && !e.text.contains("internal-marker-")
        && !e.text.contains("rawInput")));
    assert_eq!(after.iter().filter(|e| e.kind == "PlanUpdated").count(), 1);
    let Reply::Session(fork) = server
        .host()
        .call(Call::Fork {
            session: sid.clone(),
            title: "review".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    for session in [sid, fork.id] {
        let copy = server.wait(&session, |v| v.len() == 1).await;
        assert_eq!(serde_json::to_string(&copy[0].progress).unwrap(), expected);
    }
    // Both event pages above cover the persisted log; reopening the store and
    // comparing snapshots above proves the timeline round-trips from disk.
}
