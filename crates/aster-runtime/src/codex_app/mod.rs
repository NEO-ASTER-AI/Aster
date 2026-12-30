//! Codex app-server v2. Each Aster task owns one stdio connection and one
//! active vendor turn. Only a successfully completed thread may be resumed.
mod approval;
mod output;
mod wire;

use super::{Agent, prompt::Input};
use anyhow::{Context, Result, bail, ensure};
use aster_execution::Execution;
use aster_protocol::{SteeringOutcome, Task};
use aster_storage::Store;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path};
use tokio::process::{ChildStdin, ChildStdout};

pub(super) struct Client {
    wire: wire::Transport,
    thread: String,
    turn: Option<String>,
    early: VecDeque<Value>,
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

fn matches_turn(params: &Value, thread: &str, turn: &str) -> bool {
    params["threadId"] == thread && params["turnId"] == turn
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
        spec: &Agent,
        input: &Input,
        prompt: &str,
    ) -> Result<()> {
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
                json!({"threadId":self.thread,"input":blocks}),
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
        if let Some(mut usage) = out.usage {
            usage.provider = if spec.provider.is_empty() {
                started["modelProvider"].as_str().unwrap_or("OpenAI").into()
            } else {
                spec.provider.clone()
            };
            usage.model = started["model"].as_str().unwrap_or(&spec.model).into();
            db.record_usage(task, usage).await?;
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
