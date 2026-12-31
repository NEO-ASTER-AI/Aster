use crate::{Agent, Protocol, prompt::Input};
use anyhow::{Context, Result, ensure};
use aster_protocol::{Task, TurnOptions, Usage};
use aster_storage::Store;
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use url::{Host, Url};

const CONTEXT_LIMIT: usize = 512 * 1024;
const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

pub fn validate_chat_base_url(value: &str) -> Result<()> {
    let url = Url::parse(value).context("invalid OpenAI-compatible base_url")?;
    ensure!(
        matches!(url.scheme(), "https" | "http"),
        "base_url must use HTTPS or loopback HTTP"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "base_url cannot contain credentials"
    );
    ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "base_url cannot contain a query or fragment"
    );
    ensure!(
        url.path().trim_end_matches('/').rsplit('/').next() == Some("v1"),
        "base_url must end with /v1"
    );
    if url.scheme() == "http" {
        let loopback = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
            None => false,
        };
        ensure!(loopback, "HTTP base_url is limited to loopback hosts");
    }
    Ok(())
}

fn endpoint(base: &str) -> Result<Url> {
    validate_chat_base_url(base)?;
    let mut url = Url::parse(base)?;
    let path = format!("{}/chat/completions", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

fn messages(task: &Task, past: &[Task], input: &Input) -> Result<Vec<Value>> {
    let mut selected = Vec::new();
    let mut remaining = CONTEXT_LIMIT;
    for turn in past.iter().rev() {
        let turn_size = turn.prompt.len().saturating_add(turn.output.len());
        let steering_size: usize = turn
            .steering
            .iter()
            .filter(|entry| entry.state == "injected")
            .map(|entry| entry.text.len())
            .sum();
        let size = turn_size.saturating_add(steering_size).saturating_add(32);
        if size > remaining {
            break;
        }
        remaining -= size;
        selected.push(turn);
    }
    selected.reverse();
    let mut result = Vec::new();
    if selected.len() < past.len() {
        result.push(
            json!({"role":"system","content":"Earlier conversation omitted due to context limit."}),
        );
    }
    for turn in selected {
        result.push(json!({"role":"user","content":turn.prompt}));
        for entry in turn
            .steering
            .iter()
            .filter(|entry| entry.state == "injected")
        {
            result.push(json!({"role":"user","content":entry.text}));
        }
        if !turn.output.is_empty() {
            result.push(json!({"role":"assistant","content":turn.output}));
        }
    }
    for entry in task
        .steering
        .iter()
        .filter(|entry| entry.state == "injected")
    {
        result.push(json!({"role":"user","content":entry.text}));
    }
    result.push(current_message(input)?);
    ensure!(
        serde_json::to_vec(&result)?.len() <= CONTEXT_LIMIT + OUTPUT_LIMIT * 2,
        "request context too large"
    );
    Ok(result)
}

fn current_message(input: &Input) -> Result<Value> {
    let mut blocks = vec![json!({"type":"text","text":input.text})];
    let image_bytes: usize = input.images.iter().map(|(_, bytes)| bytes.len()).sum();
    ensure!(image_bytes <= OUTPUT_LIMIT, "image input limit reached");
    for (mime, bytes) in &input.images {
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        blocks.push(
            json!({"type":"image_url","image_url":{"url":format!("data:{mime};base64,{data}")}}),
        );
    }
    let content = if blocks.len() == 1 {
        input.text.clone()
    } else {
        serde_json::to_string(&blocks)?
    };
    ensure!(
        content.len() <= CONTEXT_LIMIT + OUTPUT_LIMIT * 2,
        "current message too large"
    );
    Ok(json!({"role":"user","content":content}))
}

fn usage(value: &Value, spec: &Agent, agent: &str, model: &str) -> Option<Usage> {
    let usage = value.get("usage")?;
    let input = usage.get("prompt_tokens")?.as_i64()?;
    let output = usage.get("completion_tokens")?.as_i64()?;
    Some(Usage {
        agent: agent.to_owned(),
        provider: spec.provider.clone(),
        model: value
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(model)
            .to_owned(),
        turns: 1,
        input,
        cached: usage
            .get("prompt_tokens_details")
            .and_then(|value| value.get("cached_tokens"))
            .and_then(Value::as_i64)
            .unwrap_or_default(),
        output,
        cost_usd: None,
    })
}

async fn api_key(path: Option<&Path>) -> Result<Option<String>> {
    let Some(path) = path else { return Ok(None) };
    let key = tokio::fs::read_to_string(path)
        .await
        .context("could not read configured API key file")?;
    let key = key.trim().to_owned();
    ensure!(
        !key.is_empty() && key.len() <= 4096 && !key.chars().any(char::is_control),
        "invalid API key file"
    );
    Ok(Some(key))
}

pub(super) async fn run(
    db: &Store,
    task: &Task,
    past: Vec<Task>,
    spec: &Agent,
    options: &TurnOptions,
    input: Input,
) -> Result<()> {
    ensure!(
        matches!(spec.protocol, Protocol::OpenAiChat),
        "invalid chat protocol"
    );
    let agent = db.workspace(task.session.clone()).await?.agent;
    let model = options.model.as_deref().unwrap_or(&spec.model);
    ensure!(!model.trim().is_empty(), "no model selected");
    ensure!(
        spec.model_allowlist.is_empty()
            || spec.model_allowlist.iter().any(|allowed| allowed == model),
        "selected model is not allowed"
    );
    let messages = messages(task, &past, &input)?;
    let effort = options
        .reasoning_effort
        .as_deref()
        .or(spec.default_reasoning_effort.as_deref());
    if let Some(effort) = effort {
        ensure!(
            spec.reasoning_efforts.is_empty()
                || spec
                    .reasoning_efforts
                    .iter()
                    .any(|allowed| allowed == effort),
            "selected reasoning effort is not allowed"
        );
    }
    let mut body = json!({"model":model,"messages":messages,"stream":spec.stream});
    if let Some(effort) = effort {
        body["reasoning_effort"] = json!(effort);
    }
    if spec.stream {
        body["stream_options"] = json!({"include_usage":true});
    }
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .no_proxy();
    if spec.timeout_secs > 0 {
        builder = builder.timeout(Duration::from_secs(spec.timeout_secs));
    }
    let client = builder
        .build()
        .context("could not create OpenAI-compatible client")?;
    let key = api_key(spec.api_key_file.as_deref()).await?;
    let mut request = client.post(endpoint(&spec.base_url)?).json(&body);
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = request
        .send()
        .await
        .context("OpenAI-compatible request failed")?;
    ensure!(
        response.status().is_success(),
        "OpenAI-compatible request failed with HTTP {}",
        response.status().as_u16()
    );
    if spec.stream {
        stream(db, task, response, spec, &agent, model).await
    } else {
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .context("OpenAI-compatible response failed")?
        {
            ensure!(
                bytes.len().saturating_add(chunk.len()) <= RESPONSE_LIMIT,
                "OpenAI-compatible response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        let value: Value =
            serde_json::from_slice(&bytes).context("invalid OpenAI-compatible response")?;
        let content = content(&value["choices"][0]["message"]["content"])?;
        ensure!(content.len() <= OUTPUT_LIMIT, "agent output limit reached");
        if !content.is_empty() {
            db.event(task, "MessageDelta", content).await?;
        }
        if let Some(usage) = usage(&value, spec, &agent, model) {
            db.record_usage(task, usage).await?;
        }
        Ok(())
    }
}

fn content(value: &Value) -> Result<String> {
    if let Some(text) = value.as_str() {
        return Ok(text.to_owned());
    }
    let Some(blocks) = value.as_array() else {
        return Ok(String::new());
    };
    Ok(blocks
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>())
}

struct StreamState {
    model: String,
    output: usize,
    last_usage: Option<Usage>,
}

async fn stream(
    db: &Store,
    task: &Task,
    mut response: reqwest::Response,
    spec: &Agent,
    agent: &str,
    requested_model: &str,
) -> Result<()> {
    let mut pending = Vec::new();
    let mut received = 0usize;
    let mut state = StreamState {
        model: requested_model.to_owned(),
        output: 0,
        last_usage: None,
    };
    while let Some(chunk) = response
        .chunk()
        .await
        .context("OpenAI-compatible stream failed")?
    {
        received = received.saturating_add(chunk.len());
        ensure!(
            received <= RESPONSE_LIMIT,
            "OpenAI-compatible stream too large"
        );
        pending.extend_from_slice(&chunk);
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = pending.drain(..=newline).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            process_line(db, task, &line, spec, agent, requested_model, &mut state).await?;
        }
        ensure!(
            pending.len() <= LINE_LIMIT,
            "OpenAI-compatible stream line too large"
        );
    }
    if !pending.is_empty() {
        process_line(db, task, &pending, spec, agent, requested_model, &mut state).await?;
    }
    if let Some(usage) = state.last_usage {
        db.record_usage(task, usage).await?;
    }
    Ok(())
}

async fn process_line(
    db: &Store,
    task: &Task,
    line: &[u8],
    spec: &Agent,
    agent: &str,
    requested_model: &str,
    state: &mut StreamState,
) -> Result<()> {
    let line = std::str::from_utf8(line).context("invalid UTF-8 in OpenAI-compatible stream")?;
    let Some(data) = line.strip_prefix("data:").map(str::trim_start) else {
        return Ok(());
    };
    if data == "[DONE]" {
        return Ok(());
    }
    let value: Value =
        serde_json::from_str(data).context("invalid OpenAI-compatible stream event")?;
    if let Some(name) = value["model"].as_str() {
        state.model = name.to_owned();
    }
    if let Some(usage) = usage(&value, spec, agent, requested_model) {
        state.last_usage = Some(usage);
    }
    let text = content(&value["choices"][0]["delta"]["content"])?;
    state.output = state.output.saturating_add(text.len());
    ensure!(state.output <= OUTPUT_LIMIT, "agent output limit reached");
    if !text.is_empty() {
        db.event(task, "MessageDelta", text).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_attachments_become_data_urls_in_openai_messages() {
        let message = current_message(&Input {
            text: "describe this".into(),
            images: vec![("image/png".into(), vec![0, 1, 2])],
        })
        .unwrap();
        let parsed: Value = serde_json::from_str(message["content"].as_str().unwrap()).unwrap();
        assert_eq!(parsed[1]["type"], "image_url");
        assert_eq!(parsed[1]["image_url"]["url"], "data:image/png;base64,AAEC");
    }

    #[test]
    fn base_url_requires_v1_and_rejects_remote_http_and_url_secrets() {
        assert!(validate_chat_base_url("https://api.example/v1").is_ok());
        assert!(validate_chat_base_url("http://localhost:11434/v1").is_ok());
        assert!(validate_chat_base_url("http://127.0.0.1:11434/v1/").is_ok());
        assert!(validate_chat_base_url("http://api.example/v1").is_err());
        assert!(validate_chat_base_url("https://user:secret@api.example/v1").is_err());
        assert!(validate_chat_base_url("https://api.example/v1?key=secret").is_err());
        assert!(validate_chat_base_url("https://api.example/v1/chat/completions").is_err());
    }
}
