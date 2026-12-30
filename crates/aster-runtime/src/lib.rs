mod acp;
mod codex_app;
mod discovery;
mod prompt;
mod questions;
mod structured;
use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::Task;
use aster_storage::Store;
pub use discovery::{Discovery, discover};
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdout, Command},
    task::JoinSet,
    time::timeout,
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub timeout_secs: u64,
    pub protocol: Protocol,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub resume: bool,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Text,
    Acp,
    Codex,
    #[serde(rename = "codex-app-server")]
    CodexApp,
    Claude,
}
impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Acp => "acp",
            Self::Codex => "codex",
            Self::CodexApp => "codex-app-server",
            Self::Claude => "claude",
        }
    }
}

impl Agent {
    pub fn key(&self) -> String {
        use sha2::{Digest, Sha256};
        let configuration = format!(
            "{:?}:{:?}:{:?}:{}:{}:{}",
            self.program,
            self.cwd,
            self.args,
            self.model,
            self.provider,
            self.protocol.as_str()
        );
        format!("{:x}", Sha256::digest(configuration.as_bytes()))
    }
}
pub async fn schedule(
    store: Store,
    execution: Execution,
    agents: BTreeMap<String, Agent>,
    parallel: usize,
) -> Result<()> {
    let mut workers = JoinSet::new();
    let mut changes = store.subscribe();
    loop {
        while workers.len() < parallel {
            let Some((session, task, past)) = store.claim().await? else {
                break;
            };
            let agent = agents.get(&session.agent).cloned();
            let db = store.clone();
            let execution = execution.clone();
            workers.spawn(async move {
                let outcome = async {
                    let mut spec = agent.context("agent removed from configuration")?;
                    if session.project.is_some() || session.worktree.is_some() {
                        spec.cwd = execution.workspace_root(&session).await?;
                    }
                    execute(&db, &execution, &task, past, spec).await
                }
                .await;
                db.complete(task.id, outcome.err().map(|err| err.to_string()))
                    .await
            });
        }
        tokio::select! {
            Some(outcome)=workers.join_next(),if !workers.is_empty()=>outcome??,
            changed=changes.changed(),if workers.len()<parallel=>changed?,
        }
    }
}

async fn cancelled(db: &Store, t: &Task) -> Result<()> {
    let mut changes = db.subscribe();
    loop {
        if db.cancelled(t.id.clone()).await? {
            bail!("cancelled");
        }
        changes.changed().await?;
    }
}

fn context(t: &Task, past: Vec<Task>) -> String {
    let mut input = String::new();
    let mut budget = 512 * 1024usize;
    let start = past
        .iter()
        .rposition(|turn| {
            let extra: usize = turn
                .steering
                .iter()
                .filter(|s| s.state == "injected")
                .map(|s| s.text.len() + 7)
                .sum();
            let bytes = turn.prompt.len() + turn.output.len() + 20 + extra;
            if bytes > budget {
                return true;
            }
            budget -= bytes;
            false
        })
        .map_or(0, |i| i + 1);
    if start > 0 {
        input.push_str("[Earlier turns omitted due to the context limit.]\n");
    }
    for turn in past.into_iter().skip(start) {
        input.push_str(&format!("User: {}\n", turn.prompt));
        for entry in turn.steering.iter().filter(|s| s.state == "injected") {
            input.push_str(&format!("User: {}\n", entry.text));
        }
        input.push_str(&format!("Assistant: {}\n", turn.output));
    }
    if !input.is_empty() {
        input.push_str("User: ");
    }
    input.push_str(&t.prompt);
    input
}

async fn execute(
    db: &Store,
    execution: &Execution,
    t: &Task,
    past: Vec<Task>,
    spec: Agent,
) -> Result<()> {
    let mut input = prompt::Input::prepare(db, t).await?;
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args);
    let previous = if spec.resume && matches!(spec.protocol, Protocol::Codex | Protocol::Claude) {
        db.native_session(t.session.clone(), spec.key()).await?
    } else {
        None
    };
    if matches!(spec.protocol, Protocol::Codex | Protocol::Claude) {
        if !spec.model.is_empty() {
            cmd.args(["--model", &spec.model]);
        }
        if let Some(id) = &previous {
            ensure!(
                id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') && !id.starts_with('-'),
                "invalid CLI session identifier"
            );
            cmd.args([
                if matches!(spec.protocol, Protocol::Codex) {
                    "resume"
                } else {
                    "--resume"
                },
                id,
            ]);
        }
    }
    let _images = input.configure(&mut cmd, spec.protocol).await?;
    if matches!(spec.protocol, Protocol::Codex) {
        cmd.arg("-");
    }
    cmd.envs(&spec.env)
        .current_dir(&spec.cwd)
        .kill_on_drop(true)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    cmd.process_group(0);
    // Context assembly may have overlapped a stop or restart.
    ensure!(!db.cancelled(t.id.clone()).await?, "cancelled");
    let mut child = cmd.spawn().context("could not start configured agent")?;
    let mut stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let mut app = None;
    let run = async {
        db.event(t, "AgentStarted", String::new()).await?;
        let prompt = if previous.is_some() {
            input.text.clone()
        } else {
            let mut turn = t.clone();
            turn.prompt.clone_from(&input.text);
            context(&turn, past)
        };
        match spec.protocol {
            Protocol::Text => {
                let write = async {
                    stdin.write_all(prompt.as_bytes()).await?;
                    drop(stdin);
                    Ok::<_, anyhow::Error>(())
                };
                tokio::try_join!(write, read_text(db, t, stdout))?;
                let status = child.wait().await?;
                ensure!(status.success(), "agent exited with {status}");
            }
            Protocol::Acp => {
                acp::prompt(db, execution, t, stdin, stdout, &spec, (&input, &prompt)).await?
            }
            Protocol::CodexApp => {
                let client = app.insert(codex_app::Client::new(stdin, stdout));
                client.run(db, execution, t, &spec, &input, &prompt).await?;
            }
            Protocol::Codex | Protocol::Claude => {
                let prompt = input.cli_prompt(&spec, prompt)?;
                let write = async {
                    stdin.write_all(prompt.as_bytes()).await?;
                    drop(stdin);
                    Ok::<_, anyhow::Error>(())
                };
                let (_, external) =
                    tokio::try_join!(write, structured::read(db, t, stdout, &spec))?;
                let status = child.wait().await?;
                ensure!(status.success(), "agent exited with {status}");
                if spec.resume
                    && let Some(id) = external
                {
                    db.remember_session(t, spec.key(), id).await?;
                }
            }
        }
        Ok(())
    };
    let outcome = tokio::select! {
        result=timeout(Duration::from_secs(spec.timeout_secs),run)=>result.unwrap_or_else(|_|Err(anyhow::anyhow!("agent timed out"))),
        result=cancelled(db,t)=>result,
    };
    if outcome.is_err()
        && let Some(client) = &mut app
    {
        // Give the vendor a bounded opportunity to stop active tools and
        // acknowledge turn/interrupt before reaping the process group.
        let _ = timeout(Duration::from_secs(2), client.interrupt()).await;
    }
    drop(app);
    if let Some(pid) = child.id() {
        // The un-reaped leader owns the process group until wait returns.
        #[cfg(unix)]
        unsafe {
            libc::killpg(pid as i32, libc::SIGKILL);
        }
        #[cfg(not(unix))]
        let _ = pid;
        let _ = child.kill().await;
    }
    outcome
}

async fn read_text(db: &Store, t: &Task, mut stdout: ChildStdout) -> Result<()> {
    let mut buf = [0; 8192];
    let mut carry = Vec::new();
    let mut total = 0;
    loop {
        let n = stdout.read(&mut buf).await?;
        if n == 0 {
            ensure!(carry.is_empty(), "incomplete UTF-8 output");
            return Ok(());
        }
        total += n;
        ensure!(total <= 8 * 1024 * 1024, "agent output limit reached");
        carry.extend_from_slice(&buf[..n]);
        let len = match std::str::from_utf8(&carry) {
            Ok(s) => s.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(e) => return Err(e.into()),
        };
        if len > 0 {
            db.event(
                t,
                "MessageDelta",
                String::from_utf8(carry.drain(..len).collect())?,
            )
            .await?;
        }
    }
}
