use super::*;
use aster_protocol::{Enrollment, MemoryAction as M, MemoryScope as Scope, Role};

fn memory(sid: &str, action: M) -> Call {
    Call::Memory {
        session: sid.into(),
        action,
    }
}
fn save(sid: &str, scope: Scope, text: &str) -> Call {
    memory(
        sid,
        M::Save {
            scope,
            previous: None,
            title: "Design note".into(),
            text: text.into(),
        },
    )
}
fn list(sid: &str) -> Call {
    memory(
        sid,
        M::List {
            query: "design".into(),
            deleted: false,
        },
    )
}
pub(super) async fn device_token(server: &Server, role: Role) -> String {
    let admin = server.host();
    let Reply::Invitation(invite) = admin.call(Call::Invite { role }).await.unwrap() else {
        panic!()
    };
    let key = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "paired client".into(),
        })
        .await
        .unwrap();
    admin
        .call(Call::AuthorizeDevice {
            id: key.id,
            fingerprint: key.fingerprint,
        })
        .await
        .unwrap();
    key.token
}
pub(super) async fn device(server: &Server, role: Role) -> Host {
    Host::new(&server.url, device_token(server, role).await).unwrap()
}

#[tokio::test]
async fn scoped_memory_compare_and_swap_and_undo() {
    let server = Server::start().await;
    let sid = server.session("text").await;
    let sibling = server.session("acp_files").await;
    let elsewhere = server.session("acp").await;
    let admin = server.host();
    let op = device(&server, Role::Operator).await;
    let viewer = device(&server, Role::Viewer).await;
    assert!(viewer.call(list(&sid)).await.is_err());
    assert!(
        op.call(save(&sid, Scope::Project, "not allowed"))
            .await
            .is_err()
    );
    assert!(
        op.call(save(&sid, Scope::Session, "password=example"))
            .await
            .is_err()
    );
    op.call(save(&sid, Scope::Session, "local")).await.unwrap();
    let Reply::Memory(note) = admin
        .call(save(&sid, Scope::Project, "project"))
        .await
        .unwrap()
    else {
        panic!()
    };
    admin.call(save(&sid, Scope::Host, "shared")).await.unwrap();
    for (s, n) in [(&sid, 3), (&sibling, 2), (&elsewhere, 1)] {
        let Reply::Memories(items) = op.call(list(s)).await.unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), n);
    }
    assert!(
        op.call(memory(
            &elsewhere,
            M::Get {
                id: note.id.clone()
            }
        ))
        .await
        .is_err()
    );
    assert!(
        op.call(memory(
            &sid,
            M::Remove {
                scope: Scope::Session,
                previous: note.reference()
            }
        ))
        .await
        .is_err()
    );
    let edit = memory(
        &sid,
        M::Save {
            scope: Scope::Project,
            previous: Some(note.reference()),
            title: note.title.clone(),
            text: "new".into(),
        },
    );
    let (a, b) = tokio::join!(admin.call(edit.clone()), admin.call(edit));
    assert_ne!(a.is_ok(), b.is_ok());
    let Reply::Memory(updated) = a.or(b).unwrap() else {
        panic!()
    };
    let Reply::Memory(removed) = admin
        .call(memory(
            &sibling,
            M::Remove {
                scope: Scope::Project,
                previous: updated.reference(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(removed.deleted);
    let Reply::Memory(restored) = admin
        .call(memory(
            &sid,
            M::Undo {
                scope: Scope::Project,
                previous: removed.reference(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!restored.deleted);
    assert_eq!(restored.text, "new");
    assert_eq!(restored.revision, 4);
}

#[tokio::test]
async fn fork_at_rebuilds_only_visible_prefix_for_next_agent_turn() {
    let server = Server::start().await;
    let parent = server.session("text").await;
    let host = server.host();
    for prompt in ["first-context-marker", "later-context-marker"] {
        host.call(Call::Submit {
            session: parent.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: prompt.into(),
        })
        .await
        .unwrap();
    }
    let history = server
        .wait(&parent, |items| {
            items.len() == 2 && items.iter().all(|task| task.state == "completed")
        })
        .await;
    let Reply::Session(branch) = host
        .call(Call::ForkAt {
            session: parent.clone(),
            task: history[0].id.clone(),
            title: "context branch".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::Submit {
        session: branch.id.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "branch-question-marker".into(),
    })
    .await
    .unwrap();
    let branched = server
        .wait(&branch.id, |items| {
            items.len() == 2 && items.last().is_some_and(|task| task.state == "completed")
        })
        .await;
    let output = &branched[1].output;
    assert!(output.contains("first-context-marker"), "{output}");
    assert!(output.contains("branch-question-marker"), "{output}");
    assert!(!output.contains("later-context-marker"), "{output}");
    let Reply::History(original) = host
        .call(Call::History {
            session: parent.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(original.len(), 2);
}

#[tokio::test]
async fn context_snapshot_survives_queue_restart_and_fork() {
    let mut server = Server::start().await;
    let sid = server.session("text").await;
    let owner = server.host();
    let viewer_key = device_token(&server, Role::Viewer).await;
    let viewer = Host::new(&server.url, viewer_key.clone()).unwrap();
    let Reply::Memory(note) = owner
        .call(save(&sid, Scope::Session, "pinned v1"))
        .await
        .unwrap()
    else {
        panic!()
    };
    owner
        .call(Call::PauseQueue {
            session: sid.clone(),
            paused: true,
        })
        .await
        .unwrap();
    let id = Uuid::new_v4().to_string();
    let file = aster_context::prepare("片段.rs".into(), b"fn main() {}").unwrap();
    let req = Call::Compose {
        session: sid.clone(),
        id: id.clone(),
        prompt: "review".into(),
        files: vec![file.clone()],
        memories: vec![note.reference()],
    };
    assert!(viewer.call(req.clone()).await.is_err());
    let Reply::Task(queued) = owner.call(req.clone()).await.unwrap() else {
        panic!()
    };
    assert_eq!(queued.files[0].sha256, file.sha256);
    assert!(
        owner
            .call(Call::Submit {
                session: sid.clone(),
                id: id.clone(),
                prompt: "review".into()
            })
            .await
            .is_err()
    );
    let mut conflict = req.clone();
    if let Call::Compose { files, .. } = &mut conflict {
        files[0].name = "other.rs".into()
    }
    assert!(owner.call(conflict).await.is_err());
    owner
        .call(memory(
            &sid,
            M::Save {
                scope: Scope::Session,
                previous: Some(note.reference()),
                title: note.title.clone(),
                text: "v2".into(),
            },
        ))
        .await
        .unwrap();
    owner.call(req.clone()).await.unwrap();
    let mut stale = req.clone();
    if let Call::Compose { id, .. } = &mut stale {
        *id = Uuid::new_v4().to_string()
    }
    assert!(owner.call(stale).await.is_err());
    let Reply::Events(events) = owner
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
    assert!(
        !events
            .iter()
            .any(|e| e.text.contains("pinned") || e.text.contains("main()"))
    );
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    // Discard sockets that belonged to the killed process. Reuse both identities.
    let owner = server.host();
    let viewer = Host::new(&server.url, viewer_key).unwrap();
    owner
        .call(Call::PauseQueue {
            session: sid.clone(),
            paused: false,
        })
        .await
        .unwrap();
    let history = server
        .wait(&sid, |items| items[0].state == "completed")
        .await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].prompt, "review");
    assert!(history[0].output.contains("pinned v1") && history[0].output.contains("fn main()"));
    let Reply::History(redacted) = viewer
        .call(Call::History {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(redacted[0].files.is_empty() && redacted[0].memories.is_empty());
    let download = |s: &str, t: &str| Call::Attachment {
        session: s.into(),
        task: t.into(),
        index: 0,
    };
    assert!(viewer.call(download(&sid, &id)).await.is_err());
    let Reply::Session(fork) = owner
        .call(Call::Fork {
            session: sid.clone(),
            title: "Fork".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(owner.call(download(&fork.id, &id)).await.is_err());
    let copy = server.wait(&fork.id, |items| items.len() == 1).await;
    assert_eq!(copy[0].files, history[0].files);
    let Reply::Download { base64, sha256 } =
        owner.call(download(&fork.id, &copy[0].id)).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(sha256, file.sha256);
    assert_eq!(base64, file.base64);
    let Reply::Memories(memories) = owner.call(list(&fork.id)).await.unwrap() else {
        panic!()
    };
    assert!(memories.is_empty());
}

#[tokio::test]
async fn image_adapters_resume_cleanup_and_capability_checks() {
    let server = Server::start().await;
    let image = aster_context::prepare(
        "photo.png".into(),
        include_bytes!("../../../../resources/128.png"),
    )
    .unwrap();
    let host = server.host();
    for agent in ["test_acp", "test_codex", "test_claude", "text", "acp"] {
        let sid = server.session(agent).await;
        let supports = agent.starts_with("test_");
        for (n, prompt) in ["first", "second"].into_iter().enumerate() {
            host.call(Call::Compose {
                session: sid.clone(),
                id: Uuid::new_v4().to_string(),
                prompt: prompt.into(),
                files: vec![image.clone()],
                memories: vec![],
            })
            .await
            .unwrap();
            let history = server
                .wait(&sid, |v| {
                    matches!(v[n].state.as_str(), "failed" | "completed")
                })
                .await;
            let turn = &history[n];
            if !supports {
                assert_eq!(turn.state, "failed");
                assert!(turn.error.as_deref().unwrap().contains("image"));
                break;
            }
            assert_eq!(turn.state, "completed", "{agent}: {:?}", turn.error);
            assert_eq!(turn.output, prompt);
            if agent == "test_codex" {
                let path =
                    std::fs::read_to_string(server.dir.path().join("image-path.txt")).unwrap();
                assert!(!std::path::Path::new(&path).exists());
            }
        }
    }
}

#[tokio::test]
async fn draft_memory_permissions_project_validation_and_first_compose() {
    let server = Server::start_with(|dir, source| {
        let north = dir.join("north");
        std::fs::create_dir(&north).unwrap();
        source.push_str(&format!(
            "\n[projects.north]\ncwd=\"{}\"\nagents=[\"text\"]\n",
            north.display()
        ));
    })
    .await;
    let admin = server.host();
    let operator = device(&server, Role::Operator).await;
    let maintainer = device(&server, Role::Maintainer).await;
    let viewer = device(&server, Role::Viewer).await;
    let draft = |agent: &str, project: Option<&str>, action: M| Call::DraftMemory {
        agent: agent.into(),
        project: project.map(str::to_owned),
        action,
    };
    let save = |scope: Scope, text: &str| M::Save {
        scope,
        previous: None,
        title: "Draft note".into(),
        text: text.into(),
    };
    let list = |project: Option<&str>| {
        draft(
            "text",
            project,
            M::List {
                query: "Draft".into(),
                deleted: false,
            },
        )
    };
    let Reply::Sessions(initial) = admin.call(Call::Sessions).await.unwrap() else {
        panic!()
    };
    assert!(initial.is_empty());
    assert!(viewer.call(list(None)).await.is_err());
    let Reply::Memories(items) = operator.call(list(None)).await.unwrap() else {
        panic!()
    };
    assert!(items.is_empty());
    assert!(
        operator
            .call(draft("text", None, save(Scope::Project, "op")))
            .await
            .is_err()
    );
    assert!(
        operator
            .call(draft("text", None, save(Scope::Session, "op")))
            .await
            .is_err()
    );
    let Reply::Memory(host) = maintainer
        .call(draft("text", None, save(Scope::Host, "host")))
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Memory(default_project) = maintainer
        .call(draft("text", None, save(Scope::Project, "default")))
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Memory(north_project) = maintainer
        .call(draft("text", Some("north"), save(Scope::Project, "north")))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        maintainer
            .call(draft("text", None, save(Scope::Session, "session")))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(draft("text", None, save(Scope::Session, "session")))
            .await
            .is_err()
    );
    for invalid in [
        draft(
            "missing",
            None,
            M::List {
                query: "".into(),
                deleted: false,
            },
        ),
        draft(
            "text",
            Some("missing"),
            M::List {
                query: "".into(),
                deleted: false,
            },
        ),
        draft(
            "acp",
            Some("north"),
            M::List {
                query: "".into(),
                deleted: false,
            },
        ),
    ] {
        assert!(admin.call(invalid).await.is_err());
    }
    let Reply::Memories(default_notes) = operator.call(list(None)).await.unwrap() else {
        panic!()
    };
    assert_eq!(default_notes.len(), 2);
    assert!(default_notes.iter().any(|n| n.id == host.id));
    assert!(default_notes.iter().any(|n| n.id == default_project.id));
    let Reply::Memories(north_notes) = operator.call(list(Some("north"))).await.unwrap() else {
        panic!()
    };
    assert_eq!(north_notes.len(), 2);
    assert!(north_notes.iter().any(|n| n.id == host.id));
    assert!(north_notes.iter().any(|n| n.id == north_project.id));
    let Reply::Sessions(sessions) = admin.call(Call::Sessions).await.unwrap() else {
        panic!()
    };
    assert!(sessions.is_empty(), "draft memory must not create sessions");

    let Reply::Session(session) = admin
        .call(Call::Create {
            title: "first".into(),
            agent: "text".into(),
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Task(task) = admin
        .call(Call::Compose {
            session: session.id.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: "use draft memory".into(),
            files: vec![],
            memories: vec![north_project.reference()],
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(task.memories, vec![north_project.reference()]);
    let Reply::Memory(session_note) = admin
        .call(memory(&session.id, save(Scope::Session, "session")))
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Memories(north_notes) = admin.call(list(Some("north"))).await.unwrap() else {
        panic!()
    };
    assert_eq!(north_notes.len(), 2);
    assert!(!north_notes.iter().any(|n| n.id == session_note.id));
    assert!(
        admin
            .call(draft(
                "text",
                Some("north"),
                M::Get {
                    id: session_note.id.clone()
                }
            ))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(draft(
                "text",
                Some("north"),
                M::Remove {
                    scope: Scope::Session,
                    previous: session_note.reference(),
                }
            ))
            .await
            .is_err()
    );
    assert!(
        admin
            .call(draft(
                "text",
                Some("north"),
                M::Undo {
                    scope: Scope::Session,
                    previous: session_note.reference(),
                }
            ))
            .await
            .is_err()
    );
    let Reply::Memories(visible) = admin
        .call(memory(
            &session.id,
            M::List {
                query: "Draft".into(),
                deleted: false,
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(visible.len(), 3);
}
