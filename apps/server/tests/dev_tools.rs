#![cfg(unix)]
use aster_host::{Host, HostRuntime};
use aster_protocol::{
    Call, DevToolAction as Op, DevToolsSettings, ExtensionAction as ExtOp, GhLoginKind, GhState,
    NewSessionWorkspace, ProjectFeatureConfig, Reply, SecretString, WorkspaceAction as Action,
};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

struct Server {
    dir: tempfile::TempDir,
    process: Option<Child>,
    url: String,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(process) = self.process.as_mut() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

impl Server {
    fn write_fake_gh(dir: &Path) {
        let bin = dir.join("fake-bin");
        std::fs::create_dir_all(&bin).unwrap();
        let gh = bin.join("gh");
        let dir_str = dir.to_string_lossy();
        let script = format!(
            r#"#!/bin/sh
DIR="{dir_str}"
case "$*" in
  *--version*)
    echo "gh version 2.61.0 (2026-01-02)"
    exit 0
    ;;
  *"auth status"*)
    if [ -f "$DIR/logged_in" ]; then
      echo '{{"hosts":{{"github.com":[{{"state":"success","active":true,"host":"github.com","login":"octo-rpc","tokenSource":"keyring"}}]}}}}'
    else
      echo '{{"hosts":{{}}}}'
    fi
    exit 0
    ;;
  *--web*)
    printf '! First copy your one-time code: QWER-9876\n' >&2
    printf 'Open this URL to continue in your web browser: https://github.com/login/device\n' >&2
    i=0
    while [ $i -lt 200 ]; do
      if [ -f "$DIR/approve" ]; then
        touch "$DIR/logged_in"
        exit 0
      fi
      i=$((i + 1))
      sleep 0.05
    done
    exit 1
    ;;
  *"auth logout"*)
    rm -f "$DIR/logged_in"
    exit 0
    ;;
  *--with-token*)
    IFS= read -r tok
    if [ "$tok" = "good-token" ]; then
      touch "$DIR/logged_in"
      exit 0
    fi
    echo "HTTP 401 Bad credentials secret-echo-token" >&2
    exit 1
    ;;
esac
exit 1
"#
        );
        std::fs::write(&gh, script).unwrap();
        let mut perms = std::fs::metadata(&gh).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&gh, perms).unwrap();
    }

    fn spawn_process(&self) -> Child {
        let path_env = format!(
            "{}:{}",
            self.dir.path().join("fake-bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(self.dir.path())
            .env("ASTER_TOKEN", &self.token)
            .env("PATH", path_env)
            .arg("config.toml")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn restart(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
        self.process = Some(self.spawn_process());
        let host = self.host();
        // Wait for readiness on the tokio runtime via block_in_place.
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                timeout(Duration::from_secs(10), async {
                    while host.call(Call::Status).await.is_err() {
                        sleep(Duration::from_millis(25)).await;
                    }
                })
                .await
                .expect("restarted server did not become ready");
            });
        });
    }

    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self::write_fake_gh(dir.path());
        let repo = dir.path().join("repo");
        init_git_repo(&repo);
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();

        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        let config = format!(
            r#"listen="{addr}"
database="test.sqlite"
parallel=2
allow_project_registration=true
[access.text]
read_files=true
git=true
git_write=true
shell="/bin/sh"
[agents.text]
program="/bin/sh"
args=["-c", "cat; printf done"]
protocol="text"
cwd="{repo}"
timeout_secs=5
"#,
            repo = repo.display()
        );
        std::fs::write(dir.path().join("config.toml"), config).unwrap();

        let mut server = Self {
            dir,
            process: None,
            url: format!("http://{addr}"),
            token,
        };
        server.process = Some(server.spawn_process());
        let host = server.host();
        timeout(Duration::from_secs(10), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("server did not become ready");

        let host = server.host();
        for (id, root) in [("repo", "repo"), ("plain", "plain")] {
            let root_path = server.dir.path().join(root);
            let reply = host
                .call(Call::RegisterProject {
                    id: id.into(),
                    title: id.into(),
                    root: root_path.display().to_string(),
                    agents: vec!["text".into()],
                })
                .await
                .unwrap();
            assert!(
                matches!(reply, Reply::ProjectRegistered(_)),
                "register {id}: {reply:?}"
            );
        }
        server
    }

    fn host(&self) -> Host {
        Host::new(&self.url, self.token.clone()).unwrap()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn init_git_repo(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "init").unwrap();
    git(root, &["add", "README.md"]);
    git(
        root,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    );
}

async fn dev_status(host: &Host) -> aster_protocol::DevToolsStatus {
    let reply = host
        .call(Call::DevTools { action: Op::Status })
        .await
        .unwrap();
    match reply {
        Reply::DevToolsStatus(status) => status,
        other => panic!("expected DevToolsStatus, got {other:?}"),
    }
}

async fn save_settings(host: &Host, settings: DevToolsSettings) -> aster_protocol::DevToolsStatus {
    let reply = host
        .call(Call::DevTools {
            action: Op::Save { settings },
        })
        .await
        .unwrap();
    match reply {
        Reply::DevToolsStatus(status) => status,
        other => panic!("expected DevToolsStatus on save, got {other:?}"),
    }
}

async fn poll_login(host: &Host, id: &str, want_terminal: bool) -> aster_protocol::GhLoginState {
    timeout(Duration::from_secs(10), async {
        loop {
            let reply = host
                .call(Call::DevTools {
                    action: Op::LoginStatus {
                        id: Some(id.to_owned()),
                    },
                })
                .await
                .unwrap();
            if let Reply::GhLogin(state) = reply {
                let terminal = matches!(
                    state.kind,
                    GhLoginKind::Succeeded
                        | GhLoginKind::Failed
                        | GhLoginKind::Cancelled
                        | GhLoginKind::Idle
                );
                if (want_terminal && terminal)
                    || (!want_terminal
                        && state.kind == GhLoginKind::Waiting
                        && state.code.is_some())
                {
                    return state;
                }
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("gh login state polling timed out")
}

async fn create_project_session(
    host: &Host,
    project: &str,
    title: &str,
) -> aster_protocol::Session {
    let reply = host
        .call(Call::Create {
            title: title.into(),
            agent: "text".into(),
            project: Some(project.into()),
        })
        .await
        .unwrap();
    match reply {
        Reply::Session(session) => session,
        other => panic!("expected Session, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dev_tools_gh_login_and_settings_work_end_to_end_over_rpc() {
    let mut server = Server::start().await;
    let host = server.host();

    // Initial status: real git found, fake gh installed and signed out.
    let status = dev_status(&host).await;
    assert!(status.git.found, "git should be found on PATH");
    assert_eq!(status.gh.state, GhState::SignedOut);
    assert!(status.can_edit && status.can_login);
    assert_eq!(status.settings, DevToolsSettings::default());

    // Browser device flow via RPC against the target server process.
    let reply = host
        .call(Call::DevTools {
            action: Op::LoginStart,
        })
        .await
        .unwrap();
    let Reply::GhLogin(started) = reply else {
        panic!("expected GhLogin reply");
    };
    assert!(!started.id.is_empty());
    let waiting = poll_login(&host, &started.id, false).await;
    assert_eq!(waiting.code.as_deref(), Some("QWER-9876"));
    assert_eq!(
        waiting.url.as_deref(),
        Some("https://github.com/login/device")
    );

    std::fs::write(server.path("approve"), b"1").unwrap();
    let done = poll_login(&host, &started.id, true).await;
    assert_eq!(done.kind, GhLoginKind::Succeeded);
    assert_eq!(done.account.as_deref(), Some("octo-rpc"));

    // Logout through RPC restores signed-out state.
    let reply = host
        .call(Call::DevTools {
            action: Op::Logout {
                account: done.account.clone(),
            },
        })
        .await
        .unwrap();
    let Reply::DevToolsStatus(after_logout) = reply else {
        panic!("expected DevToolsStatus after logout");
    };
    assert_eq!(after_logout.gh.state, GhState::SignedOut);

    // Token login failure must not leak the token into returned state.
    let reply = host
        .call(Call::DevTools {
            action: Op::LoginToken {
                token: SecretString::new("bad-token-abc"),
            },
        })
        .await
        .unwrap();
    let Reply::GhLogin(token_start) = reply else {
        panic!("expected GhLogin for token login");
    };
    let failed = poll_login(&host, &token_start.id, true).await;
    assert_eq!(failed.kind, GhLoginKind::Failed);
    let message = failed.message.unwrap_or_default();
    assert!(!message.contains("bad-token-abc"));

    // Invalid settings are rejected with an inline error and do not persist.
    let invalid = save_settings(
        &host,
        DevToolsSettings {
            worktree_root: Some("relative/path".into()),
            ctrl_copy_paste: true,
            ..Default::default()
        },
    )
    .await;
    assert!(invalid.error.is_some());
    assert!(!invalid.settings.ctrl_copy_paste);
    assert!(invalid.settings.worktree_root.is_none());

    // Valid settings persist on the host and update Status snapshot field.
    let custom_root = server.path("chosen-worktrees");
    let saved = save_settings(
        &host,
        DevToolsSettings {
            background_fetch: true,
            worktree_root: Some(custom_root.display().to_string()),
            shell_path: Some("/bin/sh".into()),
            ctrl_copy_paste: true,
            ..Default::default()
        },
    )
    .await;
    assert!(saved.error.is_none(), "save error: {:?}", saved.error);
    assert_eq!(
        saved.settings.worktree_root.as_deref(),
        Some(custom_root.canonicalize().unwrap().to_str().unwrap())
    );
    assert!(saved.settings.ctrl_copy_paste);

    server.restart();
    let host = server.host();
    let after_restart = dev_status(&host).await;
    assert!(after_restart.settings.ctrl_copy_paste);
    assert!(after_restart.settings.background_fetch);
    assert_eq!(
        after_restart.settings.shell_path.as_deref(),
        Some(
            Path::new("/bin/sh")
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn default_new_session_workspace_policy_and_project_override() {
    let server = Server::start().await;
    let host = server.host();

    // Host default Local: project session is local.
    let local = create_project_session(&host, "repo", "default local").await;
    assert!(local.worktree.is_none());

    // Worktrees base defaults to sibling `<project>-worktrees` when host.toml omits it.
    let sibling_base = server.path("repo-worktrees");
    assert!(!sibling_base.exists());

    let saved = save_settings(
        &host,
        DevToolsSettings {
            new_session_workspace: NewSessionWorkspace::Worktree,
            ..Default::default()
        },
    )
    .await;
    assert!(saved.error.is_none());
    let wt_session = create_project_session(&host, "repo", "auto worktree").await;
    assert!(wt_session.worktree.is_some(), "expected worktree session");
    assert!(sibling_base.is_dir(), "default worktree base should exist");
    // Git status inside the session resolves through validated worktree root.
    let git_reply = host
        .call(Call::Workspace {
            session: wt_session.id.clone(),
            action: Action::GitStatus,
        })
        .await
        .unwrap();
    assert!(
        matches!(git_reply, Reply::Text(_)),
        "unexpected git reply: {git_reply:?}"
    );

    // Remember remembers last choice for the project (Worktree for repo, Local for non-git).
    let plain_session = create_project_session(&host, "plain", "non git falls back").await;
    assert!(plain_session.worktree.is_none());

    save_settings(
        &host,
        DevToolsSettings {
            new_session_workspace: NewSessionWorkspace::Remember,
            ..Default::default()
        },
    )
    .await;
    let remembered = create_project_session(&host, "repo", "remembered worktree").await;
    assert!(
        remembered.worktree.is_some(),
        "remember should reuse project's last worktree choice"
    );

    // Per-project override Local beats host Worktree policy and updates remembered choice.
    let feature = ProjectFeatureConfig {
        worktree: aster_protocol::WorktreeTemplate {
            new_session_workspace: Some(NewSessionWorkspace::Local),
            ..Default::default()
        },
        ..Default::default()
    };
    let reply = host
        .call(Call::Extension {
            action: ExtOp::SaveProjectConfig {
                project: "repo".into(),
                expected_updated: 0,
                config: feature,
            },
        })
        .await
        .unwrap();
    assert!(
        matches!(reply, Reply::ProjectFeatureConfig(_)),
        "save project feature config failed: {reply:?}"
    );
    save_settings(
        &host,
        DevToolsSettings {
            new_session_workspace: NewSessionWorkspace::Worktree,
            ..Default::default()
        },
    )
    .await;
    let overridden = create_project_session(&host, "repo", "project override local").await;
    assert!(overridden.worktree.is_none(), "project override must win");
}
