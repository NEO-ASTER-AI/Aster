mod acp;
mod chat;
mod codex_app;
mod discovery;
pub mod gateway;
mod harness;
pub mod managed_harness;
mod pi_rpc;
mod prompt;
mod questions;
mod structured;
mod title;
pub use title::{clean_session_title, generate_session_title};
use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::{PermissionMode, Task, TurnChoices, TurnModel, TurnOptions};
use aster_storage::Store;
pub use chat::validate_chat_base_url;
pub use discovery::{Discovery, DiscoveryScan, Scan, discover, scan, scan_with_harnesses};
pub use gateway::{AgentGateway, TaskScope};
pub use harness::{
    HARNESSES, Harness, default_discovery_agents, harness, harnesses, supported_discovery_agents,
};
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdout, Command},
    task::JoinSet,
    time::timeout,
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    #[serde(default)]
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
    /// Explicit selectable model IDs for CLI adapters without model discovery.
    #[serde(default)]
    pub model_allowlist: Vec<String>,
    /// Explicit effort values for CLI adapters with a supported effort flag.
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    /// Server-configured effort used when a turn does not select one.
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key_file: Option<PathBuf>,
    #[serde(default = "default_stream")]
    pub stream: bool,
}

fn default_stream() -> bool {
    true
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Text,
    Acp,
    Codex,
    #[serde(rename = "codex-app-server")]
    CodexApp,
    Claude,
    #[serde(rename = "openai-chat")]
    OpenAiChat,
    #[serde(rename = "pi-rpc")]
    PiRpc,
}
impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Acp => "acp",
            Self::Codex => "codex",
            Self::CodexApp => "codex-app-server",
            Self::Claude => "claude",
            Self::OpenAiChat => "openai-chat",
            Self::PiRpc => "pi-rpc",
        }
    }
}

impl Agent {
    pub fn key(&self) -> String {
        use sha2::{Digest, Sha256};
        let configuration = format!(
            "{:?}:{:?}:{:?}",
            (
                &self.program,
                &self.cwd,
                &self.args,
                &self.model,
                &self.provider,
                self.protocol.as_str(),
                self.resume,
                &self.model_allowlist,
                &self.reasoning_efforts,
                &self.default_reasoning_effort
            ),
            self.base_url,
            (&self.api_key_file, self.stream)
        );
        format!("{:x}", Sha256::digest(configuration.as_bytes()))
    }
}

pub async fn turn_choices(name: &str, spec: &Agent) -> Result<TurnChoices> {
    let mut models = if matches!(spec.protocol, Protocol::CodexApp) {
        codex_app::model_choices(spec).await.unwrap_or_default()
    } else if matches!(spec.protocol, Protocol::PiRpc) {
        match pi_rpc::model_choices(spec).await {
            Ok(models) => models,
            // Keep explicitly configured choices usable when Pi is offline.
            Err(_) if !spec.model_allowlist.is_empty() || !spec.model.is_empty() => Vec::new(),
            // A failed probe must not be cached as an empty catalog.
            Err(error) => return Err(error),
        }
    } else {
        Vec::new()
    };
    if !spec.model_allowlist.is_empty() {
        if models.is_empty() {
            models = spec
                .model_allowlist
                .iter()
                .map(|model| TurnModel {
                    model: model.clone(),
                    display_name: model.clone(),
                    is_default: model == &spec.model,
                    default_reasoning_effort: spec.default_reasoning_effort.clone(),
                    reasoning_efforts: spec.reasoning_efforts.clone(),
                })
                .collect();
        } else {
            models.retain(|choice| spec.model_allowlist.contains(&choice.model));
            for choice in &mut models {
                if !spec.reasoning_efforts.is_empty() {
                    choice
                        .reasoning_efforts
                        .retain(|effort| spec.reasoning_efforts.contains(effort));
                }
                choice.is_default |= choice.model == spec.model;
            }
        }
    }
    if models.is_empty() && !spec.model.is_empty() {
        models.push(TurnModel {
            model: spec.model.clone(),
            display_name: spec.model.clone(),
            is_default: true,
            default_reasoning_effort: spec.default_reasoning_effort.clone(),
            reasoning_efforts: spec.reasoning_efforts.clone(),
        });
    }
    if matches!(spec.protocol, Protocol::Codex) {
        for choice in &mut models {
            if !spec.reasoning_efforts.is_empty() {
                choice
                    .reasoning_efforts
                    .retain(|effort| spec.reasoning_efforts.contains(effort));
            }
            if choice.default_reasoning_effort.is_none() {
                choice.default_reasoning_effort = spec.default_reasoning_effort.clone();
            }
        }
    }
    Ok(TurnChoices {
        agent: name.to_owned(),
        provider: spec.provider.clone(),
        protocol: spec.protocol.as_str().to_owned(),
        models,
    })
}

pub async fn rate_limits(spec: &Agent) -> Result<Vec<aster_protocol::RateLimitWindow>> {
    if matches!(spec.protocol, Protocol::CodexApp) {
        codex_app::rate_limits(spec).await
    } else {
        Ok(Vec::new())
    }
}

pub async fn schedule(
    store: Store,
    execution: Execution,
    lookup: impl Fn(&str) -> Option<Agent> + Send + Sync,
    parallel: usize,
    gateway: Arc<AgentGateway>,
) -> Result<()> {
    let mut workers = JoinSet::new();
    let mut changes = store.subscribe();
    let mut cleanup = tokio::time::interval(Duration::from_secs(60));
    loop {
        while workers.len() < parallel {
            let Some((session, task, past)) = store.claim().await? else {
                break;
            };
            let agent = lookup(&session.agent);
            let db = store.clone();
            let execution = execution.clone();
            let gateway = gateway.clone();
            workers.spawn(async move {
                let outcome = async {
                    let mut spec = agent.context("agent removed from configuration")?;
                    if session.project.is_some() || session.worktree.is_some() {
                        spec.cwd = execution.workspace_root(&session).await?;
                    }
                    let options = db.turn_options(task.id.clone()).await?;
                    validate_turn_allowlist(
                        spec.protocol,
                        &spec.model_allowlist,
                        &spec.reasoning_efforts,
                        &options,
                    )?;
                    execute(&db, &execution, &task, past, spec, options, &gateway).await
                }
                .await;
                db.complete(task.id, outcome.err().map(|err| err.to_string()))
                    .await
            });
        }
        tokio::select! {
            Some(outcome)=workers.join_next(),if !workers.is_empty()=>outcome??,
            changed=changes.changed(),if workers.len()<parallel=>changed?,
            _=cleanup.tick()=>gateway.cleanup(),
        }
    }
}

fn validate_turn_allowlist(
    protocol: Protocol,
    model_allowlist: &[String],
    reasoning_efforts: &[String],
    options: &TurnOptions,
) -> Result<()> {
    if let Some(mode) = options.permission_mode {
        ensure!(
            PermissionMode::modes_for_protocol(protocol.as_str()).contains(&mode),
            "selected permission mode is not supported for this agent"
        );
    }
    if let Some(model) = options.model.as_deref() {
        ensure!(
            model_allowlist.is_empty() || model_allowlist.iter().any(|m| m == model),
            "selected model is not allowed for this agent"
        );
    }
    if let Some(effort) = options.reasoning_effort.as_deref() {
        ensure!(
            reasoning_efforts.is_empty() || reasoning_efforts.iter().any(|e| e == effort),
            "selected reasoning effort is not allowed for this agent"
        );
    }
    Ok(())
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

enum Running {
    Codex(Box<codex_app::Client>),
    Pi(Box<pi_rpc::Client>),
}

async fn execute(
    db: &Store,
    execution: &Execution,
    t: &Task,
    past: Vec<Task>,
    spec: Agent,
    options: TurnOptions,
    gateway: &AgentGateway,
) -> Result<()> {
    let mut input = prompt::Input::prepare(db, t).await?;
    if matches!(spec.protocol, Protocol::OpenAiChat) {
        ensure!(!db.cancelled(t.id.clone()).await?, "cancelled");
        let run = async {
            db.event(t, "AgentStarted", String::new()).await?;
            chat::run(db, t, past, &spec, &options, input).await
        };
        return tokio::select! {
            result = timeout(Duration::from_secs(spec.timeout_secs), run) => {
                result.unwrap_or_else(|_| Err(anyhow::anyhow!("agent timed out")))
            }
            result = cancelled(db, t) => result,
        };
    }
    let workspace = db.workspace(t.session.clone()).await?;
    let previous = if spec.resume
        && matches!(
            spec.protocol,
            Protocol::Codex | Protocol::Claude | Protocol::PiRpc
        ) {
        db.native_session(t.session.clone(), spec.key()).await?
    } else {
        None
    };
    let is_pi = matches!(spec.protocol, Protocol::PiRpc);
    // Keep `spec` unchanged so spec.key() (used for native_session bindings)
    // matches between lookup and remember_session. Deriving workspace_root from
    // the session DB (not the native file header) keeps header cwd checks real.
    let workspace_root = if is_pi && workspace.project.is_none() && workspace.worktree.is_none() {
        execution.session_cwd(&workspace, &t.id).await?
    } else {
        execution.workspace_root(&workspace).await?
    };
    let workspace_root = tokio::fs::canonicalize(workspace_root).await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default();
    let scope = TaskScope {
        task_id: t.id.clone(),
        session_id: t.session.clone(),
        agent: workspace.agent.clone(),
        cwd: workspace_root.clone(),
        expires_at: now.saturating_add(spec.timeout_secs.min(86400) as i64 + 60),
        permission_mode: options.permission_mode,
    };
    let issued = gateway.issue(scope);
    let _lease = issued
        .as_ref()
        .map(|token| gateway::Lease::new(gateway, token.clone()));
    let access = issued.as_deref().map(|token| (gateway.endpoint(), token));
    let pi = if is_pi {
        let permissions = execution.agent_permissions(&workspace.agent);
        let has_acl = execution.has_agent_policy(&workspace.agent);
        let cwd = workspace_root.clone();
        if let Some(path) = &previous {
            let path = pi_rpc::validate_session_path(path)?;
            pi_rpc::validate_session_header(&path, &cwd).await?;
        }
        let (dir, guard, gateway_extension) = pi_rpc::guard_file()?;
        let args = pi_rpc::turn_args(
            &spec,
            &options,
            has_acl.then_some(&permissions),
            previous.clone(),
            &guard,
            access.is_some().then_some(gateway_extension.as_path()),
        );
        Some((dir, args, cwd, permissions, has_acl))
    } else {
        None
    };
    let mut cmd = Command::new(&spec.program);
    if let Some((_, args, ..)) = &pi {
        cmd.args(args);
    } else {
        cmd.args(&spec.args);
    }
    if matches!(spec.protocol, Protocol::Codex | Protocol::Claude) {
        let model = options.model.as_deref().unwrap_or(&spec.model);
        if !model.is_empty() {
            cmd.args(["--model", model]);
        }
        if matches!(spec.protocol, Protocol::Codex)
            && let Some(effort) = options
                .reasoning_effort
                .as_deref()
                .or(spec.default_reasoning_effort.as_deref())
        {
            cmd.args(["--effort", effort]);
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
    cmd.envs(&spec.env);
    if let Some((_, _, cwd, permissions, has_acl)) = &pi {
        cmd.current_dir(cwd)
            .env("ASTER_PI_GUARD", "1")
            .env("ASTER_PI_WORKSPACE", cwd.to_string_lossy().as_ref())
            .env("ASTER_PI_ACL_ENFORCED", if *has_acl { "1" } else { "0" })
            .env(
                "ASTER_PI_ALLOW_READ",
                if !*has_acl || permissions.read_files {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "ASTER_PI_ALLOW_WRITE",
                if !*has_acl || (permissions.write_files && permissions.agent_patches) {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "ASTER_PI_ALLOW_COMMANDS",
                if !*has_acl || permissions.agent_commands {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "ASTER_PI_PERMISSION_MODE",
                options
                    .permission_mode
                    .unwrap_or(PermissionMode::Default)
                    .as_str(),
            );
        if let Some((url, token)) = access {
            cmd.env("ASTER_AGENT_MCP_URL", url)
                .env("ASTER_AGENT_MCP_TOKEN", token);
        }
    } else {
        cmd.current_dir(&workspace_root);
    }
    cmd.kill_on_drop(true)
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
    let mut app: Option<Running> = None;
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
                acp::prompt(
                    db,
                    execution,
                    t,
                    stdin,
                    stdout,
                    &spec,
                    (&input, &prompt),
                    access,
                )
                .await?
            }
            Protocol::CodexApp => {
                let slot = app.insert(Running::Codex(Box::new(codex_app::Client::new(
                    stdin, stdout,
                ))));
                let Running::Codex(client) = slot else {
                    unreachable!("Codex client slot")
                };
                client
                    .run(
                        db,
                        execution,
                        t,
                        codex_app::TurnStart {
                            spec: &spec,
                            input: &input,
                            prompt: &prompt,
                            options: &options,
                        },
                    )
                    .await?;
            }
            Protocol::PiRpc => {
                let slot = app.insert(Running::Pi(Box::new(pi_rpc::Client::new(stdin, stdout))));
                let Running::Pi(client) = slot else {
                    unreachable!("Pi client slot")
                };
                client
                    .run(
                        db,
                        t,
                        pi_rpc::TurnStart {
                            spec: &spec,
                            input: &input,
                            prompt: &prompt,
                            options: &options,
                            previous: previous.clone(),
                        },
                    )
                    .await?;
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
            Protocol::OpenAiChat => unreachable!("OpenAI chat returns before spawning a CLI"),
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
        let _ = timeout(Duration::from_secs(2), async {
            match client {
                Running::Codex(client) => client.interrupt().await,
                Running::Pi(client) => client.interrupt().await,
            }
        })
        .await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cli_turn_choices_use_only_server_configured_model_ids() {
        let spec = Agent {
            program: "/agent".into(),
            args: Vec::new(),
            cwd: "/tmp".into(),
            timeout_secs: 1,
            protocol: Protocol::Claude,
            model: "configured-default".into(),
            provider: "configured-provider".into(),
            env: BTreeMap::new(),
            resume: false,
            model_allowlist: vec!["configured-default".into(), "configured-choice".into()],
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        let choices = turn_choices("claude", &spec).await.unwrap();
        assert_eq!(choices.agent, "claude");
        assert_eq!(choices.provider, "configured-provider");
        assert_eq!(choices.models.len(), 2);
        assert!(choices.models.iter().any(|choice| choice.is_default));
        assert!(
            choices
                .models
                .iter()
                .all(|choice| choice.model.starts_with("configured-"))
        );
    }
}

#[cfg(test)]
mod allowlist_tests {
    use super::*;
    #[test]
    fn turn_allowlist_blocks_disallowed_model_and_effort_for_any_protocol() {
        let models = vec!["allowed-model".to_owned()];
        let efforts = vec!["low".to_owned(), "high".to_owned()];
        assert!(
            validate_turn_allowlist(
                Protocol::PiRpc,
                &models,
                &efforts,
                &TurnOptions {
                    model: Some("evil-model".into()),
                    reasoning_effort: None,
                    permission_mode: None,
                }
            )
            .is_err()
        );
        assert!(
            validate_turn_allowlist(
                Protocol::PiRpc,
                &models,
                &efforts,
                &TurnOptions {
                    model: None,
                    reasoning_effort: Some("medium".into()),
                    permission_mode: None,
                }
            )
            .is_err()
        );
        assert!(
            validate_turn_allowlist(
                Protocol::PiRpc,
                &models,
                &efforts,
                &TurnOptions {
                    model: Some("allowed-model".into()),
                    reasoning_effort: Some("high".into()),
                    permission_mode: Some(PermissionMode::AcceptEdits),
                }
            )
            .is_ok()
        );
        assert!(
            validate_turn_allowlist(
                Protocol::PiRpc,
                &[],
                &[],
                &TurnOptions {
                    model: Some("anything".into()),
                    reasoning_effort: None,
                    permission_mode: None,
                }
            )
            .is_ok()
        );
        assert!(
            validate_turn_allowlist(
                Protocol::OpenAiChat,
                &[],
                &[],
                &TurnOptions {
                    model: None,
                    reasoning_effort: None,
                    permission_mode: Some(PermissionMode::FullAccess),
                }
            )
            .is_err()
        );
    }
}
