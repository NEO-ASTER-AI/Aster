#![cfg(unix)]
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, Reply, Task, WorkspaceAction as Action};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

struct Server {
    dir: tempfile::TempDir,
    process: Child,
    url: String,
    token: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
impl Server {
    fn spawn(dir: &tempfile::TempDir, token: &str) -> Child {
        Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(dir)
            .env("ASTER_TOKEN", token)
            .arg("config.toml")
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }
    async fn start() -> Self {
        Self::start_with(|_, _| {}).await
    }
    async fn start_with(setup: impl FnOnce(&std::path::Path, &mut String)) -> Self {
        // The server canonicalizes roots; match that when TMPDIR is a symlink (macOS /var).
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let worktrees = dir.path().join("worktrees");
        std::fs::create_dir(&worktrees).unwrap();
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        std::fs::write(
            dir.path().join("config.toml"),
            format!(
                r#"listen="{addr}"
database="runtime.sqlite"
parallel=2
[access.text]
read_files=true
write_files=true
git=true
git_write=true
worktrees_dir="{}"
shell="/bin/sh"
[access.acp_files]
read_files=true
write_files=true
[agents.text]
program="/bin/sh"
args=["-c", 'cat; sleep 0.25; printf done']
protocol="text"
cwd="{}"
timeout_secs=5
[agents.slow]
program="/bin/sleep"
args=["2"]
protocol="text"
cwd="/"
timeout_secs=1
[agents.acp]
program="/usr/bin/python3"
args=["{}"]
protocol="acp"
cwd="/"
timeout_secs=30
[agents.acp_files]
program="/usr/bin/python3"
args=["{}"]
protocol="acp"
cwd="{}"
timeout_secs=30
"#,
                worktrees.display(),
                project.display(),
                dir.path().join("agent.py").display(),
                dir.path().join("agent_files.py").display(),
                project.display()
            ),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("agent.py"),
            include_str!("../../../tests/acp.py"),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("agent_files.py"),
            include_str!("../../../tests/acp_files.py"),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("agent_events.py"),
            include_str!("../../../tests/agent_events.py"),
        )
        .unwrap();
        let config = dir.path().join("config.toml");
        let mut source = std::fs::read_to_string(&config).unwrap();
        let questions = dir.path().join("ask.py");
        std::fs::write(&questions, include_str!("../../../tests/acp_questions.py")).unwrap();
        source.push_str(&format!(
            r#"
[agents.ask]
program="/usr/bin/python3"
args=["{}"]
protocol="acp"
cwd="/"
timeout_secs=30
"#,
            questions.display()
        ));
        std::fs::write(
            dir.path().join("steering.py"),
            include_str!("../../../tests/acp_steering.py"),
        )
        .unwrap();
        source.push_str(&format!(
            r#"
[agents.steer]
program="/usr/bin/python3"
args=["{}"]
protocol="acp"
cwd="/"
timeout_secs=30
"#,
            dir.path().join("steering.py").display()
        ));
        source.push_str(&format!(
            r#"
[agents.acp_reader]
program="/usr/bin/python3"
args=["{}", "read-only"]
protocol="acp"
cwd="{}"
timeout_secs=30
[access.acp_reader]
read_files=true
"#,
            dir.path().join("agent_files.py").display(),
            project.display()
        ));
        std::fs::write(
            dir.path().join("app.py"),
            include_str!("../../../tests/codex_app.py"),
        )
        .unwrap();
        for name in ["app", "restricted", "mismatch"] {
            source.push_str(&format!(
                r#"
[agents.{name}]
program="/usr/bin/python3"
args=["{}","{name}"]
protocol="codex-app-server"
model="fixture"
resume=true
cwd="{}"
timeout_secs=20
"#,
                dir.path().join("app.py").display(),
                project.display()
            ));
        }
        source.push_str(
            r#"
[access.app]
read_files=true
write_files=true
agent_patches=true
agent_commands=true
"#,
        );
        for name in ["acp", "codex", "claude"] {
            source.push_str(&format!(
                r#"
[agents.test_{name}]
program="/usr/bin/python3"
args=["{}","{name}"]
protocol="{name}"
model="test"
provider="fixture"
resume=true
cwd="/"
timeout_secs=30
env={{TEST_CONFIG="configured"}}
"#,
                dir.path().join("agent_events.py").display()
            ));
        }
        setup(dir.path(), &mut source);
        std::fs::write(&config, source).unwrap();
        let process = Self::spawn(&dir, &token);
        let server = Self {
            dir,
            process,
            url: format!("http://{addr}"),
            token,
        };
        server.ready().await;
        server
    }
    fn host(&self) -> Host {
        Host::new(&self.url, self.token.clone()).unwrap()
    }
    async fn ready(&self) {
        let host = self.host();
        timeout(Duration::from_secs(5), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    async fn session(&self, agent: &str) -> String {
        let Reply::Session(s) = self
            .host()
            .call(Call::Create {
                title: "first".into(),
                agent: agent.into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        s.id
    }
    async fn wait(&self, session: &str, condition: impl Fn(&[Task]) -> bool) -> Vec<Task> {
        let host = self.host();
        timeout(Duration::from_secs(25), async {
            loop {
                let Reply::History(items) = host
                    .call(Call::History {
                        session: session.into(),
                    })
                    .await
                    .unwrap()
                else {
                    panic!()
                };
                if condition(&items) {
                    return items;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }
}
fn submit(session: &str) -> Call {
    Call::Submit {
        session: session.into(),
        id: Uuid::new_v4().to_string(),
        prompt: "hello 世界".into(),
    }
}

#[tokio::test]
async fn disconnect_replay_and_fork() {
    let server = Server::start().await;
    assert!(
        Host::new(&server.url, "bad".into())
            .unwrap()
            .call(Call::Sessions)
            .await
            .is_err()
    );
    assert!(Host::new("http://example.org", String::new()).is_err());
    let session = server.session("text").await;
    let req = submit(&session);
    let host = server.host();
    let (a, b) = tokio::join!(host.call(req.clone()), host.call(req.clone()));
    assert!(a.is_ok() && b.is_ok());
    drop(host);
    let items = server.wait(&session, |v| v[0].state == "completed").await;
    let host = server.host();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "completed");
    assert_eq!(items[0].output, "hello 世界done");
    let mut conflict = req;
    if let Call::Submit { ref mut prompt, .. } = conflict {
        *prompt = "changed".into();
    }
    assert!(host.call(conflict).await.is_err());
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(session.clone()),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(events.windows(2).all(|w| w[0].seq < w[1].seq));
    let after = events.last().unwrap().seq;
    assert_eq!(events.last().unwrap().kind, "TaskCompleted");
    let (events, rename) = tokio::join!(
        host.call(Call::Events {
            session: Some(session.clone()),
            after,
            wait_ms: 2000
        }),
        host.call(Call::Rename {
            session: session.clone(),
            title: "new".into()
        })
    );
    rename.unwrap();
    assert!(matches!(events.unwrap(),Reply::Events(v) if v.len()==1 && v[0].seq>after));
    let Reply::Session(fork) = host
        .call(Call::Fork {
            session,
            title: "copy".into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        server.wait(&fork.id, |v| v.len() == 1).await[0].output,
        items[0].output
    );
}
#[tokio::test]
async fn approval_is_single_use_and_survives_client_change() {
    let server = Server::start().await;
    for allow in [true, false] {
        let sid = server.session("acp").await;
        server.host().call(submit(&sid)).await.unwrap();
        let pending = server.wait(&sid, |v| v[0].approval.is_some()).await;
        let decision = Call::Decide {
            id: pending[0].approval.clone().unwrap(),
            allow,
        };
        server.host().call(decision.clone()).await.unwrap();
        assert!(server.host().call(decision).await.is_err());
        let done = server.wait(&sid, |v| v[0].state == "completed").await;
        assert_eq!(done[0].output, if allow { "yes" } else { "no" });
    }
}
#[tokio::test]
async fn independent_sessions_and_cancellation() {
    let server = Server::start().await;
    let host = server.host();
    let a = server.session("acp").await;
    let b = server.session("text").await;
    for sid in [&a, &a, &b] {
        host.call(submit(sid)).await.unwrap();
    }
    server.wait(&b, |v| v[0].state == "completed").await;
    let tasks = server.wait(&a, |v| v[0].approval.is_some()).await;
    assert_eq!(tasks[1].state, "queued");
    for t in tasks.iter().rev() {
        host.call(Call::Cancel { id: t.id.clone() }).await.unwrap();
    }
    server
        .wait(&a, |v| v.iter().all(|t| t.state == "cancelled"))
        .await;
    let slow = server.session("slow").await;
    host.call(submit(&slow)).await.unwrap();
    let failed = server.wait(&slow, |v| v[0].state == "failed").await;
    assert_eq!(failed[0].error.as_deref(), Some("agent timed out"));
}
#[tokio::test]
async fn crash_marks_interrupted_and_runs_queue_once() {
    let mut server = Server::start().await;
    let sid = server.session("acp").await;
    for _ in 0..2 {
        server.host().call(submit(&sid)).await.unwrap();
    }
    server.wait(&sid, |v| v[0].approval.is_some()).await;
    assert!(aster_storage::Store::open(&server.dir.path().join("runtime.sqlite")).is_err());
    server.process.kill().unwrap();
    server.process.wait().unwrap();
    server.process = Server::spawn(&server.dir, &server.token);
    server.ready().await;
    let tasks = server.wait(&sid, |v| v[1].approval.is_some()).await;
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].state, "interrupted");
    assert!(tasks[0].approval.is_none());
    server
        .host()
        .call(Call::Cancel {
            id: tasks[1].id.clone(),
        })
        .await
        .unwrap();
    server.wait(&sid, |v| v[1].state == "cancelled").await;
}

fn workspace(session: &str, action: Action) -> Call {
    Call::Workspace {
        session: session.into(),
        action,
    }
}

#[tokio::test]
async fn scoped_files_and_real_git() {
    let server = Server::start().await;
    let project = server.dir.path().join("project");
    let host = server.host();
    let sid = server.session("text").await;
    let disabled = server.session("slow").await;
    assert!(
        host.call(workspace(&disabled, Action::List { path: ".".into() }))
            .await
            .is_err()
    );
    std::fs::write(project.join("file.txt"), "hello\n").unwrap();
    std::os::unix::fs::symlink("../config.toml", project.join("outside")).unwrap();
    for path in ["../config.toml", "outside", "/etc/hosts"] {
        assert!(
            host.call(workspace(&sid, Action::Read { path: path.into() }))
                .await
                .is_err()
        );
    }
    let list = host
        .call(workspace(&sid, Action::List { path: ".".into() }))
        .await
        .unwrap();
    assert!(matches!(list,Reply::Files(v) if v.len()==1 && v[0].name=="file.txt"));
    let file = host
        .call(workspace(
            &sid,
            Action::Read {
                path: "file.txt".into(),
            },
        ))
        .await
        .unwrap();
    assert!(matches!(file,Reply::Text(s) if s=="hello\n"));
    for args in [["init", "-q"], ["add", "file.txt"]] {
        assert!(
            Command::new("git")
                .current_dir(&project)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    for action in [Action::GitStatus, Action::GitDiff { staged: true }] {
        let reply = host.call(workspace(&sid, action)).await.unwrap();
        assert!(matches!(reply,Reply::Text(s) if s.contains("file.txt")));
    }
}

async fn approvals(host: &Host, session: &str) -> Vec<aster_protocol::Approval> {
    let Reply::Approvals(items) = host
        .call(Call::Approvals {
            session: session.into(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    items
}

#[tokio::test]
async fn file_edits_require_current_content_and_one_time_approval() {
    let server = Server::start().await;
    let project = server.dir.path().join("project");
    std::fs::write(project.join("file.txt"), "before\n").unwrap();
    let host = server.host();
    let sid = server.session("text").await;
    let disabled = server.session("slow").await;
    let write = |content: &str, expected: &str| Action::Write {
        path: "file.txt".into(),
        content: content.into(),
        expected: expected.into(),
    };
    assert!(
        host.call(workspace(&disabled, write("no", "before\n")))
            .await
            .is_err()
    );
    assert!(
        host.call(workspace(&sid, write("no", "stale")))
            .await
            .is_err()
    );
    let Reply::Approval(pending) = host
        .call(workspace(&sid, write("denied\n", "before\n")))
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: false,
    })
    .await
    .unwrap();
    assert!(
        host.call(Call::Decide {
            id: pending.id,
            allow: false
        })
        .await
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(project.join("file.txt")).unwrap(),
        "before\n"
    );

    let Reply::Approval(pending) = host
        .call(workspace(&sid, write("after\n", "before\n")))
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let result = timeout(Duration::from_secs(3), async {
        loop {
            let items = approvals(&host, &sid).await;
            if items
                .iter()
                .any(|a| a.id == pending.id && a.state == "failed")
            {
                panic!("file write failed: {items:?}");
            }
            if items
                .iter()
                .any(|a| a.id == pending.id && a.state == "completed")
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if result.is_err() {
        panic!(
            "approval did not finish: {:?}",
            approvals(&host, &sid).await
        );
    }
    assert_eq!(
        std::fs::read_to_string(project.join("file.txt")).unwrap(),
        "after\n"
    );

    let Reply::Approval(pending) = host
        .call(workspace(&sid, write("clobber\n", "after\n")))
        .await
        .unwrap()
    else {
        panic!()
    };
    std::fs::write(project.join("file.txt"), "external\n").unwrap();
    host.call(Call::Decide {
        id: pending.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(3), async {
        loop {
            if approvals(&host, &sid)
                .await
                .iter()
                .any(|a| a.id == pending.id && a.state == "failed")
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(project.join("file.txt")).unwrap(),
        "external\n"
    );
}

#[tokio::test]
async fn acp_file_callbacks_use_workspace_approval() {
    let server = Server::start().await;
    let project = server.dir.path().join("project");
    std::fs::write(project.join("file.txt"), "before\nsecond\n").unwrap();
    let sid = server.session("acp_files").await;
    let host = server.host();
    host.call(submit(&sid)).await.unwrap();
    let pending = timeout(Duration::from_secs(25), async {
        loop {
            let items = approvals(&host, &sid).await;
            if let Some(item) = items.iter().find(|a| a.state == "pending") {
                break item.clone();
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    host.call(Call::Decide {
        id: pending.id,
        allow: true,
    })
    .await
    .unwrap();
    let done = server.wait(&sid, |v| v[0].state == "completed").await;
    assert_eq!(done[0].output, "written");
    assert_eq!(
        std::fs::read_to_string(project.join("file.txt")).unwrap(),
        "after\n"
    );
}

#[tokio::test]
async fn device_pairing_code_expires_and_revocation_is_live() {
    let server = Server::start().await;
    let cert = server.dir.path().join("device");
    assert!(
        Command::new("openssl")
            .current_dir(server.dir.path())
            .args([
                "req",
                "-new",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-subj",
                "/CN=pairing-test",
                "-keyout",
                "device.key",
                "-out",
                "device.crt",
                "-days",
                "1"
            ])
            .status()
            .unwrap()
            .success()
    );
    let certificate = std::fs::read_to_string(cert.with_extension("crt")).unwrap();
    let host = server.host();
    assert!(
        host.call(Call::PairStart {
            name: "bad".into(),
            certificate: "no".into()
        })
        .await
        .is_err()
    );
    let start = |name: &str| Call::PairStart {
        name: name.into(),
        certificate: certificate.clone(),
    };
    let Reply::Pairing { device, code } = host.call(start("phone")).await.unwrap() else {
        panic!()
    };
    let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    for _ in 0..5 {
        assert!(
            host.call(Call::PairConfirm {
                id: device.id.clone(),
                code: wrong.clone()
            })
            .await
            .is_err()
        );
    }
    let Reply::Devices(items) = host.call(Call::Devices).await.unwrap() else {
        panic!()
    };
    assert_eq!(items[0].state, "expired");
    let Reply::Pairing { device, code } = host.call(start("phone")).await.unwrap() else {
        panic!()
    };
    assert_eq!(code.len(), 6);
    let Reply::Device(active) = host
        .call(Call::PairConfirm {
            id: device.id.clone(),
            code,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(active.state, "active");
    let Reply::Device(revoked) = host.call(Call::PairRevoke { id: device.id }).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(revoked.state, "revoked");
}

#[tokio::test]
async fn pty_reconnect_resize_and_replay() {
    let server = Server::start().await;
    let sid = server.session("text").await;
    let other = server.session("text").await;
    let opened = server
        .host()
        .call(workspace(&sid, Action::OpenTerminal { rows: 24, cols: 80 }))
        .await
        .unwrap();
    let Reply::Terminal(id) = opened else {
        panic!()
    };
    let host = server.host();
    let resize = Action::Resize {
        id: id.clone(),
        rows: 31,
        cols: 94,
    };
    assert!(host.call(workspace(&other, resize.clone())).await.is_err());
    host.call(workspace(&sid, resize)).await.unwrap();
    let list = host.call(workspace(&sid, Action::Terminals)).await.unwrap();
    assert!(matches!(list,Reply::Terminals(v) if v.contains(&id)));
    let snapshot = Action::TerminalScreen { id: id.clone() };
    assert!(
        host.call(workspace(&other, snapshot.clone()))
            .await
            .is_err()
    );
    let Reply::TerminalScreen {
        rows: 31,
        cols: 94,
        after,
        ..
    } = host.call(workspace(&sid, snapshot.clone())).await.unwrap()
    else {
        panic!()
    };
    let draw = Action::Input {
        id: id.clone(),
        data: "printf '\\033[2J\\033[H\\033[34m\\344\\270\\255\\346\\226\\207\\033[0m\\n'\n".into(),
    };
    host.call(workspace(&sid, draw)).await.unwrap();
    drop(host);
    let host = server.host();
    timeout(Duration::from_secs(5), async {
        loop {
            let Reply::TerminalScreen {
                lines,
                cursor,
                after: current,
                ..
            } = host.call(workspace(&sid, snapshot.clone())).await.unwrap()
            else {
                panic!()
            };
            assert_eq!(lines.len(), 31);
            if lines[0] == "中文" && current > after {
                assert!(cursor.is_some());
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let input = Action::Input {
        id: id.clone(),
        data: "stty size; exit\n".into(),
    };
    host.call(workspace(&sid, input)).await.unwrap();
    drop(host);
    let mut output = Vec::new();
    timeout(Duration::from_secs(5), async {
        let mut after = 0;
        loop {
            let reply = server
                .host()
                .call(Call::Events {
                    session: Some(sid.clone()),
                    after,
                    wait_ms: 500,
                })
                .await
                .unwrap();
            let Reply::Events(events) = reply else {
                panic!()
            };
            for event in events {
                after = event.seq;
                if event.kind == "TerminalClosed" {
                    return;
                }
                if event.kind == "TerminalOutput" {
                    let payload: serde_json::Value = serde_json::from_str(&event.text).unwrap();
                    assert_eq!(payload["id"], id);
                    output.extend(
                        STANDARD
                            .decode(payload["base64"].as_str().unwrap())
                            .unwrap(),
                    );
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&output).contains("31 94"));
    assert!(server.host().call(workspace(&sid, snapshot)).await.is_err());
    let observe = Action::ObserveTerminal { id: id.clone() };
    assert!(
        server
            .host()
            .call(workspace(&other, observe.clone()))
            .await
            .is_err()
    );
    let Reply::TerminalScreen {
        closed,
        lines,
        cursor,
        rows,
        cols,
        ..
    } = server.host().call(workspace(&sid, observe)).await.unwrap()
    else {
        panic!("expected the final screen")
    };
    assert!(closed && cursor.is_none());
    assert_eq!((rows, cols), (31, 94));
    assert!(lines.iter().any(|line| line == "31 94"));
    let list = server
        .host()
        .call(workspace(&sid, Action::Terminals))
        .await
        .unwrap();
    assert!(matches!(list, Reply::Terminals(ids) if ids.is_empty()));
}

#[tokio::test]
async fn unique_device_roles_token_rotation_and_live_revocation() {
    use aster_protocol::{Enrollment, Role};
    let server = Server::start().await;
    let admin = server.host();
    let sid = server.session("text").await;
    assert!(
        admin
            .call(Call::Invite { role: Role::Admin })
            .await
            .is_err()
    );
    let Reply::Invitation(invite) = admin
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!()
    };
    let request = Enrollment {
        id: invite.id,
        code: invite.code,
        name: "my phone".into(),
    };
    let key = admin.enroll(request.clone()).await.unwrap();
    assert!(admin.enroll(request).await.is_err());
    let client = Host::new(&server.url, key.token.clone()).unwrap();
    assert!(client.call(Call::Status).await.is_err());
    let id = key.id.clone();
    assert!(
        admin
            .call(Call::AuthorizeDevice {
                id: id.clone(),
                fingerprint: "unknown".into()
            })
            .await
            .is_err()
    );
    admin
        .call(Call::AuthorizeDevice {
            id: id.clone(),
            fingerprint: key.fingerprint.clone(),
        })
        .await
        .unwrap();
    let Reply::Status { role, access, .. } = client.call(Call::Status).await.unwrap() else {
        panic!()
    };
    assert_eq!(role, Role::Viewer);
    assert!(
        client
            .call(Call::ControlAgent {
                agent: "text".into(),
                revision: 0,
                action: aster_protocol::AgentAction::Drain
            })
            .await
            .is_err()
    );
    assert!(access["text"].files && !access["text"].write_files && !access["text"].terminal);
    let input = Call::Submit {
        session: sid.clone(),
        id: Uuid::new_v4().to_string(),
        prompt: "Task".into(),
    };
    assert!(client.call(input.clone()).await.is_err());
    assert!(client.call(Call::Devices).await.is_err());
    let Reply::Terminal(term) = admin
        .call(workspace(&sid, Action::OpenTerminal { rows: 24, cols: 80 }))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        client
            .call(workspace(&sid, Action::TerminalScreen { id: term.clone() }))
            .await
            .is_err()
    );
    admin
        .call(workspace(&sid, Action::CloseTerminal { id: term }))
        .await
        .unwrap();
    assert!(
        client
            .call(Call::Workspace {
                session: sid.clone(),
                action: Action::Terminals
            })
            .await
            .is_err()
    );
    admin
        .call(Call::DeviceRole {
            id: id.clone(),
            role: Role::Operator,
        })
        .await
        .unwrap();
    client.call(input).await.unwrap();
    std::fs::write(server.dir.path().join("project/file"), "old").unwrap();
    let Reply::Approval(a) = client
        .call(Call::Workspace {
            session: sid.clone(),
            action: Action::Write {
                path: "file".into(),
                expected: "old".into(),
                content: "new".into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(a.details.is_empty());
    let decision = Call::Decide {
        id: a.id,
        allow: false,
    };
    assert!(client.call(decision.clone()).await.is_err());
    let Reply::Events(items) = client
        .call(Call::Events {
            session: Some(sid),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        items
            .iter()
            .any(|e| e.kind == "Redacted" && e.text.is_empty())
    );
    admin
        .call(Call::DeviceRole {
            id: id.clone(),
            role: Role::Reviewer,
        })
        .await
        .unwrap();
    client.call(decision).await.unwrap();
    let Reply::Credential(next) = client.call(Call::RotateToken).await.unwrap() else {
        panic!()
    };
    assert_ne!(next.fingerprint, key.fingerprint);
    assert!(client.call(Call::Status).await.is_err());
    let renewed = Host::new(&server.url, next.token.clone()).unwrap();
    renewed.call(Call::Status).await.unwrap();
    let waiter = renewed.clone();
    let waiting = tokio::spawn(async move {
        waiter
            .call(Call::Events {
                session: None,
                after: 99999,
                wait_ms: 25000,
            })
            .await
    });
    sleep(Duration::from_millis(100)).await;
    admin
        .call(Call::PairRevoke { id: id.clone() })
        .await
        .unwrap();
    assert!(
        timeout(Duration::from_secs(2), waiting)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    assert!(renewed.call(Call::Status).await.is_err());
    let Reply::Audit(items) = admin.call(Call::Audit).await.unwrap() else {
        panic!()
    };
    assert!(
        items
            .iter()
            .any(|a| a.target == id && a.action == "revoked")
    );
    assert!(
        items
            .iter()
            .any(|a| a.actor == id && a.action == "forbidden")
    );
    let bytes = std::fs::read(server.dir.path().join("runtime.sqlite-wal")).unwrap();
    for token in [key.token, next.token] {
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    }
}

#[tokio::test]
async fn invalid_attempts_expire_device_invite() {
    use aster_protocol::{Enrollment, Role};
    let server = Server::start().await;
    let host = server.host();
    let Reply::Invitation(invite) = host
        .call(Call::Invite {
            role: Role::Operator,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    let mut request = Enrollment {
        id: invite.id,
        code: "invalid".into(),
        name: "test".into(),
    };
    for _ in 0..5 {
        assert!(host.enroll(request.clone()).await.is_err());
    }
    request.code = invite.code;
    assert!(host.enroll(request).await.is_err());
}

#[tokio::test]
async fn native_context_and_usage_across_structured_protocols() {
    let server = Server::start().await;
    let host = server.host();
    for agent in ["test_acp", "test_codex", "test_claude"] {
        let sid = server.session(agent).await;
        for (i, prompt) in ["first", "second"].iter().enumerate() {
            host.call(Call::Submit {
                session: sid.clone(),
                id: Uuid::new_v4().to_string(),
                prompt: prompt.to_string(),
            })
            .await
            .unwrap();
            let items = server
                .wait(&sid, |t| {
                    t.len() == i + 1 && matches!(t[i].state.as_str(), "completed" | "failed")
                })
                .await;
            assert_eq!(items[i].state, "completed", "{agent}: {:?}", items[i].error);
            assert_eq!(items[i].output, *prompt);
        }
        let Reply::UsageReport(report) = host
            .call(Call::UsageReport {
                session: Some(sid.clone()),
                days: 7,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(report.timeline.len(), 7);
        assert_eq!(report.timeline.iter().map(|d| d.turns).sum::<i64>(), 2);
        let Reply::Usage(rows) = host
            .call(Call::Usage {
                session: Some(sid),
                since: 0,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].turns, 2);
        assert_eq!(rows[0].provider, "fixture");
        assert_eq!(rows[0].input, if agent == "test_acp" { 6 } else { 14 });
        assert_eq!(
            rows[0].cost_usd,
            if agent == "test_claude" {
                Some(0.02)
            } else {
                None
            }
        );
    }
}

#[tokio::test]
async fn board_priority_search_branches_trash_and_inbox() {
    use aster_protocol::BranchKind;
    let server = Server::start().await;
    let host = server.host();
    let sid = server.session("text").await;
    host.call(Call::PauseQueue {
        session: sid.clone(),
        paused: true,
    })
    .await
    .unwrap();
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    for id in [&first, &second] {
        host.call(Call::Submit {
            session: sid.clone(),
            id: id.clone(),
            prompt: "hello".into(),
        })
        .await
        .unwrap();
    }
    host.call(Call::EditQueued {
        id: second.clone(),
        prompt: "你好 workspace".into(),
    })
    .await
    .unwrap();
    host.call(Call::Prioritize {
        id: second.clone(),
        interrupt: false,
    })
    .await
    .unwrap();
    assert!(
        host.call(Call::Archive {
            session: sid.clone(),
            archived: true
        })
        .await
        .is_err()
    );
    let Reply::Board(items) = host.call(Call::Board).await.unwrap() else {
        panic!()
    };
    assert!(items[0].paused && items[0].queued == 2);
    host.call(Call::PauseQueue {
        session: sid.clone(),
        paused: false,
    })
    .await
    .unwrap();
    let items = server
        .wait(&sid, |t| t.iter().all(|item| item.state == "completed"))
        .await;
    assert!(
        items
            .iter()
            .find(|item| item.id == first)
            .unwrap()
            .output
            .contains("你好")
    );
    assert!(
        host.call(Call::Prioritize {
            id: first.clone(),
            interrupt: true
        })
        .await
        .is_err()
    );
    let Reply::Hits(items) = host
        .call(Call::Search {
            query: "WORKSPACE 你好".into(),
            archived: false,
            session: None,
            project: None,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(items[0].session.id, sid);
    for (kind, count) in [
        (BranchKind::Subagent, 0),
        (BranchKind::Side, 2),
        (BranchKind::Handoff, 2),
    ] {
        let Reply::Session(child) = host
            .call(Call::Branch {
                session: sid.clone(),
                agent: "text".into(),
                title: "child".into(),
                kind,
                prompt: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let Reply::History(tasks) = host
            .call(Call::History { session: child.id })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(tasks.len(), count);
    }
    let Reply::Board(items) = host.call(Call::Board).await.unwrap() else {
        panic!()
    };
    assert_eq!(
        items
            .iter()
            .filter(|c| c.parent.as_deref() == Some(&sid))
            .count(),
        3
    );
    let Reply::Inbox(inbox) = host.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert!(inbox.len() == 2 && !inbox[0].seen);
    host.call(Call::Pin {
        session: sid.clone(),
        pinned: true,
    })
    .await
    .unwrap();
    let Reply::Board(pinned) = server.host().call(Call::Board).await.unwrap() else {
        panic!()
    };
    assert!(pinned[0].pinned && pinned[0].session.id == sid);
    host.call(Call::SetNotice {
        seq: inbox[0].seq,
        seen: true,
    })
    .await
    .unwrap();
    let Reply::Inbox(read) = host.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert!(read[0].seen && !read[1].seen);
    host.call(Call::MarkRead {
        through: inbox[0].seq,
    })
    .await
    .unwrap();
    let Reply::Inbox(inbox) = host.call(Call::Inbox).await.unwrap() else {
        panic!()
    };
    assert!(inbox.iter().all(|i| i.seen));
    assert!(
        host.call(Call::Delete {
            session: sid.clone()
        })
        .await
        .is_err()
    );
    host.call(Call::Archive {
        session: sid.clone(),
        archived: true,
    })
    .await
    .unwrap();
    host.call(Call::Delete {
        session: sid.clone(),
    })
    .await
    .unwrap();
    assert!(
        host.call(Call::History {
            session: sid.clone()
        })
        .await
        .is_err()
    );
    let Reply::Sessions(items) = host.call(Call::Trash).await.unwrap() else {
        panic!()
    };
    assert_eq!(items[0].id, sid);
    host.call(Call::Restore {
        session: sid.clone(),
    })
    .await
    .unwrap();
    let Reply::History(restored) = host.call(Call::History { session: sid }).await.unwrap() else {
        panic!()
    };
    assert_eq!(restored.len(), 2);
}

async fn approve_workspace(host: &Host, sid: &str, action: Action) -> aster_protocol::Approval {
    let Reply::Approval(request) = host.call(workspace(sid, action)).await.unwrap() else {
        panic!()
    };
    host.call(Call::Decide {
        id: request.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    let done = timeout(Duration::from_secs(5), async {
        loop {
            let current = approvals(host, sid)
                .await
                .into_iter()
                .find(|a| a.id == request.id)
                .unwrap();
            if !matches!(current.state.as_str(), "pending" | "approved") {
                break current;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(done.state, "completed", "{:?}", request);
    done
}

#[tokio::test]
async fn bounded_search_create_upload_download_and_remove() {
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let create = Action::CreateFile {
        path: "a.txt".into(),
        content: "line1\n你好 here".into(),
    };
    approve_workspace(&host, &sid, create.clone()).await;
    assert!(host.call(workspace(&sid, create)).await.is_err());
    let Reply::Matches { items, truncated } = host
        .call(workspace(
            &sid,
            Action::Find {
                path: ".".into(),
                query: "你好".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(!truncated && items.len() == 1 && items[0].line == Some(2));
    let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let upload = |path: &str, hash: &str| Action::Upload {
        path: path.into(),
        base64: "YWJj".into(),
        sha256: hash.into(),
    };
    for op in [
        upload("../leak", sha256),
        upload("file.bin", "invalid"),
        upload(".git/config", sha256),
    ] {
        assert!(host.call(workspace(&sid, op)).await.is_err());
    }
    approve_workspace(&host, &sid, upload("file.bin", sha256)).await;
    let Reply::Download {
        base64,
        sha256: actual,
    } = host
        .call(workspace(
            &sid,
            Action::Download {
                path: "file.bin".into(),
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(actual, sha256);
    assert_eq!(base64, "YWJj");
    approve_workspace(
        &host,
        &sid,
        Action::RemoveFile {
            path: "a.txt".into(),
            expected: "line1\n你好 here".into(),
        },
    )
    .await;
    assert!(!server.dir.path().join("project/a.txt").exists());
}

#[tokio::test]
async fn approved_git_rechecks_index_and_manages_worktrees() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    run(&["init", "-q"]);
    run(&["config", "user.name", "Aster Integration"]);
    run(&["config", "user.email", "test@example.invalid"]);
    let path = dir.join("file.txt");
    std::fs::write(&path, "a").unwrap();
    let stage = Action::GitWrite {
        change: Change::Stage {
            path: "file.txt".into(),
        },
    };
    let Reply::Approval(review) = host.call(workspace(&sid, stage.clone())).await.unwrap() else {
        panic!()
    };
    assert!(run(&["ls-files"]).is_empty());
    std::fs::write(&path, "b").unwrap();
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            if approvals(&host, &sid).await[0].state == "failed" {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(run(&["ls-files"]).is_empty());
    approve_workspace(&host, &sid, stage).await;
    assert_eq!(run(&["ls-files"]).trim(), "file.txt");
    for change in [
        Change::Commit {
            message: "first".into(),
        },
        Change::CreateBranch {
            branch: "test-ui".into(),
        },
        Change::SwitchBranch {
            branch: "test-ui".into(),
        },
        Change::AddWorktree {
            branch: "test-wt".into(),
        },
    ] {
        approve_workspace(&host, &sid, Action::GitWrite { change }).await;
    }
    assert!(
        matches!(host.call(workspace(&sid,Action::GitLog)).await,Ok(Reply::Text(log)) if log.contains("first"))
    );
    assert_eq!(run(&["branch", "--show-current"]).trim(), "test-ui");
    let worktree = server.dir.path().join("worktrees/test-wt");
    assert!(worktree.join("file.txt").is_file());
    let remove = Action::GitWrite {
        change: Change::RemoveWorktree {
            branch: "test-wt".into(),
        },
    };
    std::fs::write(worktree.join("new"), "dirty").unwrap();
    assert!(host.call(workspace(&sid, remove.clone())).await.is_err());
    std::fs::remove_file(worktree.join("new")).unwrap();
    approve_workspace(&host, &sid, remove).await;
    assert!(!worktree.exists());
    for change in [
        Change::Stage {
            path: "../secret".into(),
        },
        Change::AddWorktree {
            branch: "--unsafe".into(),
        },
    ] {
        assert!(
            host.call(workspace(&sid, Action::GitWrite { change }))
                .await
                .is_err()
        );
    }
}

fn git_run(dir: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn git_try(dir: &std::path::Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap())
}

fn init_git_project(dir: &std::path::Path) -> (String, String) {
    git_run(dir, &["init", "-q"]);
    git_run(dir, &["config", "user.name", "Aster Integration"]);
    git_run(dir, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(dir.join("file.txt"), "one\n").unwrap();
    git_run(dir, &["add", "file.txt"]);
    git_run(dir, &["commit", "-q", "-m", "first"]);
    let branch = git_run(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .trim()
        .to_owned();
    let head = git_run(dir, &["rev-parse", "HEAD"]).trim().to_owned();
    (branch, head)
}

fn configure_upstream(dir: &std::path::Path, branch: &str, remote: &str) {
    git_run(dir, &["remote", "add", "origin", remote]);
    git_run(
        dir,
        &["config", &format!("branch.{branch}.remote"), "origin"],
    );
    git_run(
        dir,
        &[
            "config",
            &format!("branch.{branch}.merge"),
            &format!("refs/heads/{branch}"),
        ],
    );
}

async fn wait_approval_state(host: &Host, session: &str, id: &str, state: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            if approvals(host, session)
                .await
                .iter()
                .any(|approval| approval.id == id && approval.state == state)
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn git_write_approval_requires_the_reviewed_config_fingerprint() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    init_git_project(&dir);
    let included = dir.join(".git/reviewed.inc");
    let secret = "test-git-risk-value-secret";
    std::fs::write(
        &included,
        format!("[filter \"evil\"]\n\tclean = {secret}\n"),
    )
    .unwrap();
    git_run(
        &dir,
        &["config", "include.path", included.to_str().unwrap()],
    );
    std::fs::write(dir.join("file.txt"), "two\n").unwrap();
    let stage = Action::GitWrite {
        change: Change::Stage {
            path: "file.txt".into(),
        },
    };
    let Reply::Approval(review) = host.call(workspace(&sid, stage.clone())).await.unwrap() else {
        panic!()
    };
    assert!(!review.details.contains(secret));
    let details: serde_json::Value = serde_json::from_str(&review.details).unwrap();
    let fingerprint = details["trust"]["fingerprint"].as_str().unwrap();
    assert_eq!(fingerprint.len(), 64);
    assert!(
        details["trust"]["risks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|risk| risk == "filter.evil.clean")
    );
    std::fs::write(
        &included,
        format!("[filter \"evil\"]\n\tclean = {secret}\n\tsmudge = cat\n"),
    )
    .unwrap();
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "failed").await;
    assert!(git_run(&dir, &["diff", "--cached", "--name-only"]).is_empty());

    let Reply::Approval(review) = host.call(workspace(&sid, stage)).await.unwrap() else {
        panic!()
    };
    assert!(!review.details.contains(secret));
    let details: serde_json::Value = serde_json::from_str(&review.details).unwrap();
    assert_ne!(details["trust"]["fingerprint"], fingerprint);
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "completed").await;
    assert_eq!(
        git_run(&dir, &["diff", "--cached", "--name-only"]).trim(),
        "file.txt"
    );
    let Reply::Approvals(recorded) = host
        .call(Call::Approvals {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(recorded.iter().all(|item| !item.details.contains(secret)));
    let Reply::Events(events) = host
        .call(Call::Events {
            session: Some(sid),
            after: 0,
            wait_ms: 0,
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(events.iter().all(|event| !event.text.contains(secret)));
}

#[tokio::test]
async fn approved_git_push_pushes_approved_head_and_rechecks_snapshot() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let remote = server.dir.path().join("remote.git");
    let remote_str = remote.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["init", "-q", "--bare", &remote_str]);
    let (branch, head) = init_git_project(&dir);
    configure_upstream(&dir, &branch, &remote_str);
    let push = Action::GitWrite {
        change: Change::Push,
    };
    let Reply::Approval(review) = host.call(workspace(&sid, push.clone())).await.unwrap() else {
        panic!()
    };
    let details: serde_json::Value = serde_json::from_str(&review.details).unwrap();
    assert_eq!(details["head"], head);
    assert_eq!(details["branch"], branch);
    assert_eq!(details["remote"], "origin");
    assert_eq!(details["upstream_ref"], format!("refs/heads/{branch}"));
    let url = git_run(&dir, &["remote", "get-url", "--push", "origin"]);
    let url = url.trim();
    assert_eq!(
        details["push_url_sha256"],
        aster_context::digest(url.as_bytes())
    );
    assert!(!review.details.contains(url));
    assert!(git_try(server.dir.path(), &["--git-dir", &remote_str, "show-ref"]).is_none());
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "completed").await;
    assert_eq!(
        git_run(
            server.dir.path(),
            &[
                "--git-dir",
                &remote_str,
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
        .trim(),
        head
    );

    std::fs::write(dir.join("file.txt"), "two\n").unwrap();
    git_run(&dir, &["add", "file.txt"]);
    git_run(&dir, &["commit", "-q", "-m", "second"]);
    let Reply::Approval(review) = host.call(workspace(&sid, push.clone())).await.unwrap() else {
        panic!()
    };
    std::fs::write(dir.join("file.txt"), "three\n").unwrap();
    git_run(&dir, &["add", "file.txt"]);
    git_run(&dir, &["commit", "-q", "-m", "third"]);
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "failed").await;
    assert_eq!(
        git_run(
            server.dir.path(),
            &[
                "--git-dir",
                &remote_str,
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
        .trim(),
        head
    );

    let other = server.dir.path().join("other.git");
    let other_str = other.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["init", "-q", "--bare", &other_str]);
    let Reply::Approval(review) = host.call(workspace(&sid, push)).await.unwrap() else {
        panic!()
    };
    git_run(&dir, &["remote", "set-url", "--push", "origin", &other_str]);
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "failed").await;
    assert_eq!(
        git_run(
            server.dir.path(),
            &[
                "--git-dir",
                &remote_str,
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
        .trim(),
        head
    );
    assert!(git_try(server.dir.path(), &["--git-dir", &other_str, "show-ref"]).is_none());
}

#[tokio::test]
async fn git_push_ignores_head_tags_branches_and_remote_mirror_configuration() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let remote = server.dir.path().join("remote.git");
    let remote_str = remote.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["init", "-q", "--bare", &remote_str]);
    let (branch, head) = init_git_project(&dir);
    git_run(&dir, &["tag", "lightweight"]);
    git_run(&dir, &["tag", "-a", "annotated", "-m", "annotated"]);
    git_run(&dir, &["branch", "other"]);
    configure_upstream(&dir, &branch, &remote_str);
    git_run(&dir, &["config", "remote.origin.mirror", "true"]);
    let Reply::Approval(review) = host
        .call(workspace(
            &sid,
            Action::GitWrite {
                change: Change::Push,
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "completed").await;
    let refs = git_run(server.dir.path(), &["--git-dir", &remote_str, "show-ref"]);
    let lines: Vec<_> = refs.lines().collect();
    assert_eq!(lines.len(), 1, "unexpected remote refs: {refs}");
    assert_eq!(lines[0], format!("{head} refs/heads/{branch}"));
}

#[tokio::test]
async fn git_push_rejects_multiple_push_urls() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let (branch, _) = init_git_project(&dir);
    let remote = server.dir.path().join("remote.git");
    let remote_str = remote.to_str().unwrap().to_owned();
    let extra = server.dir.path().join("extra.git");
    let extra_str = extra.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["init", "-q", "--bare", &remote_str]);
    git_run(server.dir.path(), &["init", "-q", "--bare", &extra_str]);
    configure_upstream(&dir, &branch, &remote_str);
    git_run(
        &dir,
        &["remote", "set-url", "--push", "origin", &remote_str],
    );
    git_run(
        &dir,
        &["remote", "set-url", "--add", "--push", "origin", &extra_str],
    );
    assert_eq!(
        git_run(&dir, &["remote", "get-url", "--push", "--all", "origin"])
            .lines()
            .count(),
        2
    );
    assert!(
        host.call(workspace(
            &sid,
            Action::GitWrite {
                change: Change::Push,
            },
        ))
        .await
        .is_err()
    );
    assert!(approvals(&host, &sid).await.is_empty());
}

#[tokio::test]
async fn git_push_requires_upstream_and_rejects_non_fast_forward_and_dangerous_urls() {
    use aster_protocol::{Enrollment, GitChange as Change, Role};
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let (branch, head) = init_git_project(&dir);
    let push = Action::GitWrite {
        change: Change::Push,
    };
    assert!(host.call(workspace(&sid, push.clone())).await.is_err());
    git_run(&dir, &["checkout", "-q", "--detach", "HEAD"]);
    assert!(host.call(workspace(&sid, push.clone())).await.is_err());
    git_run(&dir, &["checkout", "-q", &branch]);
    let remote = server.dir.path().join("remote.git");
    let remote_str = remote.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["init", "-q", "--bare", &remote_str]);
    configure_upstream(&dir, &branch, &remote_str);
    let Reply::Invitation(invite) = host
        .call(Call::Invite { role: Role::Viewer })
        .await
        .unwrap()
    else {
        panic!()
    };
    let key = host
        .enroll(Enrollment {
            id: invite.id,
            code: invite.code,
            name: "viewer".into(),
        })
        .await
        .unwrap();
    host.call(Call::AuthorizeDevice {
        id: key.id,
        fingerprint: key.fingerprint,
    })
    .await
    .unwrap();
    let viewer = Host::new(&server.url, key.token).unwrap();
    assert!(viewer.call(workspace(&sid, push.clone())).await.is_err());
    let marker = server.dir.path().join("ext-ran");
    for malicious in [
        format!("ext::sh -c 'touch {}'", marker.display()),
        "fd::3".into(),
    ] {
        git_run(&dir, &["remote", "set-url", "--push", "origin", &malicious]);
        assert!(host.call(workspace(&sid, push.clone())).await.is_err());
    }
    assert!(!marker.exists());
    assert!(approvals(&host, &sid).await.is_empty());
    git_run(
        &dir,
        &["remote", "set-url", "--push", "origin", &remote_str],
    );
    let Reply::Approval(review) = host.call(workspace(&sid, push.clone())).await.unwrap() else {
        panic!()
    };
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "completed").await;
    assert_eq!(
        git_run(
            server.dir.path(),
            &[
                "--git-dir",
                &remote_str,
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
        .trim(),
        head
    );
    let other = server.dir.path().join("other");
    let other_str = other.to_str().unwrap().to_owned();
    git_run(server.dir.path(), &["clone", "-q", &remote_str, &other_str]);
    git_run(&other, &["config", "user.name", "Other"]);
    git_run(&other, &["config", "user.email", "other@example.invalid"]);
    git_run(
        &other,
        &["checkout", "-q", "-B", &branch, &format!("origin/{branch}")],
    );
    std::fs::write(other.join("remote.txt"), "remote\n").unwrap();
    git_run(&other, &["add", "remote.txt"]);
    git_run(&other, &["commit", "-q", "-m", "remote advance"]);
    let remote_head = git_run(&other, &["rev-parse", "HEAD"]).trim().to_owned();
    git_run(
        &other,
        &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")],
    );
    std::fs::write(dir.join("file.txt"), "local\n").unwrap();
    git_run(&dir, &["add", "file.txt"]);
    git_run(&dir, &["commit", "-q", "-m", "local advance"]);
    let Reply::Approval(review) = host.call(workspace(&sid, push)).await.unwrap() else {
        panic!()
    };
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "failed").await;
    assert_eq!(
        git_run(
            server.dir.path(),
            &[
                "--git-dir",
                &remote_str,
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
        .trim(),
        remote_head
    );
}

#[tokio::test]
async fn git_push_approval_details_and_events_omit_remote_credentials() {
    use aster_protocol::GitChange as Change;
    let server = Server::start().await;
    let sid = server.session("text").await;
    let host = server.host();
    let dir = server.dir.path().join("project");
    let (branch, head) = init_git_project(&dir);
    let secret = "test-push-credential-7f3a";
    let url = format!("http://user:{secret}@127.0.0.1:1/repo.git");
    configure_upstream(&dir, &branch, &url);
    let Reply::Approval(review) = host
        .call(workspace(
            &sid,
            Action::GitWrite {
                change: Change::Push,
            },
        ))
        .await
        .unwrap()
    else {
        panic!()
    };
    let details: serde_json::Value = serde_json::from_str(&review.details).unwrap();
    assert_eq!(details["head"], head);
    assert_eq!(details["branch"], branch);
    assert_eq!(details["remote"], "origin");
    assert_eq!(details["upstream_ref"], format!("refs/heads/{branch}"));
    assert_eq!(
        details["push_url_sha256"],
        aster_context::digest(url.as_bytes())
    );
    assert!(!review.details.contains(secret));
    assert!(!review.details.contains(&url));
    let Reply::Approvals(items) = host
        .call(Call::Approvals {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        items
            .iter()
            .all(|approval| !approval.details.contains(secret) && !approval.details.contains(&url))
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
    assert!(
        events
            .iter()
            .all(|event| !event.text.contains(secret) && !event.text.contains(&url))
    );
    host.call(Call::Decide {
        id: review.id.clone(),
        allow: true,
    })
    .await
    .unwrap();
    wait_approval_state(&host, &sid, &review.id, "failed").await;
    let Reply::Approvals(items) = host
        .call(Call::Approvals {
            session: sid.clone(),
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert!(
        items
            .iter()
            .any(|approval| approval.id == review.id && approval.state == "failed")
    );
    assert!(
        items
            .iter()
            .all(|approval| !approval.details.contains(secret) && !approval.details.contains(&url))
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
    assert!(events.iter().any(|event| event.kind == "GitFailed"));
    assert!(
        events
            .iter()
            .all(|event| !event.text.contains(secret) && !event.text.contains(&url))
    );
}

#[path = "support/acp_files.rs"]
mod acp_files;
#[path = "support/acp_permissions.rs"]
mod acp_permissions;
#[path = "support/agents.rs"]
mod agents;
#[path = "support/codex_app.rs"]
mod codex_app;
#[path = "support/context.rs"]
mod context;
#[path = "support/discovery.rs"]
mod discovery;
#[path = "support/inbox.rs"]
mod inbox;
#[path = "support/projects.rs"]
mod projects;

#[path = "support/questions.rs"]
mod questions;
#[path = "support/steering.rs"]
mod steering;
#[path = "support/studio.rs"]
mod studio;
#[path = "support/worktrees.rs"]
mod worktrees;

#[path = "support/extensions.rs"]
mod extensions;

#[path = "support/skills.rs"]
mod skills;

#[path = "support/file_changes.rs"]
mod file_changes;

#[path = "support/workflow_orchestration.rs"]
mod workflow_orchestration;

#[path = "support/mcp_admin.rs"]
mod mcp_admin;

#[path = "support/project_access.rs"]
mod project_access;

#[path = "support/side_agent.rs"]
mod side_agent;

#[path = "support/openai_chat.rs"]
mod openai_chat;

#[path = "support/pi_rpc.rs"]
mod pi_rpc;

#[path = "support/agent_mcp.rs"]
mod agent_mcp;

#[tokio::test]
async fn backup_restore_commands_copy_online_history_without_server_credentials() {
    let server = Server::start().await;
    let sid = server.session("text").await;
    server.host().call(submit(&sid)).await.unwrap();
    server.wait(&sid, |v| v[0].state == "completed").await;
    let copy = |args: [&str; 3]| {
        Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(server.dir.path())
            .env_remove("ASTER_TOKEN")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(
        copy(["backup", "runtime.sqlite", "snapshot.db"])
            .status
            .success()
    );
    assert!(
        copy(["restore", "snapshot.db", "restored.db"])
            .status
            .success()
    );
    assert!(
        !copy(["restore", "snapshot.db", "runtime.sqlite"])
            .status
            .success()
    );
    let restored = aster_storage::Store::open(&server.dir.path().join("restored.db")).unwrap();
    let Reply::History(items) = restored.call(Call::History { session: sid }).await.unwrap() else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].output, "hello 世界done");
}
