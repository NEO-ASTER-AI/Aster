#![cfg(unix)]
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, CliImportItem, ExtensionAction as Op, Reply};
use aster_runtime::{Agent, Protocol};
use std::{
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
        self.stop();
    }
}

impl Server {
    async fn start(home: &Path, project: &Path, other: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        let config = format!(
            r#"listen="{addr}"
database="runtime.sqlite"
parallel=2
[agents.text]
program="/bin/echo"
args=[]
protocol="text"
cwd="{}"
timeout_secs=5
[agents.pi]
program="/bin/echo"
args=["--mode", "rpc"]
protocol="pi-rpc"
resume=true
cwd="{}"
timeout_secs=5
[agents.pi_other]
program="/bin/echo"
args=["--mode", "rpc"]
protocol="pi-rpc"
resume=true
cwd="{}"
timeout_secs=5
[agents.codex]
program="/bin/echo"
protocol="codex"
resume=true
cwd="{}"
timeout_secs=5
[agents.claude]
program="/bin/echo"
protocol="claude"
resume=true
cwd="{}"
timeout_secs=5
[agents.acp]
program="/bin/echo"
protocol="acp"
resume=true
cwd="{}"
timeout_secs=5
"#,
            project.display(),
            project.display(),
            other.display(),
            project.display(),
            project.display(),
            project.display(),
        );
        std::fs::write(dir.path().join("config.toml"), config).unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(dir.path())
            .env("ASTER_TOKEN", &token)
            .env("ASTER_CLI_HISTORY_HOME", home)
            .arg("config.toml")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let server = Self {
            dir,
            process: Some(process),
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
        timeout(Duration::from_secs(10), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    fn stop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

fn agent_spec(protocol: Protocol, cwd: &Path, args: Vec<String>) -> Agent {
    Agent {
        program: PathBuf::from("/bin/echo"),
        args,
        cwd: cwd.to_path_buf(),
        timeout_secs: 5,
        protocol,
        model: String::new(),
        provider: String::new(),
        env: Default::default(),
        resume: true,
        model_allowlist: Vec::new(),
        reasoning_efforts: Vec::new(),
        default_reasoning_effort: None,
        base_url: String::new(),
        api_key_file: None,
        stream: true,
    }
}

fn import_item(source: &str, path: &str, agent: &str, native: bool) -> CliImportItem {
    CliImportItem {
        source: source.into(),
        path: path.into(),
        title: None,
        agent: agent.into(),
        project: None,
        native,
    }
}

#[tokio::test]
async fn scan_and_import_cli_histories_with_native_bindings_and_partial_failures() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let other = dir.path().join("other");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&other).unwrap();

    let claude_path = home.join(".claude/projects/proj/claude.jsonl");
    let codex_path = home.join(".codex/sessions/2024/codex.jsonl");
    let pi_path = home.join(".pi/agent/sessions/pi.jsonl");
    let outside_path = dir.path().join("secret.jsonl");
    let symlink_path = home.join(".claude/projects/proj/link.jsonl");

    let claude_text = format!(
        concat!(
            "{{\"type\":\"user\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:00Z\",\"message\":{{\"content\":\"claude first\"}}}}\n",
            "{{\"type\":\"user\",\"isSidechain\":true,\"sessionId\":\"99999999-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:01Z\",\"message\":{{\"content\":\"sidechain\"}}}}\n",
            "{{\"type\":\"assistant\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:02Z\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"claude answer\"}}]}}}}\n",
            "{{\"type\":\"user\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:03Z\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"content\":\"x\"}}]}}}}\n",
            "{{\"type\":\"user\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:04Z\",\"message\":{{\"content\":\"claude second\"}}}}\n",
            "{{\"type\":\"assistant\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-03-01T00:00:05Z\",\"message\":{{\"content\":\"claude answer two\"}}}}\n",
        ),
        cwd = project.display()
    );
    let codex_text = format!(
        concat!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"22222222-2222-3333-4444-555555555555\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-02-01T00:00:00Z\"}}}}\n",
            "{{\"type\":\"turn_context\",\"payload\":{{\"model\":\"gpt-5\"}}}}\n",
            "{{\"type\":\"response_item\",\"timestamp\":\"2024-02-01T00:00:01Z\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"<environment_context>ignore</environment_context>\"}},{{\"type\":\"input_text\",\"text\":\"codex first\"}}]}}}}\n",
            "{{\"type\":\"response_item\",\"timestamp\":\"2024-02-01T00:00:02Z\",\"payload\":{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"codex answer\"}}]}}}}\n",
        ),
        cwd = project.display()
    );
    let pi_text = format!(
        concat!(
            "{{\"type\":\"session\",\"id\":\"pi-session-1\",\"cwd\":\"{cwd}\",\"timestamp\":\"2024-04-01T00:00:00Z\"}}\n",
            "{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"pi first\"}}]}}}}\n",
            "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"pi answer\"}}]}}}}\n",
        ),
        cwd = project.display()
    );
    write(&claude_path, &claude_text);
    write(&codex_path, &codex_text);
    write(&pi_path, &pi_text);
    write(&outside_path, &claude_text);
    std::os::unix::fs::symlink(&outside_path, &symlink_path).unwrap();

    let claude_bytes = std::fs::read(&claude_path).unwrap();
    let claude_mtime = std::fs::metadata(&claude_path).unwrap().modified().unwrap();
    let codex_bytes = std::fs::read(&codex_path).unwrap();
    let pi_bytes = std::fs::read(&pi_path).unwrap();

    let server = Server::start(&home, &project, &other).await;
    let host = server.host();

    let scan = |query: String,
                project_root: Option<String>,
                source: Option<String>,
                limit: u32,
                offset: u32| {
        let host = host.clone();
        async move {
            host.call(Call::Extension {
                action: Op::ScanCliHistory {
                    query,
                    project_root,
                    source,
                    limit,
                    offset,
                },
            })
            .await
            .unwrap()
        }
    };

    let Reply::CliHistory {
        items,
        total,
        truncated,
    } = scan(String::new(), None, None, 50, 0).await
    else {
        panic!("expected CliHistory")
    };
    assert!(!truncated);
    assert_eq!(total, 3);
    assert_eq!(items.len(), 3);
    let sources: Vec<&str> = items.iter().map(|item| item.source.as_str()).collect();
    assert_eq!(sources, vec!["pi", "claude", "codex"]);
    let claude_item = items.iter().find(|item| item.source == "claude").unwrap();
    assert_eq!(claude_item.turns, 2);
    assert_eq!(claude_item.message_count, 4);
    assert_eq!(claude_item.title, "claude first");
    assert_eq!(claude_item.first_prompt, "claude first");
    assert_eq!(claude_item.last_reply, "claude answer two");
    assert!(claude_item.native_supported);
    assert!(claude_item.native_reason.contains("原生续接"));
    assert_eq!(
        claude_item.external_id,
        "11111111-2222-3333-4444-555555555555"
    );
    let codex_item = items.iter().find(|item| item.source == "codex").unwrap();
    assert_eq!(codex_item.turns, 1);
    assert_eq!(codex_item.first_prompt, "codex first");
    let pi_item = items.iter().find(|item| item.source == "pi").unwrap();
    assert_eq!(pi_item.turns, 1);
    assert_eq!(pi_item.title, "pi first");

    let Reply::CliHistory { items, total, .. } =
        scan(String::new(), None, Some("claude".into()), 50, 0).await
    else {
        panic!()
    };
    assert_eq!(total, 1);
    assert_eq!(items[0].source, "claude");

    let Reply::CliHistory { items, total, .. } = scan("codex".into(), None, None, 50, 0).await
    else {
        panic!()
    };
    assert_eq!(total, 1);
    assert_eq!(items[0].source, "codex");

    let Reply::CliHistory { total, .. } = scan(
        String::new(),
        Some(project.to_string_lossy().into_owned()),
        None,
        50,
        0,
    )
    .await
    else {
        panic!()
    };
    assert_eq!(total, 3);
    let Reply::CliHistory { total, .. } = scan(
        String::new(),
        Some(other.to_string_lossy().into_owned()),
        None,
        50,
        0,
    )
    .await
    else {
        panic!()
    };
    assert_eq!(total, 0);

    let Reply::CliHistory { items, total, .. } = scan(String::new(), None, None, 1, 1).await else {
        panic!()
    };
    assert_eq!(total, 3);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].source, "claude");

    let claude_path = claude_path.to_string_lossy().into_owned();
    let codex_path = codex_path.to_string_lossy().into_owned();
    let pi_path_string = pi_path.to_string_lossy().into_owned();
    let symlink_string = symlink_path.to_string_lossy().into_owned();
    let Reply::CliImportResult { imported, errors } = host
        .call(Call::Extension {
            action: Op::ImportCliHistory {
                items: vec![
                    import_item("claude", &claude_path, "claude", true),
                    import_item("codex", &codex_path, "codex", true),
                    import_item("pi", &pi_path_string, "pi", true),
                    import_item("pi", &pi_path_string, "pi_other", true),
                    import_item("claude", &claude_path, "acp", true),
                    import_item("claude", &claude_path, "text", true),
                    import_item("claude", "/etc/passwd", "claude", false),
                    import_item("claude", &symlink_string, "claude", false),
                ],
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected CliImportResult")
    };
    assert_eq!(errors.len(), 2, "errors: {errors:?}");
    assert!(errors.iter().any(|error| error.contains("/etc/passwd")));
    assert!(errors.iter().any(|error| error.contains("link.jsonl")));
    assert_eq!(imported.len(), 6);
    assert!(imported[0].native_bound);
    assert!(imported[1].native_bound);
    assert!(imported[2].native_bound);
    assert!(!imported[3].native_bound);
    assert!(imported[3].note.contains("目录不一致"));
    assert!(!imported[4].native_bound);
    assert!(imported[4].note.contains("ACP loadSession"));
    assert!(!imported[5].native_bound);

    for (index, expected_turns, prompts) in [
        (0usize, 2usize, vec!["claude first", "claude second"]),
        (1, 1, vec!["codex first"]),
        (2, 1, vec!["pi first"]),
        (3, 1, vec!["pi first"]),
        (4, 2, vec!["claude first", "claude second"]),
        (5, 2, vec!["claude first", "claude second"]),
    ] {
        let session = &imported[index].session;
        let Reply::History(history) = host
            .call(Call::History {
                session: session.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected history")
        };
        assert_eq!(history.len(), expected_turns, "session {index}");
        assert!(history.iter().all(|task| task.state == "completed"));
        let actual: Vec<&str> = history.iter().map(|task| task.prompt.as_str()).collect();
        assert_eq!(actual, prompts, "session {index}");
        if index == 0 {
            assert_eq!(history[0].output, "claude answer");
            assert_eq!(history[1].output, "claude answer two");
        }
    }

    assert_eq!(std::fs::read(&claude_path).unwrap(), claude_bytes);
    assert_eq!(std::fs::read(&codex_path).unwrap(), codex_bytes);
    assert_eq!(std::fs::read(&pi_path_string).unwrap(), pi_bytes);
    assert_eq!(
        std::fs::metadata(&claude_path).unwrap().modified().unwrap(),
        claude_mtime
    );

    let pi_session = imported[2].session.id.clone();
    let pi_other_session = imported[3].session.id.clone();
    let claude_session = imported[0].session.id.clone();
    let codex_session = imported[1].session.id.clone();

    let mut server = server;
    server.stop();
    let store = aster_storage::Store::open(&server.dir.path().join("runtime.sqlite")).unwrap();
    let pi_key = agent_spec(
        Protocol::PiRpc,
        &project,
        vec!["--mode".into(), "rpc".into()],
    )
    .key();
    let pi_other_key =
        agent_spec(Protocol::PiRpc, &other, vec!["--mode".into(), "rpc".into()]).key();
    let claude_key = agent_spec(Protocol::Claude, &project, Vec::new()).key();
    let codex_key = agent_spec(Protocol::Codex, &project, Vec::new()).key();
    let canonical_pi = std::fs::canonicalize(&pi_path_string)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        store
            .native_session(pi_session.clone(), pi_key.clone())
            .await
            .unwrap(),
        Some(canonical_pi)
    );
    assert_eq!(
        store
            .native_session(pi_other_session, pi_other_key)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .native_session(pi_session, claude_key.clone())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .native_session(claude_session, claude_key)
            .await
            .unwrap(),
        Some("11111111-2222-3333-4444-555555555555".into())
    );
    assert_eq!(
        store
            .native_session(codex_session, codex_key)
            .await
            .unwrap(),
        Some("22222222-2222-3333-4444-555555555555".into())
    );
}
