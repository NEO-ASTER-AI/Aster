//! Codex app-server v2. Each Aster task owns one stdio connection and one
//! active vendor turn. Only a successfully completed thread may be resumed.
mod approval;
mod output;
mod wire;

use super::{Agent, prompt::Input};
use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::{RateLimitWindow, SteeringOutcome, Task, TurnModel, TurnOptions};
use aster_storage::Store;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path, process::Stdio, time::Duration};
use tokio::{
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};

pub(super) struct Client {
    wire: wire::Transport,
    thread: String,
    turn: Option<String>,
    early: VecDeque<Value>,
}

pub(super) struct TurnStart<'a> {
    pub spec: &'a Agent,
    pub input: &'a Input,
    pub prompt: &'a str,
    pub options: &'a TurnOptions,
}

fn identifier(value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .context("invalid Codex identifier")
}

fn text_input(text: &str) -> Value {
    json!({"type":"text","text":text,"text_elements":[]})
}

fn turn_params(thread: &str, input: Vec<Value>, spec: &Agent, options: &TurnOptions) -> Value {
    let mut params = json!({"threadId":thread,"input":input});
    let model = options.model.as_deref().unwrap_or(&spec.model);
    if !model.is_empty() {
        params["model"] = json!(model);
    }
    if let Some(effort) = options
        .reasoning_effort
        .as_deref()
        .or(spec.default_reasoning_effort.as_deref())
    {
        params["effort"] = json!(effort);
    }
    params
}

async fn app_request(spec: &Agent, method: &str, params: Value) -> Result<Value> {
    async fn run(spec: &Agent, method: &str, params: Value) -> Result<Value> {
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .envs(&spec.env)
            .env_remove("ASTER_TOKEN")
            .env_remove("ASTER_RELAY_TOKEN")
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let input = child.stdin.take().context("Codex has no stdin")?;
        let output = child.stdout.take().context("Codex has no stdout")?;
        let mut transport = wire::Transport::new(input, output);
        transport
            .send(json!({"id":1,"method":"initialize","params":{
                "clientInfo":{"name":"aster","title":"Aster","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":false}
            }}))
            .await?;
        loop {
            let packet = transport.receive().await?;
            if packet.get("id") == Some(&json!(1)) {
                ensure!(
                    packet["error"].is_null() && packet["result"]["userAgent"].is_string(),
                    "Codex app-server initialize failed"
                );
                break;
            }
        }
        transport
            .send(json!({"method":"initialized","params":{}}))
            .await?;
        transport
            .send(json!({"id":2,"method":method,"params":params}))
            .await?;
        loop {
            let packet = transport.receive().await?;
            if packet.get("id") == Some(&json!(2)) {
                ensure!(packet["error"].is_null(), "Codex {method} failed");
                return Ok(packet["result"].clone());
            }
        }
    }

    timeout(Duration::from_secs(8), run(spec, method, params))
        .await
        .context("Codex app-server request timed out")?
}

pub async fn model_choices(spec: &Agent) -> Result<Vec<TurnModel>> {
    let mut result = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..8 {
        let params = json!({"includeHidden":false,"limit":100,"cursor":cursor});
        let response = app_request(spec, "model/list", params).await?;
        let items = response["data"]
            .as_array()
            .context("invalid model/list response")?;
        ensure!(
            result.len() + items.len() <= 500,
            "model catalog limit exceeded"
        );
        for item in items {
            let model = item["model"].as_str().unwrap_or_default();
            if model.is_empty() {
                continue;
            }
            let efforts = item["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|effort| effort["reasoningEffort"].as_str())
                .map(str::to_owned)
                .collect();
            result.push(TurnModel {
                model: model.to_owned(),
                display_name: item["displayName"].as_str().unwrap_or(model).to_owned(),
                is_default: item["isDefault"].as_bool().unwrap_or(false),
                default_reasoning_effort: item["defaultReasoningEffort"]
                    .as_str()
                    .map(str::to_owned),
                reasoning_efforts: efforts,
            });
        }
        cursor = response["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(result)
}

fn rate_window(value: &Value) -> Option<RateLimitWindow> {
    let used_percent = u32::try_from(value["usedPercent"].as_u64()?).ok()?;
    Some(RateLimitWindow {
        window_duration_mins: value["windowDurationMins"]
            .as_i64()
            .and_then(|minutes| u32::try_from(minutes).ok()),
        used_percent,
        resets_at: value["resetsAt"].as_i64(),
    })
}

pub async fn rate_limits(spec: &Agent) -> Result<Vec<RateLimitWindow>> {
    let response = app_request(spec, "account/rateLimits/read", json!({})).await?;
    let snapshot = response["rateLimits"]
        .as_object()
        .map(|_| &response["rateLimits"])
        .or_else(|| {
            response["rateLimitsByLimitId"]["codex"]
                .as_object()
                .map(|_| &response["rateLimitsByLimitId"]["codex"])
        });
    let Some(snapshot) = snapshot else {
        return Ok(Vec::new());
    };
    Ok(["primary", "secondary"]
        .into_iter()
        .filter_map(|name| rate_window(&snapshot[name]))
        .collect())
}

fn matches_turn(params: &Value, thread: &str, turn: &str) -> bool {
    params["threadId"] == thread && params["turnId"] == turn
}

async fn decline_title_request(transport: &mut wire::Transport, packet: &Value) -> Result<()> {
    let reply = match packet["method"].as_str() {
        Some("item/commandExecution/requestApproval" | "item/fileChange/requestApproval") => {
            json!({"decision":"decline"})
        }
        Some("item/tool/requestUserInput") => json!({"answers":{}}),
        Some("item/permissions/requestApproval") => {
            json!({"permissions":{},"scope":"turn"})
        }
        Some("mcpServer/elicitation/request") => json!({"action":"decline"}),
        _ => {
            return transport
                .send(json!({"id":packet["id"],"error":{"code":-32601,"message":"Unsupported client method"}}))
                .await;
        }
    };
    transport
        .send(json!({"id":packet["id"],"result":reply}))
        .await
}

/// One ephemeral Codex app-server thread and turn for a session title.
pub(crate) async fn title(spec: &Agent, cwd: &Path, prompt: &str) -> Result<String> {
    let mut cmd = crate::title::command(spec, cwd, spec.args.clone());
    let (child, input, output) = crate::title::spawn_io(&mut cmd)?;
    let run = async move {
        let mut transport = wire::Transport::new(input, output);
        transport
            .send(json!({"id":1,"method":"initialize","params":{
                "clientInfo":{"name":"aster","title":"Aster","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"experimentalApi":false}
            }}))
            .await?;
        loop {
            let packet = transport.receive().await?;
            if packet.get("method").is_some() && packet.get("id").is_some() {
                decline_title_request(&mut transport, &packet).await?;
            } else if packet.get("id") == Some(&json!(1)) {
                ensure!(packet["error"].is_null(), "Codex title initialize failed");
                break;
            }
        }
        transport
            .send(json!({"method":"initialized","params":{}}))
            .await?;
        let mut params = json!({
            "cwd": cwd,
            "sandbox":"read-only",
            "approvalPolicy":"never",
            "ephemeral":true,
            "config":{"web_search":"disabled"}
        });
        if !spec.model.is_empty() {
            params["model"] = json!(spec.model);
        }
        transport
            .send(json!({"id":2,"method":"thread/start","params":params}))
            .await?;
        let thread = loop {
            let packet = transport.receive().await?;
            if packet.get("method").is_some() && packet.get("id").is_some() {
                decline_title_request(&mut transport, &packet).await?;
            } else if packet.get("id") == Some(&json!(2)) {
                ensure!(packet["error"].is_null(), "Codex title thread/start failed");
                break identifier(&packet["result"]["thread"]["id"])?;
            }
        };
        let start = turn_params(
            &thread,
            vec![text_input(prompt)],
            spec,
            &TurnOptions::default(),
        );
        transport
            .send(json!({"id":3,"method":"turn/start","params":start}))
            .await?;
        let mut turn: Option<String> = None;
        let mut reply = String::new();
        loop {
            let packet = transport.receive().await?;
            if packet.get("method").is_some() {
                let method = packet["method"].as_str().unwrap_or_default();
                if packet.get("id").is_some() {
                    decline_title_request(&mut transport, &packet).await?;
                    continue;
                }
                let p = &packet["params"];
                if method == "item/completed" && p["item"]["type"] == "agentMessage" {
                    if let Some(text) = p["item"]["text"].as_str() {
                        reply = text.to_owned();
                    }
                } else if method == "turn/completed"
                    && p["threadId"].as_str() == Some(thread.as_str())
                    && turn
                        .as_deref()
                        .is_none_or(|id| p["turn"]["id"].as_str() == Some(id))
                {
                    ensure!(
                        p["turn"]["status"].as_str() == Some("completed"),
                        "Codex title turn did not complete"
                    );
                    break;
                }
            } else if packet.get("id") == Some(&json!(3)) {
                ensure!(packet["error"].is_null(), "Codex title turn/start failed");
                turn = Some(identifier(&packet["result"]["turn"]["id"])?);
            }
        }
        drop(transport);
        Ok::<String, anyhow::Error>(reply)
    }
    .await;
    child.stop().await;
    let reply = run?;
    ensure!(!reply.trim().is_empty(), "Codex returned no title text");
    Ok(reply)
}

impl Client {
    pub fn new(input: ChildStdin, output: ChildStdout) -> Self {
        Self {
            wire: wire::Transport::new(input, output),
            thread: String::new(),
            turn: None,
            early: VecDeque::new(),
        }
    }

    async fn unsupported(&mut self, packet: &Value) -> Result<()> {
        let reply=match packet["method"].as_str() {
            Some("item/commandExecution/requestApproval"|"item/fileChange/requestApproval")=>json!({"decision":"decline"}),
            Some("item/tool/requestUserInput")=>json!({"answers":{}}),
            Some("item/permissions/requestApproval")=>json!({"permissions":{},"scope":"turn"}),
            Some("mcpServer/elicitation/request")=>json!({"action":"decline"}),
            _=>return self.wire.send(json!({"id":packet["id"],"error":{"code":-32601,"message":"Unsupported client method"}})).await
        };
        self.wire
            .send(json!({"id":packet["id"],"result":reply}))
            .await
    }

    async fn request(&mut self, id: u8, method: &str, params: Value) -> Result<Value> {
        self.wire
            .send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let mut packet = self.wire.receive().await?;
            if packet.get("method").is_some() {
                if method == "turn/start" && packet["params"]["threadId"] == self.thread {
                    // Notifications can precede the reply that names our turn.
                    ensure!(self.early.len() < 256, "too many early Codex notifications");
                    self.early.push_back(packet);
                } else if packet.get("id").is_some() {
                    self.unsupported(&packet).await?;
                }
                continue;
            }
            ensure!(packet["id"] == id, "unexpected Codex response id");
            ensure!(
                packet["error"].is_null() && packet["result"].is_object(),
                "Codex {method} failed, verify configuration and authentication"
            );
            return Ok(packet["result"].take());
        }
    }

    pub async fn run(
        &mut self,
        db: &Store,
        execution: &Execution,
        task: &Task,
        start: TurnStart<'_>,
    ) -> Result<()> {
        let TurnStart {
            spec,
            input,
            prompt,
            options,
        } = start;
        let init=self.request(1,"initialize",json!({
            "clientInfo":{"name":"aster","title":"Aster","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":false}
        })).await?;
        ensure!(
            init["userAgent"].is_string(),
            "invalid Codex startup response"
        );
        self.wire
            .send(json!({"method":"initialized","params":{}}))
            .await?;
        let previous = if spec.resume {
            db.native_session(task.session.clone(), spec.key()).await?
        } else {
            None
        };
        let cwd = tokio::fs::canonicalize(&spec.cwd).await?;
        let mut params = json!({"cwd":cwd,"sandbox":"read-only","approvalPolicy":"untrusted",
            "approvalsReviewer":"user","config":{"web_search":"disabled"}});
        if !spec.model.is_empty() {
            params["model"] = json!(spec.model);
        }
        let started = if let Some(id) = &previous {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            self.request(2, "thread/resume", params).await?
        } else {
            params["ephemeral"] = json!(!spec.resume);
            self.request(2, "thread/start", params).await?
        };
        ensure!(
            started["sandbox"]["type"] == "readOnly"
                && started["sandbox"]["networkAccess"] == false
                && started["approvalPolicy"] == "untrusted"
                && started["approvalsReviewer"] == "user"
                && started["cwd"]
                    .as_str()
                    .is_some_and(|dir| Path::new(dir) == cwd),
            "Codex did not confirm the requested workspace and review policy"
        );
        self.thread = identifier(&started["thread"]["id"])?;
        ensure!(
            previous.as_ref().is_none_or(|p| p == &self.thread),
            "Codex resumed a different thread"
        );
        let mut blocks = vec![text_input(if previous.is_some() {
            &input.text
        } else {
            prompt
        })];
        for (mime, data) in &input.images {
            let url = format!("data:{mime};base64,{}", STANDARD.encode(data));
            blocks.push(json!({"type":"image","url":url}));
        }
        let response = self
            .request(
                3,
                "turn/start",
                turn_params(&self.thread, blocks, spec, options),
            )
            .await?;
        let turn = identifier(&response["turn"]["id"])?;
        self.turn = Some(turn.clone());
        let workspace = db.workspace(task.session.clone()).await?;
        let mut reviews = approval::Reviews {
            execution,
            agent: workspace.agent,
            cwd: &cwd,
            pending: Default::default(),
            answered: Default::default(),
        };
        let out = self.live(db, task, &turn, &mut reviews).await?;
        let provider = if spec.provider.is_empty() {
            started["modelProvider"]
                .as_str()
                .unwrap_or("OpenAI")
                .to_owned()
        } else {
            spec.provider.clone()
        };
        let model = options
            .model
            .as_deref()
            .or_else(|| started["model"].as_str())
            .unwrap_or(&spec.model)
            .to_owned();
        let usage = out.usage;
        let context = out.context;
        if let Some(mut usage) = usage {
            usage.provider = provider.clone();
            usage.model = model.clone();
            db.record_usage(task, usage).await?;
        }
        if let Some(mut context) = context {
            context.provider = provider;
            context.model = model;
            db.event(task, "ContextUpdated", serde_json::to_string(&context)?)
                .await?;
        }
        if spec.resume {
            db.remember_session(task, spec.key(), self.thread.clone())
                .await?;
        }
        Ok(())
    }

    async fn live(
        &mut self,
        db: &Store,
        task: &Task,
        turn: &str,
        reviews: &mut approval::Reviews<'_>,
    ) -> Result<output::Output> {
        let mut signals = db.open_steering(task).await?;
        let mut inflight: Option<String> = None;
        let mut out = output::Output::default();
        loop {
            let packet = if let Some(packet) = self.early.pop_front() {
                packet
            } else {
                tokio::select! {
                    packet=self.wire.receive()=>packet?,
                    changed=signals.changed(), if inflight.is_none()=>{
                        changed?;
                        if let Some(note)=db.take_steering(task).await? {
                            self.wire.send(json!({"id":note.id,"method":"turn/steer","params":{
                                "threadId":self.thread,"expectedTurnId":turn,"input":[text_input(&note.text)]
                            }})).await?;
                            inflight=Some(note.id);
                        }
                        continue;
                    }
                }
            };
            let Some(method) = packet["method"].as_str() else {
                let id = inflight.take().context("unsolicited Codex response")?;
                ensure!(packet["id"] == id, "unexpected Codex steering response");
                let state = if !packet["error"].is_null() {
                    SteeringOutcome::Rejected
                } else if packet["result"]["turnId"] == turn {
                    SteeringOutcome::Injected
                } else {
                    SteeringOutcome::Unknown
                };
                db.acknowledge_steering(task, id, state).await?;
                signals.mark_changed();
                continue;
            };
            let params = &packet["params"];
            let current = matches_turn(params, &self.thread, turn);
            if packet.get("id").is_some() {
                if current
                    && method == "item/tool/requestUserInput"
                    && (packet["id"].is_string() || packet["id"].is_i64())
                    && reviews.answered.len() < 512
                    && reviews.answered.insert(packet["id"].to_string())
                {
                    let result = super::questions::codex(db, task, params).await;
                    self.wire
                        .send(json!({"id":packet["id"],"result":result}))
                        .await?;
                } else if current
                    && (packet["id"].is_string() || packet["id"].is_number())
                    && matches!(
                        method,
                        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
                    )
                {
                    let result = reviews.decision(db, task, &packet).await?;
                    self.wire
                        .send(json!({"id":packet["id"],"result":result}))
                        .await?;
                } else {
                    self.unsupported(&packet).await?;
                }
            } else if method == "turn/completed"
                && params["threadId"] == self.thread
                && params["turn"]["id"] == turn
            {
                self.turn = None;
                match params["turn"]["status"].as_str() {
                    Some("completed") => return Ok(out),
                    Some("interrupted") => bail!("Codex interrupted the turn"),
                    _ => bail!("Codex turn failed, check account, model and quota"),
                }
            } else if current {
                reviews.track(method, params);
                out.notify(db, task, method, params).await?;
            }
        }
    }

    pub async fn interrupt(&mut self) -> Result<()> {
        let Some(turn) = self.turn.take() else {
            return Ok(());
        };
        self.wire.send(json!({"id":4,"method":"turn/interrupt","params":{"threadId":self.thread,"turnId":turn}})).await?;
        loop {
            let packet = self.wire.receive().await?;
            if packet["method"] == "turn/completed"
                && packet["params"]["threadId"] == self.thread
                && packet["params"]["turn"]["id"] == turn
            {
                return Ok(());
            }
            if packet.get("method").is_some() && packet.get("id").is_some() {
                self.unsupported(&packet).await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Agent {
        Agent {
            program: "/codex".into(),
            args: Vec::new(),
            cwd: "/tmp".into(),
            timeout_secs: 1,
            protocol: crate::Protocol::CodexApp,
            model: "default-model".into(),
            provider: "provider".into(),
            env: Default::default(),
            resume: false,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        }
    }

    #[test]
    fn turn_start_uses_model_and_effort_fields() {
        let params = turn_params(
            "thread",
            vec![json!({"type":"text","text":"hello"})],
            &spec(),
            &TurnOptions {
                model: Some("selected".into()),
                reasoning_effort: Some("deep".into()),
                permission_mode: None,
            },
        );
        assert_eq!(params["model"], "selected");
        assert_eq!(params["effort"], "deep");
        assert_eq!(params["threadId"], "thread");
    }

    #[test]
    fn rate_limit_window_omits_unavailable_values_without_inventing_defaults() {
        assert_eq!(
            rate_window(&json!({"usedPercent":41,"windowDurationMins":300,"resetsAt":1800})),
            Some(RateLimitWindow {
                window_duration_mins: Some(300),
                used_percent: 41,
                resets_at: Some(1800),
            })
        );
        assert_eq!(
            rate_window(&json!({"usedPercent":0})),
            Some(RateLimitWindow {
                window_duration_mins: None,
                used_percent: 0,
                resets_at: None,
            })
        );
        assert!(rate_window(&json!({"usedPercent":-1})).is_none());
    }
}
