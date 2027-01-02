use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

#[tokio::test]
async fn only_explicit_native_profiles_run_and_visible_deltas_are_not_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let home = dir.path().join("home");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(home.join(".local/bin")).unwrap();
    for command in ["codex", "claude", "codex-acp", "claude-code-acp", "gemini"] {
        let path = bin.join(command);
        fs::write(&path, include_str!("../../../../tests/cli_discover.py")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    fs::write(
        dir.path().join("config.toml"),
        format!(
            r#"listen="{addr}"
database="discover.sqlite"
parallel=2
[discovery]
cwd="{0}"
agents=["codex-cli","claude-cli","codex"]
[agents.codex]
cwd="{0}"
protocol="text"
program="/bin/cat"
timeout_secs=15
"#,
            dir.path().display()
        ),
    )
    .unwrap();
    let token = Uuid::new_v4().to_string();
    let process = Command::new(env!("CARGO_BIN_EXE_aster-server"))
        .current_dir(&dir)
        .env("PATH", &bin)
        .env("HOME", &home)
        .env("ASTER_TOKEN", &token)
        .env("ASTER_RELAY_TOKEN", "test-only")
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
    let host = server.host();
    let Reply::Status {
        agent_details,
        harnesses,
        ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(agent_details.len(), 3);
    let codex_cli = harnesses
        .iter()
        .find(|harness| harness.id == "codex-cli")
        .unwrap();
    assert!(codex_cli.installed && codex_cli.supported);
    assert_eq!(codex_cli.command, "codex");
    assert_eq!(
        codex_cli.path,
        bin.join("codex").canonicalize().unwrap().to_string_lossy()
    );
    let pi = harnesses.iter().find(|harness| harness.id == "pi").unwrap();
    assert!(pi.supported);
    assert!(!pi.installed);
    assert_eq!(pi.command, "pi");
    assert_eq!(pi.protocol, "pi-rpc");
    assert_eq!(pi.label, "Pi");
    assert!(pi.install_hint.contains("RPC"));
    for (name, protocol, provider, expected) in [
        ("codex", "text", "", "hello 世界"),
        ("codex-cli", "codex", "OpenAI", "Complete"),
        (
            "claude-cli",
            "claude",
            "Anthropic",
            "First line\n第二行\nLast",
        ),
    ] {
        let agent = agent_details.iter().find(|p| p.name == name).unwrap();
        assert_eq!(agent.protocol, protocol);
        assert_eq!(agent.provider, provider);
        assert_eq!(agent.discovered, name.ends_with("-cli"));
        let sid = server.session(name).await;
        host.call(submit(&sid)).await.unwrap();
        let history = server
            .wait(&sid, |rows| {
                matches!(rows[0].state.as_str(), "completed" | "failed")
            })
            .await;
        assert_eq!(
            history[0].state, "completed",
            "{name}: {:?}",
            history[0].error
        );
        assert_eq!(history[0].output, expected);
        let progress = &history[0].progress;
        assert!(!serde_json::to_string(progress).unwrap().contains("private"));
        if name == "codex-cli" {
            assert_eq!(progress.tools[0].kind, "exec");
            assert_eq!(progress.plan[0].text, "Check");
            assert_eq!(
                progress.plan[0].state,
                aster_protocol::ActivityState::Completed
            );
        }
        if name == "claude-cli" {
            assert_eq!(progress.tools.len(), 1);
            assert_eq!(progress.tools[0].name.as_deref(), Some("Example"));
            assert_eq!(
                progress.tools[0].state,
                aster_protocol::ActivityState::Failed
            );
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
            let kinds: Vec<_> = events
                .iter()
                .filter(|e| e.kind.starts_with("ToolCall"))
                .map(|e| e.kind.as_str())
                .collect();
            assert_eq!(kinds, ["ToolCallStarted", "ToolCallCompleted"]);
            assert!(events.iter().all(|e| !e.text.contains("private")));
            let chunks: Vec<_> = events
                .iter()
                .filter(|e| e.kind == "MessageDelta")
                .map(|e| e.text.as_str())
                .collect();
            assert_eq!(chunks, ["First ", "line", "\n第", "二行", "\nLast"]);
        }
    }
}

#[tokio::test]
async fn pi_rpc_harness_is_discovered_registered_and_runnable() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let home = dir.path().join("home");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(home.join(".local/bin")).unwrap();
    let peer = dir.path().join("pi_rpc.py");
    fs::write(&peer, include_str!("../../../../tests/pi_rpc.py")).unwrap();
    let pi = bin.join("pi");
    fs::write(
        &pi,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then printf '0.9.1\\n'; exit 0; fi\nexec /usr/bin/python3 '{}' \"$@\"\n",
            peer.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o700)).unwrap();
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    fs::write(
        dir.path().join("config.toml"),
        format!(
            r#"listen="{addr}"
database="pi.sqlite"
parallel=2
[discovery]
cwd="{}"
agents=["pi"]
"#,
            dir.path().display()
        ),
    )
    .unwrap();
    let token = Uuid::new_v4().to_string();
    let process = Command::new(env!("CARGO_BIN_EXE_aster-server"))
        .current_dir(&dir)
        .env("PATH", &bin)
        .env("HOME", &home)
        .env("ASTER_TOKEN", &token)
        .env("ASTER_RELAY_TOKEN", "test-only")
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
    let host = server.host();
    let Reply::Status {
        agent_details,
        harnesses,
        ..
    } = host.call(Call::Status).await.unwrap()
    else {
        panic!()
    };
    let agent = agent_details.iter().find(|item| item.name == "pi").unwrap();
    assert_eq!(agent.protocol, "pi-rpc");
    assert_eq!(agent.provider, "Pi");
    assert!(agent.discovered);
    let info = harnesses.iter().find(|item| item.id == "pi").unwrap();
    assert!(info.supported && info.installed);
    assert_eq!(info.version, "0.9.1");
    assert_eq!(info.protocol, "pi-rpc");
    assert_eq!(info.label, "Pi");
    assert_eq!(info.path, pi.canonicalize().unwrap().to_string_lossy());
    let sid = server.session("pi").await;
    host.call(submit(&sid)).await.unwrap();
    let history = server
        .wait(&sid, |rows| {
            matches!(rows[0].state.as_str(), "completed" | "failed")
        })
        .await;
    assert_eq!(history[0].state, "completed", "{:?}", history[0].error);
    assert_eq!(history[0].output, "First line\nSecond");
}
