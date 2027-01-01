use super::*;
use aster_protocol::{Enrollment, FileChangeDirection, Role, TurnFileConflict, TurnFiles};

fn write(session: &str, expected: &str, content: &str) -> Call {
    Call::Workspace {
        session: session.into(),
        action: Action::Write {
            path: "tracked.txt".into(),
            expected: expected.into(),
            content: content.into(),
        },
    }
}

async fn decide(host: &Host, approval: aster_protocol::Approval) {
    host.call(Call::Decide {
        id: approval.id,
        allow: true,
    })
    .await
    .unwrap();
}

async fn wait_contents(path: &std::path::Path, expected: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            if std::fs::read_to_string(path).ok().as_deref() == Some(expected) {
                return;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(debug_assertions)]
async fn fault_server(fault: &str) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let token = Uuid::new_v4().to_string();
    let agent = dir.path().join("agent_files.py");
    std::fs::write(&agent, include_str!("../../../../tests/acp_files.py")).unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            r#"listen="{addr}"
database="runtime.sqlite"
parallel=2
[access.acp_files]
read_files=true
write_files=true
[agents.acp_files]
program="/usr/bin/python3"
args=["{}"]
protocol="acp"
cwd="{}"
timeout_secs=30
"#,
            agent.display(),
            project.display()
        ),
    )
    .unwrap();
    let process = Command::new(env!("CARGO_BIN_EXE_aster-server"))
        .current_dir(dir.path())
        .env("ASTER_TOKEN", &token)
        .env("ASTER_TEST_TURN_RESTORE_FAULT", fault)
        .arg("config.toml")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let server = Server {
        dir,
        process,
        url: format!("http://{addr}"),
        token,
    };
    server.ready().await;
    server
}

async fn viewer(server: &Server) -> Host {
    client(server, Role::Viewer).await
}

async fn client(server: &Server, role: Role) -> Host {
    let admin = server.host();
    let Reply::Invitation(invite) = admin.call(Call::Invite { role }).await.unwrap() else {
        panic!("expected invitation")
    };
    let key = admin
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "file history viewer".into(),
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
    Host::new(&server.url, key.token).unwrap()
}

#[tokio::test]
async fn file_history_restores_only_matching_snapshots_after_explicit_approval() {
    let server = Server::start().await;
    let host = server.host();
    let sid = server.session("text").await;
    let path = server.dir.path().join("project/tracked.txt");
    std::fs::write(&path, "before\n").unwrap();

    let Reply::Approval(approval) = host.call(write(&sid, "before\n", "after\n")).await.unwrap()
    else {
        panic!("expected approval")
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
    decide(&host, approval).await;
    wait_contents(&path, "after\n").await;

    assert!(!Role::Viewer.permits(&Call::ListFileChanges {
        session: sid.clone(),
        task: None,
    }));
    assert!(Role::Operator.permits(&Call::ListFileChanges {
        session: sid.clone(),
        task: None,
    }));
    let list = || Call::ListFileChanges {
        session: sid.clone(),
        task: None,
    };
    let Reply::FileChanges(changes) = host.call(list()).await.unwrap() else {
        panic!("expected file changes")
    };
    assert!(viewer(&server).await.call(list()).await.is_err());
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.path, "tracked.txt");
    assert_eq!(change.side, 1);
    assert!(change.before_sha256.is_some() && change.after_sha256.is_some());
    let id = change.id.clone();

    let restore = |direction| Call::Workspace {
        session: sid.clone(),
        action: Action::RestoreFileChange {
            change: id.clone(),
            direction,
        },
    };
    let Reply::Approval(undo) = host.call(restore(FileChangeDirection::Undo)).await.unwrap() else {
        panic!("expected undo approval")
    };
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
    decide(&host, undo).await;
    wait_contents(&path, "before\n").await;
    let Reply::FileChanges(changes) = host.call(list()).await.unwrap() else {
        panic!("expected updated file change")
    };
    assert_eq!(changes[0].side, 0);

    let Reply::Approval(redo) = host.call(restore(FileChangeDirection::Redo)).await.unwrap() else {
        panic!("expected redo approval")
    };
    decide(&host, redo).await;
    wait_contents(&path, "after\n").await;
    let Reply::FileChanges(changes) = host.call(list()).await.unwrap() else {
        panic!("expected restored file change")
    };
    assert_eq!(changes[0].side, 1);

    std::fs::write(&path, "external\n").unwrap();
    assert!(host.call(restore(FileChangeDirection::Undo)).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
}

async fn finish(host: &Host, sid: &str, approval: aster_protocol::Approval, expected: &str) {
    let id = approval.id.clone();
    decide(host, approval).await;
    timeout(Duration::from_secs(6), async {
        loop {
            let Reply::Approvals(rows) = host
                .call(Call::Approvals {
                    session: sid.into(),
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            let state = &rows.iter().find(|a| a.id == id).unwrap().state;
            if matches!(
                state.as_str(),
                "completed" | "failed" | "rejected" | "interrupted"
            ) {
                assert_eq!(state, expected);
                break;
            }
            sleep(Duration::from_millis(12)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn create_remove_and_binary_upload_restore_an_absent_side_safely() {
    let server = Server::start().await;
    let host = server.host();
    let sid = server.session("text").await;
    let directory = server.dir.path().join("project");
    let binary = [0, 255, 4, 8];
    let text = "version one\n";
    std::fs::write(directory.join("remove.md"), text).unwrap();
    for (name, op, is_creation) in [
        (
            "new.md",
            Action::CreateFile {
                path: "new.md".into(),
                content: text.into(),
            },
            true,
        ),
        (
            "remove.md",
            Action::RemoveFile {
                path: "remove.md".into(),
                expected: text.into(),
            },
            false,
        ),
        (
            "opaque.dat",
            Action::Upload {
                path: "opaque.dat".into(),
                base64: STANDARD.encode(binary),
                sha256: aster_context::digest(&binary),
            },
            true,
        ),
    ] {
        let operate = |action| Call::Workspace {
            session: sid.clone(),
            action,
        };
        let path = directory.join(name);
        let Reply::Approval(write) = host.call(operate(op)).await.unwrap() else {
            panic!()
        };
        finish(&host, &sid, write, "completed").await;
        assert_eq!(path.exists(), is_creation);
        let Reply::FileChanges(history) = host
            .call(Call::ListFileChanges {
                session: sid.clone(),
                task: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let change = history.iter().find(|r| r.path == name).unwrap();
        assert_eq!(change.before_sha256.is_none(), is_creation);
        assert_eq!(change.after_sha256.is_some(), is_creation);
        let restore = |direction| {
            operate(Action::RestoreFileChange {
                change: change.id.clone(),
                direction,
            })
        };
        for direction in [FileChangeDirection::Undo, FileChangeDirection::Redo] {
            let Reply::Approval(request) = host.call(restore(direction)).await.unwrap() else {
                panic!()
            };
            let json: serde_json::Value = serde_json::from_str(&request.details).unwrap();
            let exists = path.exists();
            if name == "opaque.dat" {
                assert!(json.get("before").is_none() && json.get("after").is_none());
            } else {
                assert_eq!(json[if exists { "before" } else { "after" }], text);
            }
            finish(&host, &sid, request, "completed").await;
            assert_ne!(path.exists(), exists);
            if path.exists() {
                let bytes = std::fs::read(&path).unwrap();
                assert_eq!(
                    bytes,
                    if name == "opaque.dat" {
                        &binary[..]
                    } else {
                        text.as_bytes()
                    }
                );
            }
        }
        // Touch the path after the diff was opened. Review must never clobber
        // the new contents, even when the approved target was deletion.
        let Reply::Approval(waiting) = host.call(restore(FileChangeDirection::Undo)).await.unwrap()
        else {
            panic!()
        };
        std::fs::write(&path, "other editor").unwrap();
        finish(&host, &sid, waiting, "failed").await;
        assert_eq!(std::fs::read_to_string(path).unwrap(), "other editor");
        let Reply::FileChanges(updated) = host
            .call(Call::ListFileChanges {
                session: sid.clone(),
                task: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(updated.iter().find(|r| r.id == change.id).unwrap().side, 1);
    }
}

async fn checkpoint(server: &Server) -> (String, String) {
    let root = server.dir.path().join("project");
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("file.txt"), "original\n").unwrap();
    let sid = server.session("acp_files").await;
    let task = Uuid::new_v4().to_string();
    let host = server.host();
    host.call(Call::Submit {
        session: sid.clone(),
        id: task.clone(),
        prompt: "checkpoint".into(),
    })
    .await
    .unwrap();
    for _ in 0..3 {
        let request = timeout(Duration::from_secs(25), async {
            loop {
                if let Some(item) = approvals(&host, &sid)
                    .await
                    .into_iter()
                    .find(|a| a.state == "pending")
                {
                    break item;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(request.kind, "file_write");
        assert!(
            host.call(preview(&sid, &task, FileChangeDirection::Undo))
                .await
                .is_err()
        );
        finish(&host, &sid, request, "completed").await;
    }
    let result = server
        .wait(&sid, |ts| {
            matches!(ts[0].state.as_str(), "completed" | "failed")
        })
        .await;
    assert_eq!(
        result[0].output, "checkpoint ready",
        "{:?}",
        result[0].error
    );
    (sid, task)
}

fn preview(session: &str, task: &str, direction: FileChangeDirection) -> Call {
    workspace(
        session,
        Action::PreviewTurnFiles {
            task: task.into(),
            direction,
        },
    )
}

fn restore(session: &str, p: &TurnFiles) -> Call {
    workspace(
        session,
        Action::RestoreTurnFiles {
            task: p.task.clone(),
            direction: p.direction,
            fingerprint: p.fingerprint.clone().unwrap(),
        },
    )
}

async fn inspect_turn(host: &Host, call: Call) -> TurnFiles {
    let Reply::TurnFiles(p) = host.call(call).await.unwrap() else {
        panic!("expected preview")
    };
    p
}

async fn request_turn(host: &Host, call: Call) -> aster_protocol::Approval {
    let Reply::Approval(request) = host.call(call).await.unwrap() else {
        panic!("expected review")
    };
    assert_eq!(request.kind, "turn_restore");
    request
}

#[cfg(debug_assertions)]
async fn turn_revision(host: &Host, session: &str) -> i64 {
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(session.into()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!("expected events")
    };
    events
        .iter()
        .filter(|event| {
            matches!(
                event.kind.as_str(),
                "FileChangeRecorded" | "FileChangeRestored"
            )
        })
        .map(|event| event.seq)
        .max()
        .unwrap_or(0)
}

#[tokio::test]
async fn turn_checkpoint_combines_edits_and_redoes_without_changing_history() {
    use FileChangeDirection::*;
    let server = Server::start().await;
    let host = server.host();
    let (sid, task) = checkpoint(&server).await;
    let root = server.dir.path().join("project");
    let edit = root.join("file.txt");
    let new = root.join("src/追加.txt");
    let check = preview(&sid, &task, Undo);
    let p = inspect_turn(&host, check.clone()).await;
    assert_eq!((p.recorded, p.retained, p.files.len()), (3, 3, 2));
    assert_eq!(p.files[0].edits, 2);
    let diff = p.files[0].diff.as_ref().unwrap();
    assert!(
        diff.contains("-final") && diff.contains("+original") && !diff.contains("intermediate")
    );
    assert_eq!(p.files[1].after_bytes, None);
    assert_eq!(p.fingerprint.as_ref().unwrap().len(), 64);
    let undo = restore(&sid, &p);
    let other = server.session("acp_files").await;
    assert!(host.call(preview(&other, &task, Undo)).await.is_err());
    assert!(host.call(restore(&other, &p)).await.is_err());
    let restricted = viewer(&server).await;
    assert!(restricted.call(check.clone()).await.is_err());
    assert!(restricted.call(undo.clone()).await.is_err());
    let operator = client(&server, Role::Operator).await;
    let redacted = inspect_turn(&operator, check.clone()).await;
    assert!(redacted.files.iter().all(|f| f.diff.is_none()));
    assert_eq!(redacted.fingerprint, p.fingerprint);
    let denied = request_turn(&operator, undo.clone()).await;
    assert!(denied.details.is_empty());
    assert!(
        operator
            .call(Call::Decide {
                id: denied.id.clone(),
                allow: true
            })
            .await
            .is_err()
    );
    host.call(Call::Decide {
        id: denied.id,
        allow: false,
    })
    .await
    .unwrap();
    let gate = request_turn(&host, undo.clone()).await;
    assert_eq!(serde_json::from_str::<TurnFiles>(&gate.details).unwrap(), p);
    assert!(host.call(undo.clone()).await.is_err());
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "final\n");
    assert!(new.exists());
    finish(&host, &sid, gate, "completed").await;
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original\n");
    assert!(!new.exists());
    assert!(host.call(undo.clone()).await.is_err());
    let Reply::FileChanges(rows) = host
        .call(Call::ListFileChanges {
            session: sid.clone(),
            task: Some(task.clone()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(rows.iter().all(|r| r.side == 0));
    assert_eq!(rows.len(), 3);
    // Rewinding just the conversation does not detach the file checkpoint.
    host.call(Call::Rewind {
        session: sid.clone(),
        task: task.clone(),
    })
    .await
    .unwrap();
    let redo = inspect_turn(&host, preview(&sid, &task, Redo)).await;
    let gate = request_turn(&host, restore(&sid, &redo)).await;
    finish(&host, &sid, gate, "completed").await;
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "final\n");
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "created\n");
    assert!(
        host.call(undo).await.is_err(),
        "a prior generation cannot be replayed"
    );
    let Reply::History(history) = host
        .call(Call::History {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(history.is_empty());
    host.call(Call::Redo {
        session: sid.clone(),
        task: task.clone(),
    })
    .await
    .unwrap();
    assert_ne!(inspect_turn(&host, check).await.fingerprint, p.fingerprint);
    for path in [root.clone(), root.join("src")] {
        assert!(!std::fs::read_dir(path).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".aster-")
        }));
    }
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn second_file_install_or_validate_fault_rolls_back_the_whole_turn() {
    use FileChangeDirection::*;
    for phase in ["install", "validate"] {
        // The first matching call is the successful Undo. Fail the same file
        // during Redo, after the first file has already been installed.
        let server = fault_server(&format!("2:{phase}:src/追加.txt")).await;
        let host = server.host();
        let (sid, task) = checkpoint(&server).await;
        let root = server.dir.path().join("project");
        let edit = root.join("file.txt");
        let new = root.join("src/追加.txt");

        let undo = inspect_turn(&host, preview(&sid, &task, Undo)).await;
        assert_eq!(undo.files[0].edits, 2);
        let gate = request_turn(&host, restore(&sid, &undo)).await;
        finish(&host, &sid, gate, "completed").await;
        assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original\n");
        assert!(!new.exists());

        let check = preview(&sid, &task, Redo);
        let before = inspect_turn(&host, check.clone()).await;
        let revision = turn_revision(&host, &sid).await;
        let gate = request_turn(&host, restore(&sid, &before)).await;
        finish(&host, &sid, gate, "failed").await;

        assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original\n");
        assert!(!new.exists(), "{phase} failure left a new file behind");
        let Reply::FileChanges(rows) = host
            .call(Call::ListFileChanges {
                session: sid.clone(),
                task: Some(task.clone()),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.side == 0));
        assert_eq!(turn_revision(&host, &sid).await, revision);
        // The fingerprint also binds the revision, contents and sides.
        assert_eq!(inspect_turn(&host, check).await, before);
        for path in [root.clone(), root.join("src")] {
            assert!(!std::fs::read_dir(path).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".aster-")
            }));
        }
    }
}

#[tokio::test]
async fn one_changed_file_or_moved_parent_blocks_the_whole_turn() {
    use FileChangeDirection::*;
    let server = Server::start().await;
    let host = server.host();
    let (sid, task) = checkpoint(&server).await;
    let root = server.dir.path().join("project");
    let new = root.join("src/追加.txt");
    let check = preview(&sid, &task, Undo);
    let p = inspect_turn(&host, check.clone()).await;
    let gate = request_turn(&host, restore(&sid, &p)).await;
    std::fs::write(&new, "external\n").unwrap();
    finish(&host, &sid, gate, "failed").await;
    assert_eq!(std::fs::read_to_string(&new).unwrap(), "external\n");
    let blocked = inspect_turn(&host, check.clone()).await;
    assert_eq!(blocked.fingerprint, None);
    assert_eq!(blocked.files[1].conflict, Some(TurnFileConflict::Modified));
    assert!(host.call(restore(&sid, &p)).await.is_err());
    std::fs::write(&new, "created\n").unwrap();
    let gate = request_turn(&host, restore(&sid, &p)).await;
    std::fs::rename(root.join("src"), root.join("old")).unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(&new, "created\n").unwrap();
    finish(&host, &sid, gate, "failed").await;
    assert!(new.exists() && root.join("old/追加.txt").exists());
    std::fs::remove_file(&new).unwrap();
    let missing = inspect_turn(&host, check.clone()).await;
    assert_eq!(missing.files[1].conflict, Some(TurnFileConflict::Missing));
    std::os::unix::fs::symlink(root.join("old/追加.txt"), &new).unwrap();
    let symlink = inspect_turn(&host, check).await;
    assert_eq!(
        symlink.files[1].conflict,
        Some(TurnFileConflict::Unavailable)
    );
    assert_eq!(
        std::fs::read_to_string(root.join("file.txt")).unwrap(),
        "final\n"
    );
    let Reply::FileChanges(rows) = host
        .call(Call::ListFileChanges {
            session: sid,
            task: Some(task),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.side == 1));
}

fn combined_restore(session: &str, preview: &TurnFiles) -> Call {
    workspace(
        session,
        Action::RestoreTurnWithConversation {
            task: preview.task.clone(),
            direction: preview.direction,
            fingerprint: preview.fingerprint.clone().unwrap(),
        },
    )
}
async fn combined_gate(host: &Host, sid: &str, preview: &TurnFiles) -> aster_protocol::Approval {
    let Reply::Approval(request) = host.call(combined_restore(sid, preview)).await.unwrap() else {
        panic!("review required")
    };
    assert_eq!(request.kind, "turn_checkpoint");
    request
}
async fn rewind_depth(host: &Host, sid: &str) -> usize {
    let Reply::Rewound(state) = host
        .call(Call::Rewound {
            session: sid.into(),
        })
        .await
        .unwrap()
    else {
        panic!("missing history")
    };
    state.depth
}

#[tokio::test]
async fn combined_checkpoint_requires_scope_and_preserves_history_on_rejection_or_conflict() {
    use FileChangeDirection::*;
    let server = Server::start().await;
    let host = server.host();
    let (sid, task) = checkpoint(&server).await;
    let edit = server.dir.path().join("project/file.txt");
    let undo = inspect_turn(&host, preview(&sid, &task, Undo)).await;
    assert!(
        viewer(&server)
            .await
            .call(combined_restore(&sid, &undo))
            .await
            .is_err()
    );
    let gate = combined_gate(&host, &sid, &undo).await;
    host.call(Call::Decide {
        id: gate.id,
        allow: false,
    })
    .await
    .unwrap();
    assert_eq!(rewind_depth(&host, &sid).await, 0);
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "final\n");

    let gate = combined_gate(&host, &sid, &undo).await;
    std::fs::write(&edit, "external edit").unwrap();
    finish(&host, &sid, gate, "failed").await;
    assert_eq!(rewind_depth(&host, &sid).await, 0);
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "external edit");
    std::fs::write(&edit, "final\n").unwrap();

    host.call(Call::Rewind {
        session: sid.clone(),
        task: task.clone(),
    })
    .await
    .unwrap();
    assert!(host.call(combined_restore(&sid, &undo)).await.is_err());
    host.call(Call::Redo {
        session: sid.clone(),
        task: task.clone(),
    })
    .await
    .unwrap();
    let gate = combined_gate(&host, &sid, &undo).await;
    finish(&host, &sid, gate, "completed").await;
    assert_eq!(rewind_depth(&host, &sid).await, 1);
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original\n");
    let redo = inspect_turn(&host, preview(&sid, &task, Redo)).await;
    let gate = combined_gate(&host, &sid, &redo).await;
    finish(&host, &sid, gate, "completed").await;
    assert_eq!(rewind_depth(&host, &sid).await, 0);
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "final\n");
}

#[cfg(debug_assertions)]
#[tokio::test]
async fn combined_checkpoint_restores_redo_stack_on_mid_install_error() {
    use FileChangeDirection::*;
    for phase in ["install", "validate"] {
        let server = fault_server(&format!("2:{phase}:src/追加.txt")).await;
        let host = server.host();
        let (sid, task) = checkpoint(&server).await;
        let undo = inspect_turn(&host, preview(&sid, &task, Undo)).await;
        let gate = combined_gate(&host, &sid, &undo).await;
        finish(&host, &sid, gate, "completed").await;
        let redo = inspect_turn(&host, preview(&sid, &task, Redo)).await;
        let gate = combined_gate(&host, &sid, &redo).await;
        finish(&host, &sid, gate, "failed").await;
        assert_eq!(rewind_depth(&host, &sid).await, 1);
        assert_eq!(inspect_turn(&host, preview(&sid, &task, Redo)).await, redo);
        assert_eq!(
            std::fs::read_to_string(server.dir.path().join("project/file.txt")).unwrap(),
            "original\n"
        );
        let gate = combined_gate(&host, &sid, &redo).await;
        finish(&host, &sid, gate, "completed").await;
        assert_eq!(rewind_depth(&host, &sid).await, 0);
    }
}
