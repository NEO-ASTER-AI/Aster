//! Line-delimited CLI events. Only visible agent messages and selected tool metadata are persisted.
use crate::{Agent, Protocol};
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Task, Usage};
use aster_storage::Store;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::ChildStdout,
};

fn usage(value: &Value, spec: &Agent, model: &str, claude: bool) -> Option<Usage> {
    let u = &value["usage"];
    let input = u["input_tokens"].as_i64()?;
    let cached = u[if claude {
        "cache_read_input_tokens"
    } else {
        "cached_input_tokens"
    }]
    .as_i64()
    .unwrap_or_default();
    let input = if claude {
        input.checked_add(cached)?.checked_add(
            u["cache_creation_input_tokens"]
                .as_i64()
                .unwrap_or_default(),
        )?
    } else {
        input
    };
    Some(Usage {
        provider: spec.provider.clone(),
        model: model.into(),
        turns: 1,
        input,
        cached,
        output: u["output_tokens"].as_i64()?,
        cost_usd: value["total_cost_usd"].as_f64(),
        ..Default::default()
    })
}

pub(super) async fn read(
    db: &Store,
    t: &Task,
    stdout: ChildStdout,
    spec: &Agent,
) -> Result<Option<String>> {
    let claude = matches!(spec.protocol, Protocol::Claude);
    let mut lines = BufReader::new(stdout);
    let mut received = 0;
    let mut external = None;
    let mut model = spec.model.clone();
    let mut completed = false;
    let mut emitted = false;
    let mut partial = String::new();
    let mut block_index = None;
    loop {
        let mut bytes = Vec::new();
        let n = (&mut lines)
            .take(4 * 1024 * 1024)
            .read_until(b'\n', &mut bytes)
            .await?;
        if n == 0 {
            break;
        }
        received += n;
        ensure!(
            received <= 32 * 1024 * 1024 && n < 4 * 1024 * 1024,
            "CLI output limit reached"
        );
        let v: Value = serde_json::from_slice(&bytes)?;
        let top_level = v["parent_tool_use_id"].is_null() && v["agent_id"].is_null();
        let mut text = None;
        let mut continuation = false;
        match (claude, v["type"].as_str().unwrap_or_default()) {
            (false, "thread.started") => external = v["thread_id"].as_str().map(String::from),
            (true, "system") if v["subtype"] == "init" => {
                external = v["session_id"].as_str().map(String::from);
                if let Some(m) = v["model"].as_str() {
                    model = m.into();
                }
            }
            (false, "item.completed") if v["item"]["type"] == "agent_message" => {
                text = v["item"]["text"].as_str().map(String::from)
            }
            (false, "item.started" | "item.completed") => {
                let item = &v["item"];
                if matches!(
                    item["type"].as_str(),
                    Some("command_execution" | "file_change" | "mcp_tool_call" | "web_search")
                ) {
                    let kind = if v["type"] == "item.started" {
                        "ToolCallStarted"
                    } else {
                        "ToolCallCompleted"
                    };
                    db.event(
                        t,
                        kind,
                        json!({"type":item["type"],"id":item["id"],"status":item["status"]})
                            .to_string(),
                    )
                    .await?;
                } else if item["type"] == "todo_list" {
                    db.event(t, "PlanUpdated", item["items"].to_string())
                        .await?;
                }
            }
            (true, "stream_event") if top_level => {
                let event = &v["event"];
                if event["type"] == "message_start" {
                    partial.clear();
                    block_index = None;
                }
                let chunk = match event["type"].as_str() {
                    Some("content_block_start") if event["content_block"]["type"] == "text" => {
                        event["content_block"]["text"].as_str()
                    }
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        event["delta"]["text"].as_str()
                    }
                    _ => None,
                };
                if let Some(chunk) = chunk.filter(|s| !s.is_empty()) {
                    let index = event["index"].as_u64().unwrap_or_default();
                    continuation = block_index == Some(index);
                    if !continuation && !partial.is_empty() {
                        partial.push('\n');
                    }
                    block_index = Some(index);
                    partial.push_str(chunk);
                    text = Some(chunk.to_owned());
                }
            }
            (true, "user") => {
                if let Some(content) = v["message"]["content"].as_array() {
                    for block in content.iter().filter(|b| b["type"] == "tool_result") {
                        let failed = block["is_error"] == true;
                        db.event(
                            t,
                            "ToolCallCompleted",
                            json!({"id":block["tool_use_id"].as_str(),
                            "status": if failed { "failed" } else { "completed" }})
                            .to_string(),
                        )
                        .await?;
                    }
                }
            }
            (true, "assistant") => {
                let mut parts = Vec::new();
                if let Some(content) = v["message"]["content"].as_array() {
                    for block in content {
                        if block["type"] == "text"
                            && top_level
                            && let Some(s) = block["text"].as_str()
                        {
                            parts.push(s)
                        }
                        if block["type"] == "tool_use" {
                            db.event(
                                t,
                                "ToolCallStarted",
                                json!({"id":block["id"].as_str(),"name":block["name"].as_str()})
                                    .to_string(),
                            )
                            .await?;
                        }
                    }
                }
                if !parts.is_empty() {
                    let message = parts.join("\n");
                    if partial.is_empty() {
                        text = Some(message);
                    } else {
                        // A full assistant message normally repeats all visible
                        // deltas. Forward only an unstreamed suffix.
                        continuation = true;
                        let suffix = message
                            .strip_prefix(&partial)
                            .context("inconsistent CLI message stream")?;
                        text = Some(suffix.to_owned());
                    }
                    partial.clear();
                    block_index = None;
                }
            }
            (false, "turn.completed") | (true, "result") => {
                if let Some(summary) = usage(&v, spec, &model, claude) {
                    db.record_usage(t, summary).await?
                }
                ensure!(v["is_error"] != true, "agent reported a failed turn");
                if !emitted && claude {
                    text = v["result"].as_str().map(String::from);
                }
                completed = true;
            }
            (false, "turn.failed") => {
                bail!("Codex turn failed; check login, quota and model configuration")
            }
            _ => (),
        }
        if let Some(mut content) = text
            && !content.is_empty()
        {
            if emitted && !continuation {
                content.insert(0, '\n');
            }
            db.event(t, "MessageDelta", content).await?;
            emitted = true;
        }
    }
    ensure!(
        completed,
        "CLI exited without a completed turn; verify version, authentication and output format"
    );
    Ok(external)
}
