//! Pure translations from Pi RPC events to Aster text, thinking, tool, usage
//! and dialog values. Tool payloads and thinking streams are translated here
//! and bounded when aggregated into progress snapshots.
use anyhow::{Context, Result, anyhow, bail};
use aster_protocol::{Choice, ContextUsage, Field, FieldKind, QuestionForm, Usage};
use serde_json::Value;
use std::collections::BTreeMap;

const USAGE_LIMIT: i64 = 100_000_000_000;

/// Map Pi's lowercase built-in tool names to the progress categories Aster
/// already understands. Unknown and extension tools stay "other".
pub(super) fn map_tool_kind(tool_name: &str) -> &'static str {
    match tool_name {
        "read" | "ls" => "read",
        "grep" | "find" => "search",
        "bash" | "powershell" => "execute",
        "edit" | "write" => "edit",
        _ => "other",
    }
}

/// Approval text is shown to a human reviewer; reject control and bidi
/// characters that could disguise the real command or path.
pub(super) fn visible(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 128 * 1024
        && !text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(super) enum Dialog {
    Confirm {
        details: String,
    },
    Ask {
        form: QuestionForm,
        key: &'static str,
    },
}

fn confirm(request: &Value) -> Option<Dialog> {
    let title = request["title"].as_str()?;
    let message = request["message"].as_str()?;
    if !visible(title)
        || !visible(message)
        || title.len().saturating_add(message.len()) > 128 * 1024
    {
        return None;
    }
    Some(Dialog::Confirm {
        details: format!("Pi  ·  {title}\n{message}"),
    })
}

fn select(request: &Value) -> Option<Dialog> {
    let title = request["title"].as_str()?;
    let options: Vec<String> = serde_json::from_value(request["options"].clone()).ok()?;
    if !(1..=32).contains(&options.len()) {
        return None;
    }
    let options = options
        .into_iter()
        .map(|value| Choice {
            label: value.clone(),
            value,
            hint: String::new(),
        })
        .collect();
    let form = QuestionForm {
        message: title.to_owned(),
        fields: vec![Field {
            key: "choice".into(),
            label: "选择".into(),
            description: String::new(),
            kind: FieldKind::Select,
            required: true,
            free_text: false,
            options,
            initial: Vec::new(),
            min: None,
            max: None,
        }],
    };
    form.valid().then_some(Dialog::Ask {
        form,
        key: "choice",
    })
}

fn sensitive(value: &str) -> bool {
    let key: String = value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    [
        "password",
        "passwd",
        "secret",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "privatekey",
        "recoverycode",
        "credential",
        "creditcard",
        "cvv",
        "authorizationcode",
        "onetimecode",
        "密码",
        "口令",
        "私钥",
        "密钥",
        "访问令牌",
        "验证码",
        "支付卡",
        "银行卡",
        "恢复码",
    ]
    .iter()
    .any(|word| key.contains(word))
}

fn text_request(request: &Value, placeholder: &str, initial: Vec<String>) -> Option<Dialog> {
    if initial.iter().any(|value| sensitive(value)) {
        return None;
    }
    let title = request["title"].as_str()?;
    let form = QuestionForm {
        message: title.to_owned(),
        fields: vec![Field {
            key: "value".into(),
            label: title.to_owned(),
            description: placeholder.to_owned(),
            kind: FieldKind::Text,
            required: false,
            free_text: false,
            options: Vec::new(),
            initial,
            min: None,
            max: Some(4096.0),
        }],
    };
    form.valid().then_some(Dialog::Ask { form, key: "value" })
}

fn input(request: &Value) -> Option<Dialog> {
    let placeholder = match request.get("placeholder") {
        None | Some(Value::Null) => "",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return None,
    };
    text_request(request, placeholder, Vec::new())
}

fn editor(request: &Value) -> Option<Dialog> {
    let prefill = match request.get("prefill") {
        None | Some(Value::Null) => "",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return None,
    };
    let initial = if prefill.is_empty() {
        Vec::new()
    } else {
        vec![prefill.to_owned()]
    };
    text_request(request, "", initial)
}

/// Validate and translate one dialog request. `None` means the request must be
/// dismissed with `cancelled: true` without showing anything to the user.
pub(super) fn dialog(request: &Value) -> Option<Dialog> {
    if request.get("timeout").is_some() {
        return None;
    }
    match request["method"].as_str()? {
        "confirm" => confirm(request),
        "select" => select(request),
        "input" => input(request),
        "editor" => editor(request),
        _ => None,
    }
}

/// Rebuild visible assistant text from delta-only `message_update` records.
/// The authoritative `text_end` and `message_end` content may only add a
/// suffix to what was already streamed.
#[derive(Default)]
pub(super) struct TextStream {
    last_block: Option<u64>,
    blocks: BTreeMap<u64, String>,
    streamed: String,
    emitted: bool,
}

impl TextStream {
    pub fn start_message(&mut self, role: &str) {
        if role == "assistant" {
            self.last_block = None;
            self.blocks.clear();
            self.streamed.clear();
        }
    }

    fn append_block(&mut self, index: u64, chunk: &str, out: &mut String) {
        if self.streamed.is_empty() {
            if self.emitted {
                out.push('\n');
            }
        } else if self.last_block != Some(index) {
            out.push('\n');
            self.streamed.push('\n');
        }
        out.push_str(chunk);
        self.streamed.push_str(chunk);
        self.blocks.entry(index).or_default().push_str(chunk);
        self.last_block = Some(index);
    }

    pub fn update(&mut self, event: &Value) -> Result<Option<String>> {
        match event["type"].as_str().unwrap_or_default() {
            "text_start" => Ok(None),
            "text_delta" => {
                let index = event["contentIndex"].as_u64().unwrap_or(0);
                let delta = event["delta"].as_str().unwrap_or_default();
                if delta.is_empty() {
                    return Ok(None);
                }
                let mut out = String::new();
                self.append_block(index, delta, &mut out);
                if !out.is_empty() {
                    self.emitted = true;
                }
                Ok((!out.is_empty()).then_some(out))
            }
            "text_end" => {
                let index = event["contentIndex"].as_u64().unwrap_or(0);
                let content = event["content"].as_str().unwrap_or_default();
                let seen = self.blocks.get(&index).map(String::as_str).unwrap_or("");
                let suffix = content
                    .strip_prefix(seen)
                    .ok_or_else(|| anyhow!("inconsistent Pi message stream"))?;
                if suffix.is_empty() {
                    return Ok(None);
                }
                let mut out = String::new();
                self.append_block(index, suffix, &mut out);
                if !out.is_empty() {
                    self.emitted = true;
                }
                Ok((!out.is_empty()).then_some(out))
            }
            _ => Ok(None),
        }
    }

    pub fn end_message(&mut self, message: &Value) -> Result<Option<String>> {
        if message["role"].as_str() != Some("assistant") {
            return Ok(None);
        }
        let mut parts = Vec::new();
        match &message["content"] {
            Value::Array(items) => {
                for item in items {
                    if item["type"].as_str() == Some("text")
                        && let Some(text) = item["text"].as_str()
                        && !text.is_empty()
                    {
                        parts.push(text);
                    }
                }
            }
            Value::String(text) if !text.is_empty() => parts.push(text.as_str()),
            _ => {}
        }
        let final_text = parts.join("\n");
        let suffix = final_text
            .strip_prefix(self.streamed.as_str())
            .ok_or_else(|| anyhow!("inconsistent Pi message stream"))?;
        let mut out = String::new();
        if !suffix.is_empty() {
            if self.streamed.is_empty() && self.emitted {
                out.push('\n');
            }
            out.push_str(suffix);
            self.emitted = true;
        }
        self.last_block = None;
        self.blocks.clear();
        self.streamed.clear();
        Ok((!out.is_empty()).then_some(out))
    }
}

/// Accumulates assistant thinking blocks by content index so `thinking_end`
/// and final `message_end` only emit suffixes that were not already streamed.
#[derive(Default)]
pub(super) struct ThinkingStream {
    blocks: BTreeMap<u64, String>,
    started: BTreeMap<u64, std::time::Instant>,
    finished: BTreeMap<u64, bool>,
}

impl ThinkingStream {
    pub fn start_message(&mut self, role: &str) {
        if role == "assistant" {
            self.blocks.clear();
            self.started.clear();
            self.finished.clear();
        }
    }

    fn elapsed(&mut self, index: u64) -> u64 {
        let start = *self
            .started
            .entry(index)
            .or_insert_with(std::time::Instant::now);
        start.elapsed().as_millis().min(u64::MAX as u128) as u64
    }

    pub fn update(&mut self, event: &Value) -> Option<(String, u64)> {
        let index = event["contentIndex"].as_u64().unwrap_or(0);
        match event["type"].as_str().unwrap_or_default() {
            "thinking_delta" => {
                if self.finished.get(&index).copied().unwrap_or(false) {
                    return None;
                }
                let delta = event["delta"].as_str().unwrap_or_default();
                if delta.is_empty() {
                    return None;
                }
                let ms = self.elapsed(index);
                self.blocks.entry(index).or_default().push_str(delta);
                Some((delta.to_owned(), ms))
            }
            "thinking_end" => {
                if self.finished.get(&index).copied().unwrap_or(false) {
                    return None;
                }
                let content = event["content"].as_str().unwrap_or_default();
                let seen = self.blocks.get(&index).map(String::as_str).unwrap_or("");
                let suffix = content.strip_prefix(seen)?.to_owned();
                let ms = self.elapsed(index);
                if !suffix.is_empty() {
                    self.blocks.entry(index).or_default().push_str(&suffix);
                }
                self.finished.insert(index, true);
                Some((suffix, ms))
            }
            _ => None,
        }
    }

    pub fn end_message(&mut self, message: &Value) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        if message["role"].as_str() == Some("assistant")
            && let Some(items) = message["content"].as_array()
        {
            for (index, item) in items.iter().enumerate() {
                if item["type"].as_str() != Some("thinking") {
                    continue;
                }
                let index = index as u64;
                if self.finished.get(&index).copied().unwrap_or(false) {
                    continue;
                }
                let content = item["thinking"].as_str().unwrap_or_default();
                let seen = self.blocks.get(&index).map(String::as_str).unwrap_or("");
                if let Some(suffix) = content.strip_prefix(seen) {
                    let ms = self.elapsed(index);
                    if !suffix.is_empty() {
                        self.blocks.entry(index).or_default().push_str(suffix);
                    }
                    self.finished.insert(index, true);
                    out.push((suffix.to_owned(), ms));
                }
            }
        }
        self.blocks.clear();
        self.started.clear();
        self.finished.clear();
        out
    }
}

/// Sum token usage across every assistant response and compaction in one turn.
#[derive(Default)]
pub(super) struct UsageAccumulator {
    input: i64,
    cached: i64,
    output: i64,
    cost: f64,
    cost_ok: bool,
    any: bool,
    last_provider: String,
    last_model: String,
    context_window: Option<i64>,
    context_used: Option<i64>,
}

impl UsageAccumulator {
    pub fn observe_model(&mut self, model: &Value) {
        self.context_window = model["contextWindow"].as_i64().filter(|limit| *limit > 0);
    }

    pub fn observe_compaction(&mut self) {
        self.context_used = None;
    }

    pub fn observe_message(&mut self, message: &Value) -> Result<()> {
        if let Some(provider) = message["provider"].as_str().filter(|s| !s.is_empty()) {
            self.last_provider = provider.to_owned();
        }
        if let Some(model) = message["model"].as_str().filter(|s| !s.is_empty()) {
            self.last_model = model.to_owned();
        }
        if let Some(usage) = message.get("usage").filter(|v| v.is_object()) {
            self.observe_usage(usage)?;
        }
        if message["role"].as_str() == Some("assistant") {
            let stop = message["stopReason"].as_str().unwrap_or_default();
            if !matches!(stop, "error" | "aborted") {
                self.context_used = message["usage"]["totalTokens"]
                    .as_i64()
                    .filter(|used| *used >= 0);
            }
        }
        Ok(())
    }

    pub fn observe_usage(&mut self, usage: &Value) -> Result<()> {
        let field = |name: &str| {
            usage[name]
                .as_i64()
                .filter(|value| (0..=USAGE_LIMIT).contains(value))
        };
        let (Some(input), Some(output), Some(cache_read), Some(cache_write)) = (
            field("input"),
            field("output"),
            field("cacheRead"),
            field("cacheWrite"),
        ) else {
            return Ok(());
        };
        if !self.any {
            self.cost_ok = true;
        }
        let prompt = input
            .checked_add(cache_read)
            .and_then(|value| value.checked_add(cache_write))
            .context("invalid Pi usage")?;
        self.input = self.input.checked_add(prompt).context("invalid Pi usage")?;
        self.cached = self
            .cached
            .checked_add(cache_read)
            .context("invalid Pi usage")?;
        self.output = self
            .output
            .checked_add(output)
            .context("invalid Pi usage")?;
        ensure_usage_limit(self.input, self.cached, self.output)?;
        match usage["cost"]["total"].as_f64() {
            Some(cost) if cost.is_finite() && cost >= 0.0 => {
                self.cost += cost;
                if !self.cost.is_finite() {
                    bail!("invalid Pi usage");
                }
            }
            _ => self.cost_ok = false,
        }
        self.any = true;
        Ok(())
    }

    fn resolved_provider_model(
        &self,
        spec_provider: &str,
        spec_model: &str,
        options_model: Option<&str>,
    ) -> (String, String) {
        let provider = if spec_provider.is_empty() {
            self.last_provider.clone()
        } else {
            spec_provider.to_owned()
        };
        let model = options_model
            .filter(|model| !model.is_empty())
            .map(str::to_owned)
            .or_else(|| (!self.last_model.is_empty()).then(|| self.last_model.clone()))
            .unwrap_or_else(|| spec_model.to_owned());
        (provider, model)
    }

    pub fn finish(
        &self,
        spec_provider: &str,
        spec_model: &str,
        options_model: Option<&str>,
    ) -> Option<Usage> {
        if !self.any {
            return None;
        }
        let (provider, model) =
            self.resolved_provider_model(spec_provider, spec_model, options_model);
        Some(Usage {
            provider,
            model,
            turns: 1,
            input: self.input,
            cached: self.cached,
            output: self.output,
            cost_usd: self.cost_ok.then_some(self.cost),
            ..Default::default()
        })
    }

    pub fn finish_context(
        &self,
        spec_provider: &str,
        spec_model: &str,
        options_model: Option<&str>,
    ) -> Option<ContextUsage> {
        let limit = self.context_window.filter(|limit| *limit > 0)?;
        let (provider, model) =
            self.resolved_provider_model(spec_provider, spec_model, options_model);
        Some(ContextUsage {
            limit,
            used: self.context_used.filter(|used| *used >= 0),
            provider,
            model,
        })
    }
}

fn ensure_usage_limit(input: i64, cached: i64, output: i64) -> Result<()> {
    if input > USAGE_LIMIT || cached > USAGE_LIMIT || output > USAGE_LIMIT {
        bail!("invalid Pi usage");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_kinds_cover_builtin_and_unknown_tools() {
        for (tool, kind) in [
            ("read", "read"),
            ("ls", "read"),
            ("grep", "search"),
            ("find", "search"),
            ("bash", "execute"),
            ("powershell", "execute"),
            ("edit", "edit"),
            ("write", "edit"),
            ("mystery", "other"),
            ("", "other"),
        ] {
            assert_eq!(map_tool_kind(tool), kind, "{tool}");
        }
    }

    #[test]
    fn text_stream_merges_blocks_and_never_repeats_or_drops_suffixes() {
        let mut stream = TextStream::default();
        stream.start_message("assistant");
        assert_eq!(
            stream
                .update(&json!({"type":"text_start","contentIndex":0}))
                .unwrap(),
            None
        );
        assert_eq!(
            stream
                .update(&json!({"type":"text_delta","contentIndex":0,"delta":"First "}))
                .unwrap()
                .as_deref(),
            Some("First ")
        );
        assert_eq!(
            stream
                .update(&json!({"type":"thinking_delta","contentIndex":1,"delta":"private"}))
                .unwrap(),
            None
        );
        assert_eq!(
            stream
                .update(&json!({"type":"text_delta","contentIndex":0,"delta":"line"}))
                .unwrap()
                .as_deref(),
            Some("line")
        );
        assert_eq!(
            stream
                .update(&json!({"type":"text_end","contentIndex":0,"content":"First line!"}))
                .unwrap()
                .as_deref(),
            Some("!")
        );
        assert_eq!(
            stream
                .update(&json!({"type":"text_delta","contentIndex":1,"delta":"Second"}))
                .unwrap()
                .as_deref(),
            Some("\nSecond")
        );
        assert_eq!(
            stream
                .update(&json!({"type":"text_end","contentIndex":1,"content":"Second"}))
                .unwrap(),
            None
        );
        assert_eq!(
            stream
                .end_message(&json!({"role":"assistant","content":[
                    {"type":"text","text":"First line!"},
                    {"type":"thinking","thinking":"private"},
                    {"type":"text","text":"Second"}
                ]}))
                .unwrap(),
            None
        );
        // A second assistant message starts on a new line.
        stream.start_message("assistant");
        assert_eq!(
            stream
                .end_message(&json!({"role":"assistant","content":[{"type":"text","text":"Next"}]}))
                .unwrap()
                .as_deref(),
            Some("\nNext")
        );
    }

    #[test]
    fn text_stream_rejects_inconsistent_or_shorter_final_content() {
        let mut stream = TextStream::default();
        stream.start_message("assistant");
        stream
            .update(&json!({"type":"text_delta","contentIndex":0,"delta":"hello"}))
            .unwrap();
        assert!(
            stream
                .update(&json!({"type":"text_end","contentIndex":0,"content":"other"}))
                .is_err()
        );
        let mut stream = TextStream::default();
        stream.start_message("assistant");
        stream
            .update(&json!({"type":"text_delta","contentIndex":0,"delta":"hello"}))
            .unwrap();
        assert!(
            stream
                .end_message(&json!({"role":"assistant","content":[{"type":"text","text":"hel"}]}))
                .is_err()
        );
    }

    #[test]
    fn usage_accumulates_prompt_cache_and_cost_across_messages_and_compaction() {
        let mut usage = UsageAccumulator::default();
        usage
            .observe_message(&json!({
                "role":"assistant","provider":"fixture","model":"m",
                "usage":{"input":10,"cacheRead":2,"cacheWrite":1,"output":3,"cost":{"total":0.01}}
            }))
            .unwrap();
        usage
            .observe_usage(
                &json!({"input":1,"cacheRead":0,"cacheWrite":0,"output":2,"cost":{"total":0.005}}),
            )
            .unwrap();
        let summary = usage.finish("", "", None).unwrap();
        assert_eq!(summary.provider, "fixture");
        assert_eq!(summary.model, "m");
        assert_eq!(summary.turns, 1);
        assert_eq!(summary.input, 14);
        assert_eq!(summary.cached, 2);
        assert_eq!(summary.output, 5);
        assert_eq!(summary.cost_usd, Some(0.015));

        let mut missing = UsageAccumulator::default();
        missing
            .observe_message(&json!({
                "role":"assistant","usage":{"input":4,"cacheRead":0,"cacheWrite":0,"output":1}
            }))
            .unwrap();
        let summary = missing.finish("Pi", "configured", Some("chosen")).unwrap();
        assert_eq!(summary.provider, "Pi");
        assert_eq!(summary.model, "chosen");
        assert_eq!(summary.input, 4);
        assert_eq!(summary.cost_usd, None);

        let mut skipped = UsageAccumulator::default();
        skipped
            .observe_message(&json!({"role":"assistant","usage":{"input":4,"output":1}}))
            .unwrap();
        assert!(skipped.finish("Pi", "m", None).is_none());
    }

    #[test]
    fn context_follows_the_last_valid_assistant_total_without_accumulating() {
        let mut usage = UsageAccumulator::default();
        usage.observe_model(&json!({"provider":"fixture","id":"m","contextWindow":128000}));
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop","provider":"fixture","model":"m",
                "usage":{"input":10,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":15,"cost":{"total":0.01}}
            }))
            .unwrap();
        assert_eq!(usage.finish_context("", "", None).unwrap().used, Some(15));
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop","provider":"fixture","model":"m",
                "usage":{"input":20,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":25,"cost":{"total":0.02}}
            }))
            .unwrap();
        let context = usage.finish_context("", "", None).unwrap();
        assert_eq!(context.limit, 128_000);
        assert_eq!(
            context.used,
            Some(25),
            "last assistant total replaces, never sums"
        );
        assert_eq!(context.provider, "fixture");
        assert_eq!(context.model, "m");

        // A later assistant message without totalTokens makes occupancy unknown.
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop",
                "usage":{"input":20,"cacheRead":0,"cacheWrite":0,"output":5}
            }))
            .unwrap();
        assert_eq!(usage.finish_context("", "", None).unwrap().used, None);
    }

    #[test]
    fn failed_or_aborted_assistant_messages_do_not_replace_context_used() {
        let mut usage = UsageAccumulator::default();
        usage.observe_model(&json!({"contextWindow":128000}));
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop",
                "usage":{"input":10,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":15}
            }))
            .unwrap();
        for stop in ["error", "aborted"] {
            usage
                .observe_message(&json!({
                    "role":"assistant","stopReason":stop,
                    "usage":{"input":10,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":999}
                }))
                .unwrap();
            assert_eq!(
                usage.finish_context("Pi", "m", None).unwrap().used,
                Some(15)
            );
        }
    }

    #[test]
    fn compaction_clears_used_until_the_next_assistant_message() {
        let mut usage = UsageAccumulator::default();
        usage.observe_model(&json!({"contextWindow":128000}));
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop",
                "usage":{"input":10,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":15}
            }))
            .unwrap();
        usage.observe_compaction();
        let context = usage.finish_context("Pi", "m", None).unwrap();
        assert_eq!(context.used, None, "window remains known, used is unknown");
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop",
                "usage":{"input":4,"cacheRead":0,"cacheWrite":0,"output":2,"totalTokens":6}
            }))
            .unwrap();
        assert_eq!(usage.finish_context("Pi", "m", None).unwrap().used, Some(6));
    }

    #[test]
    fn switching_models_replaces_or_clears_the_context_window() {
        let mut usage = UsageAccumulator::default();
        usage.observe_model(&json!({"id":"a","contextWindow":128000}));
        assert_eq!(
            usage.finish_context("Pi", "a", None).unwrap().limit,
            128_000
        );
        usage.observe_model(&json!({"id":"b","contextWindow":64000}));
        assert_eq!(usage.finish_context("Pi", "b", None).unwrap().limit, 64_000);
        usage.observe_model(&json!({"id":"c"}));
        assert!(usage.finish_context("Pi", "c", None).is_none());
        usage.observe_model(&json!({"id":"d","contextWindow":0}));
        assert!(usage.finish_context("Pi", "d", None).is_none());
    }

    #[test]
    fn finish_context_uses_the_same_provider_and_model_rules_as_finish() {
        let mut usage = UsageAccumulator::default();
        usage.observe_model(&json!({"contextWindow":128000}));
        usage
            .observe_message(&json!({
                "role":"assistant","stopReason":"stop","provider":"reported","model":"reported-model",
                "usage":{"input":10,"cacheRead":0,"cacheWrite":0,"output":5,"totalTokens":15,"cost":{"total":0.01}}
            }))
            .unwrap();
        let summary = usage.finish("spec", "spec-model", Some("chosen")).unwrap();
        let context = usage
            .finish_context("spec", "spec-model", Some("chosen"))
            .unwrap();
        assert_eq!(
            (&context.provider, &context.model),
            (&summary.provider, &summary.model)
        );

        let summary = usage.finish("", "spec-model", None).unwrap();
        let context = usage.finish_context("", "spec-model", None).unwrap();
        assert_eq!(
            (&context.provider, &context.model),
            (&summary.provider, &summary.model)
        );
        assert_eq!(
            (context.provider.as_str(), context.model.as_str()),
            ("reported", "reported-model")
        );
    }

    #[test]
    fn dialog_matrix_rejects_timeouts_sensitive_and_oversized_requests() {
        assert!(matches!(
            dialog(&json!({"method":"confirm","title":"T","message":"M"})),
            Some(Dialog::Confirm { details }) if details.contains("Pi  ·  T")
        ));
        assert!(
            dialog(&json!({"method":"confirm","title":"T","message":"M","timeout":1000})).is_none()
        );
        assert!(dialog(&json!({"method":"confirm","title":"T","message":""})).is_none());
        assert!(dialog(&json!({"method":"confirm","title":"T","message":"bad\r"})).is_none());
        assert!(
            dialog(&json!({"method":"confirm","title":"T","message":"\u{202e}evil"})).is_none()
        );
        assert!(
            dialog(&json!({"method":"confirm","title":"T","message":"x".repeat(128*1024)}))
                .is_none()
        );

        let valid = dialog(&json!({"method":"select","title":"Pick","options":["A","B"]}));
        assert!(matches!(valid, Some(Dialog::Ask { key: "choice", .. })));
        assert!(dialog(&json!({"method":"select","title":"Pick","options":[]})).is_none());
        let many: Vec<String> = (0..33).map(|i| format!("o{i}")).collect();
        assert!(dialog(&json!({"method":"select","title":"Pick","options":many})).is_none());
        assert!(dialog(&json!({"method":"select","title":"Pick","options":["A","A"]})).is_none());
        assert!(dialog(&json!({"method":"select","title":"请输入密码","options":["A"]})).is_none());
        assert!(dialog(&json!({"method":"select","title":"Pick","options":["secret"]})).is_none());
        assert!(dialog(&json!({"method":"select","title":"Pick","options":[1]})).is_none());
        assert!(
            dialog(&json!({"method":"select","title":"Pick","options":["A"],"timeout":10}))
                .is_none()
        );

        assert!(matches!(
            dialog(&json!({"method":"input","title":"Name","placeholder":"hint"})),
            Some(Dialog::Ask { key: "value", .. })
        ));
        assert!(dialog(&json!({"method":"input","title":"API key"})).is_none());
        assert!(
            dialog(&json!({"method":"input","title":"Name","placeholder":"x".repeat(2049)}))
                .is_none()
        );

        assert!(matches!(
            dialog(&json!({"method":"editor","title":"Notes","prefill":"line1\nline2"})),
            Some(Dialog::Ask { key: "value", .. })
        ));
        assert!(
            dialog(&json!({"method":"editor","title":"Notes","prefill":"x".repeat(4097)}))
                .is_none()
        );
        assert!(
            dialog(&json!({"method":"editor","title":"Notes","prefill":"请输入密码"})).is_none()
        );
        assert!(
            dialog(&json!({"method":"editor","title":"Notes","prefill":"bad\u{0007}"})).is_none()
        );
        assert!(dialog(&json!({"method":"unknown","title":"Notes"})).is_none());
    }
}

#[cfg(test)]
mod thinking_stream_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn thinking_stream_dedupes_end_and_final_message_and_ignores_non_assistant() {
        let mut stream = ThinkingStream::default();
        stream.start_message("assistant");
        assert_eq!(
            stream
                .update(&json!({"type": "thinking_delta", "contentIndex": 0, "delta": "第一步"}))
                .map(|(text, _)| text),
            Some("第一步".into())
        );
        assert_eq!(
            stream
                .update(
                    &json!({"type": "thinking_end", "contentIndex": 0, "content": "第一步，完成"})
                )
                .map(|(text, _)| text),
            Some("，完成".into())
        );
        assert!(
            stream
                .update(
                    &json!({"type": "thinking_end", "contentIndex": 0, "content": "第一步，完成"})
                )
                .is_none()
        );
        let tail = stream.end_message(&json!({
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "第一步，完成"},
                {"type": "text", "text": "正式回复"},
                {"type": "thinking", "thinking": "第二段补发"}
            ]
        }));
        assert_eq!(tail.len(), 1);
        assert_eq!(tail[0].0, "第二段补发");
        assert!(
            stream
                .end_message(&json!({"role": "assistant", "content": []}))
                .is_empty()
        );

        stream.start_message("assistant");
        assert_eq!(
            stream
                .update(&json!({"type": "thinking_delta", "contentIndex": 0, "delta": "甲"}))
                .map(|(text, _)| text),
            Some("甲".into())
        );
        assert!(stream
            .end_message(&json!({"role": "toolResult", "content": [{"type": "thinking", "thinking": "忽略"}]}))
            .is_empty());
    }
}
