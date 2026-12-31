use super::*;
use aster_protocol::{Answers, FlowAction as Flow, Node, Notice, QuestionAction, Step, Workflow};

fn answer(task: &Task, action: QuestionAction, values: Answers) -> Call {
    Call::AnswerQuestion {
        session: task.session.clone(),
        task: task.id.clone(),
        id: task.questions.last().unwrap().id.clone(),
        action,
        values,
    }
}

async fn inbox(host: &Host) -> Vec<Notice> {
    let Reply::Inbox(notices) = host.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    notices
}

fn notice<'a>(notices: &'a [Notice], kind: &str, reference: &str) -> &'a Notice {
    notices
        .iter()
        .find(|notice| notice.kind == kind && notice.reference.as_deref() == Some(reference))
        .unwrap_or_else(|| panic!("missing {kind} notice for {reference}"))
}

#[tokio::test]
async fn inbox_projects_question_and_approval_targets_through_resolution() {
    let server = Server::start().await;
    let host = server.host();
    let submit = |session: &str, prompt: &str| Call::Submit {
        session: session.into(),
        id: Uuid::new_v4().to_string(),
        prompt: prompt.into(),
    };

    let question_session = server.session("ask").await;
    host.call(submit(&question_session, "decline"))
        .await
        .unwrap();
    let first = server
        .wait(&question_session, |items| {
            items.len() == 1 && !items[0].questions.is_empty()
        })
        .await
        .remove(0);
    let first_question = first.questions[0].id.clone();
    host.call(answer(&first, QuestionAction::Decline, Answers::new()))
        .await
        .unwrap();
    server
        .wait(&question_session, |items| items[0].state == "completed")
        .await;
    assert!(
        host.call(answer(&first, QuestionAction::Decline, Answers::new()))
            .await
            .is_err()
    );

    host.call(submit(&question_session, "decline"))
        .await
        .unwrap();
    let second = server
        .wait(&question_session, |items| {
            items.len() == 2 && !items[1].questions.is_empty()
        })
        .await
        .remove(1);
    let second_question = second.questions[0].id.clone();
    let notices = inbox(&host).await;
    assert!(!notice(&notices, "AgentQuestion", &first_question).waiting);
    assert!(notice(&notices, "AgentQuestion", &second_question).waiting);
    host.call(answer(
        &second,
        QuestionAction::Accept,
        Answers::from([("scope".into(), vec!["both".into()])]),
    ))
    .await
    .unwrap();
    server
        .wait(&question_session, |items| items[1].state == "completed")
        .await;
    let notices = inbox(&host).await;
    assert!(!notice(&notices, "AgentQuestion", &first_question).waiting);
    assert!(!notice(&notices, "AgentQuestion", &second_question).waiting);

    let workspace_session = server.session("text").await;
    std::fs::write(server.dir.path().join("project/file.txt"), "before\n").unwrap();
    let Reply::Approval(pending) = host
        .call(workspace(
            &workspace_session,
            Action::Write {
                path: "file.txt".into(),
                content: "after\n".into(),
                expected: "before\n".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    let notices = inbox(&host).await;
    assert!(notice(&notices, "PermissionRequested", &pending.id).waiting);
    let Reply::Approvals(rows) = host
        .call(Call::Approvals {
            session: workspace_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        rows.iter()
            .filter(|row| row.id == pending.id && row.state == "pending")
            .count(),
        1
    );
    let Reply::History(tasks) = host
        .call(Call::History {
            session: workspace_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        tasks
            .iter()
            .all(|task| task.approval.as_deref() != Some(pending.id.as_str()))
    );
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    assert!(
        host.call(Call::Decide {
            id: pending.id.clone(),
            allow: true,
        })
        .await
        .is_err()
    );
    let notices = inbox(&host).await;
    assert!(!notice(&notices, "PermissionRequested", &pending.id).waiting);

    let task_approval_session = server.session("acp").await;
    host.call(submit(&task_approval_session, "permission"))
        .await
        .unwrap();
    let pending = server
        .wait(&task_approval_session, |items| items[0].approval.is_some())
        .await;
    let approval_id = pending[0].approval.clone().unwrap();
    let notices = inbox(&host).await;
    assert!(notice(&notices, "PermissionRequested", &approval_id).waiting);
    let Reply::History(tasks) = host
        .call(Call::History {
            session: task_approval_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        tasks
            .iter()
            .filter(|task| task.approval.as_deref() == Some(approval_id.as_str()))
            .count(),
        1
    );
    let Reply::Approvals(rows) = host
        .call(Call::Approvals {
            session: task_approval_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(rows.iter().all(|row| row.id != approval_id));
    host.call(Call::Decide {
        id: approval_id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    server
        .wait(&task_approval_session, |items| {
            items[0].state == "completed"
        })
        .await;
    let notices = inbox(&host).await;
    assert!(!notice(&notices, "PermissionRequested", &approval_id).waiting);
}

#[tokio::test]
async fn inbox_keeps_paused_workflow_question_waiting_until_answered() {
    let server = Server::start().await;
    let host = server.host();
    let session = server.session("text").await;
    let workflow = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Inbox".into(),
        revision: 0,
        nodes: vec![
            Node {
                key: "ask".into(),
                next: Some("follow".into()),
                step: Step::Question {
                    question: "Continue?".into(),
                },
            },
            Node {
                key: "follow".into(),
                next: None,
                step: Step::Question {
                    question: "Next?".into(),
                },
            },
        ],
    };
    let flow_id = workflow.id.clone();
    host.call(Call::Workflow {
        action: Flow::Save { workflow },
    })
    .await
    .unwrap();
    let run = Uuid::new_v4().to_string();
    host.call(Call::Workflow {
        action: Flow::Start {
            id: flow_id,
            session: session.clone(),
            input: "input".into(),
            request_id: run.clone(),
        },
    })
    .await
    .unwrap();
    let wait_run = |state: &'static str, node: Option<&'static str>| {
        let host = server.host();
        let run = run.clone();
        async move {
            timeout(Duration::from_secs(5), async {
                loop {
                    let Reply::RunDetail { run: current, .. } = host
                        .call(Call::Workflow {
                            action: Flow::Inspect { run: run.clone() },
                        })
                        .await
                        .unwrap()
                    else {
                        panic!()
                    };
                    if current.state == state
                        && node.is_none_or(|node| current.node.as_deref() == Some(node))
                    {
                        break;
                    }
                    sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
        }
    };
    let questions = |notices: &[Notice]| {
        notices
            .iter()
            .filter(|notice| {
                notice.kind == "WorkflowQuestion"
                    && notice.reference.as_deref() == Some(run.as_str())
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    wait_run("question", Some("ask")).await;
    let Reply::RunDetail { run: current, .. } = host
        .call(Call::Workflow {
            action: Flow::Inspect { run: run.clone() },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(current.id, run);
    assert_eq!(current.session, session);
    assert_eq!(current.state, "question");
    assert_eq!(current.node.as_deref(), Some("ask"));
    assert_eq!(current.question.as_deref(), Some("Continue?"));
    assert!(!current.paused);
    let notices = inbox(&host).await;
    let rows = questions(&notices);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].waiting);
    host.call(Call::Workflow {
        action: Flow::Pause {
            run: run.clone(),
            paused: true,
        },
    })
    .await
    .unwrap();
    let notices = inbox(&host).await;
    let rows = questions(&notices);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].waiting);
    assert!(
        host.call(Call::Workflow {
            action: Flow::Answer {
                run: run.clone(),
                node: "ask".into(),
                text: "yes".into(),
            },
        })
        .await
        .is_err()
    );
    host.call(Call::Workflow {
        action: Flow::Pause {
            run: run.clone(),
            paused: false,
        },
    })
    .await
    .unwrap();
    assert!(
        host.call(Call::Workflow {
            action: Flow::Answer {
                run: run.clone(),
                node: "changed".into(),
                text: "yes".into(),
            },
        })
        .await
        .is_err()
    );
    host.call(Call::Workflow {
        action: Flow::Answer {
            run: run.clone(),
            node: "ask".into(),
            text: "yes".into(),
        },
    })
    .await
    .unwrap();
    wait_run("question", Some("follow")).await;
    let Reply::RunDetail { run: current, .. } = host
        .call(Call::Workflow {
            action: Flow::Inspect { run: run.clone() },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(current.node.as_deref(), Some("follow"));
    assert_eq!(current.question.as_deref(), Some("Next?"));
    let notices = inbox(&host).await;
    let rows = questions(&notices);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].waiting, "latest WorkflowQuestion event is waiting");
    assert!(
        !rows[1].waiting,
        "older WorkflowQuestion event for the same run is not waiting"
    );
    host.call(Call::Workflow {
        action: Flow::Pause {
            run: run.clone(),
            paused: true,
        },
    })
    .await
    .unwrap();
    let notices = inbox(&host).await;
    let rows = questions(&notices);
    assert_eq!(rows.len(), 2);
    assert!(rows[0].waiting, "paused latest question stays waiting");
    assert!(!rows[1].waiting);
    assert!(
        host.call(Call::Workflow {
            action: Flow::Answer {
                run: run.clone(),
                node: "follow".into(),
                text: "next".into(),
            },
        })
        .await
        .is_err()
    );
    host.call(Call::Workflow {
        action: Flow::Pause {
            run: run.clone(),
            paused: false,
        },
    })
    .await
    .unwrap();
    host.call(Call::Workflow {
        action: Flow::Answer {
            run: run.clone(),
            node: "follow".into(),
            text: "next".into(),
        },
    })
    .await
    .unwrap();
    wait_run("completed", None).await;
    let notices = inbox(&host).await;
    assert!(questions(&notices).iter().all(|notice| !notice.waiting));
    assert!(!notice(&notices, "WorkflowCompleted", &run).waiting);
}

#[tokio::test]
async fn inbox_direct_roles_keep_operator_and_viewer_read_only() {
    use aster_protocol::Role;
    let server = Server::start().await;
    let admin = server.host();
    let operator = super::context::device(&server, Role::Operator).await;
    let viewer = super::context::device(&server, Role::Viewer).await;

    let session = server.session("ask").await;
    admin
        .call(Call::Submit {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "decline".into(),
        })
        .await
        .unwrap();
    let task = server
        .wait(&session, |items| {
            items.len() == 1 && !items[0].questions.is_empty()
        })
        .await
        .remove(0);
    let question = task.questions[0].id.clone();
    let Reply::History(history) = operator
        .call(Call::History {
            session: session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        history
            .iter()
            .flat_map(|task| &task.questions)
            .filter(|item| item.id == question && item.state == "pending")
            .count(),
        1
    );
    let Reply::History(history) = viewer
        .call(Call::History {
            session: session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(history.iter().all(|task| task.questions.is_empty()));
    assert!(
        viewer
            .call(answer(&task, QuestionAction::Decline, Answers::new()))
            .await
            .is_err()
    );
    assert!(
        operator
            .call(Call::Decide {
                id: "unrelated".into(),
                allow: true,
            })
            .await
            .is_err()
    );
    operator
        .call(answer(&task, QuestionAction::Decline, Answers::new()))
        .await
        .unwrap();
    server
        .wait(&session, |items| items[0].state == "completed")
        .await;

    let workspace_session = server.session("text").await;
    std::fs::write(server.dir.path().join("project/file.txt"), "before\n").unwrap();
    let Reply::Approval(pending) = operator
        .call(workspace(
            &workspace_session,
            Action::Write {
                path: "file.txt".into(),
                content: "after\n".into(),
                expected: "before\n".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Approvals(rows) = operator
        .call(Call::Approvals {
            session: workspace_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        rows.iter()
            .filter(|row| row.id == pending.id && row.state == "pending")
            .count(),
        1
    );
    let Reply::Approvals(rows) = viewer
        .call(Call::Approvals {
            session: workspace_session.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(rows.iter().all(|row| row.details.is_empty()));
    assert!(
        operator
            .call(Call::Decide {
                id: pending.id.clone(),
                allow: true,
            })
            .await
            .is_err()
    );
    assert!(
        viewer
            .call(Call::Decide {
                id: pending.id.clone(),
                allow: true,
            })
            .await
            .is_err()
    );
    admin
        .call(Call::Decide {
            id: pending.id.clone(),
            allow: false,
        })
        .await
        .unwrap();
    assert!(
        admin
            .call(Call::Decide {
                id: pending.id,
                allow: true,
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn later_is_private_per_device_and_advertised_by_status() {
    use aster_protocol::Role;
    use std::time::{SystemTime, UNIX_EPOCH};
    let server = Server::start().await;
    let admin = server.host();
    let Reply::Status { later, now, .. } = admin.call(Call::Status).await.unwrap() else {
        panic!()
    };
    assert!(later);
    let system_now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!((now - system_now).abs() <= 60, "status clock drifted");
    let viewer = super::context::device(&server, Role::Viewer).await;
    let session = server.session("text").await;
    admin
        .call(Call::Submit {
            session: session.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "hello".into(),
        })
        .await
        .unwrap();
    server
        .wait(&session, |items| {
            items.len() == 1 && items[0].state == "completed"
        })
        .await;
    let notices = inbox(&admin).await;
    let seq = notices
        .iter()
        .find(|notice| notice.kind == "TaskCompleted")
        .unwrap()
        .seq;
    let until = now + 3_600;
    viewer
        .call(Call::Later {
            seq,
            until: Some(until),
        })
        .await
        .unwrap();
    assert!(
        viewer
            .call(Call::Later {
                seq,
                until: Some(now - 1),
            })
            .await
            .is_err()
    );
    let Reply::Snoozed(items) = viewer.call(Call::LaterList).await.unwrap() else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].seq, seq);
    assert_eq!(items[0].snooze_until, Some(until));
    assert!(inbox(&viewer).await.iter().all(|notice| notice.seq != seq));
    assert!(inbox(&admin).await.iter().any(|notice| notice.seq == seq));
    viewer.call(Call::Later { seq, until: None }).await.unwrap();
    viewer.call(Call::Later { seq, until: None }).await.unwrap();
    let Reply::Snoozed(items) = viewer.call(Call::LaterList).await.unwrap() else {
        panic!()
    };
    assert!(items.is_empty());
    assert!(inbox(&viewer).await.iter().any(|notice| notice.seq == seq));
}
