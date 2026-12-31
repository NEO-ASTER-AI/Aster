use super::*;
use aster_protocol::{ProjectAccess, Role};

fn configure(root: &std::path::Path, config: &mut String) {
    let project = root.join("north");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("marker.txt"), "north").unwrap();
    std::fs::create_dir(root.join("south")).unwrap();
    config.insert_str(
        0,
        "managed_project_access=true\nallow_project_registration=true\n",
    );
}

#[tokio::test]
async fn managed_project_access_overrides_only_explicit_projects() {
    let server = Server::start_with(configure).await;
    let host = server.host();
    let Reply::ProjectRegistered(project) = host
        .call(Call::RegisterProject {
            id: "north".into(),
            title: "North".into(),
            root: server.dir.path().join("north").display().to_string(),
            agents: vec!["text".into()],
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(project.id, "north");
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "managed project".into(),
            agent: "text".into(),
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Status {
        managed_project_access,
        project_access,
        configured_projects,
        ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    assert!(managed_project_access);
    assert!(project_access.contains_key("north"));
    assert!(configured_projects.is_empty());
    assert!(matches!(
        host.call(workspace(
            &session.id,
            Action::Read {
                path: "marker.txt".into()
            }
        ))
        .await
        .unwrap(),
        Reply::Text(_)
    ));

    let denied = ProjectAccess::default();
    assert!(matches!(
        host.call(Call::SetProjectAccess {
            project: "north".into(),
            access: denied
        })
        .await
        .unwrap(),
        Reply::ProjectAccess { .. }
    ));
    assert!(
        host.call(workspace(
            &session.id,
            Action::Read {
                path: "marker.txt".into()
            }
        ))
        .await
        .is_err()
    );
    let enabled = ProjectAccess {
        read_files: true,
        ..ProjectAccess::default()
    };
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: enabled,
    })
    .await
    .unwrap();
    assert!(matches!(
        host.call(workspace(
            &session.id,
            Action::Read {
                path: "marker.txt".into()
            }
        ))
        .await
        .unwrap(),
        Reply::Text(_)
    ));
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess {
            read_files: true,
            git_read: true,
            ..ProjectAccess::default()
        },
    })
    .await
    .unwrap();
    assert!(
        host.call(workspace(&session.id, Action::Worktrees))
            .await
            .is_err()
    );
    let Reply::Status {
        configured_projects,
        ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(configured_projects, ["north"]);
}

#[tokio::test]
async fn project_access_calls_remain_admin_only() {
    let server = Server::start_with(configure).await;
    let host = server.host();
    host.call(Call::RegisterProject {
        id: "north".into(),
        title: "North".into(),
        root: server.dir.path().join("north").display().to_string(),
        agents: vec!["text".into()],
    })
    .await
    .unwrap();
    let Reply::Invitation(invite) = host
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!()
    };
    let credential = host
        .enroll(aster_protocol::Enrollment {
            id: invite.id,
            code: invite.code,
            name: "viewer".into(),
        })
        .await
        .unwrap();
    host.call(Call::AuthorizeDevice {
        id: credential.id.clone(),
        fingerprint: credential.fingerprint.clone(),
    })
    .await
    .unwrap();
    let viewer = Host::new(&server.url, credential.token).unwrap();
    let Reply::Status {
        role,
        managed_project_access,
        project_access,
        ..
    } = viewer.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(role, Role::Viewer);
    assert!(!managed_project_access);
    assert!(!project_access["north"].files);
    assert!(
        viewer
            .call(Call::ProjectAccess {
                project: "north".into()
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn revoked_project_grant_stops_pending_writes_and_terminal_actions() {
    let server = Server::start_with(configure).await;
    let host = server.host();
    host.call(Call::RegisterProject {
        id: "north".into(),
        title: "North".into(),
        root: server.dir.path().join("north").display().to_string(),
        agents: vec!["text".into()],
    })
    .await
    .unwrap();
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "managed project".into(),
            agent: "text".into(),
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess {
            read_files: true,
            write_files: true,
            terminal: true,
            ..ProjectAccess::default()
        },
    })
    .await
    .unwrap();
    let Reply::Approval(pending) = host
        .call(workspace(
            &session.id,
            Action::CreateFile {
                path: "pending.txt".into(),
                content: "must not commit".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess::default(),
    })
    .await
    .unwrap();
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if super::approvals(&host, &session.id)
                .await
                .iter()
                .any(|item| item.id == pending.id && item.state == "failed")
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!server.dir.path().join("north/pending.txt").exists());
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess {
            read_files: true,
            terminal: true,
            ..ProjectAccess::default()
        },
    })
    .await
    .unwrap();
    host.call(Call::RegisterProject {
        id: "south".into(),
        title: "South".into(),
        root: server.dir.path().join("south").display().to_string(),
        agents: vec!["text".into()],
    })
    .await
    .unwrap();
    let Reply::Session(terminal_session) = host
        .call(Call::Create {
            title: "default terminal".into(),
            agent: "text".into(),
            project: Some("south".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Terminal(terminal) = host
        .call(workspace(
            &terminal_session.id,
            Action::OpenTerminal { rows: 24, cols: 80 },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        host.call(Call::SetProjectAccess {
            project: "south".into(),
            access: ProjectAccess::default(),
        })
        .await
        .is_err()
    );
    host.call(workspace(
        &terminal_session.id,
        Action::CloseTerminal {
            id: terminal.clone(),
        },
    ))
    .await
    .unwrap();
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess::default(),
    })
    .await
    .unwrap();
    assert!(
        host.call(workspace(
            &session.id,
            Action::OpenTerminal { rows: 24, cols: 80 },
        ))
        .await
        .is_err()
    );
}

#[tokio::test]
async fn new_explicit_deny_revokes_pending_default_project_write() {
    let server = Server::start_with(configure).await;
    let host = server.host();
    host.call(Call::RegisterProject {
        id: "north".into(),
        title: "North".into(),
        root: server.dir.path().join("north").display().to_string(),
        agents: vec!["text".into()],
    })
    .await
    .unwrap();
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "default access".into(),
            agent: "text".into(),
            project: Some("north".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let Reply::Approval(pending) = host
        .call(workspace(
            &session.id,
            Action::CreateFile {
                path: "pending-default.txt".into(),
                content: "must not commit".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::SetProjectAccess {
        project: "north".into(),
        access: ProjectAccess::default(),
    })
    .await
    .unwrap();
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if super::approvals(&host, &session.id)
                .await
                .iter()
                .any(|item| item.id == pending.id && item.state == "failed")
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(!server.dir.path().join("north/pending-default.txt").exists());
}
