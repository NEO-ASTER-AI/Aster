//! Keep private reasoning, raw tool input and process output outside the log.
use anyhow::{Context, Result, ensure};
use aster_protocol::{ContextUsage, Task, Usage};
use aster_storage::Store;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Output {
    messages: BTreeMap<String, String>,
    last_id: Option<String>,
    pub usage: Option<Usage>,
    pub context: Option<ContextUsage>,
    prior_total: Option<[i64; 3]>,
}

fn context_usage(value: &Value) -> Option<ContextUsage> {
    let limit = value["modelContextWindow"]
        .as_i64()
        .filter(|limit| *limit > 0)?;
    let used = value["last"]["totalTokens"]
        .as_i64()
        .filter(|used| *used >= 0);
    Some(ContextUsage {
        limit,
        used,
        ..Default::default()
    })
}

fn tokens(v: &Value) -> Option<[i64; 3]> {
    let counts = [
        v["inputTokens"].as_i64()?,
        v["cachedInputTokens"].as_i64()?,
        v["outputTokens"].as_i64()?,
    ];
    counts
        .iter()
        .all(|n| (0..=100_000_000_000).contains(n))
        .then_some(counts)
}

impl Output {
    pub fn record_tokens(&mut self, value: &Value) {
        // The window belongs to the model that produced this notification; a
        // missing or invalid window clears any previous model's value.
        self.context = context_usage(value);
        let (Some(last), Some(total)) = (tokens(&value["last"]), tokens(&value["total"])) else {
            return;
        };
        if !total.iter().zip(last).all(|(n, l)| *n >= l) {
            return;
        }
        let base = self
            .prior_total
            .get_or_insert_with(|| std::array::from_fn(|i| total[i] - last[i]));
        // Totals include earlier turns on a resumed thread. Duplicate usage
        // notifications must not double count the final model request.
        if !(0..3).all(|i| total[i] >= base[i]) {
            return;
        }
        let current = [total[0] - base[0], total[1] - base[1], total[2] - base[2]];
        if current == [0, 0, 0] || current[1] > current[0] {
            return;
        }
        self.usage = Some(Usage {
            turns: 1,
            input: current[0],
            cached: current[1],
            output: current[2],
            ..Default::default()
        });
    }

    async fn append(
        &mut self,
        db: &Store,
        task: &Task,
        id: &str,
        value: &str,
        final_text: bool,
    ) -> Result<()> {
        ensure!(!id.is_empty() && id.len() <= 1024, "invalid message ID");
        let visible = self.messages.entry(id.into()).or_default();
        let suffix = if final_text {
            value
                .strip_prefix(visible.as_str())
                .context("Codex final text does not match streamed content")?
        } else {
            value
        };
        if suffix.is_empty() {
            return Ok(());
        }
        visible.push_str(suffix);
        let text = if self
            .last_id
            .as_deref()
            .is_some_and(|previous| previous != id)
        {
            format!("\n{suffix}")
        } else {
            suffix.to_owned()
        };
        self.last_id = Some(id.into());
        db.event(task, "MessageDelta", text).await
    }

    pub async fn notify(
        &mut self,
        db: &Store,
        task: &Task,
        method: &str,
        params: &Value,
    ) -> Result<()> {
        match method {
            "item/agentMessage/delta" => {
                self.append(
                    db,
                    task,
                    params["itemId"].as_str().context("missing message ID")?,
                    params["delta"].as_str().context("invalid message delta")?,
                    false,
                )
                .await?;
            }
            "thread/tokenUsage/updated" => self.record_tokens(&params["tokenUsage"]),
            "turn/plan/updated" => {
                if let Some(steps) = params["plan"].as_array() {
                    let plan: Vec<_> = steps
                        .iter()
                        .take(256)
                        .filter_map(|v| {
                            Some(json!({
                                "step":v["step"].as_str()?, "status":v["status"].as_str()?
                            }))
                        })
                        .collect();
                    db.event(task, "PlanUpdated", serde_json::to_string(&plan)?)
                        .await?;
                }
            }
            "item/started" | "item/completed" => {
                let item = &params["item"];
                let completed = method == "item/completed";
                let id = item["id"].as_str().unwrap_or_default();
                let kind = item["type"].as_str().unwrap_or_default();
                if completed && kind == "agentMessage" {
                    self.append(
                        db,
                        task,
                        id,
                        item["text"].as_str().context("missing message text")?,
                        true,
                    )
                    .await?;
                } else if matches!(
                    kind,
                    "commandExecution"
                        | "fileChange"
                        | "mcpToolCall"
                        | "webSearch"
                        | "imageView"
                        | "dynamicToolCall"
                        | "collabAgentToolCall"
                ) {
                    db.event(
                        task,
                        if completed {
                            "ToolCallCompleted"
                        } else {
                            "ToolCallStarted"
                        },
                        json!({"type":kind,"id":id,"status":item["status"].as_str()}).to_string(),
                    )
                    .await?;
                }
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token_usage(last_total: i64, total_total: i64, window: Value) -> Value {
        json!({
            "modelContextWindow": window,
            "last": {
                "inputTokens": 10,
                "cachedInputTokens": 2,
                "outputTokens": 5,
                "totalTokens": last_total,
            },
            "total": {
                "inputTokens": 100,
                "cachedInputTokens": 20,
                "outputTokens": 50,
                "totalTokens": total_total,
            },
        })
    }

    #[test]
    fn context_uses_the_last_turn_total_and_never_the_resumed_thread_total() {
        let mut output = Output::default();
        output.record_tokens(&token_usage(26_000, 900_000, json!(128_000)));
        assert_eq!(
            output.context,
            Some(ContextUsage {
                limit: 128_000,
                used: Some(26_000),
                ..Default::default()
            })
        );
        assert_eq!(output.usage.as_ref().unwrap().input, 10);
    }

    #[test]
    fn missing_or_null_context_window_clears_the_previous_model_window() {
        let mut output = Output::default();
        output.record_tokens(&token_usage(26_000, 26_000, json!(128_000)));
        assert!(output.context.is_some());
        output.record_tokens(&token_usage(26_000, 26_000, Value::Null));
        assert_eq!(output.context, None);
        output.record_tokens(&token_usage(26_000, 26_000, json!(64_000)));
        assert_eq!(output.context.as_ref().unwrap().limit, 64_000);
        output.record_tokens(&token_usage(26_000, 26_000, json!(0)));
        assert_eq!(output.context, None);
        output.record_tokens(&token_usage(26_000, 26_000, json!(64_000)));
        // A token usage payload without modelContextWindow clears too.
        output.record_tokens(&json!({
            "last": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1},
            "total": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1}
        }));
        assert_eq!(output.context, None);
    }

    #[test]
    fn context_used_is_unknown_when_last_total_is_missing_or_negative() {
        let mut output = Output::default();
        output.record_tokens(&json!({
            "modelContextWindow": 128_000,
            "last": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1},
            "total": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1}
        }));
        assert_eq!(output.context.as_ref().unwrap().used, None);
        output.record_tokens(&json!({
            "modelContextWindow": 128_000,
            "last": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1, "totalTokens": -4},
            "total": {"inputTokens": 1, "cachedInputTokens": 0, "outputTokens": 1}
        }));
        assert_eq!(output.context.as_ref().unwrap().used, None);
    }
}
