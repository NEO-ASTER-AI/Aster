use super::*;
use aster_protocol::{BranchKind, Role, TurnOptions};
use std::{fmt::Write, fs, path::Path};

fn configure(root: &Path, config: &mut String) {
    fs::create_dir_all(root.join("north")).unwrap();
    for (name, access) in [
        (
            "old",
            "[access.old]\nread_files=true\nwrite_files=true\ngit=true\ngit_write=true\nshell=\"/bin/sh\"\n",
        ),
        ("limited", "[access.limited]\nread_files=true\n"),
        ("other", "[access.other]\nread_files=true\n"),
        (
            "commands",
            "[access.commands]\nread_files=true\nagent_commands=true\n",
        ),
        (
            "patches",
            "[access.patches]\nread_files=true\nwrite_files=true\nagent_patches=true\n",
        ),
    ] {
        let model = match name {
            "old" => "model=\"old-model\"\nmodel_allowlist=[\"old-model\"]\n",
            "limited" => "model=\"new-model\"\nmodel_allowlist=[\"new-model\"]\n",
            _ => "",
        };
        writeln!(
            config,
            r#"
[agents.{name}]
program="/bin/sh"
args=["-c", "cat >/dev/null; echo done"]
protocol="text"
cwd="{}"
timeout_secs=5
{model}{access}"#,
            root.join("project").display()
        )
        .unwrap();
    }
    writeln!(
        config,
        r#"
[projects.north]
cwd="{}"
agents=["old", "limited"]
"#,
        root.join("north").display()
    )
    .unwrap();
}

async fn side(host: &Host, parent: &str, agent: &str) -> String {
    let Reply::Session(session) = host
        .call(Call::Branch {
            session: parent.into(),
            agent: agent.into(),
            title: "side".into(),
            kind: BranchKind::Side,
            prompt: None,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    session.id
}

async fn main_session(host: &Host, agent: &str, project: Option<&str>) -> String {
    let Reply::Session(session) = host
        .call(Call::Create {
            title: "main".into(),
            agent: agent.into(),
            project: project.map(str::to_owned),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    session.id
}

#[tokio::test]
async fn side_agent_switch_enforces_roles_permissions_project_and_concurrency() {
    let mut server = Server::start_with(configure).await;
    let admin = server.host();
    let main = main_session(&admin, "old", None).await;
    let child = side(&admin, &main, "old").await;
    let viewer = super::context::device(&server, Role::Viewer).await;
    assert!(
        viewer
            .call(Call::SetSideAgent {
                session: child.clone(),
                agent: "limited".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err()
    );
    let operator = super::context::device(&server, Role::Operator).await;
    assert!(
        operator
            .call(Call::SetSideAgent {
                session: child.clone(),
                agent: "missing".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err()
    );
    for expanding in ["commands", "patches"] {
        assert!(
            operator
                .call(Call::SetSideAgent {
                    session: child.clone(),
                    agent: expanding.into(),
                    expected_agent: "old".into(),
                })
                .await
                .is_err(),
            "{expanding} expands effective permissions"
        );
    }
    let Reply::Session(switched) = operator
        .call(Call::SetSideAgent {
            session: child.clone(),
            agent: "limited".into(),
            expected_agent: "old".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(switched.agent, "limited");
    assert!(
        operator
            .call(Call::SetSideAgent {
                session: child.clone(),
                agent: "old".into(),
                expected_agent: "limited".into(),
            })
            .await
            .is_err(),
        "switching back would expand permissions"
    );
    assert!(
        admin
            .call(Call::SetSideAgent {
                session: child.clone(),
                agent: "other".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err(),
        "stale expected agent must fail CAS"
    );

    let project_main = main_session(&admin, "old", Some("north")).await;
    let project_side = side(&admin, &project_main, "old").await;
    assert!(
        admin
            .call(Call::SetSideAgent {
                session: project_side.clone(),
                agent: "other".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err(),
        "agent outside project allowlist"
    );
    assert!(
        admin
            .call(Call::SetSideAgent {
                session: project_side.clone(),
                agent: "limited".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_ok()
    );

    let race = side(&admin, &main, "old").await;
    let (a, b) = tokio::join!(
        admin.call(Call::SetSideAgent {
            session: race.clone(),
            agent: "limited".into(),
            expected_agent: "old".into(),
        }),
        admin.call(Call::SetSideAgent {
            session: race.clone(),
            agent: "other".into(),
            expected_agent: "old".into(),
        })
    );
    assert_ne!(a.is_ok(), b.is_ok());

    let persisted = side(&admin, &main, "old").await;
    admin
        .call(Call::SetSideAgent {
            session: persisted.clone(),
            agent: "limited".into(),
            expected_agent: "old".into(),
        })
        .await
        .unwrap();
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let restored = server.host();
    let Reply::Board(cards) = restored.call(Call::Board).await.unwrap() else {
        panic!()
    };
    let card = cards
        .iter()
        .find(|card| card.session.id == persisted)
        .unwrap();
    assert_eq!(card.session.agent, "limited");
}

fn git(root: &Path, args: &[&str]) {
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
}

fn configure_worktree(root: &Path, config: &mut String) {
    let repository = root.join("wt-repo");
    let checkout = root.join("worktrees").join("review");
    fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "-q"]);
    git(&repository, &["config", "user.name", "Aster Integration"]);
    git(
        &repository,
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(repository.join("marker.txt"), "main\n").unwrap();
    git(&repository, &["add", "marker.txt"]);
    git(&repository, &["commit", "-q", "-m", "fixture"]);
    git(
        &repository,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "review",
            checkout.to_str().unwrap(),
            "HEAD",
        ],
    );
    fs::write(checkout.join("marker.txt"), "worktree\n").unwrap();
    for name in ["old", "old2"] {
        writeln!(
            config,
            r#"
[agents.{name}]
program="/bin/sh"
args=["-c", "cat >/dev/null; echo done"]
protocol="text"
cwd="{}"
timeout_secs=5
[access.{name}]
read_files=true
write_files=true
git=true
git_write=true
worktrees_dir="{}"
shell="/bin/sh"
"#,
            root.join("project").display(),
            root.join("worktrees").display()
        )
        .unwrap();
    }
    writeln!(
        config,
        r#"
[agents.limited]
program="/bin/sh"
args=["-c", "cat >/dev/null; echo done"]
protocol="text"
cwd="{}"
timeout_secs=5
[access.limited]
read_files=true
[projects.wt]
cwd="{}"
agents=["old", "old2", "limited"]
"#,
        root.join("project").display(),
        repository.display()
    )
    .unwrap();
}

#[tokio::test]
async fn side_agent_switch_prechecks_worktree_and_keeps_checkout() {
    let server = Server::start_with(configure_worktree).await;
    let host = server.host();
    let Reply::WorktreeOptions { items, .. } = host
        .call(Call::WorktreeOptions {
            agent: "old".into(),
            project: Some("wt".into()),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let option = &items[0];
    let Reply::Session(worktree) = host
        .call(Call::CreateInWorktree {
            title: "review".into(),
            agent: "old".into(),
            project: Some("wt".into()),
            worktree: option.id.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(worktree.worktree.as_deref(), Some("review"));
    let child = side(&host, &worktree.id, "old").await;
    assert!(
        host.call(Call::SetSideAgent {
            session: child.clone(),
            agent: "limited".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_err(),
        "agent without worktrees_dir must be rejected before update"
    );
    let Reply::Board(cards) = host.call(Call::Board).await.unwrap() else {
        panic!()
    };
    let card = cards.iter().find(|c| c.session.id == child).unwrap();
    assert_eq!(card.session.agent, "old");
    assert_eq!(card.session.worktree.as_deref(), Some("review"));
    assert!(
        host.call(Call::SetSideAgent {
            session: child.clone(),
            agent: "old2".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_ok(),
        "valid worktree agent should pass precheck"
    );
    let Reply::Board(cards) = host.call(Call::Board).await.unwrap() else {
        panic!()
    };
    let card = cards.iter().find(|c| c.session.id == child).unwrap();
    assert_eq!(card.session.agent, "old2");
    assert_eq!(card.session.worktree.as_deref(), Some("review"));
}

#[tokio::test]
async fn side_agent_switch_rejects_old_model_options_and_queued_turn() {
    let server = Server::start_with(configure).await;
    let admin = server.host();
    let main = main_session(&admin, "old", None).await;
    let child = side(&admin, &main, "old").await;
    admin
        .call(Call::SetSideAgent {
            session: child.clone(),
            agent: "limited".into(),
            expected_agent: "old".into(),
        })
        .await
        .unwrap();
    let before = match admin
        .call(Call::History {
            session: child.clone(),
        })
        .await
        .unwrap()
    {
        Reply::History(items) => items.len(),
        _ => panic!(),
    };
    assert!(
        admin
            .call(Call::SubmitWithOptions {
                session: child.clone(),
                id: Uuid::new_v4().to_string(),
                prompt: "old options".into(),
                files: Vec::new(),
                memories: Vec::new(),
                options: TurnOptions {
                    model: Some("old-model".into()),
                    reasoning_effort: None,
                    permission_mode: None,
                },
            })
            .await
            .is_err(),
        "old agent model must be rejected by validate_turn_options after switch"
    );
    let Reply::History(items) = admin
        .call(Call::History {
            session: child.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), before, "rejected options must not add history");

    let queued_side = side(&admin, &main, "old").await;
    admin
        .call(Call::PauseQueue {
            session: queued_side.clone(),
            paused: true,
        })
        .await
        .unwrap();
    let task = Uuid::new_v4().to_string();
    admin
        .call(Call::Submit {
            session: queued_side.clone(),
            id: task.clone(),
            prompt: "stay queued".into(),
        })
        .await
        .unwrap();
    assert!(
        admin
            .call(Call::SetSideAgent {
                session: queued_side.clone(),
                agent: "limited".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err(),
        "queued task must block switching"
    );
    let Reply::History(items) = admin
        .call(Call::History {
            session: queued_side.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "queued");
    admin.call(Call::Cancel { id: task }).await.unwrap();
}
