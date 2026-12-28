mod acp;
mod discovery;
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
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Text,
    Acp,
}
impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Acp => "acp",
        }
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
                let outcome = match agent {
                    Some(spec) => execute(&db, &execution, &task, past, spec).await,
                    None => Err(anyhow::anyhow!("agent removed from configuration")),
                };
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
    for turn in past {
        input.push_str(&format!(
            "User: {}\nAssistant: {}\n",
            turn.prompt, turn.output
        ));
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
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .kill_on_drop(true)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().context("could not start configured agent")?;
    let mut stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let run = async {
        db.event(t, "AgentStarted", String::new()).await?;
        let prompt = context(t, past);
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
                acp::prompt(db, execution, t, stdin, stdout, &spec.cwd, &prompt).await?
            }
        }
        Ok(())
    };
    let outcome = tokio::select! {
        result=timeout(Duration::from_secs(spec.timeout_secs),run)=>result.unwrap_or_else(|_|Err(anyhow::anyhow!("agent timed out"))),
        result=cancelled(db,t)=>result,
    };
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
