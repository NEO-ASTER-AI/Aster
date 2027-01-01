use super::*;
use aster_protocol::WorktreeOption;
use std::{fmt::Write, fs, path::Path};

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn configure_worktree_projects(root: &Path, config: &mut String) {
    for (id, branch) in [("north", "north-review"), ("south", "south-review")] {
        let repository = root.join(id);
        let checkout = root.join("worktrees").join(branch);
        fs::create_dir(&repository).unwrap();
        git(&repository, &["init", "-q"]);
        git(&repository, &["config", "user.name", "Aster Integration"]);
        git(
            &repository,
            &["config", "user.email", "test@example.invalid"],
        );
        fs::write(repository.join("marker.txt"), format!("{id} main\n")).unwrap();
        git(&repository, &["add", "marker.txt"]);
        git(
            &repository,
            &["commit", "-q", "-m", &format!("{id} fixture")],
        );
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                checkout.to_str().unwrap(),
                "HEAD",
            ],
        );
        fs::write(checkout.join("marker.txt"), format!("{id} worktree\n")).unwrap();
        fs::write(
            checkout.join("worktree-only.txt"),
            format!("{id} checkout\n"),
        )
        .unwrap();
        fs::write(
            repository.join("main-only.txt"),
            format!("{id} main only\n"),
        )
        .unwrap();
        writeln!(
            config,
            r#"
[projects.{id}]
cwd="{}"
agents=["text"]
"#,
            repository.display()
        )
        .unwrap();
    }
}

async fn options(host: &Host, agent: &str, project: Option<&str>) -> Vec<WorktreeOption> {
    let Reply::WorktreeOptions {
        agent: replied_agent,
        project: replied_project,
        items,
    } = host
        .call(Call::WorktreeOptions {
            agent: agent.into(),
            project: project.map(str::to_owned),
        })
        .await
        .unwrap()
    else {
        panic!("expected worktree options")
    };
    assert_eq!(replied_agent, agent);
    assert_eq!(replied_project.as_deref(), project);
    items
}

fn create_in_worktree(agent: &str, project: Option<&str>, worktree: &str) -> Call {
    Call::CreateInWorktree {
        title: "Worktree session".into(),
        agent: agent.into(),
        project: project.map(str::to_owned),
        worktree: worktree.into(),
    }
}

fn read(session: &str, path: &str) -> Call {
    workspace(session, Action::Read { path: path.into() })
}

async fn assert_north_worktree_root(host: &Host, session: &str) {
    let Reply::Text(marker) = host.call(read(session, "marker.txt")).await.unwrap() else {
        panic!("expected marker file")
    };
    assert_eq!(marker, "north worktree\n");
    let Reply::Files(files) = host
        .call(workspace(session, Action::List { path: ".".into() }))
        .await
        .unwrap()
    else {
        panic!("expected file listing")
    };
    assert!(files.iter().any(|entry| entry.name == "worktree-only.txt"));
    assert!(!files.iter().any(|entry| entry.name == "main-only.txt"));
    assert!(host.call(read(session, "main-only.txt")).await.is_err());
}

async fn viewer(server: &Server) -> Host {
    use aster_protocol::{Enrollment, Role};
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
            name: "worktree viewer".into(),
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
async fn worktree_options_create_project_session_and_keep_binding_across_archive_and_restart() {
    let mut server = Server::start_with(configure_worktree_projects).await;
    let host = server.host();
    let Reply::Status {
        access, projects, ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!("expected status")
    };
    assert!(access["text"].worktrees && access["text"].worktree_sessions);
    assert_eq!(
        projects.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["north", "south"]
    );

    let listed = options(&host, "text", Some("north")).await;
    assert_eq!(listed.len(), 1);
    let choice = &listed[0];
    assert_eq!(choice.name, "north-review");
    assert_eq!(choice.branch.as_deref(), Some("north-review"));
    assert_eq!(choice.id.len(), 64);
    assert!(choice.id.bytes().all(|b| b.is_ascii_hexdigit()));

    let Reply::Session(session) = host
        .call(Call::CreateInWorktree {
            title: "Review north".into(),
            agent: "text".into(),
            project: Some("north".into()),
            worktree: choice.id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected session")
    };
    assert_eq!(session.title, "Review north");
    assert_eq!(session.agent, "text");
    assert_eq!(session.project.as_deref(), Some("north"));
    assert_eq!(session.worktree.as_deref(), Some("north-review"));
    assert!(!session.archived);
    assert_north_worktree_root(&host, &session.id).await;

    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert!(sessions.iter().any(|item| {
        item.id == session.id
            && item.project.as_deref() == Some("north")
            && item.worktree.as_deref() == Some("north-review")
    }));

    let Reply::Session(archived) = host
        .call(Call::Archive {
            session: session.id.clone(),
            archived: true,
        })
        .await
        .unwrap()
    else {
        panic!("expected archived session")
    };
    assert!(archived.archived);
    assert!(host.call(read(&session.id, "marker.txt")).await.is_err());
    let Reply::Session(active) = host
        .call(Call::Archive {
            session: session.id.clone(),
            archived: false,
        })
        .await
        .unwrap()
    else {
        panic!("expected restored session")
    };
    assert!(!active.archived);
    assert_north_worktree_root(&host, &session.id).await;

    host.call(Call::Archive {
        session: session.id.clone(),
        archived: true,
    })
    .await
    .unwrap();
    host.call(Call::Delete {
        session: session.id.clone(),
    })
    .await
    .unwrap();
    let Reply::Sessions(trash) = host.call(Call::Trash).await.unwrap() else {
        panic!("expected trash")
    };
    assert!(
        trash.iter().any(|item| {
            item.id == session.id && item.worktree.as_deref() == Some("north-review")
        })
    );
    let Reply::Session(restored) = host
        .call(Call::Restore {
            session: session.id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected restored session")
    };
    assert!(!restored.archived);
    assert_eq!(restored.worktree.as_deref(), Some("north-review"));
    assert_north_worktree_root(&host, &session.id).await;

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let host = server.host();
    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert!(sessions.iter().any(|item| {
        item.id == session.id
            && item.project.as_deref() == Some("north")
            && item.worktree.as_deref() == Some("north-review")
    }));
    assert_north_worktree_root(&host, &session.id).await;
    let after_restart = options(&host, "text", Some("north")).await;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].id, choice.id);
}

#[tokio::test]
async fn invalid_forged_stale_and_cross_project_worktree_selections_are_rejected() {
    let server = Server::start_with(configure_worktree_projects).await;
    let host = server.host();
    let north = options(&host, "text", Some("north")).await;
    let south = options(&host, "text", Some("south")).await;
    assert_eq!(north.len(), 1);
    assert_eq!(south.len(), 1);
    assert_eq!(north[0].name, "north-review");
    assert_eq!(south[0].name, "south-review");
    assert_ne!(north[0].id, south[0].id);
    let north_id = north[0].id.clone();
    let south_id = south[0].id.clone();

    for call in [
        create_in_worktree("text", Some("north"), &"f".repeat(64)),
        create_in_worktree("text", Some("north"), "short"),
        create_in_worktree("text", Some("south"), &north_id),
        create_in_worktree("text", Some("north"), &south_id),
        create_in_worktree("text", None, &north_id),
        create_in_worktree("text", Some("missing"), &north_id),
        create_in_worktree("acp", Some("north"), &north_id),
        create_in_worktree("acp", None, &north_id),
        create_in_worktree("missing", Some("north"), &north_id),
    ] {
        assert!(host.call(call).await.is_err());
    }
    for call in [
        Call::WorktreeOptions {
            agent: "acp".into(),
            project: Some("north".into()),
        },
        Call::WorktreeOptions {
            agent: "acp".into(),
            project: None,
        },
        Call::WorktreeOptions {
            agent: "missing".into(),
            project: Some("north".into()),
        },
        Call::WorktreeOptions {
            agent: "text".into(),
            project: Some("missing".into()),
        },
    ] {
        assert!(host.call(call).await.is_err());
    }

    let repository = server.dir.path().join("north");
    let temporary = server.dir.path().join("worktrees/north-temp");
    git(
        &repository,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "north-temp",
            temporary.to_str().unwrap(),
            "HEAD",
        ],
    );
    let with_temporary = options(&host, "text", Some("north")).await;
    assert_eq!(with_temporary.len(), 2);
    let stale = with_temporary
        .iter()
        .find(|option| option.name == "north-temp")
        .unwrap()
        .id
        .clone();
    git(
        &repository,
        &["worktree", "remove", temporary.to_str().unwrap()],
    );
    assert!(
        host.call(create_in_worktree("text", Some("north"), &stale))
            .await
            .is_err()
    );

    let Reply::Sessions(sessions) = host.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert!(sessions.is_empty());
}

#[tokio::test]
async fn viewer_cannot_list_or_create_worktree_sessions() {
    let server = Server::start_with(configure_worktree_projects).await;
    let admin = server.host();
    let choice = options(&admin, "text", Some("north")).await.remove(0);
    let viewer = viewer(&server).await;
    let Reply::Status { role, access, .. } = viewer.call(Call::Status).await.unwrap() else {
        panic!("expected status")
    };
    assert_eq!(role, aster_protocol::Role::Viewer);
    assert!(access["text"].files && access["text"].git && access["text"].git_updates);
    assert!(!access["text"].worktrees && !access["text"].worktree_sessions);
    assert!(!access["text"].write_files && !access["text"].git_write && !access["text"].terminal);

    assert!(
        viewer
            .call(Call::WorktreeOptions {
                agent: "text".into(),
                project: Some("north".into()),
            })
            .await
            .is_err()
    );
    assert!(
        viewer
            .call(Call::CreateInWorktree {
                title: "Viewer worktree".into(),
                agent: "text".into(),
                project: Some("north".into()),
                worktree: choice.id.clone(),
            })
            .await
            .is_err()
    );
    let Reply::Sessions(sessions) = admin.call(Call::Sessions).await.unwrap() else {
        panic!("expected sessions")
    };
    assert!(sessions.is_empty());

    let Reply::Session(session) = admin
        .call(Call::CreateInWorktree {
            title: "Admin worktree".into(),
            agent: "text".into(),
            project: Some("north".into()),
            worktree: choice.id,
        })
        .await
        .unwrap()
    else {
        panic!("expected session")
    };
    assert_eq!(session.worktree.as_deref(), Some("north-review"));
    assert_north_worktree_root(&admin, &session.id).await;
}

#[tokio::test]
async fn project_settings_reject_moving_bound_worktrees_and_remove_without_deleting_checkout() {
    let server = Server::start_with(|root, config| {
        configure_worktree_projects(root, config);
        config.insert_str(0, "allow_project_registration = true\n");
    })
    .await;
    let host = server.host();
    let repository = server.dir.path().join("dynamic");
    let checkout = server.dir.path().join("worktrees/dynamic-review");
    fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "-q"]);
    git(&repository, &["config", "user.name", "Aster Integration"]);
    git(
        &repository,
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(repository.join("marker.txt"), "dynamic main\n").unwrap();
    git(&repository, &["add", "marker.txt"]);
    git(&repository, &["commit", "-q", "-m", "dynamic fixture"]);
    git(
        &repository,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "dynamic-review",
            checkout.to_str().unwrap(),
            "HEAD",
        ],
    );
    fs::write(checkout.join("marker.txt"), "dynamic worktree\n").unwrap();
    host.call(Call::RegisterProject {
        id: "dynamic".into(),
        title: "Dynamic".into(),
        root: repository.to_string_lossy().into_owned(),
        agents: vec!["text".into()],
    })
    .await
    .unwrap();
    let choices = options(&host, "text", Some("dynamic")).await;
    assert_eq!(choices.len(), 1);
    let Reply::Session(session) = host
        .call(create_in_worktree("text", Some("dynamic"), &choices[0].id))
        .await
        .unwrap()
    else {
        panic!("worktree session was not created")
    };
    let moved = server.dir.path().join("moved");
    fs::create_dir(&moved).unwrap();
    assert!(
        host.call(Call::UpdateProject {
            project: "dynamic".into(),
            title: "Moved dynamic".into(),
            root: moved.to_string_lossy().into_owned(),
            expected_root: repository.to_string_lossy().into_owned(),
        })
        .await
        .is_err()
    );
    assert!(matches!(
        host.call(read(&session.id, "marker.txt")).await.unwrap(),
        Reply::Text(text) if text == "dynamic worktree\n"
    ));
    host.call(Call::RemoveProject {
        project: "dynamic".into(),
        expected_root: repository.to_string_lossy().into_owned(),
    })
    .await
    .unwrap();
    assert_eq!(
        fs::read_to_string(checkout.join("marker.txt")).unwrap(),
        "dynamic worktree\n"
    );
    assert!(host.call(read(&session.id, "marker.txt")).await.is_err());
}
