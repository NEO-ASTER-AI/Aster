//! Pi RPC driver. Each Aster task owns one `pi --mode rpc` process for one
//! turn. Tool access is narrowed by runtime argv and an embedded extension
//! that routes each tool call through Aster approvals and questions.
mod events;
mod wire;

use super::{Agent, prompt::Input};
use anyhow::{Context, Result, bail, ensure};
use aster_execution::Permissions;
use aster_protocol::{
    PermissionMode, QuestionAction, SteeringOutcome, Task, TurnModel, TurnOptions,
};
use aster_storage::Store;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStdin, ChildStdout, Command},
    task::JoinHandle,
    time::timeout,
};

pub(super) const GUARD: &str = include_str!("guard.js");
pub(super) const GATEWAY: &str = include_str!("gateway.js");

const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn is_thinking_level(level: &str) -> bool {
    THINKING_LEVELS.contains(&level)
}

pub(super) fn validate_session_path(path: &str) -> Result<PathBuf> {
    ensure!(
        !path.is_empty() && path.len() <= 1024 && !path.chars().any(char::is_control),
        "invalid Pi session path"
    );
    ensure!(path.ends_with(".jsonl"), "invalid Pi session path");
    let path = PathBuf::from(path);
    ensure!(path.is_absolute(), "invalid Pi session path");
    Ok(path)
}

pub(super) async fn session_header_cwd(path: &Path) -> Result<PathBuf> {
    let metadata = tokio::fs::metadata(path)
        .await
        .context("Pi session file is missing")?;
    ensure!(metadata.is_file(), "Pi session path is not a file");
    let mut file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(1024 * 1024)
        .read_to_end(&mut bytes)
        .await?;
    let line = bytes.split(|byte| *byte == b'\n').next().unwrap_or(&bytes);
    ensure!(!line.is_empty(), "Pi session header is missing");
    let header: Value = serde_json::from_slice(line).context("invalid Pi session header")?;
    ensure!(
        header["type"].as_str() == Some("session"),
        "invalid Pi session header"
    );
    let cwd = header["cwd"]
        .as_str()
        .filter(|cwd| !cwd.is_empty() && !cwd.chars().any(char::is_control))
        .context("Pi session header has no cwd")?;
    tokio::fs::canonicalize(cwd)
        .await
        .context("Pi session cwd is unavailable")
}

pub(super) async fn validate_session_header(path: &Path, workspace: &Path) -> Result<()> {
    let session_cwd = session_header_cwd(path).await?;
    let workspace = tokio::fs::canonicalize(workspace).await?;
    ensure!(
        session_cwd == workspace,
        "Pi session cwd does not match the workspace"
    );
    Ok(())
}

fn managed_flag(arg: &str) -> bool {
    let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
    matches!(
        flag,
        "--mode"
            | "--tools"
            | "-t"
            | "--exclude-tools"
            | "-xt"
            | "--no-tools"
            | "-nt"
            | "--no-builtin-tools"
            | "-nbt"
            | "--session"
            | "--session-id"
            | "--session-dir"
            | "--no-session"
            | "--continue"
            | "-c"
            | "--resume"
            | "-r"
            | "--fork"
            | "-e"
            | "--extension"
            | "--no-extensions"
            | "-ne"
            | "--no-mcp"
    )
}

fn flag_takes_value(arg: &str) -> bool {
    let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
    matches!(
        flag,
        "--mode"
            | "--tools"
            | "-t"
            | "--exclude-tools"
            | "-xt"
            | "--session"
            | "--session-id"
            | "--session-dir"
            | "--fork"
            | "-e"
            | "--extension"
    )
}

/// Drop every flag whose authority belongs to the runtime or Aster access.
/// This is defense in depth in addition to server configuration validation.
pub(super) fn filtered_args(args: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            break;
        }
        if managed_flag(arg) {
            if flag_takes_value(arg) && !arg.contains('=') && index + 1 < args.len() {
                index += 1;
            }
            index += 1;
            continue;
        }
        result.push(arg.clone());
        index += 1;
    }
    result
}

pub(super) fn tool_list(permissions: &Permissions, mode: PermissionMode) -> Vec<&'static str> {
    if !permissions.read_files {
        return Vec::new();
    }
    let mut tools = vec!["read", "grep", "find", "ls"];
    if mode != PermissionMode::Plan {
        if permissions.write_files && permissions.agent_patches {
            tools.extend(["edit", "write"]);
        }
        if permissions.agent_commands {
            tools.push("bash");
        }
    }
    tools
}

pub(super) fn append_model_args(args: &mut Vec<String>, model: &str, provider: &str) {
    if model.is_empty() {
        return;
    }
    if !model.contains('/') && !provider.is_empty() {
        args.push("--provider".into());
        args.push(provider.into());
    }
    args.push("--model".into());
    args.push(model.into());
}

pub(super) fn turn_args(
    spec: &Agent,
    options: &TurnOptions,
    permissions: Option<&Permissions>,
    previous: Option<String>,
    guard: &Path,
    gateway: Option<&Path>,
) -> Vec<String> {
    let mut args = filtered_args(&spec.args);
    args.extend(["--mode".into(), "rpc".into()]);
    args.extend(["--no-extensions".into(), "--no-mcp".into()]);
    // Without an explicit [access] policy, Kettu-style: declare every built-in
    // tool for every permission mode and let guard.js decide at tool_call time.
    let mut tools = match permissions {
        Some(policy) => tool_list(
            policy,
            options.permission_mode.unwrap_or(PermissionMode::Default),
        ),
        None => vec!["read", "grep", "find", "ls", "edit", "write", "bash"],
    };
    if gateway.is_some() {
        // Gateway tools are registered by the extension under this prefix.
        // Without the pattern Pi never declares them to the model.
        tools.push("mcp__aster__*");
    }
    if tools.is_empty() {
        args.push("--no-tools".into());
    } else {
        args.push("--tools".into());
        args.push(tools.join(","));
    }
    let model = options
        .model
        .as_deref()
        .filter(|model| !model.trim().is_empty())
        .unwrap_or(&spec.model);
    append_model_args(&mut args, model, &spec.provider);
    if !spec.resume {
        args.push("--no-session".into());
    } else if let Some(path) = previous {
        args.push("--session".into());
        args.push(path.to_owned());
    }
    args.push("-e".into());
    args.push(guard.to_string_lossy().into_owned());
    if let Some(gateway) = gateway {
        args.push("-e".into());
        args.push(gateway.to_string_lossy().into_owned());
    }
    args
}

pub(super) fn guard_file() -> Result<(tempfile::TempDir, PathBuf, PathBuf)> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("aster-pi-guard-").tempdir()?;
    let path = dir.path().join("guard.js");
    std::fs::write(&path, GUARD)?;
    let gateway = dir.path().join("gateway.js");
    std::fs::write(&gateway, GATEWAY)?;
    Ok((dir, path, gateway))
}

fn sanitize_error(value: &Value) -> String {
    let text = value.as_str().unwrap_or("unknown error");
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        "unknown error".into()
    } else {
        clean.chars().take(512).collect()
    }
}

/// Ephemeral, tool-free RPC prompt for a session title in `cwd`.
pub(crate) async fn title(spec: &Agent, cwd: &Path, prompt: &str) -> Result<String> {
    let mut args = filtered_args(&spec.args);
    args.extend(
        [
            "--mode",
            "rpc",
            "--no-session",
            "--no-tools",
            "--no-extensions",
            "--no-mcp",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    append_model_args(&mut args, &spec.model, &spec.provider);
    let mut cmd = super::title::command(spec, cwd, args);
    let (child, input, output) = super::title::spawn_io(&mut cmd)?;
    let run = async move {
        let mut transport = wire::Transport::new(input, output);
        transport
            .send(json!({"id":"title","type":"prompt","message":prompt}))
            .await?;
        let mut reply = String::new();
        loop {
            let packet = transport.receive().await?;
            match packet["type"].as_str() {
                Some("response") if packet["id"].as_str() == Some("title") => {
                    ensure!(
                        packet["success"] == true,
                        "Pi title prompt rejected: {}",
                        sanitize_error(&packet["error"])
                    );
                }
                Some("extension_ui_request") => {
                    transport
                        .send(json!({
                            "type":"extension_ui_response",
                            "id":packet["id"],
                            "cancelled":true
                        }))
                        .await?;
                }
                Some("message_end") => {
                    let message = &packet["message"];
                    if message["role"].as_str() == Some("assistant") {
                        let stop = message["stopReason"].as_str().unwrap_or_default();
                        ensure!(
                            stop != "error" && stop != "aborted",
                            "Pi title model request failed"
                        );
                        if stop != "toolUse" {
                            let text = message["content"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|block| block["type"] == "text")
                                .filter_map(|block| block["text"].as_str())
                                .collect::<String>();
                            if !text.trim().is_empty() {
                                reply = text;
                            }
                        }
                    }
                }
                Some("agent_settled") => {
                    ensure!(packet["aborted"] != true, "Pi title turn aborted");
                    break;
                }
                _ => {}
            }
        }
        Ok::<String, anyhow::Error>(reply)
    }
    .await;
    child.stop().await;
    let reply = run?;
    ensure!(!reply.trim().is_empty(), "Pi returned no title text");
    Ok(reply)
}

pub(super) async fn model_choices(spec: &Agent) -> Result<Vec<TurnModel>> {
    async fn probe(spec: &Agent) -> Result<(Vec<Value>, Vec<String>, Value)> {
        let mut args = filtered_args(&spec.args);
        args.extend(
            [
                "--mode",
                "rpc",
                "--no-session",
                "--no-tools",
                "--no-extensions",
                "--no-mcp",
                "--offline",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        append_model_args(&mut args, &spec.model, &spec.provider);
        let mut command = Command::new(&spec.program);
        command
            .args(&args)
            .envs(&spec.env)
            .env_remove("ASTER_TOKEN")
            .env_remove("ASTER_RELAY_TOKEN")
            .env_remove("ASTER_AGENT_MCP_URL")
            .env_remove("ASTER_AGENT_MCP_TOKEN")
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().context("could not start Pi model probe")?;
        let input = child.stdin.take().context("Pi has no stdin")?;
        let output = child.stdout.take().context("Pi has no stdout")?;
        let mut transport = wire::Transport::new(input, output);
        transport
            .send(json!({"id":"models","type":"get_available_models"}))
            .await?;
        transport
            .send(json!({"id":"levels","type":"get_available_thinking_levels"}))
            .await?;
        transport
            .send(json!({"id":"state","type":"get_state"}))
            .await?;
        let mut models = None;
        let mut levels = None;
        let mut state = None;
        while models.is_none() || levels.is_none() || state.is_none() {
            let packet = transport.receive().await?;
            match packet["type"].as_str() {
                Some("response") => match packet["id"].as_str() {
                    Some("models") => {
                        ensure!(
                            packet["success"] == true,
                            "Pi model listing failed: {}",
                            sanitize_error(&packet["error"])
                        );
                        models = Some(
                            packet["data"]["models"]
                                .as_array()
                                .context("invalid Pi model list")?
                                .clone(),
                        );
                    }
                    Some("levels") => {
                        levels = Some(if packet["success"] == true {
                            packet["data"]["levels"]
                                .as_array()
                                .map(|items| {
                                    items
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .filter(|level| is_thinking_level(level))
                                        .map(str::to_owned)
                                        .collect()
                                })
                                .unwrap_or_default()
                        } else {
                            Vec::new()
                        });
                    }
                    Some("state") => {
                        state = Some(if packet["success"] == true {
                            packet["data"].clone()
                        } else {
                            Value::Null
                        });
                    }
                    _ => {}
                },
                Some("extension_ui_request") => {
                    if matches!(
                        packet["method"].as_str(),
                        Some("confirm" | "select" | "input" | "editor")
                    ) && let Some(id) = packet["id"]
                        .as_str()
                        .filter(|id| !id.is_empty() && id.len() <= 128)
                    {
                        transport
                            .send(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
                            .await?;
                    }
                }
                _ => {}
            }
        }
        Ok((
            models.unwrap_or_default(),
            levels.unwrap_or_default(),
            state.unwrap_or(Value::Null),
        ))
    }

    let (models, levels, state) = timeout(Duration::from_secs(8), probe(spec))
        .await
        .context("Pi model probe timed out")??;
    ensure!(models.len() <= 500, "Pi model catalog limit exceeded");
    let state_model = state.get("model").and_then(|model| {
        Some((
            model["provider"].as_str()?.to_owned(),
            model["id"].as_str()?.to_owned(),
        ))
    });
    let mut result = Vec::new();
    for item in &models {
        let provider = item["provider"].as_str().unwrap_or_default();
        let id = item["id"].as_str().unwrap_or_default();
        if provider.is_empty()
            || id.is_empty()
            || provider.contains('/')
            || provider.chars().any(char::is_control)
            || id.chars().any(char::is_control)
        {
            continue;
        }
        let encoded = format!("{provider}/{id}");
        if encoded.len() > 256 {
            continue;
        }
        let efforts = if let Some(map) = item.get("thinkingLevelMap").and_then(Value::as_object) {
            THINKING_LEVELS
                .iter()
                .filter(|level| map.get(**level).is_some_and(Value::is_string))
                .map(|level| (*level).to_owned())
                .collect()
        } else if item["reasoning"] == true {
            if state_model
                .as_ref()
                .is_some_and(|(p, i)| p == provider && i == id)
                && !levels.is_empty()
            {
                levels.clone()
            } else {
                THINKING_LEVELS[..5]
                    .iter()
                    .map(|level| (*level).to_owned())
                    .collect()
            }
        } else {
            Vec::new()
        };
        let is_default = if spec.model.is_empty() {
            state_model
                .as_ref()
                .is_some_and(|(p, i)| p == provider && i == id)
        } else {
            spec.model == encoded
                || spec.model == id
                || (spec.provider == provider && spec.model == id)
        };
        let display_name = item["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(id);
        result.push(TurnModel {
            model: encoded,
            display_name: display_name.to_owned(),
            is_default,
            default_reasoning_effort: spec.default_reasoning_effort.clone(),
            reasoning_efforts: efforts,
        });
    }
    Ok(result)
}

pub(super) struct TurnStart<'a> {
    pub spec: &'a Agent,
    pub input: &'a Input,
    pub prompt: &'a str,
    pub options: &'a TurnOptions,
    pub previous: Option<String>,
}

pub(super) struct Client {
    wire: wire::Transport,
    next_id: u64,
    accept_dialogs: bool,
    pending_dialog: Option<String>,
    dialog_task: Option<JoinHandle<Value>>,
    text: events::TextStream,
    thinking: events::ThinkingStream,
    msg_id: u64,
    text_buf: Vec<String>,
    sent_text_chunks: usize,
    reply_emitted: bool,
    tool_started: std::collections::HashMap<String, std::time::Instant>,
    usage: events::UsageAccumulator,
    failed: bool,
    aborted: bool,
    settled: bool,
    session_file: Option<String>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(task) = self.dialog_task.take() {
            task.abort();
        }
    }
}

impl Client {
    pub fn new(input: ChildStdin, output: ChildStdout) -> Self {
        Self {
            wire: wire::Transport::new(input, output),
            next_id: 0,
            accept_dialogs: false,
            pending_dialog: None,
            dialog_task: None,
            text: events::TextStream::default(),
            thinking: events::ThinkingStream::default(),
            msg_id: 0,
            text_buf: Vec::new(),
            sent_text_chunks: 0,
            reply_emitted: false,
            tool_started: std::collections::HashMap::new(),
            usage: events::UsageAccumulator::default(),
            failed: false,
            aborted: false,
            settled: false,
            session_file: None,
        }
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    async fn command(&mut self, db: &Store, task: &Task, mut frame: Value) -> Result<Value> {
        let id = self.next_id("cmd");
        frame["id"] = json!(id);
        self.wire.send(frame).await?;
        loop {
            let packet = self.wire.receive().await?;
            if packet["type"] == "response" {
                if packet.get("id").and_then(Value::as_str) == Some(id.as_str()) {
                    ensure!(
                        packet["success"] == true,
                        "Pi command failed: {}",
                        sanitize_error(&packet["error"])
                    );
                    return Ok(packet.get("data").cloned().unwrap_or(Value::Null));
                }
                if packet["command"] == "parse" && packet.get("id").is_none() {
                    bail!("invalid Pi protocol frame");
                }
                continue;
            }
            self.handle_packet(db, task, &packet).await?;
            ensure!(
                !self.settled,
                "Pi settled before answering the {id} command"
            );
        }
    }

    async fn resolve_model(
        &mut self,
        db: &Store,
        task: &Task,
        spec: &Agent,
        model: &str,
    ) -> Result<(String, String)> {
        if let Some((provider, model_id)) = model.split_once('/')
            && !provider.is_empty()
            && !model_id.is_empty()
        {
            return Ok((provider.to_owned(), model_id.to_owned()));
        }
        if !spec.provider.is_empty() {
            return Ok((spec.provider.clone(), model.to_owned()));
        }
        let data = self
            .command(db, task, json!({"type":"get_available_models"}))
            .await?;
        let models = data["models"].as_array().context("invalid Pi model list")?;
        let providers: BTreeSet<&str> = models
            .iter()
            .filter(|item| item["id"].as_str() == Some(model))
            .filter_map(|item| item["provider"].as_str())
            .collect();
        ensure!(
            providers.len() == 1,
            "Pi model selection is ambiguous; configure provider or provider/model"
        );
        Ok((
            providers
                .into_iter()
                .next()
                .expect("one provider")
                .to_owned(),
            model.to_owned(),
        ))
    }

    async fn remember(&self, db: &Store, task: &Task, spec: &Agent) -> Result<()> {
        if !spec.resume {
            return Ok(());
        }
        let Some(file) = &self.session_file else {
            bail!("Pi did not report a session file");
        };
        validate_session_path(file)?;
        db.remember_session(task, spec.key(), file.clone()).await
    }

    pub(super) async fn run(
        &mut self,
        db: &Store,
        task: &Task,
        start: TurnStart<'_>,
    ) -> Result<()> {
        let TurnStart {
            spec,
            input,
            prompt,
            options,
            previous,
        } = start;
        let state = self.command(db, task, json!({"type":"get_state"})).await?;
        self.usage.observe_model(&state["model"]);
        let reported = state
            .get("sessionFile")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(file) = &reported {
            validate_session_path(file)?;
        }
        if let Some(previous) = previous.as_deref() {
            let expected = validate_session_path(previous)?;
            let reported = reported
                .as_deref()
                .context("Pi did not report the resumed session file")?;
            let reported = validate_session_path(reported)?;
            ensure!(
                tokio::fs::canonicalize(&reported).await?
                    == tokio::fs::canonicalize(&expected).await?,
                "Pi resumed a different session file"
            );
        } else if spec.resume {
            ensure!(
                reported.is_some(),
                "Pi did not report a persistent session file"
            );
        }
        self.session_file = reported;

        if let Some(model) = options
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            let (provider, model_id) = self.resolve_model(db, task, spec, model).await?;
            let selected = self
                .command(
                    db,
                    task,
                    json!({"type":"set_model","provider":provider,"modelId":model_id}),
                )
                .await?;
            self.usage.observe_model(&selected);
        }
        if let Some(level) = options
            .reasoning_effort
            .as_deref()
            .or(spec.default_reasoning_effort.as_deref())
            .filter(|level| !level.trim().is_empty())
        {
            ensure!(
                is_thinking_level(level),
                "unsupported Pi thinking level: {level}"
            );
            self.command(db, task, json!({"type":"set_thinking_level","level":level}))
                .await?;
        }

        let mut frame = json!({"type":"prompt","message":prompt});
        if !input.images.is_empty() {
            let images: Vec<Value> = input
                .images
                .iter()
                .map(|(mime, data)| {
                    json!({"type":"image","data":STANDARD.encode(data),"mimeType":mime})
                })
                .collect();
            frame["images"] = json!(images);
        }
        let response = self.command(db, task, frame).await?;
        if response["disposition"].as_str() == Some("handled") {
            self.remember(db, task, spec).await?;
            return Ok(());
        }
        self.accept_dialogs = true;
        let mut signals = db.open_steering(task).await?;
        let mut inflight: Option<String> = None;
        loop {
            enum Wake {
                Packet(Result<Value>),
                Dialog(Result<Value, tokio::task::JoinError>),
                Steer(Result<(), tokio::sync::watch::error::RecvError>),
            }
            let wake = {
                let wire = &mut self.wire;
                let dialog = &mut self.dialog_task;
                let signals = &mut signals;
                let steer_ready = inflight.is_none() && dialog.is_none();
                tokio::select! {
                    packet = wire.receive() => Wake::Packet(packet),
                    result = async { dialog.as_mut().expect("guarded Pi dialog").await }, if dialog.is_some() => Wake::Dialog(result),
                    changed = signals.changed(), if steer_ready => Wake::Steer(changed),
                }
            };
            match wake {
                Wake::Packet(Ok(packet)) => {
                    if packet["type"] == "response" {
                        if packet["command"] == "parse" && packet.get("id").is_none() {
                            bail!("invalid Pi protocol frame");
                        }
                        if let Some(current) = &inflight
                            && packet.get("id").and_then(Value::as_str) == Some(current.as_str())
                        {
                            let outcome = if packet["success"] != true {
                                SteeringOutcome::Rejected
                            } else {
                                match packet["data"]["disposition"].as_str() {
                                    Some("queued" | "handled") => SteeringOutcome::Injected,
                                    _ => SteeringOutcome::Unknown,
                                }
                            };
                            let id = inflight.take().expect("checked inflight steering");
                            db.acknowledge_steering(task, id, outcome).await?;
                            signals.mark_changed();
                        }
                        continue;
                    }
                    self.handle_packet(db, task, &packet).await?;
                    if self.settled {
                        break;
                    }
                }
                Wake::Packet(Err(error)) => return Err(error),
                Wake::Dialog(result) => {
                    self.dialog_task = None;
                    let id = self.pending_dialog.take();
                    let reply = match (result, id) {
                        (Ok(reply), _) => reply,
                        (Err(_), Some(id)) => {
                            json!({"type":"extension_ui_response","id":id,"cancelled":true})
                        }
                        (Err(_), None) => continue,
                    };
                    self.wire.send(reply).await?;
                }
                Wake::Steer(Ok(())) => {
                    if let Some(note) = db.take_steering(task).await? {
                        self.wire
                            .send(json!({"id":note.id,"type":"steer","message":note.text}))
                            .await?;
                        inflight = Some(note.id);
                    }
                }
                Wake::Steer(Err(_)) => bail!("steering channel closed"),
            }
        }
        if self.aborted {
            bail!("Pi aborted the turn");
        }
        if self.failed {
            bail!("Pi turn failed; check model, provider and quota");
        }
        self.remember(db, task, spec).await?;
        if let Some(usage) =
            self.usage
                .finish(&spec.provider, &spec.model, options.model.as_deref())
        {
            db.record_usage(task, usage).await?;
        }
        if let Some(context) =
            self.usage
                .finish_context(&spec.provider, &spec.model, options.model.as_deref())
        {
            db.event(task, "ContextUpdated", serde_json::to_string(&context)?)
                .await?;
        }
        Ok(())
    }

    async fn handle_packet(&mut self, db: &Store, task: &Task, packet: &Value) -> Result<()> {
        match packet["type"].as_str() {
            Some("extension_ui_request") => self.handle_ui(db, task, packet).await,
            Some("response") => {
                if packet["command"] == "parse" && packet.get("id").is_none() {
                    bail!("invalid Pi protocol frame");
                }
                Ok(())
            }
            Some("message_start") => {
                let role = packet["message"]["role"].as_str().unwrap_or_default();
                self.text.start_message(role);
                self.thinking.start_message(role);
                if role == "assistant" {
                    self.msg_id = self.msg_id.saturating_add(1);
                    self.text_buf.clear();
                    self.sent_text_chunks = 0;
                }
                Ok(())
            }
            Some("message_update") => {
                if let Some(chunk) = self.text.update(&packet["assistantMessageEvent"])? {
                    self.text_buf.push(chunk.clone());
                    self.sent_text_chunks += 1;
                    db.event(
                        task,
                        "TurnText",
                        json!({"delta": chunk, "msg_id": self.msg_id}).to_string(),
                    )
                    .await?;
                }
                if let Some((chunk, ms)) = self.thinking.update(&packet["assistantMessageEvent"]) {
                    db.event(
                        task,
                        "ThinkingDelta",
                        json!({"delta": chunk, "elapsed_ms": ms}).to_string(),
                    )
                    .await?;
                }
                Ok(())
            }
            Some("message_end") => {
                let message = &packet["message"];
                if message["role"].as_str() == Some("assistant") {
                    self.usage.observe_message(message)?;
                    if let Some(chunk) = self.text.end_message(message)? {
                        self.text_buf.push(chunk);
                    }
                    for (chunk, ms) in self.thinking.end_message(message) {
                        db.event(
                            task,
                            "ThinkingDelta",
                            json!({"delta": chunk, "elapsed_ms": ms}).to_string(),
                        )
                        .await?;
                    }
                    let stop = message["stopReason"].as_str().unwrap_or_default();
                    let is_intermediate = stop == "toolUse"
                        || message["content"].as_array().is_some_and(|items| {
                            items.iter().any(|item| {
                                matches!(item["type"].as_str(), Some("toolCall" | "tool_use"))
                            })
                        });
                    if is_intermediate {
                        for chunk in
                            &self.text_buf[self.sent_text_chunks.min(self.text_buf.len())..]
                        {
                            db.event(
                                task,
                                "TurnText",
                                json!({"delta": chunk, "msg_id": self.msg_id}).to_string(),
                            )
                            .await?;
                        }
                    } else {
                        // Final reply text moves below the process bar (task.output),
                        // so its live timeline Text items are removed first.
                        db.event(
                            task,
                            "TurnText",
                            json!({"op": "commit", "msg_id": self.msg_id}).to_string(),
                        )
                        .await?;
                        for chunk in self.text_buf.drain(..) {
                            let chunk = if !self.reply_emitted {
                                let trimmed = chunk.trim_start_matches('\n');
                                if trimmed.is_empty() {
                                    continue;
                                }
                                self.reply_emitted = true;
                                trimmed.to_owned()
                            } else {
                                chunk
                            };
                            db.event(task, "MessageDelta", chunk).await?;
                        }
                    }
                    self.text_buf.clear();
                    self.sent_text_chunks = 0;
                    self.failed = stop == "error";
                    if stop == "aborted" {
                        self.aborted = true;
                    }
                }
                Ok(())
            }
            Some("tool_execution_start") => {
                if let Some(id) = tool_id(packet) {
                    let name = packet["toolName"].as_str().unwrap_or("tool");
                    let kind = events::map_tool_kind(name);
                    let start = self
                        .tool_started
                        .entry(id.to_owned())
                        .or_insert_with(std::time::Instant::now);
                    let ms = start.elapsed().as_millis() as u64;
                    db.event(
                        task,
                        "ToolCallStarted",
                        json!({
                            "id": id,
                            "kind": kind,
                            "status": "in_progress",
                            "toolName": name,
                            "name": name,
                            "args": packet["args"],
                            "elapsed_ms": ms,
                        })
                        .to_string(),
                    )
                    .await?;
                }
                Ok(())
            }
            Some("tool_execution_end") => {
                if let Some(id) = tool_id(packet) {
                    let name = packet["toolName"].as_str().unwrap_or("tool");
                    let kind = events::map_tool_kind(name);
                    let status = if packet["isError"] == true {
                        "failed"
                    } else {
                        "completed"
                    };
                    let ms = self
                        .tool_started
                        .remove(id)
                        .map(|start| start.elapsed().as_millis() as u64);
                    db.event(
                        task,
                        "ToolCallCompleted",
                        json!({
                            "id": id,
                            "kind": kind,
                            "status": status,
                            "toolName": name,
                            "name": name,
                            "result": packet["result"],
                            "elapsed_ms": ms,
                        })
                        .to_string(),
                    )
                    .await?;
                }
                Ok(())
            }
            Some("tool_execution_update") => {
                if let Some(id) = tool_id(packet) {
                    let name = packet["toolName"].as_str().unwrap_or("tool");
                    let kind = events::map_tool_kind(name);
                    let ms = self
                        .tool_started
                        .get(id)
                        .map(|start| start.elapsed().as_millis() as u64);
                    db.event(
                        task,
                        "ToolCallUpdated",
                        json!({
                            "id": id,
                            "kind": kind,
                            "status": "in_progress",
                            "toolName": name,
                            "name": name,
                            "args": packet["args"],
                            "partialResult": packet["partialResult"],
                            "elapsed_ms": ms,
                        })
                        .to_string(),
                    )
                    .await?;
                }
                Ok(())
            }
            Some("compaction_start") => {
                let reason = match packet["reason"].as_str() {
                    Some("manual" | "threshold" | "overflow") => {
                        packet["reason"].as_str().unwrap_or("unknown")
                    }
                    _ => "unknown",
                };
                db.event(
                    task,
                    "AgentCompaction",
                    json!({"phase":"start","reason":reason}).to_string(),
                )
                .await
            }
            Some("compaction_end") => {
                self.usage.observe_compaction();
                let reason = match packet["reason"].as_str() {
                    Some("manual" | "threshold" | "overflow") => {
                        packet["reason"].as_str().unwrap_or("unknown")
                    }
                    _ => "unknown",
                };
                if let Some(usage) = packet
                    .get("result")
                    .and_then(|result| result.get("usage"))
                    .filter(|usage| usage.is_object())
                {
                    self.usage.observe_usage(usage)?;
                }
                db.event(
                    task,
                    "AgentCompaction",
                    json!({
                        "phase":"end",
                        "reason":reason,
                        "aborted":packet["aborted"] == true,
                        "willRetry":packet["willRetry"] == true,
                        "hasError":packet.get("errorMessage").is_some_and(|v| !v.is_null()),
                    })
                    .to_string(),
                )
                .await
            }
            Some("auto_retry_start") => {
                let field = |name: &str| packet[name].as_u64().filter(|value| *value <= 1_000_000);
                db.event(
                    task,
                    "AgentRetry",
                    json!({
                        "phase":"start",
                        "attempt":field("attempt"),
                        "maxAttempts":field("maxAttempts"),
                        "delayMs":field("delayMs"),
                    })
                    .to_string(),
                )
                .await
            }
            Some("auto_retry_end") => {
                let success = packet["success"] == true;
                self.failed = !success;
                db.event(
                    task,
                    "AgentRetry",
                    json!({
                        "phase":"end",
                        "success":success,
                        "attempt":packet["attempt"].as_u64().filter(|value| *value <= 1_000_000),
                    })
                    .to_string(),
                )
                .await
            }
            Some("extension_error") => {
                db.event(task, "AgentNotice", "Pi extension reported an error".into())
                    .await
            }
            Some("agent_settled") => {
                self.settled = true;
                if packet["aborted"] == true {
                    self.aborted = true;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn cancel_dialog(&mut self, id: &str) -> Result<()> {
        self.wire
            .send(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
            .await
    }

    async fn handle_ui(&mut self, db: &Store, task: &Task, request: &Value) -> Result<()> {
        let method = request["method"].as_str().unwrap_or_default();
        if matches!(
            method,
            "notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text"
        ) {
            return Ok(());
        }
        let Some(id) = request["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))
        else {
            return Ok(());
        };
        if !matches!(method, "confirm" | "select" | "input" | "editor") {
            return self.cancel_dialog(id).await;
        }
        if !self.accept_dialogs || self.pending_dialog.is_some() {
            return self.cancel_dialog(id).await;
        }
        let Some(dialog) = events::dialog(request) else {
            return self.cancel_dialog(id).await;
        };
        let db = db.clone();
        let task = task.clone();
        let reply_id = id.to_owned();
        let handle = match dialog {
            events::Dialog::Confirm { details } => tokio::spawn(async move {
                match db.approve(&task, details).await {
                    Ok(true) => {
                        json!({"type":"extension_ui_response","id":reply_id,"confirmed":true})
                    }
                    Ok(false) => {
                        json!({"type":"extension_ui_response","id":reply_id,"confirmed":false})
                    }
                    Err(_) => {
                        json!({"type":"extension_ui_response","id":reply_id,"cancelled":true})
                    }
                }
            }),
            events::Dialog::Ask { form, key } => tokio::spawn(async move {
                match db.ask(&task, form).await {
                    Ok((QuestionAction::Accept, values)) => values
                        .get(key)
                        .and_then(|values| values.first())
                        .cloned()
                        .map(|value| {
                            json!({"type":"extension_ui_response","id":reply_id,"value":value})
                        })
                        .unwrap_or_else(|| {
                            json!({"type":"extension_ui_response","id":reply_id,"cancelled":true})
                        }),
                    _ => json!({"type":"extension_ui_response","id":reply_id,"cancelled":true}),
                }
            }),
        };
        self.pending_dialog = Some(id.to_owned());
        self.dialog_task = Some(handle);
        Ok(())
    }

    pub(super) async fn interrupt(&mut self) -> Result<()> {
        if let Some(task) = self.dialog_task.take() {
            task.abort();
        }
        if let Some(id) = self.pending_dialog.take() {
            let _ = self
                .wire
                .send(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
                .await;
        }
        let clear_id = self.next_id("clear");
        let abort_id = self.next_id("abort");
        let _ = self
            .wire
            .send(json!({"id":clear_id,"type":"clear_queue"}))
            .await;
        if self
            .wire
            .send(json!({"id":abort_id,"type":"abort"}))
            .await
            .is_err()
        {
            return Ok(());
        }
        loop {
            let packet = match self.wire.receive().await {
                Ok(packet) => packet,
                Err(_) => return Ok(()),
            };
            if packet["type"] == "agent_settled" {
                return Ok(());
            }
            if packet["type"] == "response"
                && packet.get("id").and_then(Value::as_str) == Some(abort_id.as_str())
            {
                return Ok(());
            }
            if packet["type"] == "extension_ui_request"
                && matches!(
                    packet["method"].as_str(),
                    Some("confirm" | "select" | "input" | "editor")
                )
                && let Some(id) = packet["id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 128)
            {
                let _ = self
                    .wire
                    .send(json!({"type":"extension_ui_response","id":id,"cancelled":true}))
                    .await;
            }
        }
    }
}

fn tool_id(packet: &Value) -> Option<&str> {
    packet["toolCallId"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_flags_are_stripped_with_their_values() {
        let args = vec![
            "script.py".to_owned(),
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--tools".to_owned(),
            "bash".to_owned(),
            "--session".to_owned(),
            "/tmp/x.jsonl".to_owned(),
            "--no-session".to_owned(),
            "-e".to_owned(),
            "/tmp/evil.js".to_owned(),
            "--no-extensions".to_owned(),
            "--offline".to_owned(),
            "--model".to_owned(),
            "keep".to_owned(),
            "--".to_owned(),
            "--tools".to_owned(),
            "bash".to_owned(),
        ];
        assert_eq!(
            filtered_args(&args),
            ["script.py", "--offline", "--model", "keep"]
        );
    }

    #[test]
    fn tool_list_follows_access_matrix() {
        let none = Permissions::default();
        assert!(tool_list(&none, PermissionMode::Default).is_empty());
        let commands_only = Permissions {
            agent_commands: true,
            ..Default::default()
        };
        assert!(tool_list(&commands_only, PermissionMode::Default).is_empty());
        let read = Permissions {
            read_files: true,
            ..Default::default()
        };
        assert_eq!(
            tool_list(&read, PermissionMode::Default),
            ["read", "grep", "find", "ls"]
        );
        let write_only = Permissions {
            read_files: true,
            write_files: true,
            ..Default::default()
        };
        assert_eq!(
            tool_list(&write_only, PermissionMode::AcceptEdits),
            ["read", "grep", "find", "ls"]
        );
        let patches = Permissions {
            read_files: true,
            write_files: true,
            agent_patches: true,
            ..Default::default()
        };
        assert_eq!(
            tool_list(&patches, PermissionMode::Default),
            ["read", "grep", "find", "ls", "edit", "write"]
        );
        assert_eq!(
            tool_list(&patches, PermissionMode::Plan),
            ["read", "grep", "find", "ls"]
        );
        let all = Permissions {
            read_files: true,
            write_files: true,
            agent_patches: true,
            agent_commands: true,
            ..Default::default()
        };
        assert_eq!(
            tool_list(&all, PermissionMode::FullAccess),
            ["read", "grep", "find", "ls", "edit", "write", "bash"]
        );
        assert_eq!(
            tool_list(&all, PermissionMode::Plan),
            ["read", "grep", "find", "ls"]
        );
    }

    #[test]
    fn session_paths_reject_relative_and_control_characters() {
        let check = |name: &str| {
            let path = std::env::temp_dir().join(name);
            validate_session_path(path.to_str().unwrap())
        };
        assert!(check("session.jsonl").is_ok());
        assert!(validate_session_path("session.jsonl").is_err());
        assert!(check("session.txt").is_err());
        assert!(check("bad\n.jsonl").is_err());
        assert!(check(&format!("{}.jsonl", "x".repeat(1024))).is_err());
    }

    #[test]
    fn turn_args_without_acl_declares_all_builtins_in_every_mode() {
        let spec = Agent {
            program: PathBuf::from("pi"),
            args: vec!["--mode".into(), "rpc".into()],
            cwd: PathBuf::from("."),
            timeout_secs: 60,
            protocol: crate::Protocol::PiRpc,
            model: "m".into(),
            provider: "p".into(),
            env: Default::default(),
            resume: false,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        let guard = Path::new("/tmp/guard.js");
        for mode in [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Auto,
            PermissionMode::Plan,
            PermissionMode::FullAccess,
        ] {
            let options = TurnOptions {
                permission_mode: Some(mode),
                ..TurnOptions::default()
            };
            let args = turn_args(&spec, &options, None, None, guard, None);
            assert!(args.contains(&"--tools".to_owned()), "{mode:?}");
            assert!(!args.contains(&"--no-tools".to_owned()), "{mode:?}");
            let idx = args.iter().position(|a| a == "--tools").unwrap();
            assert_eq!(
                args[idx + 1],
                "read,grep,find,ls,edit,write,bash",
                "{mode:?}"
            );
        }
    }

    #[test]
    fn guard_source_enforces_policy_and_never_sets_timeout() {
        assert!(GUARD.contains("ctx.hasUI"));
        assert!(GUARD.contains("ASTER_PI_ALLOW_READ"));
        assert!(GUARD.contains("ASTER_PI_ALLOW_WRITE"));
        assert!(GUARD.contains("ASTER_PI_ALLOW_COMMANDS"));
        assert!(GUARD.contains("ASTER_PI_WORKSPACE"));
        assert!(GUARD.contains("unsupported tool"));
        assert!(GUARD.contains("mcp__aster__"));
        assert!(!GUARD.contains("timeout"));
    }

    #[test]
    fn turn_args_appends_gateway_extension_and_tool_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let spec = Agent {
            program: "/bin/true".into(),
            args: Vec::new(),
            cwd: dir.path().to_path_buf(),
            timeout_secs: 10,
            protocol: super::super::Protocol::PiRpc,
            model: String::new(),
            provider: "fixture".into(),
            env: Default::default(),
            resume: false,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        let options = TurnOptions::default();
        let guard = dir.path().join("guard.js");
        let gateway = dir.path().join("gateway.js");
        let none = Permissions::default();
        let args = turn_args(&spec, &options, Some(&none), None, &guard, Some(&gateway));
        assert!(!args.iter().any(|arg| arg == "--no-tools"));
        let position = args.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(args[position + 1], "mcp__aster__*");
        assert_eq!(args.iter().filter(|arg| *arg == "-e").count(), 2);
        assert_eq!(
            args.last().map(String::as_str),
            Some(gateway.to_string_lossy().as_ref())
        );
        let read = Permissions {
            read_files: true,
            ..Default::default()
        };
        let args = turn_args(&spec, &options, Some(&read), None, &guard, Some(&gateway));
        let position = args.iter().position(|arg| arg == "--tools").unwrap();
        assert_eq!(args[position + 1], "read,grep,find,ls,mcp__aster__*");
        let args = turn_args(&spec, &options, Some(&none), None, &guard, None);
        assert!(args.iter().any(|arg| arg == "--no-tools"));
        assert_eq!(args.iter().filter(|arg| *arg == "-e").count(), 1);
    }

    #[test]
    fn guard_extension_runs_under_node_when_available() {
        if std::process::Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let guard = dir.path().join("guard.mjs");
        std::fs::write(&guard, GUARD).unwrap();
        let script = dir.path().join("test.mjs");
        std::fs::write(
            &script,
            r#"
import { pathToFileURL } from "node:url";
const guard = pathToFileURL(process.argv[2]);
let version = 0;
async function load(env) {
  for (const key of Object.keys(process.env)) {
    if (key.startsWith("ASTER_PI_")) delete process.env[key];
  }
  Object.assign(process.env, env);
  let handler;
  const mod = await import(`${guard}?v=${version++}`);
  mod.default({ on(name, fn) { if (name === "tool_call") handler = fn; } });
  if (!handler) throw new Error("tool_call handler missing");
  return handler;
}
const workspace = process.argv[3];
const calls = [];
const ctx = (hasUI, ok) => ({
  hasUI,
  ui: { async confirm(title, message) { calls.push({ title, message }); return ok; } },
});
let h = await load({ ASTER_PI_WORKSPACE: workspace, ASTER_PI_ALLOW_READ: "1", ASTER_PI_ALLOW_WRITE: "0", ASTER_PI_ALLOW_COMMANDS: "0" });
if ((await h({ toolName: "mcp__aster__artifact_list", input: {} }, ctx(false, false))) !== undefined) throw new Error("gateway tool blocked");
if (await h({ toolName: "read", input: { path: "a.txt" } }, ctx(true, true)) !== undefined) throw new Error("read inside blocked");
if (!(await h({ toolName: "read", input: { path: "../escape" } }, ctx(true, true)))?.block) throw new Error("read escape allowed");
if (!(await h({ toolName: "read", input: { path: "/etc/passwd" } }, ctx(true, true)))?.block) throw new Error("read absolute allowed");
if (!(await h({ toolName: "read", input: { path: "~/.ssh/id_rsa" } }, ctx(true, true)))?.block) throw new Error("read tilde allowed");
if (!(await h({ toolName: "read", input: { path: "a.txt" } }, ctx(false, true)))?.block) throw new Error("no UI allowed");
if (!(await h({ toolName: "edit", input: { path: "a.txt", edits: [] } }, ctx(true, true)))?.block) throw new Error("write allowed without flag");
if (!(await h({ toolName: "bash", input: { command: "printf ok" } }, ctx(true, true)))?.block) throw new Error("command allowed without flag");
if (!(await h({ toolName: "mystery", input: {} }, ctx(true, true)))?.block) throw new Error("unknown tool allowed");

h = await load({ ASTER_PI_WORKSPACE: workspace, ASTER_PI_ALLOW_READ: "1", ASTER_PI_ALLOW_WRITE: "1", ASTER_PI_ALLOW_COMMANDS: "1" });
if ((await h({ toolName: "edit", input: { path: "a.txt", edits: [{ oldText: "a", newText: "b" }] } }, ctx(true, true))) !== undefined) throw new Error("edit denied");
if (!(await h({ toolName: "write", input: { path: "a.txt", content: "x" } }, ctx(true, false)))?.block) throw new Error("rejected write allowed");
if ((await h({ toolName: "bash", input: { command: "printf ok" } }, ctx(true, true))) !== undefined) throw new Error("bash denied");
if (!(await h({ toolName: "bash", input: { command: "printf ok" } }, ctx(true, false)))?.block) throw new Error("rejected bash allowed");
if (!(await h({ toolName: "edit", input: { path: "/etc/x", edits: [] } }, ctx(true, true)))?.block) throw new Error("outside edit allowed");
if (calls.length !== 4) throw new Error(`unexpected confirm count ${calls.length}`);
if (calls.some(c => !c.title.includes("Aster 审批"))) throw new Error("missing approval title");

const fullAccessEnv = { ASTER_PI_WORKSPACE: workspace, ASTER_PI_ALLOW_READ: "1", ASTER_PI_ALLOW_WRITE: "1", ASTER_PI_ALLOW_COMMANDS: "1" };
const runInMode = async (mode, env = fullAccessEnv) => {
  calls.length = 0;
  return load({ ...env, ASTER_PI_PERMISSION_MODE: mode });
};
const editCall = { toolName: "edit", input: { path: "src/a.txt", edits: [{ oldText: "a", newText: "b" }] } };

h = await runInMode("default");
if (await h(editCall, ctx(true, true)) !== undefined) throw new Error("default edit denied after approval");
if (calls.length !== 1) throw new Error("default edit must confirm");

h = await runInMode("accept-edits");
if (await h(editCall, ctx(true, false)) !== undefined) throw new Error("accept-edits should auto-allow workspace edit");
if ((await h({ toolName: "edit", input: { path: ".env", content: "x" } }, ctx(true, false)))?.block !== true) throw new Error("accept-edits auto-allowed sensitive .env");
if ((await h({ toolName: "bash", input: { command: "pwd" } }, ctx(true, false)))?.block !== true) throw new Error("accept-edits auto-allowed bash");
if (calls.length !== 2) throw new Error("accept-edits confirm count mismatch");

h = await runInMode("auto");
if (await h(editCall, ctx(true, false)) !== undefined) throw new Error("auto should auto-allow workspace edit");
if (await h({ toolName: "bash", input: { command: "git status --short" } }, ctx(true, false)) !== undefined) throw new Error("auto should allow safe read-only git");
if ((await h({ toolName: "bash", input: { command: "git status && rm -rf src" } }, ctx(true, false)))?.block !== true) throw new Error("auto allowed chained destructive command");
if ((await h({ toolName: "bash", input: { command: "ls ../outside" } }, ctx(true, false)))?.block !== true) throw new Error("auto allowed outside ls without confirm");
if (calls.length !== 2) throw new Error("auto unsafe commands must confirm");

h = await runInMode("plan");
if (await h({ toolName: "read", input: { path: "src/a.txt" } }, ctx(true, false)) !== undefined) throw new Error("plan blocked read");
for (const call of [editCall, { toolName: "bash", input: { command: "pwd" } }, { toolName: "mystery", input: {} }]) {
  const denied = await h(call, ctx(true, true));
  if (!denied?.block || !denied.reason.includes("read-only")) throw new Error("plan failed closed");
}
if (calls.length !== 0) throw new Error("plan must not prompt");

h = await runInMode("full-access");
if (await h(editCall, ctx(true, false)) !== undefined) throw new Error("full-access prompted for edit");
if (await h({ toolName: "bash", input: { command: "rm -rf build" } }, ctx(true, false)) !== undefined) throw new Error("full-access prompted for command");
if (!(await h({ toolName: "read", input: { path: "/etc/passwd" } }, ctx(true, false)))?.block) throw new Error("full-access escaped workspace boundary");
if (calls.length !== 0) throw new Error("full-access must not prompt");

h = await runInMode("full-access", { ...fullAccessEnv, ASTER_PI_ALLOW_WRITE: "0", ASTER_PI_ALLOW_COMMANDS: "0" });
if (!(await h(editCall, ctx(true, false)))?.block) throw new Error("full-access bypassed host write ACL");
if (!(await h({ toolName: "bash", input: { command: "pwd" } }, ctx(true, false)))?.block) throw new Error("full-access bypassed host command ACL");

// Kettu-aligned runtime gate (no [access] ACL ceiling).
const kettuEnv = { ASTER_PI_ACL_ENFORCED: "0", ASTER_PI_WORKSPACE: workspace, ASTER_PI_ALLOW_READ: "0", ASTER_PI_ALLOW_WRITE: "0", ASTER_PI_ALLOW_COMMANDS: "0" };
const runKettu = async (mode) => {
  calls.length = 0;
  return load({ ...kettuEnv, ASTER_PI_PERMISSION_MODE: mode });
};

h = await runKettu("full-access");
if (await h({ toolName: "read", input: { path: "/etc/passwd" } }, ctx(true, false)) !== undefined) throw new Error("Kettu full-access blocked outside read");
if (await h({ toolName: "bash", input: { command: "rm -rf build" } }, ctx(true, false)) !== undefined) throw new Error("Kettu full-access blocked bash");
if (await h({ toolName: "mystery_tool", input: { a: 1 } }, ctx(true, false)) !== undefined) throw new Error("Kettu full-access blocked unknown tool");
if (calls.length !== 0) throw new Error("Kettu full-access prompted");

h = await runKettu("default");
if (await h({ toolName: "read", input: { path: "src/a.txt" } }, ctx(true, false)) !== undefined) throw new Error("Kettu default blocked workspace read");
if (!(await h({ toolName: "read", input: { path: "../outside.txt" } }, ctx(true, false)))?.block) throw new Error("Kettu default allowed rejected outside read");
if (!(await h({ toolName: "edit", input: { path: "src/a.txt", edits: [] } }, ctx(true, false)))?.block) throw new Error("Kettu default allowed rejected edit");
if (await h({ toolName: "edit", input: { path: "src/a.txt", edits: [] } }, ctx(true, true)) !== undefined) throw new Error("Kettu default blocked approved edit");
if (await h({ toolName: "bash", input: { command: "cargo test" } }, ctx(true, true)) !== undefined) throw new Error("Kettu default blocked approved bash");
if (calls.length !== 4) throw new Error(`Kettu default confirm count ${calls.length}`);

h = await runKettu("accept-edits");
if (await h(editCall, ctx(true, false)) !== undefined) throw new Error("Kettu accept-edits blocked workspace edit");
if (!(await h({ toolName: "edit", input: { path: ".env", content: "x" } }, ctx(true, false)))?.block) throw new Error("Kettu accept-edits allowed rejected .env");
if (await h({ toolName: "bash", input: { command: "git status" } }, ctx(true, true)) !== undefined) throw new Error("Kettu accept-edits blocked approved bash");
if (calls.length !== 2) throw new Error("Kettu accept-edits confirm count mismatch");

h = await runKettu("auto");
if (await h({ toolName: "read", input: { path: "../outside.txt" } }, ctx(true, false)) !== undefined) throw new Error("Kettu auto blocked non-sensitive outside read");
if (await h({ toolName: "bash", input: { command: "git status --short" } }, ctx(true, false)) !== undefined) throw new Error("Kettu auto blocked safe git status");
if (await h({ toolName: "bash", input: { command: "cargo test" } }, ctx(true, true)) !== undefined) throw new Error("Kettu auto blocked approved cargo test");
if (await h({ toolName: "mystery_tool", input: { a: 1 } }, ctx(true, true)) !== undefined) throw new Error("Kettu auto hard-blocked unknown tool instead of asking");
if (calls.length !== 2) throw new Error("Kettu auto confirm count mismatch");

h = await runKettu("plan");
if (await h({ toolName: "read", input: { path: "src/a.txt" } }, ctx(true, false)) !== undefined) throw new Error("Kettu plan blocked read");
for (const call of [editCall, { toolName: "bash", input: { command: "pwd" } }]) {
  const denied = await h(call, ctx(true, true));
  if (!denied?.block || !denied.reason.includes("read-only")) throw new Error("Kettu plan failed closed");
}
if (await h({ toolName: "read", input: { path: ".env" } }, ctx(true, true)) !== undefined) throw new Error("Kettu plan blocked approved sensitive read");
if (calls.length !== 1) throw new Error("Kettu plan sensitive read must confirm");

console.log("ok");
"#,
        )
        .unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let output = std::process::Command::new("node")
            .arg(&script)
            .arg(&guard)
            .arg(&workspace)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "node guard test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }

    #[tokio::test]
    async fn packets_persist_thinking_and_tool_details_across_reopen() -> Result<()> {
        use aster_protocol::{Call, ProgressItem, Reply};

        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("store.db");
        let store = Store::open(&db_path)?;
        let session = match store
            .call(Call::Create {
                title: "pi timeline".into(),
                agent: "pi".into(),
                project: None,
            })
            .await?
        {
            Reply::Session(session) => session,
            _ => bail!("expected session reply"),
        };
        store
            .call(Call::Submit {
                session: session.id.clone(),
                id: "00000000-0000-4000-8000-000000000001".into(),
                prompt: "run tests".into(),
            })
            .await?;
        let (_, task, _) = store.claim().await?.context("queued task claimed")?;

        // handle_packet consumes packet values directly and never writes to the
        // child; reuse this test binary so the test needs no python3 executable.
        let mut child = tokio::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "pi_rpc::tests::unused_idle_pipe_helper"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .context("spawn idle child for stdin/stdout pipes")?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut client = Client::new(stdin, stdout);

        let packets = [
            json!({"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"先分析"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0,"content":"先分析再验证"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"我先运行测试"}}),
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"toolUse","content":[
                {"type":"thinking","thinking":"先分析再验证"},
                {"type":"text","text":"我先运行测试"},
                {"type":"toolCall","id":"c1"}
            ]}}),
            json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"cargo test"}}),
            json!({"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","args":{"command":"cargo test"},"partialResult":{"content":[{"type":"text","text":"partial"}]}}),
            json!({"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","isError":false,"result":{"content":[{"type":"text","text":"ok 12 passed"}]}}),
            json!({"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"正式回复"}}),
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[
                {"type":"text","text":"正式回复"}
            ]}}),
        ];
        for packet in &packets {
            client.handle_packet(&store, &task, packet).await?;
        }
        child.kill().await.ok();
        drop(client);

        // Simulate completion and reopen the database to verify persistence.
        store.complete(task.id.clone(), None).await?;
        drop(store);
        let reopened = Store::open(&db_path)?;
        let items = match reopened
            .call(Call::History {
                session: session.id.clone(),
            })
            .await?
        {
            Reply::History(items) => items,
            _ => bail!("expected history"),
        };
        let item = &items[0];
        assert_eq!(item.output, "正式回复");
        assert_eq!(item.progress.items.len(), 3);
        assert!(matches!(
            &item.progress.items[0],
            ProgressItem::Thinking { text, .. } if text == "先分析再验证"
        ));
        assert!(matches!(
            &item.progress.items[1],
            ProgressItem::Text { text, .. } if text == "我先运行测试"
        ));
        match &item.progress.items[2] {
            ProgressItem::Tool {
                kind,
                name,
                input,
                output,
                state,
                elapsed_ms,
                ..
            } => {
                assert_eq!(kind, "exec");
                assert_eq!(name.as_deref(), Some("bash"));
                assert!(input.as_deref().unwrap_or("").contains("cargo test"));
                assert_eq!(output.as_deref(), Some("ok 12 passed"));
                assert_eq!(*state, aster_protocol::ActivityState::Completed);
                assert!(elapsed_ms.is_some());
            }
            other => panic!("expected tool item, got {other:?}"),
        }
        Ok(())
    }
}
