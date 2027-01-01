//! Loopback MCP endpoint for agent tool access.
//!
//! Agents authenticate with a per-task scoped token issued by
//! [`aster_runtime::gateway`]. The master `ASTER_TOKEN` is never accepted here
//! and every write or external tool call is approved through Aster's approval
//! centre before any side effect runs.
use super::{Api, auth::Transport};
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{
    ArtifactAction, Call, Format, MemoryAction, MemoryRef, MemoryScope, Reply, Tool,
    WorkspaceAction,
};
use aster_runtime::gateway::TaskScope;
use axum::{
    Extension, Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(50);
const APPROVAL_POLL: Duration = Duration::from_millis(500);
const MAX_OUTPUT: usize = 64 * 1024;
const TRUNCATION_MARKER: &str = "\n[truncated]";
const MAX_TOOLS: usize = 256;
const MAX_NAME: usize = 64;
const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;
const PREVIEW_CHARS: usize = 4096;
const MCP_CACHE_TTL: Duration = Duration::from_secs(60);
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const DEFAULT_PROTOCOL: &str = "2025-11-25";

static CALLS: Semaphore = Semaphore::const_new(16);

pub async fn rpc(
    State(api): State<Arc<Api>>,
    transport: Option<Extension<Transport>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if transport.is_some() {
        return error_response(
            StatusCode::FORBIDDEN,
            -32001,
            "agent gateway is only available locally",
        );
    }
    let Some(token) = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_owned)
    else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            -32001,
            "invalid or expired agent token",
        );
    };
    let Some(scope) = api.gateway.resolve(&token) else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            -32001,
            "invalid or expired agent token",
        );
    };
    let message: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, -32700, "invalid JSON"),
    };
    if message.is_array() {
        return error_response(
            StatusCode::BAD_REQUEST,
            -32600,
            "batch requests are not supported",
        );
    }
    if !message.is_object() {
        return error_response(StatusCode::BAD_REQUEST, -32600, "invalid JSON-RPC request");
    }
    let Some(method) = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return error_response(StatusCode::BAD_REQUEST, -32600, "invalid JSON-RPC request");
    };
    let Some(id) = message.get("id").cloned() else {
        // Notifications (initialized, cancelled, ...) have no response body.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match method.as_str() {
        "initialize" => rpc_result(id, initialize_result(&params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => {
            let catalog = build_catalog(&api, &scope).await;
            let tools: Vec<Value> = catalog.iter().map(CatalogEntry::descriptor).collect();
            rpc_result(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let Ok(_permit) = CALLS.try_acquire() else {
                return rpc_error(id, -32000, "too many concurrent tool calls");
            };
            match call_tool(&api, &scope, &token, &params).await {
                Ok(result) => rpc_result(id, result),
                Err((code, message)) => rpc_error(id, code, &message),
            }
        }
        _ => rpc_error(id, -32601, "unsupported method"),
    }
}

fn json_response(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn error_response(status: StatusCode, code: i64, message: &str) -> Response {
    json_response(
        status,
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": code, "message": message}}),
    )
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    json_response(
        StatusCode::OK,
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    )
}

fn rpc_result(id: Value, result: Value) -> Response {
    json_response(
        StatusCode::OK,
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let version = if PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL
    };
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "aster", "version": env!("CARGO_PKG_VERSION")},
    })
}

fn clip_text(text: &str) -> (String, bool) {
    if text.len() <= MAX_OUTPUT {
        return (text.to_owned(), false);
    }
    let mut end = MAX_OUTPUT - TRUNCATION_MARKER.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut clipped = text[..end].to_owned();
    clipped.push_str(TRUNCATION_MARKER);
    (clipped, true)
}

fn preview(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn sanitize_error(error: &anyhow::Error) -> String {
    let text: String = error
        .to_string()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(512)
        .collect();
    let text = text.trim().to_owned();
    if text.is_empty() {
        "tool failed".into()
    } else {
        text
    }
}

struct Outcome {
    text: String,
    is_error: bool,
}

impl Outcome {
    fn ok(text: impl Into<String>) -> Self {
        let (text, _) = clip_text(&text.into());
        Self {
            text,
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        let (text, _) = clip_text(&text.into());
        Self {
            text,
            is_error: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Builtin {
    ArtifactList,
    ArtifactRead,
    ArtifactCreate,
    ArtifactUpdate,
    MemoryList,
    MemoryGet,
    MemorySave,
    FileRead,
    TerminalList,
    TerminalRead,
    TerminalExec,
}

#[derive(Clone, Debug)]
enum ToolKind {
    Builtin(Builtin),
    External { server: String, tool: String },
}

struct CatalogEntry {
    name: String,
    description: String,
    schema: Value,
    kind: ToolKind,
}

impl CatalogEntry {
    fn descriptor(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.schema,
        })
    }
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn format_enum() -> Value {
    json!(["markdown", "text", "html", "sheet", "slides", "canvas"])
}

fn builtin_entries(permissions: &aster_execution::Permissions) -> Vec<CatalogEntry> {
    let mut entries = vec![
        CatalogEntry {
            name: "artifact_list".into(),
            description: "List artifacts in the current session.".into(),
            schema: object_schema(json!({}), &[]),
            kind: ToolKind::Builtin(Builtin::ArtifactList),
        },
        CatalogEntry {
            name: "artifact_read".into(),
            description: "Read one artifact version from the current session.".into(),
            schema: object_schema(
                json!({
                    "id": {"type": "string", "minLength": 1, "maxLength": 256},
                    "version": {"type": "integer", "minimum": 1},
                }),
                &["id"],
            ),
            kind: ToolKind::Builtin(Builtin::ArtifactRead),
        },
        CatalogEntry {
            name: "artifact_create".into(),
            description:
                "Propose a new artifact in the current session. The user must approve it in Aster before it is saved."
                    .into(),
            schema: object_schema(
                json!({
                    "title": {"type": "string", "minLength": 1, "maxLength": 512},
                    "format": {"type": "string", "enum": format_enum()},
                    "content": {"type": "string", "maxLength": MAX_ARTIFACT_BYTES},
                }),
                &["title", "format", "content"],
            ),
            kind: ToolKind::Builtin(Builtin::ArtifactCreate),
        },
        CatalogEntry {
            name: "artifact_update".into(),
            description:
                "Propose a new version of an artifact in the current session. The user must approve it in Aster before it is saved."
                    .into(),
            schema: object_schema(
                json!({
                    "id": {"type": "string", "minLength": 1, "maxLength": 256},
                    "expected": {"type": "integer", "minimum": 1},
                    "title": {"type": "string", "minLength": 1, "maxLength": 512},
                    "format": {"type": "string", "enum": format_enum()},
                    "content": {"type": "string", "maxLength": MAX_ARTIFACT_BYTES},
                }),
                &["id", "expected"],
            ),
            kind: ToolKind::Builtin(Builtin::ArtifactUpdate),
        },
        CatalogEntry {
            name: "memory_list".into(),
            description: "List memories visible to the current session.".into(),
            schema: object_schema(
                json!({
                    "query": {"type": "string", "maxLength": 512},
                    "deleted": {"type": "boolean"},
                }),
                &[],
            ),
            kind: ToolKind::Builtin(Builtin::MemoryList),
        },
        CatalogEntry {
            name: "memory_get".into(),
            description: "Read one memory visible to the current session.".into(),
            schema: object_schema(
                json!({"id": {"type": "string", "minLength": 1, "maxLength": 256}}),
                &["id"],
            ),
            kind: ToolKind::Builtin(Builtin::MemoryGet),
        },
        CatalogEntry {
            name: "memory_save".into(),
            description:
                "Propose saving a session or project memory. Host-wide memory is not available to agents because it persists across sessions. The user must approve it in Aster before it is saved."
                    .into(),
            schema: object_schema(
                json!({
                    "scope": {"type": "string", "enum": ["session", "project"]},
                    "previous": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string", "minLength": 1, "maxLength": 256},
                            "revision": {"type": "integer", "minimum": 1},
                        },
                        "required": ["id", "revision"],
                        "additionalProperties": false,
                    },
                    "title": {"type": "string", "minLength": 1, "maxLength": 160},
                    "text": {"type": "string", "minLength": 1, "maxLength": 4096},
                }),
                &["scope", "title", "text"],
            ),
            kind: ToolKind::Builtin(Builtin::MemorySave),
        },
    ];
    if permissions.read_files {
        entries.push(CatalogEntry {
            name: "file_read".into(),
            description: "Read a UTF-8 text file inside the workspace.".into(),
            schema: object_schema(
                json!({
                    "path": {"type": "string", "minLength": 1, "maxLength": 4096},
                    "line": {"type": "integer", "minimum": 1},
                    "limit": {"type": "integer", "minimum": 1},
                }),
                &["path"],
            ),
            kind: ToolKind::Builtin(Builtin::FileRead),
        });
    }
    if permissions.terminal {
        entries.push(CatalogEntry {
            name: "terminal_list".into(),
            description: "List open terminals for the current session.".into(),
            schema: object_schema(json!({}), &[]),
            kind: ToolKind::Builtin(Builtin::TerminalList),
        });
        entries.push(CatalogEntry {
            name: "terminal_read".into(),
            description: "Read the visible screen of an open session terminal.".into(),
            schema: object_schema(
                json!({"id": {"type": "string", "minLength": 1, "maxLength": 256}}),
                &["id"],
            ),
            kind: ToolKind::Builtin(Builtin::TerminalRead),
        });
    }
    if permissions.terminal && permissions.agent_commands {
        entries.push(CatalogEntry {
            name: "terminal_exec".into(),
            description:
                "Propose a one-shot shell command in the workspace root. The user must approve each command in Aster before it runs."
                    .into(),
            schema: object_schema(
                json!({
                    "command": {"type": "string", "minLength": 1, "maxLength": 65536},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 300},
                }),
                &["command"],
            ),
            kind: ToolKind::Builtin(Builtin::TerminalExec),
        });
    }
    entries
}

async fn scope_permissions(api: &Api, scope: &TaskScope) -> aster_execution::Permissions {
    let Ok(workspace) = api.db.workspace(scope.session_id.clone()).await else {
        return Default::default();
    };
    let project_access = if api.managed_project_access
        && let Some(project) = &workspace.project
    {
        let Ok(access) = api.db.project_access_override(project.clone()).await else {
            return Default::default();
        };
        Some((access, api.managed_shell.clone()))
    } else {
        None
    };
    api.execution
        .effective_permissions(&workspace.agent, project_access)
        .unwrap_or_default()
}

async fn project_access(
    api: &Api,
    session: &str,
) -> Result<
    Option<(
        Option<aster_protocol::ProjectAccess>,
        Option<std::path::PathBuf>,
    )>,
> {
    let workspace = api.db.workspace(session.to_owned()).await?;
    if api.managed_project_access
        && let Some(project) = &workspace.project
    {
        let access = api.db.project_access_override(project.clone()).await?;
        return Ok(Some((access, api.managed_shell.clone())));
    }
    Ok(None)
}

async fn workspace_call(api: &Api, session: &str, action: WorkspaceAction) -> Result<Reply> {
    let workspace = api.db.workspace(session.to_owned()).await?;
    if api.managed_project_access
        && let Some(project) = &workspace.project
    {
        let access = api.db.project_access_override(project.clone()).await?;
        return api
            .execution
            .call_project(
                session.to_owned(),
                action,
                access,
                api.managed_shell.clone(),
            )
            .await;
    }
    api.execution.call(session.to_owned(), action).await
}

fn normalize_tool_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn external_entries(external: Vec<(String, Tool)>, limit: usize) -> Vec<CatalogEntry> {
    let mut used = BTreeSet::new();
    let mut entries = Vec::new();
    for (server, tool) in external {
        if entries.len() >= limit {
            break;
        }
        let normalized = normalize_tool_name(&format!("mcp__{server}__{}", tool.name));
        let mut name = normalized.clone();
        if normalized.len() > MAX_NAME || used.contains(&name) {
            let hash =
                aster_runtime::gateway::sha256_hex(format!("{server}\0{}", tool.name).as_bytes());
            let trimmed = if normalized.len() > MAX_NAME {
                normalized[..MAX_NAME - 9].to_owned()
            } else {
                normalized
            };
            let mut width = 8;
            name = format!("{trimmed}_{}", &hash[..width]);
            while used.contains(&name) && width + 4 <= hash.len() {
                width += 4;
                name = format!("{trimmed}_{}", &hash[..width]);
            }
        }
        used.insert(name.clone());
        entries.push(CatalogEntry {
            name,
            description: format!("[MCP server {server}] {}", tool.description),
            schema: tool.schema,
            kind: ToolKind::External {
                server,
                tool: tool.name,
            },
        });
    }
    entries
}

async fn allowed_mcp_servers(api: &Api, session: &str) -> Option<BTreeSet<String>> {
    let workspace = match api.db.workspace(session.to_owned()).await {
        Ok(workspace) => workspace,
        Err(_) => return Some(BTreeSet::new()),
    };
    let project = workspace.project?;
    match api.db.project_mcp_config_strict(project).await {
        Ok(None) => None,
        Ok(Some(config)) if config.mcp_restricted => Some(config.mcp_servers.into_iter().collect()),
        Ok(Some(_)) => None,
        Err(_) => Some(BTreeSet::new()),
    }
}

async fn external_tools(api: &Api, allowed: Option<&BTreeSet<String>>) -> Vec<(String, Tool)> {
    let revision = api.mcp.revision();
    let servers = api.mcp.snapshot();
    let mut stale = Vec::new();
    {
        let cache = api.mcp_cache.lock().await;
        let now = tokio::time::Instant::now();
        for (name, server) in &servers {
            if allowed.is_some_and(|set| !set.contains(name)) {
                continue;
            }
            let fresh = cache
                .get(name)
                .is_some_and(|(fetched, _)| now.duration_since(*fetched) < MCP_CACHE_TTL);
            if !fresh {
                stale.push((name.clone(), server.clone()));
            }
        }
    }
    if !stale.is_empty() {
        let mut set = tokio::task::JoinSet::new();
        for (name, server) in stale {
            set.spawn(async move {
                let result = server.list().await;
                (name, result)
            });
        }
        let mut fetched = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok((name, Ok(tools))) = joined {
                fetched.push((name, tools));
            }
        }
        let mut cache = api.mcp_cache.lock().await;
        if api.mcp.revision() == revision {
            let now = tokio::time::Instant::now();
            for (name, tools) in fetched {
                cache.insert(name, (now, tools));
            }
        }
    }
    let servers = api.mcp.snapshot();
    let cache = api.mcp_cache.lock().await;
    let mut result = Vec::new();
    for (name, _) in &servers {
        if allowed.is_some_and(|set| !set.contains(name)) {
            continue;
        }
        if let Some((_, tools)) = cache.get(name) {
            for tool in tools {
                result.push((name.clone(), tool.clone()));
            }
        }
    }
    result
}

pub(crate) async fn invalidate_mcp_cache(api: &Api, name: &str) {
    api.mcp_cache.lock().await.remove(name);
}

async fn build_catalog(api: &Api, scope: &TaskScope) -> Vec<CatalogEntry> {
    let permissions = scope_permissions(api, scope).await;
    let mut entries = builtin_entries(&permissions);
    let remaining = MAX_TOOLS.saturating_sub(entries.len());
    let allowed = allowed_mcp_servers(api, &scope.session_id).await;
    if remaining > 0 && !api.mcp.is_empty() {
        let external = external_tools(api, allowed.as_ref()).await;
        entries.extend(external_entries(external, remaining));
    }
    entries
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApprovalDecision {
    Approved,
    Rejected,
    Interrupted,
}

async fn await_approval(api: &Api, token: &str, id: &str) -> Result<ApprovalDecision> {
    let wait = api.db.wait_approval_result(id.to_owned(), APPROVAL_TIMEOUT);
    tokio::pin!(wait);
    loop {
        tokio::select! {
            result = &mut wait => {
                return Ok(match result? {
                    Some(true) => ApprovalDecision::Approved,
                    Some(false) => ApprovalDecision::Rejected,
                    None => ApprovalDecision::Interrupted,
                });
            }
            _ = tokio::time::sleep(APPROVAL_POLL) => {
                if api.gateway.resolve(token).is_none() {
                    let _ = api.db.interrupt_approval(id.to_owned()).await;
                    return Ok(ApprovalDecision::Interrupted);
                }
            }
        }
    }
}

async fn still_live(api: &Api, scope: &TaskScope, token: &str) -> Result<bool> {
    if api.gateway.resolve(token).is_none() {
        return Ok(false);
    }
    Ok(api.db.task_state(scope.task_id.clone()).await?.as_deref() == Some("running"))
}

fn arg_str<'a>(arguments: &'a Value, key: &str) -> Result<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("missing or invalid {key}"))
}

fn optional_str<'a>(arguments: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => bail!("invalid {key}"),
    }
}

fn arg_u64(arguments: &Value, key: &str) -> Result<Option<u64>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .with_context(|| format!("invalid {key}")),
    }
}

fn parse_format(value: &str) -> Result<Format> {
    serde_json::from_value(Value::String(value.to_owned()))
        .map_err(|_| anyhow::anyhow!("invalid format"))
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Markdown => "markdown",
        Format::Text => "text",
        Format::Html => "html",
        Format::Sheet => "sheet",
        Format::Slides => "slides",
        Format::Canvas => "canvas",
    }
}

fn validate_artifact_input(title: &str, content: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.len() <= 512,
        "invalid title"
    );
    ensure!(
        content.len() <= MAX_ARTIFACT_BYTES && !content.contains('\0'),
        "expected UTF-8 artifact up to 1 MiB"
    );
    Ok(())
}

fn validate_memory_input(title: &str, text: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.len() <= 160 && !title.chars().any(char::is_control),
        "invalid note title"
    );
    ensure!(
        !text.trim().is_empty() && text.len() <= 4096 && !text.contains('\0'),
        "invalid note text"
    );
    Ok(())
}

async fn finish_plain(api: &Api, id: &str, result: &Result<Reply>) {
    let error = result.as_ref().err().map(sanitize_error);
    if let Err(error) = api.db.finish_approval_plain(id.to_owned(), error).await {
        tracing::warn!(%error, "could not record gateway approval result");
    }
}

async fn call_tool(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    params: &Value,
) -> std::result::Result<Value, (i64, String)> {
    let Some(object) = params.as_object() else {
        return Err((-32602, "params must be an object".into()));
    };
    let Some(name) = object.get("name").and_then(Value::as_str) else {
        return Err((-32602, "missing tool name".into()));
    };
    let arguments = match object.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(_) => return Err((-32602, "arguments must be an object".into())),
    };
    if arguments
        .as_object()
        .is_some_and(|map| map.contains_key("session"))
    {
        return Err((-32602, "cross-session parameters are not allowed".into()));
    }
    let catalog = build_catalog(api, scope).await;
    let Some(entry) = catalog.into_iter().find(|entry| entry.name == name) else {
        if let Some(allowed) = allowed_mcp_servers(api, &scope.session_id).await
            && api.mcp.names().iter().any(|server| {
                !allowed.contains(server)
                    && name.starts_with(&format!("mcp__{}__", normalize_tool_name(server)))
            })
        {
            return Err((-32602, "该项目未授权此 MCP 服务".into()));
        }
        return Err((-32602, "unknown tool".into()));
    };
    let outcome = match entry.kind {
        ToolKind::Builtin(kind) => match run_builtin(api, scope, token, kind, &arguments).await {
            Ok(outcome) => outcome,
            Err(error) => Outcome::error(sanitize_error(&error)),
        },
        ToolKind::External { server, tool } => {
            match invoke_external(api, scope, token, &server, &tool, arguments).await {
                Ok(outcome) => outcome,
                Err(error) => Outcome::error(sanitize_error(&error)),
            }
        }
    };
    Ok(json!({
        "content": [{"type": "text", "text": outcome.text}],
        "isError": outcome.is_error,
    }))
}

async fn run_builtin(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    kind: Builtin,
    arguments: &Value,
) -> Result<Outcome> {
    match kind {
        Builtin::ArtifactList => artifact_list(api, scope).await,
        Builtin::ArtifactRead => artifact_read(api, scope, arguments).await,
        Builtin::ArtifactCreate => artifact_create(api, scope, token, arguments).await,
        Builtin::ArtifactUpdate => artifact_update(api, scope, token, arguments).await,
        Builtin::MemoryList => memory_list(api, scope, arguments).await,
        Builtin::MemoryGet => memory_get(api, scope, arguments).await,
        Builtin::MemorySave => memory_save(api, scope, token, arguments).await,
        Builtin::FileRead => file_read(api, scope, arguments).await,
        Builtin::TerminalList => terminal_list(api, scope).await,
        Builtin::TerminalRead => terminal_read(api, scope, arguments).await,
        Builtin::TerminalExec => terminal_exec(api, scope, token, arguments).await,
    }
}

async fn artifact_list(api: &Api, scope: &TaskScope) -> Result<Outcome> {
    let actor = format!("agent:{}", scope.agent);
    let Reply::Artifacts(items) = api
        .db
        .artifact(
            actor,
            ArtifactAction::List {
                session: Some(scope.session_id.clone()),
            },
        )
        .await?
    else {
        bail!("unexpected artifact response");
    };
    Ok(Outcome::ok(
        json!({"artifacts": items, "truncated": false}).to_string(),
    ))
}

fn clip_artifact_content(content: &str) -> (String, bool) {
    const BUDGET: usize = MAX_OUTPUT - 16 * 1024;
    if content.len() <= BUDGET {
        return (content.to_owned(), false);
    }
    let mut end = BUDGET - TRUNCATION_MARKER.len();
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    let mut clipped = content[..end].to_owned();
    clipped.push_str(TRUNCATION_MARKER);
    (clipped, true)
}

async fn artifact_read(api: &Api, scope: &TaskScope, arguments: &Value) -> Result<Outcome> {
    let id = arg_str(arguments, "id")?;
    let version = match arg_u64(arguments, "version")? {
        Some(value) => {
            let version = u32::try_from(value).context("invalid version")?;
            ensure!(version >= 1, "invalid version");
            Some(version)
        }
        None => None,
    };
    let actor = format!("agent:{}", scope.agent);
    let Reply::Revision(revision) = api
        .db
        .artifact(
            actor,
            ArtifactAction::Read {
                id: id.to_owned(),
                version,
            },
        )
        .await?
    else {
        bail!("unexpected artifact response");
    };
    ensure!(
        revision.artifact.session == scope.session_id,
        "artifact is not in this session"
    );
    let (content, truncated) = clip_artifact_content(&revision.content);
    let payload = json!({
        "artifact": revision.artifact,
        "content": content,
        "comments": revision.comments,
        "truncated": truncated,
    })
    .to_string();
    Ok(Outcome::ok(payload))
}

async fn artifact_create(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    arguments: &Value,
) -> Result<Outcome> {
    let title = arg_str(arguments, "title")?;
    let format_text = arg_str(arguments, "format")?;
    let content = arg_str(arguments, "content")?;
    let format = parse_format(format_text)?;
    validate_artifact_input(title, content)?;
    let details = json!({
        "action": "create",
        "title": title,
        "format": format_text,
        "bytes": content.len(),
        "sha256": aster_runtime::gateway::sha256_hex(content.as_bytes()),
        "preview": preview(content, PREVIEW_CHARS),
    });
    let approval = api
        .db
        .create_approval(
            scope.session_id.clone(),
            "artifact".into(),
            details.to_string(),
            Some(scope.task_id.clone()),
        )
        .await?;
    match await_approval(api, token, &approval.id).await? {
        ApprovalDecision::Approved => {}
        ApprovalDecision::Rejected => return Ok(Outcome::error("Rejected by user")),
        ApprovalDecision::Interrupted => {
            return Ok(Outcome::error("Approval expired or task ended"));
        }
    }
    if !still_live(api, scope, token).await? {
        api.db
            .finish_approval_plain(approval.id.clone(), Some("task no longer running".into()))
            .await?;
        return Ok(Outcome::error(
            "Task ended before the artifact could be written",
        ));
    }
    let actor = format!("agent:{}", scope.agent);
    let saved = api
        .db
        .artifact(
            actor,
            ArtifactAction::Save {
                session: scope.session_id.clone(),
                id: None,
                expected: 0,
                title: title.to_owned(),
                format,
                content: content.to_owned(),
            },
        )
        .await;
    finish_plain(api, &approval.id, &saved).await;
    match saved {
        Ok(Reply::Revision(revision)) => Ok(Outcome::ok(
            json!({"artifact": revision.artifact}).to_string(),
        )),
        Ok(_) => Ok(Outcome::error("unexpected artifact response")),
        Err(error) => Ok(Outcome::error(sanitize_error(&error))),
    }
}

async fn artifact_update(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    arguments: &Value,
) -> Result<Outcome> {
    let id = arg_str(arguments, "id")?;
    let expected_raw = arg_u64(arguments, "expected")?.context("missing expected version")?;
    let expected = u32::try_from(expected_raw).context("invalid expected version")?;
    ensure!(expected >= 1, "invalid expected version");
    let actor = format!("agent:{}", scope.agent);
    let Reply::Revision(current) = api
        .db
        .artifact(
            actor.clone(),
            ArtifactAction::Read {
                id: id.to_owned(),
                version: Some(expected),
            },
        )
        .await?
    else {
        bail!("unexpected artifact response");
    };
    ensure!(
        current.artifact.session == scope.session_id,
        "artifact is not in this session"
    );
    let title = optional_str(arguments, "title")?.unwrap_or(&current.artifact.title);
    let format = match optional_str(arguments, "format")? {
        Some(value) => parse_format(value)?,
        None => current.artifact.format,
    };
    let content = optional_str(arguments, "content")?.unwrap_or(&current.content);
    validate_artifact_input(title, content)?;
    let details = json!({
        "action": "update",
        "id": id,
        "expected": expected,
        "title": title,
        "format": format_name(format),
        "bytes": content.len(),
        "sha256": aster_runtime::gateway::sha256_hex(content.as_bytes()),
        "before": preview(&current.content, PREVIEW_CHARS),
        "after": preview(content, PREVIEW_CHARS),
    });
    let approval = api
        .db
        .create_approval(
            scope.session_id.clone(),
            "artifact".into(),
            details.to_string(),
            Some(scope.task_id.clone()),
        )
        .await?;
    match await_approval(api, token, &approval.id).await? {
        ApprovalDecision::Approved => {}
        ApprovalDecision::Rejected => return Ok(Outcome::error("Rejected by user")),
        ApprovalDecision::Interrupted => {
            return Ok(Outcome::error("Approval expired or task ended"));
        }
    }
    if !still_live(api, scope, token).await? {
        api.db
            .finish_approval_plain(approval.id.clone(), Some("task no longer running".into()))
            .await?;
        return Ok(Outcome::error(
            "Task ended before the artifact could be written",
        ));
    }
    let saved = api
        .db
        .artifact(
            actor,
            ArtifactAction::Save {
                session: scope.session_id.clone(),
                id: Some(id.to_owned()),
                expected,
                title: title.to_owned(),
                format,
                content: content.to_owned(),
            },
        )
        .await;
    finish_plain(api, &approval.id, &saved).await;
    match saved {
        Ok(Reply::Revision(revision)) => Ok(Outcome::ok(
            json!({"artifact": revision.artifact}).to_string(),
        )),
        Ok(_) => Ok(Outcome::error("unexpected artifact response")),
        Err(error) => Ok(Outcome::error(sanitize_error(&error))),
    }
}

async fn memory_list(api: &Api, scope: &TaskScope, arguments: &Value) -> Result<Outcome> {
    let query = optional_str(arguments, "query")?.unwrap_or("").to_owned();
    ensure!(query.len() <= 512, "search too long");
    let deleted = match arguments.get("deleted") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => bail!("invalid deleted flag"),
    };
    let actor = format!("agent:{}", scope.agent);
    let Reply::Memories(items) = api
        .db
        .context_call(
            actor,
            Call::Memory {
                session: scope.session_id.clone(),
                action: MemoryAction::List { query, deleted },
            },
        )
        .await?
    else {
        bail!("unexpected memory response");
    };
    Ok(Outcome::ok(json!({"memories": items}).to_string()))
}

async fn memory_get(api: &Api, scope: &TaskScope, arguments: &Value) -> Result<Outcome> {
    let id = arg_str(arguments, "id")?;
    let actor = format!("agent:{}", scope.agent);
    let Reply::Memory(note) = api
        .db
        .context_call(
            actor,
            Call::Memory {
                session: scope.session_id.clone(),
                action: MemoryAction::Get { id: id.to_owned() },
            },
        )
        .await?
    else {
        bail!("unexpected memory response");
    };
    Ok(Outcome::ok(json!({"memory": note}).to_string()))
}

fn parse_memory_previous(arguments: &Value) -> Result<Option<MemoryRef>> {
    match arguments.get("previous") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => {
            let id = map
                .get("id")
                .and_then(Value::as_str)
                .context("invalid previous memory")?;
            let revision = map
                .get("revision")
                .and_then(Value::as_i64)
                .context("invalid previous memory")?;
            ensure!(revision >= 1, "invalid previous memory");
            Ok(Some(MemoryRef {
                id: id.to_owned(),
                revision,
            }))
        }
        Some(_) => bail!("invalid previous memory"),
    }
}

async fn memory_save(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    arguments: &Value,
) -> Result<Outcome> {
    let scope_text = arg_str(arguments, "scope")?;
    let memory_scope = match scope_text {
        "session" => MemoryScope::Session,
        "project" => MemoryScope::Project,
        "host" => bail!("host memory is not available to agents"),
        _ => bail!("invalid memory scope"),
    };
    let title = arg_str(arguments, "title")?;
    let text = arg_str(arguments, "text")?;
    validate_memory_input(title, text)?;
    if memory_scope == MemoryScope::Project {
        let workspace = api.db.workspace(scope.session_id.clone()).await?;
        let root = api.execution.workspace_root(&workspace).await?;
        ensure!(
            !root.as_os_str().is_empty(),
            "project memory is unavailable"
        );
    }
    let previous = parse_memory_previous(arguments)?;
    let details = json!({
        "action": "save",
        "scope": scope_text,
        "title": title,
        "bytes": text.len(),
        "text_preview": preview(text, PREVIEW_CHARS),
    });
    let approval = api
        .db
        .create_approval(
            scope.session_id.clone(),
            "memory".into(),
            details.to_string(),
            Some(scope.task_id.clone()),
        )
        .await?;
    match await_approval(api, token, &approval.id).await? {
        ApprovalDecision::Approved => {}
        ApprovalDecision::Rejected => return Ok(Outcome::error("Rejected by user")),
        ApprovalDecision::Interrupted => {
            return Ok(Outcome::error("Approval expired or task ended"));
        }
    }
    if !still_live(api, scope, token).await? {
        api.db
            .finish_approval_plain(approval.id.clone(), Some("task no longer running".into()))
            .await?;
        return Ok(Outcome::error(
            "Task ended before the memory could be written",
        ));
    }
    let actor = format!("agent:{}", scope.agent);
    let saved = api
        .db
        .context_call(
            actor,
            Call::Memory {
                session: scope.session_id.clone(),
                action: MemoryAction::Save {
                    scope: memory_scope,
                    previous,
                    title: title.to_owned(),
                    text: text.to_owned(),
                },
            },
        )
        .await;
    finish_plain(api, &approval.id, &saved).await;
    match saved {
        Ok(Reply::Memory(note)) => Ok(Outcome::ok(json!({"memory": note}).to_string())),
        Ok(_) => Ok(Outcome::error("unexpected memory response")),
        Err(error) => Ok(Outcome::error(sanitize_error(&error))),
    }
}

async fn file_read(api: &Api, scope: &TaskScope, arguments: &Value) -> Result<Outcome> {
    let permissions = scope_permissions(api, scope).await;
    ensure!(
        permissions.read_files,
        "file reads are disabled for this agent"
    );
    let path = arg_str(arguments, "path")?;
    let line = arg_u64(arguments, "line")?.unwrap_or(1);
    let limit = arg_u64(arguments, "limit")?.unwrap_or(u64::MAX);
    ensure!(line >= 1, "line numbers are one-based");
    ensure!(limit >= 1, "limit must be positive");
    let Reply::Text(content) = workspace_call(
        api,
        &scope.session_id,
        WorkspaceAction::Read {
            path: path.to_owned(),
        },
    )
    .await?
    else {
        bail!("unexpected file response");
    };
    let selected: String = content
        .split_inclusive('\n')
        .skip(usize::try_from(line - 1).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect();
    let (content, truncated) = clip_text(&selected);
    Ok(Outcome::ok(
        json!({"path": path, "content": content, "truncated": truncated}).to_string(),
    ))
}

async fn terminal_list(api: &Api, scope: &TaskScope) -> Result<Outcome> {
    let permissions = scope_permissions(api, scope).await;
    ensure!(permissions.terminal, "terminal is disabled for this agent");
    let Reply::Terminals(ids) =
        workspace_call(api, &scope.session_id, WorkspaceAction::Terminals).await?
    else {
        bail!("unexpected terminal response");
    };
    Ok(Outcome::ok(json!({"terminals": ids}).to_string()))
}

async fn terminal_read(api: &Api, scope: &TaskScope, arguments: &Value) -> Result<Outcome> {
    let permissions = scope_permissions(api, scope).await;
    ensure!(permissions.terminal, "terminal is disabled for this agent");
    let id = arg_str(arguments, "id")?;
    let Reply::TerminalScreen {
        id, lines, closed, ..
    } = workspace_call(
        api,
        &scope.session_id,
        WorkspaceAction::TerminalScreen { id: id.to_owned() },
    )
    .await?
    else {
        bail!("unexpected terminal response");
    };
    let mut lines = lines;
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let (text, truncated) = clip_text(&lines.join("\n"));
    Ok(Outcome::ok(
        json!({"id": id, "lines": text, "truncated": truncated, "closed": closed}).to_string(),
    ))
}

async fn terminal_exec(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    arguments: &Value,
) -> Result<Outcome> {
    let permissions = scope_permissions(api, scope).await;
    ensure!(
        permissions.terminal && permissions.agent_commands,
        "agent commands are disabled for this agent"
    );
    let command = arg_str(arguments, "command")?;
    ensure!(
        !command.trim().is_empty() && command.len() <= 65536 && !command.contains('\0'),
        "invalid command"
    );
    let timeout_secs = arg_u64(arguments, "timeout_secs")?.unwrap_or(60);
    ensure!(
        (1..=300).contains(&timeout_secs),
        "timeout_secs must be between 1 and 300"
    );
    let workspace = api.db.workspace(scope.session_id.clone()).await?;
    let root = api.execution.workspace_root(&workspace).await?;
    let details = json!({
        "command": command,
        "cwd": root.to_string_lossy(),
        "timeout_secs": timeout_secs,
    });
    let approval = api
        .db
        .create_approval(
            scope.session_id.clone(),
            "command".into(),
            details.to_string(),
            Some(scope.task_id.clone()),
        )
        .await?;
    match await_approval(api, token, &approval.id).await? {
        ApprovalDecision::Approved => {}
        ApprovalDecision::Rejected => return Ok(Outcome::error("Rejected by user")),
        ApprovalDecision::Interrupted => {
            return Ok(Outcome::error("Approval expired or task ended"));
        }
    }
    if !still_live(api, scope, token).await? {
        api.db
            .finish_approval_plain(approval.id.clone(), Some("task no longer running".into()))
            .await?;
        return Ok(Outcome::error("Task ended before the command could run"));
    }
    let project_access = project_access(api, &scope.session_id).await?;
    let result = api
        .execution
        .agent_command(
            scope.session_id.clone(),
            command.to_owned(),
            timeout_secs,
            project_access,
        )
        .await;
    let error = result.as_ref().err().map(sanitize_error);
    if let Err(finish_error) = api.db.finish_approval(approval.id.clone(), error).await {
        tracing::warn!(%finish_error, "could not record command approval result");
    }
    match result {
        Ok(output) => {
            let (stdout, out_clipped) = clip_text(&output.stdout);
            let (stderr, err_clipped) = clip_text(&output.stderr);
            let truncated = output.truncated || out_clipped || err_clipped;
            Ok(Outcome::ok(
                json!({
                    "exit_code": output.exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "truncated": truncated,
                    "timed_out": output.timed_out,
                })
                .to_string(),
            ))
        }
        Err(error) => Ok(Outcome::error(sanitize_error(&error))),
    }
}

async fn invoke_external(
    api: &Api,
    scope: &TaskScope,
    token: &str,
    server: &str,
    tool: &str,
    arguments: Value,
) -> Result<Outcome> {
    if let Some(allowed) = allowed_mcp_servers(api, &scope.session_id).await {
        ensure!(allowed.contains(server), "该项目未授权此 MCP 服务");
    }
    let service = api.mcp.get(server).context("unknown MCP server")?;
    let definition = service.check(tool, &arguments).await?;
    let details = json!({
        "server": server,
        "destination": service.destination()?,
        "protocol": definition.revision,
        "tool": tool,
        "arguments": arguments,
        "description": definition.tool.description,
        "mirrored_headers": service.mirrored_headers(&definition, &arguments)?,
    });
    let gate = api
        .db
        .create_approval(
            scope.session_id.clone(),
            "mcp".into(),
            details.to_string(),
            Some(scope.task_id.clone()),
        )
        .await?;
    match await_approval(api, token, &gate.id).await? {
        ApprovalDecision::Approved => {}
        ApprovalDecision::Rejected => return Ok(Outcome::error("Rejected by user")),
        ApprovalDecision::Interrupted => {
            return Ok(Outcome::error("Approval expired or task ended"));
        }
    }
    if !still_live(api, scope, token).await? {
        api.db
            .finish_approval_plain(gate.id.clone(), Some("task no longer running".into()))
            .await?;
        return Ok(Outcome::error("Task ended before the tool could run"));
    }
    api.db
        .terminal_event(scope.session_id.clone(), "ToolCallStarted", gate.id.clone())
        .await?;
    let result = match service.invoke(&definition, &arguments).await {
        Ok(result) => result,
        Err(_) => json!({
            "isError": true,
            "content": [{"type": "text", "text": "MCP call failed or tool definition changed"}],
        }),
    };
    api.db.tool_result(gate.id.clone(), result.clone()).await?;
    Ok(mcp_outcome(&result))
}

fn mcp_outcome(result: &Value) -> Outcome {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut parts = Vec::new();
    if let Some(blocks) = result.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => parts.push(
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                ),
                Some(kind) => parts.push(format!("[{kind} omitted]")),
                None => parts.push("[content omitted]".into()),
            }
        }
    }
    let text = if parts.is_empty() {
        "(empty)".to_owned()
    } else {
        parts.join("\n")
    };
    let (text, _) = clip_text(&text);
    Outcome { text, is_error }
}
