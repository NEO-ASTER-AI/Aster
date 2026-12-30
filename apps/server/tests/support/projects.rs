use super::*;
use aster_protocol::{
    BranchKind, FlowAction, GitView, MemoryAction, MemoryScope, Node, Session, Step, Workflow,
};
use std::{fmt::Write, fs, path::Path};

fn configure(root: &Path, config: &mut String) {
    for id in ["north", "south"] {
        let cwd = root.join(id);
        fs::create_dir(&cwd).unwrap();
        fs::write(cwd.join("marker.txt"), id).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(&cwd)
                .status()
                .unwrap()
                .success()
        );
        fs::write(cwd.join(format!("{id}.txt")), id).unwrap();
        writeln!(
            config,
            r#"
[projects.{id}]
cwd="{}"
agents=["reader"]
"#,
            cwd.display()
        )
        .unwrap();
    }
    fs::write(root.join("project/marker.txt"), "default").unwrap();
    writeln!(
        config,
        r#"
[agents.reader]
program="/bin/sh"
args=["-c", "cat >/dev/null; cat marker.txt"]
protocol="text"
cwd="{}"
timeout_secs=5
[access.reader]
read_files=true
write_files=true
git=true
"#,
        root.join("project").display()
    )
    .unwrap();
}

fn create(project: Option<&str>, agent: &str) -> Call {
    Call::Create {
        title: "Scoped work".into(),
        agent: agent.into(),
        project: project.map(str::to_owned),
    }
}

async fn create_session(host: &Host, project: Option<&str>) -> Session {
    let Reply::Session(session) = host.call(create(project, "reader")).await.unwrap() else {
        panic!()
    };
    assert_eq!(session.project.as_deref(), project);
    session
}

fn read(sid: &str) -> Call {
    workspace(
        sid,
        Action::Read {
            path: "marker.txt".into(),
        },
    )
}

#[tokio::test]
async fn project_roots_follow_sessions_workflows_and_restarts() {
    let mut server = Server::start_with(configure).await;
    let host = server.host();
    let Reply::Status { projects, .. } = host.call(Call::Status).await.unwrap() else {
        panic!();
    };
    assert_eq!(
        projects.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["north", "south"]
    );
    assert!(host.call(create(Some("north"), "text")).await.is_err());
    assert!(host.call(create(Some("../south"), "reader")).await.is_err());
    let north = create_session(&host, Some("north")).await;
    let south = create_session(&host, Some("south")).await;
    let legacy = create_session(&host, None).await;
    for (session, expected) in [(&north, "north"), (&south, "south"), (&legacy, "default")] {
        assert!(
            matches!(host.call(read(&session.id)).await.unwrap(), Reply::Text(text) if text == expected)
        );
        host.call(submit(&session.id)).await.unwrap();
        let tasks = server
            .wait(&session.id, |items| items[0].state == "completed")
            .await;
        assert_eq!(tasks[0].output, expected);
    }
    assert!(matches!(
        host.call(workspace(&north.id, Action::GitStatus)).await.unwrap(),
        Reply::Text(text) if text.contains("north.txt") && !text.contains("south.txt")
    ));
    let observe = |revision| {
        workspace(
            &north.id,
            Action::ObserveGit {
                view: GitView::Status,
                revision,
            },
        )
    };
    let Reply::GitSnapshot {
        revision,
        text: Some(text),
    } = host.call(observe(None)).await.unwrap()
    else {
        panic!();
    };
    assert!(text.contains("north.txt"));
    assert!(matches!(
        host.call(observe(Some(revision.clone()))).await.unwrap(),
        Reply::GitSnapshot { revision: same, text: None } if same == revision
    ));
    fs::write(
        server.dir.path().join("north/external.txt"),
        "created outside Aster",
    )
    .unwrap();
    assert!(matches!(
        host.call(observe(Some(revision.clone()))).await.unwrap(),
        Reply::GitSnapshot { revision: new, text: Some(text) } if new != revision && text.contains("external.txt")
    ));
    let Reply::Approval(write) = host
        .call(workspace(
            &north.id,
            Action::Write {
                path: "marker.txt".into(),
                expected: "north".into(),
                content: "updated north".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!();
    };
    host.call(Call::Decide {
        id: write.id,
        allow: true,
    })
    .await
    .unwrap();
    let root = server.dir.path();
    timeout(Duration::from_secs(5), async {
        while fs::read_to_string(root.join("north/marker.txt")).unwrap() == "north" {
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("south/marker.txt")).unwrap(),
        "south"
    );
    assert_eq!(
        fs::read_to_string(root.join("project/marker.txt")).unwrap(),
        "default"
    );

    let Reply::Hits(hits) = host
        .call(Call::Search {
            query: "Scoped work".into(),
            session: None,
            archived: false,
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!();
    };
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.id, north.id);
    let Reply::Session(fork) = host
        .call(Call::Fork {
            session: north.id.clone(),
            title: "Fork".into(),
        })
        .await
        .unwrap()
    else {
        panic!();
    };
    assert_eq!(fork.project, north.project);
    let branch = |agent: &str| Call::Branch {
        session: north.id.clone(),
        title: "Branch".into(),
        agent: agent.into(),
        kind: BranchKind::Subagent,
        prompt: None,
    };
    assert!(host.call(branch("text")).await.is_err());
    assert!(
        matches!(host.call(branch("reader")).await.unwrap(), Reply::Session(s) if s.project == north.project)
    );

    host.call(Call::Memory {
        session: north.id.clone(),
        action: MemoryAction::Save {
            scope: MemoryScope::Project,
            previous: None,
            title: "Project boundary".into(),
            text: "North notes".into(),
        },
    })
    .await
    .unwrap();
    for (session, count) in [(&fork, 1), (&south, 0), (&legacy, 0)] {
        assert!(
            matches!(host.call(Call::Memory { session: session.id.clone(), action: MemoryAction::List {
            query: "Project boundary".into(), deleted: false,
        }}).await.unwrap(), Reply::Memories(items) if items.len() == count)
        );
    }

    for agent in ["reader", "text"] {
        let workflow = Workflow {
            id: Uuid::new_v4().to_string(),
            name: "Run in project".into(),
            revision: 0,
            nodes: vec![Node {
                key: "work".into(),
                next: None,
                step: Step::Agent {
                    agent: agent.into(),
                    prompt: "Read the marker".into(),
                },
            }],
        };
        let id = workflow.id.clone();
        host.call(Call::Workflow {
            action: FlowAction::Save { workflow },
        })
        .await
        .unwrap();
        let request = Uuid::new_v4().to_string();
        let response = host
            .call(Call::Workflow {
                action: FlowAction::Start {
                    id,
                    session: north.id.clone(),
                    input: String::new(),
                    request_id: request.clone(),
                },
            })
            .await;
        if agent == "reader" {
            response.unwrap();
            assert_eq!(
                super::studio::wait_run(&host, &request, "completed")
                    .await
                    .output,
                "updated north"
            );
        } else {
            assert!(response.is_err());
        }
    }

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    assert!(matches!(server.host().call(read(&fork.id)).await.unwrap(),
        Reply::Text(text) if text == "updated north"
    ));
}
