use crate::{Agent, Protocol, prompt::Input};
use anyhow::{Context, Result, ensure};
use aster_protocol::{ModelRequestRecord, Task, TurnOptions, Usage};
use aster_storage::Store;
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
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

fn truncate_audit(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n…（已截断）");
    out
}

fn system_prompt_of(messages: &[Value]) -> Option<String> {
    let parts: Vec<&str> = messages
        .iter()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("system"))
        .filter_map(|message| message.get("content").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn usage_tokens(value: &Value) -> (Option<i64>, Option<i64>, Option<i64>, Option<i64>) {
    let Some(usage) = value.get("usage") else {
        return (None, None, None, None);
    };
    (
        usage.get("prompt_tokens").and_then(Value::as_i64),
        usage
            .get("prompt_tokens_details")
            .and_then(|details| details.get("cached_tokens"))
            .and_then(Value::as_i64),
        usage.get("completion_tokens").and_then(Value::as_i64),
        usage
            .get("completion_tokens_details")
            .and_then(|details| details.get("reasoning_tokens"))
            .and_then(Value::as_i64),
    )
}

struct HttpAudit {
    session: String,
    task: String,
    provider: String,
    model: String,
    started: Instant,
    system_prompt: Option<String>,
    messages_json: Option<String>,
    tools_json: Option<String>,
    http_status: Option<u16>,
    input: Option<i64>,
    cached: Option<i64>,
    output: Option<i64>,
    reasoning: Option<i64>,
}

impl HttpAudit {
    fn new(task: &Task, messages: &[Value], spec: &Agent, model: &str) -> Self {
        let messages_json = serde_json::to_string(messages)
            .ok()
            .map(|json| truncate_audit(&json, 128 * 1024));
        Self {
            session: task.session.clone(),
            task: task.id.clone(),
            provider: spec.provider.clone(),
            model: model.to_owned(),
            started: Instant::now(),
            system_prompt: system_prompt_of(messages),
            messages_json,
            tools_json: None,
            http_status: None,
            input: None,
            cached: None,
            output: None,
            reasoning: None,
        }
    }

    fn apply_tokens(
        &mut self,
        input: Option<i64>,
        cached: Option<i64>,
        output: Option<i64>,
        reasoning: Option<i64>,
        model: Option<&str>,
    ) {
        if let Some(model) = model.filter(|model| !model.is_empty()) {
            self.model = model.to_owned();
        }
        if input.is_some() {
            self.input = input;
        }
        if cached.is_some() {
            self.cached = cached;
        }
        if output.is_some() {
            self.output = output;
        }
        if reasoning.is_some() {
            self.reasoning = reasoning;
        }
    }

    async fn finish(self, db: &Store, result: &Result<()>) {
        let (status, error) = match result {
            Ok(()) => ("completed", None),
            Err(error) => ("failed", Some(truncate_audit(&error.to_string(), 2000))),
        };
        let duration_ms = self.started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let record = ModelRequestRecord {
            id: String::new(),
            session: self.session,
            task: Some(self.task),
            granularity: "http".into(),
            provider: self.provider,
            model: self.model,
            status: status.into(),
            http_status: self.http_status,
            duration_ms: Some(duration_ms),
            input: self.input,
            cached: self.cached,
            output: self.output,
            reasoning: self.reasoning,
            system_prompt: self.system_prompt,
            messages_json: self.messages_json,
            tools_json: self.tools_json,
            error,
            created: 0,
        };
        // Audit persistence must never change the task outcome.
        let _ = db.record_http_request(record).await;
    }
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
    let mut audit = HttpAudit::new(task, &messages, spec, model);
    let mut body = json!({"model":model,"messages":messages,"stream":spec.stream});
    audit.tools_json = body
        .get("tools")
        .filter(|tools| !tools.is_null())
        .and_then(|tools| serde_json::to_string(tools).ok())
        .map(|json| truncate_audit(&json, 128 * 1024));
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
    let result = async {
        let mut request = client.post(endpoint(&spec.base_url)?).json(&body);
        if let Some(key) = key.as_deref() {
            request = request.bearer_auth(key);
        }
        let response = request
            .send()
            .await
            .context("OpenAI-compatible request failed")?;
        audit.http_status = Some(response.status().as_u16());
        ensure!(
            response.status().is_success(),
            "OpenAI-compatible request failed with HTTP {}",
            response.status().as_u16()
        );
        if spec.stream {
            stream(db, task, response, spec, &agent, model, &mut audit).await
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
            let parsed_usage = usage(&value, spec, &agent, model);
            let (input, cached, output, reasoning) = usage_tokens(&value);
            audit.apply_tokens(
                input,
                cached,
                output,
                reasoning,
                value.get("model").and_then(Value::as_str),
            );
            if let Some(usage) = parsed_usage {
                db.record_usage(task, usage).await?;
            }
            Ok(())
        }
    }
    .await;
    audit.finish(db, &result).await;
    result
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

/// One non-streaming request for a session title, with no tools or thread history.
pub(crate) async fn title(spec: &Agent, prompt: &str) -> Result<String> {
    let model = &spec.model;
    ensure!(!model.trim().is_empty(), "no model selected");
    ensure!(
        spec.model_allowlist.is_empty() || spec.model_allowlist.iter().any(|m| m == model),
        "selected model is not allowed"
    );
    let body = json!({
        "model": model,
        "messages": [{"role":"user","content":prompt}],
        "stream": false,
    });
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
    if let Some(key) = key.as_deref() {
        request = request.bearer_auth(key);
    }
    let mut response = request
        .send()
        .await
        .context("OpenAI-compatible title request failed")?;
    ensure!(
        response.status().is_success(),
        "OpenAI-compatible title request failed with HTTP {}",
        response.status().as_u16()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= RESPONSE_LIMIT,
            "title response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&bytes).context("invalid title response")?;
    let text = content(&value["choices"][0]["message"]["content"])?;
    ensure!(text.len() <= OUTPUT_LIMIT, "title output limit exceeded");
    Ok(text)
}

struct StreamState {
    model: String,
    output: usize,
    last_usage: Option<Usage>,
    tokens: (Option<i64>, Option<i64>, Option<i64>, Option<i64>),
}

async fn stream(
    db: &Store,
    task: &Task,
    mut response: reqwest::Response,
    spec: &Agent,
    agent: &str,
    requested_model: &str,
    audit: &mut HttpAudit,
) -> Result<()> {
    let mut pending = Vec::new();
    let mut received = 0usize;
    let mut state = StreamState {
        model: requested_model.to_owned(),
        output: 0,
        last_usage: None,
        tokens: (None, None, None, None),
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
    audit.model = state.model.clone();
    let (input, cached, output, reasoning) = state.tokens;
    audit.apply_tokens(input, cached, output, reasoning, Some(&state.model));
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
        state.tokens = usage_tokens(&value);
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
    use aster_protocol::{Call, Reply};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn mock_server(
        status: &'static str,
        body: &'static str,
    ) -> (String, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_length = 0usize;
            while let Ok(n) = socket.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buffer[..pos]);
                    for line in headers.lines() {
                        if let Some((name, value)) = line.split_once(':')
                            && name.eq_ignore_ascii_case("content-length")
                        {
                            content_length = value.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buffer.len() >= end + content_length
                {
                    break;
                }
            }
            let request_body = header_end
                .map(|end| String::from_utf8_lossy(&buffer[end..]).into_owned())
                .unwrap_or_default();
            let _ = tx.send(request_body);
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        (format!("http://{addr}/v1"), rx)
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        store: Store,
        task: Task,
        session: String,
    }

    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("chat.sqlite")).unwrap();
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "chat".into(),
                agent: "chat".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!("expected session")
        };
        let Reply::Task(task) = store
            .call(Call::Submit {
                session: session.id.clone(),
                id: "00000000-0000-4000-8000-000000000001".into(),
                prompt: "hi".into(),
            })
            .await
            .unwrap()
        else {
            panic!("expected task")
        };
        Fixture {
            _dir: dir,
            store,
            task,
            session: session.id,
        }
    }

    fn chat_agent(base_url: &str, stream: bool) -> Agent {
        Agent {
            program: std::path::PathBuf::new(),
            args: Vec::new(),
            cwd: std::env::temp_dir(),
            timeout_secs: 10,
            protocol: Protocol::OpenAiChat,
            model: "requested-model".into(),
            provider: "test-provider".into(),
            env: Default::default(),
            resume: false,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: base_url.into(),
            api_key_file: None,
            stream,
        }
    }

    #[test]
    fn system_prompt_joins_system_messages_and_ignores_absent() {
        let messages = vec![
            json!({"role":"system","content":"rule one"}),
            json!({"role":"user","content":"hi"}),
            json!({"role":"system","content":"rule two"}),
        ];
        assert_eq!(
            system_prompt_of(&messages).as_deref(),
            Some("rule one\n\nrule two")
        );
        assert!(system_prompt_of(&[json!({"role":"user","content":"hi"})]).is_none());
    }

    #[tokio::test]
    async fn http_audit_records_system_messages_duration_and_usage() {
        let (base, request) = mock_server(
            "200 OK",
            r#"{"model":"mock-model","choices":[{"message":{"content":"hello back"}}],"usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":2},"completion_tokens_details":{"reasoning_tokens":3}}}"#,
        )
        .await;
        let fixture = fixture().await;
        let mut big = fixture.task.clone();
        big.id = "00000000-0000-4000-8000-000000000099".into();
        big.prompt = "x".repeat(CONTEXT_LIMIT + 1024);
        let spec = chat_agent(&base, false);
        run(
            &fixture.store,
            &fixture.task,
            vec![big],
            &spec,
            &TurnOptions::default(),
            Input {
                text: "hi".into(),
                images: vec![],
            },
        )
        .await
        .unwrap();
        let request_body: Value = serde_json::from_str(&request.await.unwrap()).unwrap();
        assert_eq!(request_body["messages"][0]["role"], "system");
        let rows = fixture
            .store
            .model_requests_for_session(fixture.session.clone(), 50)
            .await
            .unwrap();
        let http: Vec<_> = rows
            .iter()
            .filter(|row| row.granularity == "http")
            .collect();
        assert_eq!(http.len(), 1);
        let row = http[0];
        assert_eq!(row.status, "completed");
        assert_eq!(row.http_status, Some(200));
        assert!(row.duration_ms.is_some_and(|ms| ms >= 0));
        assert_eq!(row.model, "mock-model");
        assert_eq!(row.provider, "test-provider");
        assert_eq!(row.task.as_deref(), Some(fixture.task.id.as_str()));
        assert_eq!(row.input, Some(10));
        assert_eq!(row.cached, Some(2));
        assert_eq!(row.output, Some(5));
        assert_eq!(row.reasoning, Some(3));
        assert_eq!(
            row.system_prompt.as_deref(),
            Some("Earlier conversation omitted due to context limit.")
        );
        let messages = row.messages_json.as_deref().unwrap();
        assert!(messages.contains("Earlier conversation omitted"));
        assert!(messages.contains("\"hi\""));
        assert!(row.tools_json.is_none());
        let turn = rows
            .iter()
            .find(|row| row.granularity == "turn")
            .expect("turn usage row");
        assert_eq!(turn.input, Some(10));
        assert_eq!(turn.cached, Some(2));
        assert_eq!(turn.output, Some(5));
        assert!(turn.duration_ms.is_none());
        assert!(turn.reasoning.is_none());
    }

    #[tokio::test]
    async fn stream_audit_records_reasoning_and_final_model() {
        let sse = "data: {\"model\":\"stream-model\",\"choices\":[{\"delta\":{\"content\":\"hi \"}}]}\n\ndata: {\"model\":\"stream-model\",\"choices\":[{\"delta\":{\"content\":\"there\"}}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":4,\"prompt_tokens_details\":{\"cached_tokens\":1},\"completion_tokens_details\":{\"reasoning_tokens\":2}}}\n\ndata: [DONE]\n\n";
        let (base, _request) = mock_server("200 OK", sse).await;
        let fixture = fixture().await;
        let spec = chat_agent(&base, true);
        run(
            &fixture.store,
            &fixture.task,
            Vec::new(),
            &spec,
            &TurnOptions::default(),
            Input {
                text: "hi".into(),
                images: vec![],
            },
        )
        .await
        .unwrap();
        let rows = fixture
            .store
            .model_requests_for_session(fixture.session.clone(), 50)
            .await
            .unwrap();
        let row = rows
            .iter()
            .find(|row| row.granularity == "http")
            .expect("http row");
        assert_eq!(row.status, "completed");
        assert_eq!(row.http_status, Some(200));
        assert_eq!(row.model, "stream-model");
        assert_eq!(row.input, Some(7));
        assert_eq!(row.cached, Some(1));
        assert_eq!(row.output, Some(4));
        assert_eq!(row.reasoning, Some(2));
        assert!(row.duration_ms.is_some());
        assert!(rows.iter().any(|row| row.granularity == "turn"));
        let Reply::History(history) = fixture
            .store
            .call(Call::History {
                session: fixture.session.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected history")
        };
        assert_eq!(history[0].output, "hi there");
    }

    #[tokio::test]
    async fn http_failure_records_failed_row_without_faking_tokens() {
        let (base, _request) =
            mock_server("500 Internal Server Error", r#"{"error":"boom"}"#).await;
        let fixture = fixture().await;
        let spec = chat_agent(&base, false);
        let error = run(
            &fixture.store,
            &fixture.task,
            Vec::new(),
            &spec,
            &TurnOptions::default(),
            Input {
                text: "hi".into(),
                images: vec![],
            },
        )
        .await;
        assert!(error.is_err());
        let rows = fixture
            .store
            .model_requests_for_session(fixture.session.clone(), 50)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.granularity, "http");
        assert_eq!(row.status, "failed");
        assert_eq!(row.http_status, Some(500));
        assert!(row.duration_ms.is_some());
        assert!(row.input.is_none());
        assert!(row.cached.is_none());
        assert!(row.output.is_none());
        assert!(row.reasoning.is_none());
        assert!(
            row.error
                .as_deref()
                .is_some_and(|text| text.contains("500"))
        );
    }

    #[tokio::test]
    async fn stream_interruption_records_failed_row() {
        let sse =
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\ndata: not-json\n\n";
        let (base, _request) = mock_server("200 OK", sse).await;
        let fixture = fixture().await;
        let spec = chat_agent(&base, true);
        let error = run(
            &fixture.store,
            &fixture.task,
            Vec::new(),
            &spec,
            &TurnOptions::default(),
            Input {
                text: "hi".into(),
                images: vec![],
            },
        )
        .await;
        assert!(error.is_err());
        let rows = fixture
            .store
            .model_requests_for_session(fixture.session.clone(), 50)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.status, "failed");
        assert_eq!(row.http_status, Some(200));
        assert!(row.duration_ms.is_some());
        assert!(row.error.is_some());
    }

    #[tokio::test]
    async fn send_failure_records_failed_row_without_status() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let fixture = fixture().await;
        let spec = chat_agent(&format!("http://{addr}/v1"), false);
        let error = run(
            &fixture.store,
            &fixture.task,
            Vec::new(),
            &spec,
            &TurnOptions::default(),
            Input {
                text: "hi".into(),
                images: vec![],
            },
        )
        .await;
        assert!(error.is_err());
        let rows = fixture
            .store
            .model_requests_for_session(fixture.session.clone(), 50)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.status, "failed");
        assert!(row.http_status.is_none());
        assert!(row.duration_ms.is_some());
        assert!(row.error.is_some());
    }
}
