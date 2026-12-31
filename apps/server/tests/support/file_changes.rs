use super::*;
use aster_protocol::{Enrollment, FileChangeDirection, Role};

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

async fn viewer(server: &Server) -> Host {
    let admin = server.host();
    let Reply::Invitation(invite) = admin
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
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
