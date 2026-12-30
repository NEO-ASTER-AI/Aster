use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::{Reply, SteeringOutcome, Task, WorkspaceAction};
use aster_storage::Store;
use serde_json::{Value, json};
use std::path::Path;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

struct Connection<'a> {
    db: &'a Store,
    task: &'a Task,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    received: usize,
    execution: &'a Execution,
    cwd: &'a Path,
    agent_session: Option<String>,
    steering_supported: bool,
}

impl Connection<'_> {
    async fn send(&mut self, frame: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&frame)?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        Ok(())
    }
    async fn steer(&mut self) -> Result<Option<String>> {
        let Some(message) = self.db.take_steering(self.task).await? else {
            return Ok(None);
        };
        let params = json!({
            "sessionId":self.agent_session.as_deref().context("missing session")?,
            "prompt":[{"type":"text","text":message.text}],
            "_meta":{"steering":{"idleBehavior":"promptRequired"}}
        });
        self.send(
            json!({"jsonrpc":"2.0","id":message.id,"method":"_session/steering","params":params}),
        )
        .await?;
        Ok(Some(message.id))
    }

    async fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        let mut steering = if method == "session/prompt" && self.steering_supported {
            Some(self.db.open_steering(self.task).await?)
        } else {
            None
        };
        let mut in_flight: Option<String> = None;
        loop {
            let mut line = Vec::new();
            // read_until is cancellation-safe if the partly filled buffer is
            // retained. Keep the *remaining* line budget across every wake.
            loop {
                let mut reader = (&mut self.output).take((1024 * 1024 - line.len()) as u64);
                tokio::select! {
                    result = reader.read_until(b'\n', &mut line) => {
                        result?;
                        break;
                    }
                    result = async { steering.as_mut().expect("guarded receiver").changed().await },
                    if steering.is_some() && in_flight.is_none() => {
                        result?;
                        in_flight = self.steer().await?;
                    }
                }
            }
            self.received += line.len();
            ensure!(
                line.last() == Some(&b'\n') && self.received <= 16 * 1024 * 1024,
                "ACP stream closed or exceeded limit"
            );
            let frame: Value = serde_json::from_slice(&line)?;
            ensure!(frame["jsonrpc"] == "2.0", "invalid ACP envelope");
            if let Some(current) = &in_flight
                && frame.get("method").is_none()
                && frame["id"].as_str() == Some(current.as_str())
            {
                let outcome = if !frame["error"].is_null() {
                    SteeringOutcome::Rejected
                } else {
                    match frame["result"]["outcome"].as_str() {
                        Some("injected") => SteeringOutcome::Injected,
                        Some("promptRequired") => SteeringOutcome::PromptRequired,
                        _ => SteeringOutcome::Unknown,
                    }
                };
                self.db
                    .acknowledge_steering(self.task, current.clone(), outcome)
                    .await?;
                in_flight = None;
                // Watch notifications can coalesce. Recheck the persisted
                // queue after each acknowledgement before waiting again.
                if let Some(signal) = &mut steering {
                    signal.mark_changed();
                }
                continue;
            }
            match frame["method"].as_str() {
                Some("session/update") => {
                    ensure!(
                        self.agent_session.is_some()
                            && frame["params"]["sessionId"].as_str()
                                == self.agent_session.as_deref(),
                        "ACP update session mismatch"
                    );
                    if method != "session/load" {
                        self.update(&frame["params"]["update"]).await?;
                    }
                }
                Some("session/request_permission") => self.permission(&frame).await?,
                Some("fs/read_text_file") => self.file(&frame, false).await?,
                Some("fs/write_text_file") => self.file(&frame, true).await?,
                Some(_) if frame.get("id").is_some() => {
                    let error = json!({"code":-32601,"message":"Unsupported client method"});
                    self.send(json!({"jsonrpc":"2.0","id":frame["id"],"error":error}))
                        .await?;
                }
                Some(_) => (),
                None => {
                    ensure!(
                        frame["id"] == id && frame.get("error").is_none(),
                        "ACP request failed: {method}"
                    );
                    return frame.get("result").cloned().context("missing ACP result");
                }
            }
        }
    }
    async fn file(&mut self, frame: &Value, write: bool) -> Result<()> {
        let params = &frame["params"];
        ensure!(
            self.agent_session.is_some()
                && params["sessionId"].as_str() == self.agent_session.as_deref(),
            "ACP file session mismatch"
        );
        let path = params["path"].as_str().context("missing ACP file path")?;
        let path = Path::new(path);
        let path = if path.is_absolute() {
            path.strip_prefix(self.cwd)
                .context("ACP path outside workspace")?
        } else {
            path
        };
        let path = path.to_string_lossy().to_string();
        let expected = if write {
            let current = self
                .execution
                .agent_file(
                    self.task.session.clone(),
                    self.task.id.clone(),
                    WorkspaceAction::Read { path: path.clone() },
                )
                .await;
            match current {
                Ok(Reply::Text(text)) => text,
                Ok(_) => bail!("invalid file read response"),
                Err(error) => {
                    self.send(json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32603,"message":error.to_string()}})).await?;
                    return Ok(());
                }
            }
        } else {
            String::new()
        };
        let action = if write {
            WorkspaceAction::Write {
                path,
                content: params["content"]
                    .as_str()
                    .context("missing ACP file content")?
                    .into(),
                expected,
            }
        } else {
            WorkspaceAction::Read { path }
        };
        let result = self
            .execution
            .agent_file(self.task.session.clone(), self.task.id.clone(), action)
            .await;
        let response = match result {
            Ok(Reply::Text(content)) if !write => {
                let line = params["line"].as_u64().unwrap_or(1);
                ensure!(line >= 1, "ACP line numbers are one-based");
                let limit = params["limit"].as_u64().unwrap_or(u64::MAX);
                let content = content
                    .split_inclusive('\n')
                    .skip((line - 1) as usize)
                    .take(limit as usize)
                    .collect::<String>();
                json!({"content":content})
            }
            Ok(_) if write => json!({}),
            Ok(_) => bail!("invalid file operation response"),
            Err(error) => {
                self.send(json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32603,"message":error.to_string()}})).await?;
                return Ok(());
            }
        };
        self.send(json!({"jsonrpc":"2.0","id":frame["id"],"result":response}))
            .await
    }
    async fn update(&self, update: &Value) -> Result<()> {
        let kind = match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    self.db
                        .event(self.task, "MessageDelta", text.to_owned())
                        .await?;
                }
                return Ok(());
            }
            Some("tool_call") => "ToolCallStarted",
            Some("tool_call_update")
                if matches!(update["status"].as_str(), Some("completed" | "failed")) =>
            {
                "ToolCallCompleted"
            }
            Some("plan") => "PlanUpdated",
            _ => return Ok(()),
        };
        self.db.event(self.task, kind, update.to_string()).await
    }
    async fn permission(&mut self, frame: &Value) -> Result<()> {
        let params = &frame["params"];
        ensure!(
            self.agent_session.is_some()
                && params["sessionId"].as_str() == self.agent_session.as_deref(),
            "ACP permission session mismatch"
        );
        let options = params["options"]
            .as_array()
            .context("missing permission options")?;
        let allow = self.db.approve(self.task, params.to_string()).await?;
        let kind = if allow { "allow_once" } else { "reject_once" };
        let answer = match options
            .iter()
            .find(|o| o["kind"] == kind)
            .and_then(|o| o["optionId"].as_str())
        {
            Some(id) => json!({"outcome":"selected","optionId":id}),
            None => json!({"outcome":"cancelled"}),
        };
        self.send(json!({"jsonrpc":"2.0","id":frame["id"],"result":{"outcome":answer}}))
            .await
    }
}

pub async fn prompt(
    db: &Store,
    execution: &Execution,
    task: &Task,
    input: ChildStdin,
    stdout: ChildStdout,
    spec: &super::Agent,
    (turn, text): (&super::prompt::Input, &str),
) -> Result<()> {
    let cwd = &spec.cwd;
    let mut conn = Connection {
        db,
        task,
        input,
        output: BufReader::new(stdout),
        received: 0,
        execution,
        cwd,
        agent_session: None,
        steering_supported: false,
    };
    let init = conn
        .request(
            1,
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true}}}),
        )
        .await?;
    ensure!(init["protocolVersion"] == 1, "unsupported ACP version");
    ensure!(
        turn.images.is_empty() || init["agentCapabilities"]["promptCapabilities"]["image"] == true,
        "this ACP agent does not accept images"
    );
    conn.steering_supported = init["_meta"]["steering"]["supported"] == true;
    let resume = spec.resume && init["agentCapabilities"]["loadSession"] == true;
    let prior = if resume {
        db.native_session(task.session.clone(), spec.key()).await?
    } else {
        None
    };
    let (id, text) = if let Some(id) = prior {
        conn.agent_session = Some(id.clone());
        conn.request(
            2,
            "session/load",
            json!({"sessionId":id,"cwd":cwd,"mcpServers":[]}),
        )
        .await?;
        (id, turn.text.as_str())
    } else {
        let session = conn
            .request(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}))
            .await?;
        let id = session["sessionId"]
            .as_str()
            .context("missing ACP session id")?
            .to_owned();
        conn.agent_session = Some(id.clone());
        (id, text)
    };
    let blocks = turn.acp_prompt(text);
    let result = conn
        .request(3, "session/prompt", json!({"sessionId":id,"prompt":blocks}))
        .await?;
    ensure!(
        result["stopReason"] == "end_turn",
        "ACP turn incomplete: {}",
        result["stopReason"]
    );
    if resume {
        db.remember_session(task, spec.key(), id).await?;
    }
    if let (Some(input), Some(output)) = (
        result["usage"]["inputTokens"].as_i64(),
        result["usage"]["outputTokens"].as_i64(),
    ) {
        db.record_usage(
            task,
            aster_protocol::Usage {
                provider: spec.provider.clone(),
                model: spec.model.clone(),
                turns: 1,
                input,
                output,
                cached: result["usage"]["cachedReadTokens"]
                    .as_i64()
                    .unwrap_or_default(),
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}
