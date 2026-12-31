use super::*;
use std::fs;

async fn send(server: &Server, agent: &str, mode: &str) -> (String, String) {
    let sid = server.session(agent).await;
    let id = Uuid::new_v4().to_string();
    server
        .host()
        .call(Call::Submit {
            id: id.clone(),
            session: sid.clone(),
            prompt: mode.into(),
        })
        .await
        .unwrap();
    (sid, id)
}

async fn create_case(mode: &str) {
    let server = Server::start().await;
    let root = server.dir.path().join("project");
    let parent = root.join("src");
    let target = parent.join("追加.txt");
    let moved = server.dir.path().join("old");
    fs::create_dir(&parent).unwrap();
    let (sid, task) = send(&server, "acp_files", mode).await;
    let host = server.host();
    // First launch of the system Python on clean macOS runners can take >10s.
    let pending = timeout(Duration::from_secs(25), async {
        loop {
            if let Some(p) = approvals(&host, &sid).await.into_iter().next() {
                break p;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(pending.state, "pending");
    assert_eq!(pending.kind, "file_write");
    let details: serde_json::Value = serde_json::from_str(&pending.details).unwrap();
    assert_eq!(
        details,
        serde_json::json!({
            "operation": "create", "path": "src/追加.txt", "before": null, "after": "你好\n"
        })
    );
    assert!(!target.exists());
    if mode == "conflict" {
        fs::write(&target, "external").unwrap();
    } else if mode == "moved" {
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
    }
    let decide = Call::Decide {
        id: pending.id,
        allow: mode != "reject",
    };
    server.host().call(decide.clone()).await.unwrap();
    assert!(host.call(decide).await.is_err());
    let turns = server
        .wait(&sid, |items| {
            matches!(items[0].state.as_str(), "completed" | "failed")
        })
        .await;
    assert_eq!(turns[0].state, "completed", "{:?}", turns[0].error);
    assert_eq!(turns[0].output, mode);
    let all = approvals(&host, &sid).await;
    assert_eq!(all.len(), 1);
    assert_eq!(
        all[0].state,
        match mode {
            "create" => "completed",
            "reject" => "rejected",
            _ => "failed",
        }
    );
    let Reply::Events(events) = host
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
    let changes = events
        .iter()
        .filter(|e| e.kind == "FileChanged")
        .collect::<Vec<_>>();
    assert_eq!(changes.len(), usize::from(mode == "create"));
    let Reply::FileChanges(file_changes) = host
        .call(Call::ListFileChanges {
            session: sid.clone(),
            task: Some(task.clone()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(file_changes.len(), usize::from(mode == "create"));
    if mode == "create" {
        assert_eq!(changes[0].text, "src/追加.txt");
        assert_eq!(changes[0].task.as_deref(), Some(task.as_str()));
        assert_eq!(file_changes[0].path, "src/追加.txt");
        assert_eq!(file_changes[0].task.as_deref(), Some(task.as_str()));
        assert_eq!(file_changes[0].side, 1);
        assert_eq!(fs::read_to_string(&target).unwrap(), "你好\n");
    } else if mode == "conflict" {
        assert_eq!(fs::read_to_string(&target).unwrap(), "external");
    } else {
        assert!(!target.exists());
        assert!(!moved.join("追加.txt").exists());
    }
    assert!(!fs::read_dir(&parent).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".aster-")
    }));
}

#[tokio::test]
async fn create_is_bound_to_the_task_and_single_use_review() {
    create_case("create").await;
    create_case("reject").await;
}

#[tokio::test]
async fn stale_create_never_overwrites_or_follows_a_moved_parent() {
    create_case("conflict").await;
    create_case("moved").await;
}

#[tokio::test]
async fn read_only_and_invalid_operations_never_open_review() {
    let server = Server::start().await;
    let root = server.dir.path().join("project");
    for dir in ["src", "dir", ".git"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    std::os::unix::fs::symlink("src", root.join("link")).unwrap();
    std::os::unix::fs::symlink("none", root.join("broken")).unwrap();
    fs::write(root.join("binary"), [1, 0, 2]).unwrap();
    fs::write(root.join("file.txt"), "first\nsecond\n").unwrap();
    for (agent, prompt, expected) in [
        ("acp_reader", "read", "read-only"),
        ("acp_files", "invalid", "guarded"),
    ] {
        let (sid, _) = send(&server, agent, prompt).await;
        let turns = server
            .wait(&sid, |v| {
                matches!(v[0].state.as_str(), "failed" | "completed")
            })
            .await;
        assert_eq!(turns[0].state, "completed", "{:?}", turns[0].error);
        assert_eq!(turns[0].output, expected);
        assert!(approvals(&server.host(), &sid).await.is_empty());
    }
    assert_eq!(
        fs::read_to_string(root.join("file.txt")).unwrap(),
        "first\nsecond\n"
    );
    assert_eq!(fs::read_dir(root.join("src")).unwrap().count(), 0);
}

#[tokio::test]
async fn direct_reads_and_search_keep_the_project_base_path() {
    let server = Server::start().await;
    let root = server.dir.path().join("project");
    fs::create_dir_all(root.join("src/nested")).unwrap();
    fs::write(root.join("src/nested/file.txt"), "hello\n").unwrap();
    std::os::unix::fs::symlink("src", root.join("alias")).unwrap();
    let sid = server.session("text").await;
    let host = server.host();
    let find = |path: &str| Action::Find {
        path: path.into(),
        query: "hello".into(),
    };
    for action in [
        Action::Read {
            path: "alias/nested/file.txt".into(),
        },
        Action::Download {
            path: "alias/nested/file.txt".into(),
        },
        Action::List {
            path: "alias".into(),
        },
        find("alias"),
    ] {
        assert!(host.call(workspace(&sid, action)).await.is_err());
    }
    let Reply::Matches { items, .. } = host.call(workspace(&sid, find("src"))).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, "src/nested/file.txt");
    let Reply::Text(text) = host
        .call(workspace(
            &sid,
            Action::Read {
                path: items[0].path.clone(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(text, "hello\n");
}
