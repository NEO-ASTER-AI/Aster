//! Ephemeral session-title generation: asks the session's own agent in a scratch directory with
//! no tools and no persisted session, leaving no task or message in the Aster thread.

use crate::{Agent, Protocol, acp, chat, codex_app, pi_rpc};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

const TITLE_CHARS: usize = 60;
const INPUT_PROMPT_CHARS: usize = 4000;

/// Generates and cleans a concise session title using `spec` (the creation agent's launch spec).
pub async fn generate_session_title(spec: &Agent, prompt: &str) -> Result<String> {
    let prompt: String = prompt.chars().take(INPUT_PROMPT_CHARS).collect();
    let dir = tempfile::tempdir()?;
    let cwd = std::fs::canonicalize(dir.path())?;
    let mut spec = spec.clone();
    spec.cwd = cwd.clone();
    spec.resume = false;
    let secs = spec.timeout_secs.clamp(15, 90);
    let raw = timeout(Duration::from_secs(secs), async {
        match spec.protocol {
            Protocol::OpenAiChat => chat::title(&spec, &prompt).await,
            Protocol::PiRpc => pi_rpc::title(&spec, &cwd, &prompt).await,
            Protocol::CodexApp => codex_app::title(&spec, &cwd, &prompt).await,
            Protocol::Acp => acp::title(&spec, &cwd, &prompt).await,
            Protocol::Text => text_title(&spec, &cwd, &prompt).await,
            Protocol::Claude | Protocol::Codex => cli_title(&spec, &cwd, &prompt).await,
        }
    })
    .await
    .context("session title generation timed out")??;
    let title = clean_session_title(&raw);
    ensure!(
        !title.is_empty() && title.len() <= 512,
        "agent returned no usable title"
    );
    Ok(title)
}

/// Keeps the first meaningful line of an agent reply, without quotes, fences or label prefixes.
pub fn clean_session_title(raw: &str) -> String {
    let text = raw.replace("\r\n", "\n");
    let body = if let Some(start) = text.find("```") {
        let after = &text[start + 3..];
        after.split_once("```").map_or(after, |(inside, _)| inside)
    } else {
        text.as_str()
    };
    let mut lines = body.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut line = lines.next().unwrap_or_default();
    if line.len() <= 16
        && line.chars().all(|c| c.is_ascii_alphabetic())
        && let Some(next) = lines.next()
    {
        line = next;
    }
    let mut s = line;
    for prefix in [
        "会话标题：",
        "会话标题:",
        "标题：",
        "标题:",
        "Title:",
        "title:",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
            break;
        }
    }
    for _ in 0..3 {
        s = s
            .trim_matches(|c: char| {
                matches!(
                    c,
                    '"' | '\'' | '`' | '*' | '“' | '”' | '‘' | '’' | '「' | '」'
                )
            })
            .trim();
        if let Some(rest) = s.strip_suffix('。').or_else(|| s.strip_suffix('.')) {
            s = rest.trim_end();
        }
    }
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(TITLE_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

pub(crate) fn command(spec: &Agent, cwd: &Path, args: Vec<String>) -> Command {
    let mut cmd = Command::new(&spec.program);
    cmd.args(args)
        .current_dir(cwd)
        .envs(&spec.env)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .env_remove("ASTER_AGENT_MCP_URL")
        .env_remove("ASTER_AGENT_MCP_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

/// Kills the whole process group on timeout or cancellation, not just the leader.
pub(crate) struct ChildGuard(pub Child);

impl ChildGuard {
    pub async fn stop(mut self) {
        kill_group(&self.0);
        let _ = self.0.kill().await;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        kill_group(&self.0);
        let _ = self.0.start_kill();
    }
}

fn kill_group(child: &Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: only signals the fresh process group created for this child.
        unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
    }
}

pub(crate) fn spawn_io(cmd: &mut Command) -> Result<(ChildGuard, ChildStdin, ChildStdout)> {
    let mut child = cmd.spawn().context("could not start agent for title")?;
    let input = child.stdin.take().context("title agent has no stdin")?;
    let output = child.stdout.take().context("title agent has no stdout")?;
    Ok((ChildGuard(child), input, output))
}

fn strip_args(args: &[String], takes_value: &[&str], bare: &[&str]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let key = arg.split_once('=').map_or(arg.as_str(), |(k, _)| k);
        if bare.contains(&key) {
            index += 1;
            continue;
        }
        if takes_value.contains(&key) {
            index += if arg.contains('=') { 1 } else { 2 };
            continue;
        }
        out.push(arg.clone());
        index += 1;
    }
    out
}

pub(crate) fn claude_title_args(spec: &Agent) -> Vec<String> {
    let mut args = strip_args(
        &spec.args,
        &[
            "--resume",
            "-r",
            "--output-format",
            "--tools",
            "--input-format",
        ],
        &[
            "--continue",
            "-c",
            "-p",
            "--print",
            "--no-session-persistence",
            "--no-tools",
        ],
    );
    args.extend([
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--no-session-persistence".into(),
        "--tools".into(),
        "".into(),
    ]);
    if !spec.model.is_empty() {
        args.extend(["--model".into(), spec.model.clone()]);
    }
    args
}

pub(crate) fn codex_title_args(spec: &Agent) -> Vec<String> {
    let mut args = strip_args(&spec.args, &["--sandbox", "-s"], &["--ephemeral"]);
    if args.last().is_some_and(|arg| arg == "-") {
        args.pop();
    }
    if !args.iter().any(|arg| arg == "--json") {
        args.push("--json".into());
    }
    args.extend(["--sandbox".into(), "read-only".into(), "--ephemeral".into()]);
    if !spec.model.is_empty() {
        args.extend(["--model".into(), spec.model.clone()]);
    }
    args.push("-".into());
    args
}

async fn text_title(spec: &Agent, cwd: &Path, prompt: &str) -> Result<String> {
    let mut cmd = command(spec, cwd, spec.args.clone());
    let (child, mut stdin, stdout) = spawn_io(&mut cmd)?;
    let write = async {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
        Ok::<_, anyhow::Error>(())
    };
    let read = async {
        let mut bytes = Vec::new();
        stdout.take(4 * 1024 * 1024).read_to_end(&mut bytes).await?;
        Ok::<_, anyhow::Error>(bytes)
    };
    let (_, bytes) = tokio::try_join!(write, read)?;
    child.stop().await;
    String::from_utf8(bytes).context("agent output is not UTF-8")
}

async fn cli_title(spec: &Agent, cwd: &Path, prompt: &str) -> Result<String> {
    let claude = matches!(spec.protocol, Protocol::Claude);
    let args = if claude {
        claude_title_args(spec)
    } else {
        codex_title_args(spec)
    };
    let mut cmd = command(spec, cwd, args);
    let (child, mut stdin, stdout) = spawn_io(&mut cmd)?;
    let write = async {
        stdin.write_all(prompt.as_bytes()).await?;
        drop(stdin);
        Ok::<_, anyhow::Error>(())
    };
    let read = read_cli_stdout(stdout, claude);
    let (_, reply) = tokio::try_join!(write, read)?;
    child.stop().await;
    ensure!(!reply.trim().is_empty(), "CLI returned no title text");
    Ok(reply)
}

async fn read_cli_stdout(stdout: ChildStdout, claude: bool) -> Result<String> {
    let mut reader = BufReader::new(stdout);
    let mut received = 0usize;
    let mut reply = String::new();
    let mut completed = false;
    loop {
        let mut bytes = Vec::new();
        let n = (&mut reader)
            .take(4 * 1024 * 1024)
            .read_until(b'\n', &mut bytes)
            .await?;
        if n == 0 {
            break;
        }
        received += n;
        ensure!(
            received <= 32 * 1024 * 1024,
            "CLI title output limit exceeded"
        );
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if claude {
            match v["type"].as_str() {
                Some("result") => {
                    if v["is_error"] == true {
                        bail!("Claude title turn failed");
                    }
                    if let Some(text) = v["result"].as_str().filter(|s| !s.trim().is_empty()) {
                        reply = text.to_owned();
                    }
                    completed = true;
                    break;
                }
                Some("assistant")
                    if v["parent_tool_use_id"].is_null() && v["agent_id"].is_null() =>
                {
                    let parts: Vec<&str> = v["message"]["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|block| block["type"] == "text")
                        .filter_map(|block| block["text"].as_str())
                        .collect();
                    if !parts.is_empty() {
                        reply = parts.join("\n");
                    }
                }
                _ => {}
            }
        } else {
            match v["type"].as_str() {
                Some("item.completed") if v["item"]["type"] == "agent_message" => {
                    if let Some(text) = v["item"]["text"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        reply = text.to_owned();
                    }
                }
                Some("turn.completed") => {
                    completed = true;
                    break;
                }
                Some("turn.failed") => bail!("Codex title turn failed"),
                _ => {}
            }
        }
    }
    ensure!(completed, "CLI exited before finishing its title turn");
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn spec(protocol: Protocol) -> Agent {
        Agent {
            program: "agent".into(),
            args: Vec::new(),
            cwd: "/tmp".into(),
            timeout_secs: 60,
            protocol,
            model: "model-x".into(),
            provider: "prov".into(),
            env: BTreeMap::new(),
            resume: true,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        }
    }

    #[test]
    fn clean_title_strips_wrappers_and_truncates() {
        assert_eq!(
            clean_session_title("```text\n标题：\"排查 SQLite 锁竞争\"。\n```"),
            "排查 SQLite 锁竞争"
        );
        assert_eq!(clean_session_title("Here is it\n"), "Here is it");
        assert_eq!(
            clean_session_title("text\n**修复   登录循环**\n第二行忽略"),
            "修复 登录循环"
        );
        assert_eq!(clean_session_title("   \n  "), "");
        assert_eq!(
            clean_session_title(&"好".repeat(80)).chars().count(),
            TITLE_CHARS
        );
    }

    #[test]
    fn cli_title_args_disable_tools_and_sessions() {
        let mut claude = spec(Protocol::Claude);
        claude.args = vec![
            "-p".into(),
            "--resume".into(),
            "abc".into(),
            "--tools".into(),
            "bash".into(),
            "--output-format=json".into(),
        ];
        let args = claude_title_args(&claude);
        assert!(!args.contains(&"--resume".into()));
        assert!(!args.contains(&"--output-format=json".into()));
        assert!(args.windows(2).any(|w| w == ["--tools", ""]));
        assert!(args.contains(&"--no-session-persistence".into()));
        assert!(args.windows(2).any(|w| w == ["--model", "model-x"]));

        let mut codex = spec(Protocol::Codex);
        codex.args = vec![
            "exec".into(),
            "--sandbox".into(),
            "danger-full-access".into(),
        ];
        let args = codex_title_args(&codex);
        assert!(!args.contains(&"danger-full-access".into()));
        assert!(args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
        assert!(args.contains(&"--ephemeral".into()));
        assert_eq!(args.last().map(String::as_str), Some("-"));
    }

    #[cfg(unix)]
    fn script_spec(protocol: Protocol, body: &str) -> (tempfile::TempDir, Agent) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake-agent.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut agent = spec(protocol);
        agent.program = path;
        agent.args = Vec::new();
        agent.timeout_secs = 15;
        (dir, agent)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn text_and_cli_protocols_generate_ephemeral_titles() {
        let out_dir = tempfile::tempdir().unwrap();
        let copy = out_dir.path().join("stdin.txt");
        let (_dir, mut text_agent) = script_spec(
            Protocol::Text,
            "cat > \"$OUT_COPY\"; printf '  \"原始输出\" \n'",
        );
        text_agent
            .env
            .insert("OUT_COPY".into(), copy.to_string_lossy().into_owned());
        let title = generate_session_title(&text_agent, "第一行输入\n第二行")
            .await
            .unwrap();
        assert_eq!(title, "原始输出");
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            "第一行输入\n第二行"
        );

        let (_d2, mut claude) = script_spec(
            Protocol::Claude,
            "cat >/dev/null\nprintf '%s' '{\"type\":\"result\",\"is_error\":false,\"result\":\"\\\"会话标题\\\"\"}'",
        );
        claude.args = vec!["--resume".into(), "old".into()];
        assert_eq!(
            generate_session_title(&claude, "prompt").await.unwrap(),
            "会话标题"
        );

        let (_d3, codex) = script_spec(
            Protocol::Codex,
            "cat >/dev/null\nprintf '%s\\n' '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Codex 标题\"}}' '{\"type\":\"turn.completed\"}'",
        );
        assert_eq!(
            generate_session_title(&codex, "prompt").await.unwrap(),
            "Codex 标题"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pi_and_acp_protocols_generate_ephemeral_titles() {
        let args_dir = tempfile::tempdir().unwrap();
        let args_file = args_dir.path().join("args.txt");
        let (_d1, mut pi) = script_spec(
            Protocol::PiRpc,
            "printf '%s\\n' \"$@\" > \"$ARGS_FILE\"\nIFS= read -r line\nprintf '%s\\n' '{\"type\":\"response\",\"id\":\"title\",\"success\":true}' '{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"stopReason\":\"stop\",\"content\":[{\"type\":\"text\",\"text\":\"Pi 自动标题\"}]}}' '{\"type\":\"agent_settled\"}'",
        );
        pi.env
            .insert("ARGS_FILE".into(), args_file.to_string_lossy().into_owned());
        assert_eq!(
            generate_session_title(&pi, "prompt").await.unwrap(),
            "Pi 自动标题"
        );
        let args = std::fs::read_to_string(&args_file).unwrap();
        assert!(args.contains("--no-session") && args.contains("--no-tools"));

        let (_d2, acp_agent) = script_spec(
            Protocol::Acp,
            r#"IFS= read -r l1
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r l2
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}'
IFS= read -r l3
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP "}}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"标题"}}}}'
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'"#,
        );
        assert_eq!(
            generate_session_title(&acp_agent, "prompt").await.unwrap(),
            "ACP 标题"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_app_protocol_generates_ephemeral_title() {
        let (_d, app) = script_spec(
            Protocol::CodexApp,
            r#"IFS= read -r a
echo '{"id":1,"result":{"userAgent":"fake"}}'
IFS= read -r b
IFS= read -r c
echo '{"id":2,"result":{"thread":{"id":"th1"}}}'
IFS= read -r d
echo '{"id":3,"result":{"turn":{"id":"t1"}}}'
echo '{"method":"item/completed","params":{"threadId":"th1","turnId":"t1","item":{"id":"m1","type":"agentMessage","text":"Codex App 标题"}}}'
echo '{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"t1","status":"completed"}}}'"#,
        );
        assert_eq!(
            generate_session_title(&app, "prompt").await.unwrap(),
            "Codex App 标题"
        );
    }

    #[tokio::test]
    async fn openai_chat_title_uses_non_stream_completion() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf);
                if let Some((head, _)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    let body_start = head.len() + 4;
                    if buf.len() >= body_start + len {
                        let body: Value =
                            serde_json::from_slice(&buf[body_start..body_start + len]).unwrap();
                        assert_eq!(body["stream"], json!(false));
                        assert_eq!(body["model"], json!("small-model"));
                        break;
                    }
                }
            }
            let payload =
                r#"{"choices":[{"message":{"role":"assistant","content":"“HTTP 标题”。"}}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });
        let mut agent = spec(Protocol::OpenAiChat);
        agent.model = "small-model".into();
        agent.base_url = format!("http://{addr}/v1");
        let title = generate_session_title(&agent, "prompt").await.unwrap();
        server.await.unwrap();
        assert_eq!(title, "HTTP 标题");
    }
}
