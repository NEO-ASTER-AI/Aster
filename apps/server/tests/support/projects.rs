use super::*;
use aster_protocol::{
    BranchKind, Enrollment, FlowAction, GitView, MemoryAction, MemoryScope, Node, Role, Session,
    Step, Workflow,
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

#[tokio::test]
async fn admin_registered_projects_are_live_persistent_and_isolated() {
    let mut server = Server::start_with(|root, config| {
        configure(root, config);
        config.insert_str(0, "allow_project_registration = true\n");
    })
    .await;
    let admin = server.host();
    let root = server.dir.path().join("dynamic");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("marker.txt"), "dynamic root").unwrap();
    let registration = Call::RegisterProject {
        id: "dynamic".into(),
        title: "Dynamic project".into(),
        root: root.to_string_lossy().into_owned(),
        agents: vec!["reader".into()],
    };
    let Reply::ProjectRegistered(project) = admin.call(registration.clone()).await.unwrap() else {
        panic!("project was not registered")
    };
    assert_eq!(project.id, "dynamic");
    assert_eq!(project.agents, ["reader"]);
    let lookup = Call::FindProject {
        root: root.join(".").to_string_lossy().into_owned(),
    };
    assert!(matches!(
        admin.call(lookup.clone()).await.unwrap(),
        Reply::ProjectLocated(found) if found.id == project.id
            && found.title == project.title && found.agents == project.agents
    ));
    assert!(
        admin
            .call(Call::FindProject { root: ".".into() })
            .await
            .is_err()
    );
    assert!(matches!(
        admin.call(Call::Status).await.unwrap(),
        Reply::Status {
            project_registration: true,
            projects,
            ..
        } if projects.iter().any(|item| item.id == "dynamic")
    ));
    let dynamic = create_session(&admin, Some("dynamic")).await;
    assert!(matches!(
        admin.call(read(&dynamic.id)).await.unwrap(),
        Reply::Text(text) if text == "dynamic root"
    ));
    assert!(admin.call(create(Some("dynamic"), "text")).await.is_err());

    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    let Reply::ProjectRegistered(nested_project) = admin
        .call(Call::RegisterProject {
            id: "nested".into(),
            title: "Nested project".into(),
            root: nested.to_string_lossy().into_owned(),
            agents: vec!["reader".into()],
        })
        .await
        .unwrap()
    else {
        panic!("nested project was not registered")
    };
    assert_eq!(nested_project.id, "nested");
    assert!(
        admin
            .call(Call::RegisterProject {
                id: "dynamic-alias".into(),
                title: "Duplicate project root".into(),
                root: root.to_string_lossy().into_owned(),
                agents: vec!["reader".into()],
            })
            .await
            .is_err()
    );

    let Reply::Invitation(invite) = admin
        .call(Call::Invite {
            role: Role::Operator,
        })
        .await
        .unwrap()
    else {
        panic!("invitation missing")
    };
    let credential = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "operator".into(),
        })
        .await
        .unwrap();
    admin
        .call(Call::AuthorizeDevice {
            id: credential.id,
            fingerprint: credential.fingerprint,
        })
        .await
        .unwrap();
    let operator = Host::new(&server.url, credential.token).unwrap();
    assert!(operator.call(registration).await.is_err());
    assert!(operator.call(lookup).await.is_err());

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    let mut restored = None;
    for _ in 0..60 {
        if let Ok(Reply::Status { projects, .. }) = admin.call(Call::Status).await
            && projects.iter().any(|item| item.id == "dynamic")
        {
            restored = Some(projects);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(restored.is_some(), "project did not survive server restart");
    let after_restart = create_session(&admin, Some("dynamic")).await;
    assert!(matches!(
        admin.call(read(&after_restart.id)).await.unwrap(),
        Reply::Text(text) if text == "dynamic root"
    ));
}

#[tokio::test]
async fn project_settings_revalidate_roots_preserve_grants_and_reject_viewer_writes() {
    let server = Server::start_with(|root, config| {
        configure(root, config);
        config.insert_str(
            0,
            "allow_project_registration = true\nmanaged_project_access = true\n",
        );
    })
    .await;
    let admin = server.host();
    let first = server.dir.path().join("first");
    let second = server.dir.path().join("second");
    let moved = server.dir.path().join("moved");
    for path in [&first, &second, &moved] {
        fs::create_dir(path).unwrap();
    }
    fs::write(first.join("marker.txt"), "first").unwrap();
    fs::write(second.join("marker.txt"), "second").unwrap();
    fs::write(moved.join("marker.txt"), "moved").unwrap();
    for (id, root) in [("first", &first), ("second", &second)] {
        admin
            .call(Call::RegisterProject {
                id: id.into(),
                title: id.into(),
                root: root.to_string_lossy().into_owned(),
                agents: vec!["reader".into()],
            })
            .await
            .unwrap();
    }
    admin
        .call(Call::SetProjectAccess {
            project: "first".into(),
            access: aster_protocol::ProjectAccess {
                read_files: true,
                write_files: false,
                git_read: true,
                git_write: false,
                terminal: false,
            },
        })
        .await
        .unwrap();
    let session = create_session(&admin, Some("first")).await;

    let Reply::Invitation(invite) = admin
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!("viewer invitation missing")
    };
    let credential = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "viewer".into(),
        })
        .await
        .unwrap();
    admin
        .call(Call::AuthorizeDevice {
            id: credential.id,
            fingerprint: credential.fingerprint,
        })
        .await
        .unwrap();
    let viewer = Host::new(&server.url, credential.token).unwrap();
    fs::remove_dir_all(&second).unwrap();
    assert!(matches!(
        viewer.call(Call::Status).await.unwrap(),
        Reply::Status { project_locations, project_access, project_grants, .. }
            if project_locations["first"].root == first.to_string_lossy()
                && project_locations["first"].available
                && project_locations["second"].root == second.to_string_lossy()
                && !project_locations["second"].available
                && project_grants["first"].read_files && project_grants["first"].git_read
                && !project_access["first"].files && !project_access["first"].git
    ));

    let stale = Call::UpdateProject {
        project: "first".into(),
        title: "stale".into(),
        root: moved.to_string_lossy().into_owned(),
        expected_root: second.to_string_lossy().into_owned(),
    };
    assert!(admin.call(stale).await.is_err());
    let update = Call::UpdateProject {
        project: "first".into(),
        title: "First renamed".into(),
        root: moved.to_string_lossy().into_owned(),
        expected_root: first.to_string_lossy().into_owned(),
    };
    assert!(viewer.call(update.clone()).await.is_err());
    assert!(matches!(
        admin.call(update).await.unwrap(),
        Reply::ProjectUpdated { project, location }
            if project.id == "first" && project.title == "First renamed"
                && location.root == moved.to_string_lossy() && location.registered
    ));
    assert!(matches!(
        admin.call(read(&session.id)).await.unwrap(),
        Reply::Text(text) if text == "moved"
    ));
    assert!(matches!(
        admin.call(Call::ProjectAccess { project: "first".into() }).await.unwrap(),
        Reply::ProjectAccess { access, .. } if access.read_files && access.git_read
    ));
    assert!(
        admin
            .call(Call::UpdateProject {
                project: "second".into(),
                title: "Second alias".into(),
                root: moved.to_string_lossy().into_owned(),
                expected_root: second.to_string_lossy().into_owned(),
            })
            .await
            .is_err()
    );

    let remove = Call::RemoveProject {
        project: "first".into(),
        expected_root: moved.to_string_lossy().into_owned(),
    };
    assert!(viewer.call(remove.clone()).await.is_err());
    assert!(matches!(
        admin.call(remove).await.unwrap(),
        Reply::ProjectRemoved { project } if project == "first"
    ));
    assert_eq!(
        fs::read_to_string(moved.join("marker.txt")).unwrap(),
        "moved"
    );
    for host in [&admin, &viewer] {
        assert!(matches!(
            host.call(Call::Status).await.unwrap(),
            Reply::Status { projects, project_locations, .. }
                if projects.iter().all(|project| project.id != "first")
                    && projects.iter().any(|project| project.id == "second")
                    && !project_locations.contains_key("first")
                    && project_locations["second"].root == second.to_string_lossy()
        ));
    }
}

#[tokio::test]
async fn project_registration_requires_explicit_server_permission() {
    let server = Server::start_with(configure).await;
    let admin = server.host();
    let root = server.dir.path().join("dynamic");
    fs::create_dir(&root).unwrap();
    assert!(
        admin
            .call(Call::FindProject {
                root: server
                    .dir
                    .path()
                    .join("north")
                    .to_string_lossy()
                    .into_owned(),
            })
            .await
            .is_err()
    );
    let reply = admin.call(Call::Status).await.unwrap();
    assert!(matches!(
        reply,
        Reply::Status {
            project_registration: false,
            ..
        }
    ));
    assert!(
        admin
            .call(Call::RegisterProject {
                id: "dynamic".into(),
                title: "Dynamic project".into(),
                root: root.to_string_lossy().into_owned(),
                agents: vec!["reader".into()],
            })
            .await
            .is_err()
    );
}
