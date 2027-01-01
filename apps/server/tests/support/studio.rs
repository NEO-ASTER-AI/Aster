use super::*;
use aster_protocol::{
    ArtifactAction as Doc, FlowAction as Flow, FlowRun, Format, Node, Role, SharedRead, Step,
    Workflow,
};
fn flow(action: Flow) -> Call {
    Call::Workflow { action }
}
fn doc(action: Doc) -> Call {
    Call::Artifact { action }
}
fn node(key: &str, next: Option<&str>, step: Step) -> Node {
    Node {
        key: key.into(),
        next: next.map(str::to_owned),
        step,
    }
}
pub(super) async fn wait_run(host: &Host, id: &str, state: &str) -> FlowRun {
    timeout(Duration::from_secs(8), async {
        loop {
            let Reply::RunDetail { run, .. } = host
                .call(flow(Flow::Inspect { run: id.into() }))
                .await
                .unwrap()
            else {
                panic!()
            };
            if run.state == state {
                return run;
            }
            assert!(
                !matches!(run.state.as_str(), "failed" | "cancelled" | "completed"),
                "{run:?}"
            );
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn durable_workflow_restarts_at_gate_and_uses_snapshot() {
    let mut s = Server::start().await;
    let h = s.host();
    let sid = s.session("text").await;
    let w = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Review".into(),
        revision: 0,
        nodes: vec![
            node(
                "code",
                Some("gate"),
                Step::Agent {
                    agent: "text".into(),
                    prompt: "task: {{input}}".into(),
                },
            ),
            node(
                "gate",
                Some("question"),
                Step::Approval {
                    message: "Proceed?".into(),
                    on_deny: None,
                },
            ),
            node(
                "question",
                Some("choose"),
                Step::Question {
                    question: "Specify output".into(),
                },
            ),
            node(
                "choose",
                Some("markdown"),
                Step::Condition {
                    contains: "yes".into(),
                    otherwise: "text".into(),
                },
            ),
            node(
                "markdown",
                None,
                Step::Artifact {
                    title: "Published".into(),
                    format: Format::Markdown,
                },
            ),
            node(
                "text",
                None,
                Step::Artifact {
                    title: "Other".into(),
                    format: Format::Text,
                },
            ),
        ],
    };
    let save = flow(Flow::Save {
        workflow: w.clone(),
    });
    assert!(!Role::Operator.permits(&save));
    let Reply::Workflow(mut saved) = h.call(save.clone()).await.unwrap() else {
        panic!()
    };
    assert_eq!(saved.revision, 1);
    assert!(h.call(save).await.is_err());
    let id = Uuid::new_v4().to_string();
    let start = flow(Flow::Start {
        id: w.id,
        session: sid.clone(),
        input: "example".into(),
        request_id: id.clone(),
    });
    h.call(start.clone()).await.unwrap();
    h.call(start).await.unwrap();
    let gate = wait_run(&h, &id, "approval").await;
    assert!(gate.output.contains("task: example"));
    assert!(
        h.call(Call::Archive {
            session: sid.clone(),
            archived: true
        })
        .await
        .is_err()
    );
    saved.nodes[4].step = Step::Artifact {
        title: "changed".into(),
        format: Format::Slides,
    };
    h.call(flow(Flow::Save { workflow: saved })).await.unwrap();
    h.call(flow(Flow::Pause {
        run: id.clone(),
        paused: true,
    }))
    .await
    .unwrap();
    s.process.kill().unwrap();
    s.process.wait().unwrap();
    s.process = Server::spawn(&s.dir, &s.token);
    s.ready().await;
    let h = s.host();
    let restarted = wait_run(&h, &id, "approval").await;
    assert!(restarted.paused);
    assert_eq!(gate.approval, restarted.approval);
    let decide = Call::Decide {
        id: gate.approval.unwrap(),
        allow: true,
    };
    h.call(decide.clone()).await.unwrap();
    assert!(h.call(decide).await.is_err());
    h.call(flow(Flow::Pause {
        run: id.clone(),
        paused: false,
    }))
    .await
    .unwrap();
    let ask = wait_run(&h, &id, "question").await;
    let answer = flow(Flow::Answer {
        run: id.clone(),
        node: ask.node.unwrap(),
        text: "yes please".into(),
    });
    h.call(answer.clone()).await.unwrap();
    assert!(h.call(answer).await.is_err());
    wait_run(&h, &id, "completed").await;
    let Reply::Artifacts(items) = h.call(doc(Doc::List { session: Some(sid) })).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Published");
    assert_eq!(items[0].format, Format::Markdown);
    let Reply::RunDetail { steps, .. } = h.call(flow(Flow::Inspect { run: id })).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(steps.iter().filter(|s| s.state == "running").count(), 1);
    assert_eq!(steps.last().unwrap().reference.as_ref(), Some(&items[0].id));
    assert!(matches!(
        &steps.last().unwrap().target,
        Some(aster_protocol::RunTarget::Artifact { title }) if title == "Published"
    ));
    assert!(steps.iter().any(|step| matches!(
        &step.target,
        Some(aster_protocol::RunTarget::Agent { session: Some(session), .. }) if !session.is_empty()
    )));
}

#[tokio::test]
async fn deny_alternate_cancel_and_invalid_output_do_not_stall_workflows() {
    let s = Server::start().await;
    let h = s.host();
    let session = s.session("text").await;
    let w = Workflow {
        id: Uuid::new_v4().to_string(),
        name: "Control".into(),
        revision: 0,
        nodes: vec![
            node(
                "review",
                Some("invalid"),
                Step::Approval {
                    message: "Save?".into(),
                    on_deny: Some("other".into()),
                },
            ),
            node(
                "invalid",
                None,
                Step::Artifact {
                    title: "Shape".into(),
                    format: Format::Canvas,
                },
            ),
            node(
                "other",
                None,
                Step::Question {
                    question: "Reason".into(),
                },
            ),
        ],
    };
    h.call(flow(Flow::Save {
        workflow: w.clone(),
    }))
    .await
    .unwrap();
    for (allow, state) in [(true, "failed"), (false, "question"), (false, "cancelled")] {
        let run = Uuid::new_v4().to_string();
        h.call(flow(Flow::Start {
            id: w.id.clone(),
            session: session.clone(),
            input: "not a canvas".into(),
            request_id: run.clone(),
        }))
        .await
        .unwrap();
        let gate = wait_run(&h, &run, "approval").await.approval.unwrap();
        let decide = Call::Decide { id: gate, allow };
        if state == "cancelled" {
            h.call(flow(Flow::Cancel { run: run.clone() }))
                .await
                .unwrap();
            assert!(h.call(decide).await.is_err());
        } else {
            h.call(decide).await.unwrap();
        }
        wait_run(&h, &run, state).await;
    }
    let Reply::Artifacts(items) = h.call(doc(Doc::List { session: None })).await.unwrap() else {
        panic!()
    };
    assert!(items.is_empty());
}

#[tokio::test]
async fn artifact_versions_annotations_and_protected_sharing() {
    let s = Server::start().await;
    let h = s.host();
    let session = s.session("text").await;
    let write = |id, expected, content: &str| {
        doc(Doc::Save {
            session: session.clone(),
            id,
            expected,
            title: "笔记".into(),
            format: Format::Markdown,
            content: content.into(),
        })
    };
    let Reply::Revision(v) = h.call(write(None, 0, "# One")).await.unwrap() else {
        panic!()
    };
    let id = v.artifact.id;
    let next = write(Some(id.clone()), 1, "# Two");
    let (a, b) = tokio::join!(h.call(next.clone()), h.call(next));
    assert_ne!(a.is_ok(), b.is_ok());
    let Reply::Revision(v) = h
        .call(doc(Doc::Comment {
            id: id.clone(),
            version: 1,
            anchor: "L1".into(),
            body: "internal note".into(),
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Revision(v) = h
        .call(doc(Doc::Resolve {
            comment: v.comments[0].id.clone(),
            resolved: true,
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(v.comments[0].resolved);
    let Reply::Revision(head) = h
        .call(doc(Doc::Read {
            id: id.clone(),
            version: None,
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(head.comments.is_empty());
    assert_eq!(head.content, "# Two");
    let Reply::Inbox(notices) = h.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert_eq!(notices[0].reference.as_ref(), Some(&id));
    assert_eq!(notices[0].version, Some(1));
    let publish = |password| {
        doc(Doc::Publish {
            id: id.clone(),
            version: 1,
            expires_in: 300,
            password: Some(password),
        })
    };
    assert!(h.call(publish("short".into())).await.is_err());
    let password = Uuid::new_v4().to_string();
    assert!(!Role::Maintainer.permits(&publish(password.clone())));
    let Reply::Published { share, key } = h.call(publish(password.clone())).await.unwrap() else {
        panic!()
    };
    assert!(share.protected);
    let guest = Host::new(&s.url, String::new()).unwrap();
    let read = |password| SharedRead {
        key: key.clone(),
        password,
    };
    assert!(guest.read_share(read(None)).await.is_err());
    assert!(guest.read_share(read(Some("wrong".into()))).await.is_err());
    let published = guest
        .read_share(read(Some(password.clone())))
        .await
        .unwrap();
    assert_eq!(published.content, "# One");
    let value = serde_json::to_value(published).unwrap();
    assert!(value.get("comments").is_none() && value.get("session").is_none());
    let Reply::Shares(entries) = h.call(doc(Doc::Revoke { share: share.id })).await.unwrap() else {
        panic!()
    };
    assert!(entries[0].revoked);
    assert!(guest.read_share(read(Some(password))).await.is_err());
}
