use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::{AcpDecision, ContextUsage, Reply, SteeringOutcome, Task, WorkspaceAction};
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
    questions: std::collections::BTreeSet<String>,
    context: Option<ContextUsage>,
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
                Some("elicitation/create") if method == "session/prompt" => {
                    let id = &frame["id"];
                    if !id.is_string() && !id.is_i64() {
                        continue;
                    }
                    let params = &frame["params"];
                    let reply = if self.agent_session.is_some()
                        && params["sessionId"].as_str() == self.agent_session.as_deref()
                        && self.questions.len() < 64
                        && self.questions.insert(id.to_string())
                    {
                        super::questions::acp(self.db, self.task, params).await
                    } else {
                        json!({"action":"decline"})
                    };
                    self.send(json!({"jsonrpc":"2.0","id":id,"result":reply}))
                        .await?;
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
        let Some(id) = frame
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
        else {
            // A notification is never authority to start a write.
            return Ok(());
        };
        let reply = match self.file_result(&frame["params"], write).await {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":error.to_string()}})
            }
        };
        self.send(reply).await
    }

    async fn file_result(&self, params: &Value, write: bool) -> Result<Value> {
        ensure!(
            self.agent_session.is_some()
                && params["sessionId"].as_str() == self.agent_session.as_deref(),
            "ACP file session mismatch"
        );
        let path = Path::new(params["path"].as_str().context("missing ACP file path")?);
        // ACP v1 uses absolute paths. Accept existing project-relative peers
        // without relaxing component checks in the execution layer.
        let relative = if path.is_absolute() {
            path.strip_prefix(self.cwd)
                .context("ACP path outside workspace")?
        } else {
            path
        };
        let path = relative
            .to_str()
            .context("invalid file path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let session = self.task.session.clone();
        if write {
            let content = params["content"]
                .as_str()
                .context("missing ACP file content")?;
            self.execution
                .agent_write_text(session, self.task.id.clone(), path, content.into())
                .await?;
            return Ok(json!({}));
        }
        let line = params
            .get("line")
            .map_or(Some(1), Value::as_u64)
            .context("invalid start line")?;
        ensure!(line >= 1, "ACP line numbers are one-based");
        let limit = params
            .get("limit")
            .map_or(Some(u64::MAX), Value::as_u64)
            .context("invalid line count")?;
        let Reply::Text(content) = self
            .execution
            .call(session, WorkspaceAction::Read { path })
            .await?
        else {
            bail!("invalid file read response");
        };
        let text: String = content
            .split_inclusive('\n')
            .skip(usize::try_from(line - 1).unwrap_or(usize::MAX))
            .take(usize::try_from(limit).unwrap_or(usize::MAX))
            .collect();
        Ok(json!({"content":text}))
    }
    async fn update(&mut self, update: &Value) -> Result<()> {
        let kind = match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = update["content"]["text"].as_str() {
                    self.db
                        .event(self.task, "MessageDelta", text.to_owned())
                        .await?;
                }
                return Ok(());
            }
            Some("agent_thought_chunk") => {
                if let Some(text) = update["content"]["text"].as_str().filter(|s| !s.is_empty()) {
                    self.db
                        .event(
                            self.task,
                            "ThinkingDelta",
                            serde_json::json!({"delta": text}).to_string(),
                        )
                        .await?;
                }
                return Ok(());
            }
            Some("usage_update") => {
                if let Some(context) = parse_usage_update(update) {
                    self.context = Some(context);
                }
                return Ok(());
            }
            Some("tool_call") => "ToolCallStarted",
            Some("tool_call_update")
                if matches!(update["status"].as_str(), Some("completed" | "failed")) =>
            {
                "ToolCallCompleted"
            }
            Some("tool_call_update") if update["status"].is_string() => "ToolCallUpdated",
            Some("plan") => "PlanUpdated",
            _ => return Ok(()),
        };
        self.db.event(self.task, kind, update.to_string()).await
    }
    async fn permission(&mut self, frame: &Value) -> Result<()> {
        // A notification must not open a gate. Only a request in the current
        // session may receive a decision.
        let id = &frame["id"];
        if !id.is_string() && !id.is_i64() {
            return Ok(());
        }
        let params = &frame["params"];
        ensure!(
            self.agent_session.is_some()
                && params["sessionId"].as_str() == self.agent_session.as_deref(),
            "ACP permission session mismatch"
        );
        let decision = self.db.approve_acp(self.task, params).await?;
        let answer = match decision {
            AcpDecision::Select { option_id, .. }
                if !self.db.cancelled(self.task.id.clone()).await? =>
            {
                json!({"outcome":"selected","optionId":option_id})
            }
            _ => json!({"outcome":"cancelled"}),
        };
        self.send(json!({"jsonrpc":"2.0","id":id,"result":{"outcome":answer}}))
            .await
    }
}

struct TitleIo {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    received: usize,
}

impl TitleIo {
    async fn send(&mut self, frame: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&frame)?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn request(
        &mut self,
        session: Option<&str>,
        text_out: &mut String,
        id: u32,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        loop {
            let mut line = Vec::new();
            let n = (&mut self.output)
                .take(1024 * 1024)
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(
                n > 0 && line.last() == Some(&b'\n'),
                "ACP title stream closed"
            );
            self.received += line.len();
            ensure!(
                self.received <= 16 * 1024 * 1024,
                "ACP title stream too large"
            );
            let frame: Value = serde_json::from_slice(&line)?;
            ensure!(frame["jsonrpc"] == "2.0", "invalid ACP envelope");
            match frame["method"].as_str() {
                Some("session/update") => {
                    if session.is_some()
                        && frame["params"]["sessionId"].as_str() == session
                        && frame["params"]["update"]["sessionUpdate"].as_str()
                            == Some("agent_message_chunk")
                        && let Some(text) = frame["params"]["update"]["content"]["text"].as_str()
                    {
                        text_out.push_str(text);
                    }
                }
                Some("session/request_permission") => {
                    if frame["id"].is_string() || frame["id"].is_number() {
                        self.send(json!({"jsonrpc":"2.0","id":frame["id"],"result":{"outcome":{"outcome":"cancelled"}}}))
                            .await?;
                    }
                }
                Some("elicitation/create") => {
                    if frame["id"].is_string() || frame["id"].is_number() {
                        self.send(
                            json!({"jsonrpc":"2.0","id":frame["id"],"result":{"action":"decline"}}),
                        )
                        .await?;
                    }
                }
                Some(_) if frame.get("id").is_some() => {
                    self.send(json!({"jsonrpc":"2.0","id":frame["id"],"error":{"code":-32601,"message":"Unsupported client method"}}))
                        .await?;
                }
                Some(_) => {}
                None if frame["id"].as_u64() == Some(u64::from(id)) => {
                    ensure!(
                        frame.get("error").is_none_or(Value::is_null),
                        "ACP title request failed: {method}"
                    );
                    return frame
                        .get("result")
                        .cloned()
                        .context("missing ACP title result");
                }
                None => {}
            }
        }
    }
}

/// One fresh ACP session in an empty directory for a session title.
pub(crate) async fn title(spec: &super::Agent, cwd: &Path, prompt: &str) -> Result<String> {
    let mut cmd = crate::title::command(spec, cwd, spec.args.clone());
    let (child, input, output) = crate::title::spawn_io(&mut cmd)?;
    let run = async move {
        let mut io = TitleIo {
            input,
            output: BufReader::new(output),
            received: 0,
        };
        let mut unused = String::new();
        let init = io
            .request(
                None,
                &mut unused,
                1,
                "initialize",
                json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false}}}),
            )
            .await?;
        ensure!(init["protocolVersion"] == json!(1), "unsupported ACP version");
        let session = io
            .request(
                None,
                &mut unused,
                2,
                "session/new",
                json!({"cwd":cwd.to_string_lossy(),"mcpServers":[]}),
            )
            .await?;
        let sid = session["sessionId"]
            .as_str()
            .context("missing ACP title session id")?
            .to_owned();
        let mut reply = String::new();
        let result = io
            .request(
                Some(&sid),
                &mut reply,
                3,
                "session/prompt",
                json!({"sessionId":sid,"prompt":[{"type":"text","text":prompt}]}),
            )
            .await?;
        ensure!(
            result["stopReason"] == "end_turn",
            "ACP title turn incomplete"
        );
        Ok::<String, anyhow::Error>(reply)
    }
    .await;
    child.stop().await;
    let reply = run?;
    ensure!(!reply.trim().is_empty(), "ACP agent returned no title text");
    Ok(reply)
}

#[allow(clippy::too_many_arguments)]
pub async fn prompt(
    db: &Store,
    execution: &Execution,
    task: &Task,
    input: ChildStdin,
    stdout: ChildStdout,
    spec: &super::Agent,
    (turn, text): (&super::prompt::Input, &str),
    gateway: Option<(&str, &str)>,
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
        questions: Default::default(),
        context: None,
    };
    let workspace = db.workspace(task.session.clone()).await?;
    let (read, write) = execution.file_access(&workspace.agent);
    let init = conn
        .request(
            1,
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{"elicitation":{"form":{}},"fs":{"readTextFile":read,"writeTextFile":write}}}),
        )
        .await?;
    ensure!(init["protocolVersion"] == 1, "unsupported ACP version");
    ensure!(
        turn.images.is_empty() || init["agentCapabilities"]["promptCapabilities"]["image"] == true,
        "this ACP agent does not accept images"
    );
    conn.steering_supported = init["_meta"]["steering"]["supported"] == true;
    let mcp_servers = match gateway {
        Some((url, token)) if init["agentCapabilities"]["mcpCapabilities"]["http"] == true => {
            json!([{
                "type": "http",
                "name": "aster",
                "url": url,
                "headers": [{"name": "Authorization", "value": format!("Bearer {token}")}]
            }])
        }
        Some(_) => {
            db.event(
                task,
                "AgentNotice",
                "ACP agent does not support HTTP MCP; Aster tools unavailable".into(),
            )
            .await?;
            json!([])
        }
        None => json!([]),
    };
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
            json!({"sessionId":id,"cwd":cwd,"mcpServers":mcp_servers}),
        )
        .await?;
        (id, turn.text.as_str())
    } else {
        let session = conn
            .request(
                2,
                "session/new",
                json!({"cwd":cwd,"mcpServers":mcp_servers}),
            )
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
    if let Some(mut context) = conn.context.take() {
        context.provider = spec.provider.clone();
        context.model = spec.model.clone();
        db.event(task, "ContextUpdated", serde_json::to_string(&context)?)
            .await?;
    }
    Ok(())
}

fn parse_usage_update(update: &Value) -> Option<ContextUsage> {
    let limit = update["size"].as_i64().filter(|limit| *limit > 0)?;
    let used = update["used"].as_i64().filter(|used| *used >= 0);
    Some(ContextUsage {
        limit,
        used,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{AcpDecision, AcpPermissionOption};
    use serde_json::{Value, json};

    #[test]
    fn usage_update_requires_a_positive_size_and_never_invents_zero_used() {
        assert_eq!(
            parse_usage_update(&json!({
                "sessionUpdate":"usage_update",
                "size":128000,
                "used":26000,
                "cost":{"amount":0.5}
            })),
            Some(ContextUsage {
                limit: 128_000,
                used: Some(26_000),
                ..Default::default()
            })
        );
        assert_eq!(
            parse_usage_update(&json!({"size":128000})),
            Some(ContextUsage {
                limit: 128_000,
                used: None,
                ..Default::default()
            })
        );
        assert_eq!(
            parse_usage_update(&json!({"size":128000,"used":-1})),
            Some(ContextUsage {
                limit: 128_000,
                used: None,
                ..Default::default()
            })
        );
        assert_eq!(parse_usage_update(&json!({"used":10})), None);
        assert_eq!(parse_usage_update(&json!({"size":0,"used":10})), None);
        assert_eq!(parse_usage_update(&json!({"size":-5,"used":10})), None);
        assert_eq!(parse_usage_update(&json!({"size":"128000"})), None);
    }

    fn permission_option(options: &[Value], allow: bool) -> Option<&str> {
        match AcpDecision::once(&AcpPermissionOption::parse(options), allow) {
            AcpDecision::Select { option_id, .. } => options
                .iter()
                .find_map(|option| option["optionId"].as_str().filter(|id| *id == option_id)),
            AcpDecision::Cancel => None,
        }
    }

    fn option(kind: &str, id: &str) -> Value {
        json!({"kind": kind, "optionId": id})
    }

    #[test]
    fn normal_once_options_resolve_both_decisions() {
        let options = vec![option("allow_once", "yes"), option("reject_once", "no")];
        assert_eq!(permission_option(&options, true), Some("yes"));
        assert_eq!(permission_option(&options, false), Some("no"));
    }

    #[test]
    fn option_order_never_escalates_once_to_always() {
        let options = vec![
            option("allow_always", "always"),
            option("reject_always", "reject-all"),
            option("allow_once", "yes"),
            option("reject_once", "no"),
        ];
        assert_eq!(permission_option(&options, true), Some("yes"));
        assert_eq!(permission_option(&options, false), Some("no"));

        let reversed = vec![
            option("reject_once", "no"),
            option("allow_once", "yes"),
            option("allow_always", "always"),
        ];
        assert_eq!(permission_option(&reversed, true), Some("yes"));
        assert_eq!(permission_option(&reversed, false), Some("no"));
    }

    #[test]
    fn only_always_options_are_not_selected_by_boolean_decision() {
        let only_always = vec![
            option("allow_always", "always"),
            option("reject_always", "never"),
        ];
        assert_eq!(permission_option(&only_always, true), None);
        assert_eq!(permission_option(&only_always, false), None);

        let mixed = vec![
            option("allow_always", "always"),
            option("reject_once", "no"),
        ];
        assert_eq!(permission_option(&mixed, true), None);
        assert_eq!(permission_option(&mixed, false), Some("no"));
    }

    #[test]
    fn missing_or_empty_option_id_is_not_selected() {
        let missing_id = vec![
            json!({"kind": "allow_once"}),
            json!({"kind": "allow_once", "optionId": null}),
            option("allow_once", ""),
            json!({"kind": "reject_once", "optionId": 7}),
        ];
        assert_eq!(permission_option(&missing_id, true), None);
        assert_eq!(permission_option(&missing_id, false), None);

        let later_valid = vec![
            json!({"kind": "allow_once"}),
            option("allow_once", "second"),
        ];
        assert_eq!(permission_option(&later_valid, true), Some("second"));
        assert_eq!(permission_option(&[], true), None);
        assert_eq!(permission_option(&[], false), None);
    }
}
