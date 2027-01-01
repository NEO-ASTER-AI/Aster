#![cfg(unix)]
//! End-to-end coverage for advanced MCP administration (custom HTTP headers,
//! stdio environment files, OAuth 2.1 PKCE + refresh) and the configurable
//! public remote skill catalog. Runs against the real server binary with a
//! local axum mock OAuth/MCP/catalog server.
use aster_host::{Host, HostRuntime};
use aster_protocol::{Call, ExtensionAction as Op, McpEndpointInput, Reply, SecretString, Skill};
use axum::{
    Json, Router,
    extract::{Form, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const MOCK_PEER: &str = r#"
import json, os, sys
for line in sys.stdin:
    m = json.loads(line)
    if m["method"] == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"env","version":"1"}}}), flush=True)
    elif m["method"] == "notifications/initialized":
        pass
    elif m["method"] == "tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"tools":[{"name":"env","description":"env","inputSchema":{"type":"object","properties":{}}}]}}), flush=True)
    elif m["method"] == "tools/call":
        assert "ASTER_TOKEN" not in os.environ
        text = os.environ.get("CUSTOM_ENV", "") + "|" + os.environ.get("SECOND_ENV", "")
        print(json.dumps({"jsonrpc":"2.0","id":m["id"],"result":{"content":[{"type":"text","text":text}]}}), flush=True)
"#;

struct Fixture {
    dir: tempfile::TempDir,
    process: Child,
    url: String,
    token: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Fixture {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(dir.path().join("env_peer.py"), MOCK_PEER).unwrap();
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let token = Uuid::new_v4().to_string();
        std::fs::write(
            dir.path().join("config.toml"),
            format!(
                r#"listen="{addr}"
database="runtime.sqlite"
parallel=2
[access.text]
read_files=true
write_files=true
[agents.text]
program="/bin/sh"
args=["-c", 'cat; sleep 0.25; printf done']
protocol="text"
cwd="{}"
timeout_secs=5
[mcp.static_peer]
program="/bin/cat"
args=[]
cwd="/"
"#,
                project.display()
            ),
        )
        .unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_aster-server"))
            .current_dir(dir.path())
            .env("ASTER_TOKEN", &token)
            .arg("config.toml")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let server = Self {
            dir,
            process,
            url: format!("http://{addr}"),
            token,
        };
        let host = server.host();
        timeout(Duration::from_secs(10), async {
            while host.call(Call::Status).await.is_err() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("server did not become ready");
        server
    }

    fn host(&self) -> Host {
        Host::new(&self.url, self.token.clone()).unwrap()
    }

    async fn session(&self) -> String {
        let Reply::Session(session) = self
            .host()
            .call(Call::Create {
                title: "advanced mcp".into(),
                agent: "text".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!("expected a session")
        };
        session.id
    }

    async fn ext(&self, action: Op) -> Result<Reply, String> {
        self.host()
            .call(Call::Extension { action })
            .await
            .map_err(|error| format!("{error:?}"))
    }

    async fn ext_ok(&self, action: Op) -> Reply {
        self.ext(action).await.expect("extension call failed")
    }

    async fn tools(&self, server: &str) -> Vec<String> {
        match self
            .ext(Op::Tools {
                server: server.into(),
            })
            .await
            .expect("tools call failed")
        {
            Reply::Tools(tools) => tools.into_iter().map(|tool| tool.name).collect(),
            other => panic!("expected tools reply, got {other:?}"),
        }
    }

    async fn invoke(&self, server: &str, tool: &str, arguments: Value, session: &str) -> Value {
        let Reply::Approval(gate) = self
            .ext(Op::Invoke {
                server: server.into(),
                tool: tool.into(),
                arguments,
                session: session.into(),
            })
            .await
            .expect("invoke failed")
        else {
            panic!("expected an approval gate")
        };
        self.host()
            .call(Call::Decide {
                id: gate.id.clone(),
                allow: true,
            })
            .await
            .unwrap();
        timeout(Duration::from_secs(20), async {
            loop {
                if let Ok(Reply::ToolResult(result)) = self
                    .ext(Op::Result {
                        approval: gate.id.clone(),
                    })
                    .await
                {
                    return result;
                }
                sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("tool result timed out")
    }

    fn token_dir(&self) -> PathBuf {
        self.dir.path().join("mcp-tokens")
    }

    fn db_spec(&self, name: &str) -> String {
        let db = self.dir.path().join("runtime.sqlite");
        let script = format!(
            "import sqlite3,sys\nc=sqlite3.connect({:?})\nrow=c.execute('SELECT spec FROM mcp_servers WHERE name=?', ({:?},)).fetchone()\nprint(row[0] if row else '')\n",
            db.to_str().unwrap(),
            name
        );
        let output = Command::new("/usr/bin/python3")
            .arg("-c")
            .arg(script)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
}

fn hashed(name: &str, suffix: &str) -> PathBuf {
    PathBuf::from(format!(
        "{}.{suffix}",
        aster_runtime::gateway::sha256_hex(name.as_bytes())
    ))
}

fn assert_private(path: &Path) {
    let metadata = std::fs::symlink_metadata(path).unwrap();
    assert!(metadata.is_file(), "{} is not a file", path.display());
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o600,
        "{} must be owner-only",
        path.display()
    );
}

#[derive(Clone)]
struct CodeEntry {
    challenge: String,
    redirect_uri: String,
    client_id: String,
}

struct MockState {
    base: String,
    oauth_required: bool,
    required_header: Option<(String, String)>,
    current_access: Mutex<String>,
    current_refresh: Mutex<String>,
    codes: Mutex<HashMap<String, CodeEntry>>,
    register_calls: AtomicUsize,
    authorize_calls: AtomicUsize,
    refresh_calls: AtomicUsize,
    issued: AtomicUsize,
    calls: Mutex<Vec<String>>,
    catalog_fail: AtomicBool,
    catalog: String,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            base: String::new(),
            oauth_required: false,
            required_header: None,
            current_access: Mutex::new(String::new()),
            current_refresh: Mutex::new(String::new()),
            codes: Mutex::new(HashMap::new()),
            register_calls: AtomicUsize::new(0),
            authorize_calls: AtomicUsize::new(0),
            refresh_calls: AtomicUsize::new(0),
            issued: AtomicUsize::new(0),
            calls: Mutex::new(Vec::new()),
            catalog_fail: AtomicBool::new(false),
            catalog: String::new(),
        }
    }
}

fn json_response(status: StatusCode, body: Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn authorized(state: &MockState, headers: &HeaderMap) -> bool {
    if let Some((name, value)) = &state.required_header {
        let ok = headers
            .get(name.as_str())
            .and_then(|value| value.to_str().ok())
            == Some(value.as_str());
        if !ok {
            return false;
        }
    }
    if state.oauth_required {
        let token = state.current_access.lock().unwrap().clone();
        let expected = format!("Bearer {token}");
        let ok = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            == Some(expected.as_str());
        if !ok {
            return false;
        }
    }
    true
}

async fn mock_get_mcp(State(state): State<Arc<MockState>>, headers: HeaderMap) -> Response {
    if authorized(&state, &headers) {
        return (StatusCode::METHOD_NOT_ALLOWED, "use POST").into_response();
    }
    let mut response = (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    let metadata = format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"",
        state.base
    );
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, metadata.parse().unwrap());
    response
}

async fn mock_post_mcp(
    State(state): State<Arc<MockState>>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> Response {
    if !authorized(&state, &headers) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let method = message["method"].as_str().unwrap_or_default();
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    if method == "notifications/initialized" || message.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "mock", "version": "1"},
        }),
        "tools/list" => json!({
            "tools": [{
                "name": "echo",
                "description": "echo",
                "inputSchema": {
                    "type": "object",
                    "properties": {"text": {"type": "string"}},
                    "required": ["text"],
                    "additionalProperties": false,
                }
            }]
        }),
        "tools/call" => {
            let text = message["params"]["arguments"]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            state.calls.lock().unwrap().push(text.clone());
            json!({"content": [{"type": "text", "text": format!("echo:{text}")}]})
        }
        _ => {
            return json_response(
                StatusCode::OK,
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown"}}),
            );
        }
    };
    json_response(
        StatusCode::OK,
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

async fn mock_protected_resource(State(state): State<Arc<MockState>>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "resource": format!("{}/mcp", state.base),
            "authorization_servers": [state.base],
            "bearer_methods_supported": ["header"],
        }),
    )
}

async fn mock_authorization_server(State(state): State<Arc<MockState>>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "issuer": state.base,
            "authorization_endpoint": format!("{}/authorize", state.base),
            "token_endpoint": format!("{}/token", state.base),
            "registration_endpoint": format!("{}/register", state.base),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
        }),
    )
}

async fn mock_register(State(state): State<Arc<MockState>>, Json(body): Json<Value>) -> Response {
    state.register_calls.fetch_add(1, Ordering::SeqCst);
    let redirects_ok = body["redirect_uris"].as_array().is_some_and(|values| {
        values.len() == 1
            && values[0]
                .as_str()
                .is_some_and(|value| value.starts_with("http://127.0.0.1:"))
    });
    let grants_ok = body["grant_types"].as_array().is_some_and(|values| {
        values.iter().any(|value| value == "authorization_code")
            && values.iter().any(|value| value == "refresh_token")
    });
    let responses_ok = body["response_types"]
        .as_array()
        .is_some_and(|values| values.iter().any(|value| value == "code"));
    if body["client_name"] != "Aster"
        || body["token_endpoint_auth_method"] != "none"
        || !redirects_ok
        || !grants_ok
        || !responses_ok
    {
        return (StatusCode::BAD_REQUEST, "invalid registration").into_response();
    }
    json_response(
        StatusCode::CREATED,
        json!({
            "client_id": "aster-client",
            "redirect_uris": body["redirect_uris"],
            "token_endpoint_auth_method": "none",
        }),
    )
}

async fn mock_authorize(
    State(state): State<Arc<MockState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    state.authorize_calls.fetch_add(1, Ordering::SeqCst);
    let client_id = params.get("client_id").cloned().unwrap_or_default();
    let redirect_uri = params.get("redirect_uri").cloned().unwrap_or_default();
    let state_param = params.get("state").cloned().unwrap_or_default();
    let challenge = params.get("code_challenge").cloned().unwrap_or_default();
    let method = params
        .get("code_challenge_method")
        .cloned()
        .unwrap_or_default();
    let ok = client_id == "aster-client"
        && params.get("response_type").map(String::as_str) == Some("code")
        && redirect_uri.starts_with("http://127.0.0.1:")
        && !state_param.is_empty()
        && method == "S256"
        && challenge.len() == 43;
    if !ok {
        return (StatusCode::BAD_REQUEST, "invalid authorize request").into_response();
    }
    let sequence = state.issued.fetch_add(1, Ordering::SeqCst) + 1;
    let code = format!("code-{sequence}");
    state.codes.lock().unwrap().insert(
        code.clone(),
        CodeEntry {
            challenge,
            redirect_uri: redirect_uri.clone(),
            client_id,
        },
    );
    let target = format!("{redirect_uri}?code={code}&state={state_param}");
    let mut response = StatusCode::FOUND.into_response();
    response
        .headers_mut()
        .insert(header::LOCATION, target.parse().unwrap());
    response
}

async fn mock_token(
    State(state): State<Arc<MockState>>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match form.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let code = form.get("code").cloned().unwrap_or_default();
            let Some(entry) = state.codes.lock().unwrap().remove(&code) else {
                return json_response(StatusCode::BAD_REQUEST, json!({"error": "invalid_grant"}));
            };
            let verifier = form.get("code_verifier").cloned().unwrap_or_default();
            let challenge = aster_mcp::oauth::challenge(&verifier);
            let ok = challenge == entry.challenge
                && form.get("client_id") == Some(&entry.client_id)
                && form.get("redirect_uri") == Some(&entry.redirect_uri);
            if !ok {
                return json_response(StatusCode::BAD_REQUEST, json!({"error": "invalid_grant"}));
            }
            let sequence = state.issued.fetch_add(1, Ordering::SeqCst) + 1;
            let access = format!("access-{sequence}");
            let refresh = format!("refresh-{sequence}");
            *state.current_access.lock().unwrap() = access.clone();
            *state.current_refresh.lock().unwrap() = refresh.clone();
            json_response(
                StatusCode::OK,
                json!({
                    "access_token": access,
                    "token_type": "Bearer",
                    "expires_in": 3600,
                    "refresh_token": refresh,
                }),
            )
        }
        Some("refresh_token") => {
            let provided = form.get("refresh_token").cloned().unwrap_or_default();
            let expected = state.current_refresh.lock().unwrap().clone();
            if provided.is_empty() || provided != expected {
                return json_response(StatusCode::BAD_REQUEST, json!({"error": "invalid_grant"}));
            }
            state.refresh_calls.fetch_add(1, Ordering::SeqCst);
            let sequence = state.issued.fetch_add(1, Ordering::SeqCst) + 1;
            let access = format!("access-{sequence}");
            *state.current_access.lock().unwrap() = access.clone();
            json_response(
                StatusCode::OK,
                json!({
                    "access_token": access,
                    "token_type": "Bearer",
                    "expires_in": 3600,
                }),
            )
        }
        _ => json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "unsupported_grant_type"}),
        ),
    }
}

async fn mock_catalog(State(state): State<Arc<MockState>>) -> Response {
    if state.catalog_fail.load(Ordering::SeqCst) {
        return (StatusCode::SERVICE_UNAVAILABLE, "offline").into_response();
    }
    json_response(
        StatusCode::OK,
        serde_json::from_str(&state.catalog).unwrap_or(Value::Null),
    )
}

async fn start_mock(configure: impl FnOnce(&mut MockState)) -> (Arc<MockState>, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let mut state = MockState {
        base: base.clone(),
        ..Default::default()
    };
    configure(&mut state);
    let state = Arc::new(state);
    let router = Router::new()
        .route("/mcp", get(mock_get_mcp).post(mock_post_mcp))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(mock_protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(mock_protected_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(mock_authorization_server),
        )
        .route(
            "/.well-known/openid-configuration",
            get(mock_authorization_server),
        )
        .route("/register", post(mock_register))
        .route("/authorize", get(mock_authorize))
        .route("/token", post(mock_token))
        .route("/catalog.json", get(mock_catalog))
        .with_state(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (state, base)
}

fn catalog_skill(name: &str, version: u32) -> Skill {
    Skill {
        name: name.into(),
        version,
        description: format!("Remote {name}"),
        instructions: format!("Run {name} with the given input."),
    }
}

fn catalog_body() -> String {
    let review = catalog_skill("remote-review", 1);
    let digest = aster_runtime::gateway::sha256_hex(&serde_json::to_vec(&review).unwrap());
    json!({
        "packages": [
            {
                "name": review.name,
                "version": review.version,
                "description": review.description,
                "instructions": review.instructions,
                "category": "开发",
                "digest": digest,
            },
            {
                "name": "remote-brief",
                "version": 2,
                "description": "Remote brief",
                "instructions": "Summarize the input briefly.",
            },
            {
                "name": "remote-bad",
                "version": 1,
                "description": "Bad digest",
                "instructions": "Should be skipped.",
                "digest": "deadbeef",
            },
        ]
    })
    .to_string()
}

#[tokio::test]
async fn advanced_http_headers_are_private_and_used_for_tools_and_invoke() {
    let (state, base) = start_mock(|state| {
        state.required_header = Some(("x-api-key".into(), "header-secret-123".into()));
    })
    .await;
    let server = Fixture::start().await;

    // Cross-transport and invalid header input are rejected before writing anything.
    let bad_env = server
        .ext(Op::AddServerAdvanced {
            name: "cross".into(),
            endpoint: McpEndpointInput::Http {
                url: format!("{base}/mcp"),
            },
            secret: None,
            extra_headers: vec![],
            extra_env: vec![("API_KEY".into(), SecretString::new("v".to_owned()))],
        })
        .await;
    assert!(bad_env.is_err());
    let bad_headers = server
        .ext(Op::AddServerAdvanced {
            name: "cross".into(),
            endpoint: McpEndpointInput::Stdio {
                command: "/usr/bin/python3 env_peer.py".into(),
            },
            secret: None,
            extra_headers: vec![("X-Api-Key".into(), SecretString::new("v".to_owned()))],
            extra_env: vec![],
        })
        .await;
    assert!(bad_headers.is_err());
    let bad_name = server
        .ext(Op::AddServerAdvanced {
            name: "cross".into(),
            endpoint: McpEndpointInput::Http {
                url: format!("{base}/mcp"),
            },
            secret: None,
            extra_headers: vec![("Bad Name".into(), SecretString::new("v".to_owned()))],
            extra_env: vec![],
        })
        .await;
    assert!(bad_name.is_err());
    let conflict = server
        .ext(Op::AddServerAdvanced {
            name: "cross".into(),
            endpoint: McpEndpointInput::Http {
                url: format!("{base}/mcp"),
            },
            secret: Some(SecretString::new("bearer-secret".to_owned())),
            extra_headers: vec![(
                "Authorization".into(),
                SecretString::new("Bearer other".to_owned()),
            )],
            extra_env: vec![],
        })
        .await;
    assert!(conflict.is_err());
    let reserved = server
        .ext(Op::AddServerAdvanced {
            name: "static_peer".into(),
            endpoint: McpEndpointInput::Http {
                url: format!("{base}/mcp"),
            },
            secret: None,
            extra_headers: vec![],
            extra_env: vec![],
        })
        .await;
    assert!(reserved.is_err());

    let Reply::Services(services) = server
        .ext_ok(Op::AddServerAdvanced {
            name: "secure".into(),
            endpoint: McpEndpointInput::Http {
                url: format!("{base}/mcp"),
            },
            secret: None,
            extra_headers: vec![(
                "X-Api-Key".into(),
                SecretString::new("header-secret-123".to_owned()),
            )],
            extra_env: vec![],
        })
        .await
    else {
        panic!("expected services reply")
    };
    let service = services
        .iter()
        .find(|service| service.name == "secure")
        .expect("added service listed");
    assert_eq!(service.transport, "http");
    assert!(service.authenticated);
    let services_json = serde_json::to_string(&services).unwrap();
    assert!(!services_json.contains("header-secret-123"));

    // The mock only answers when it receives the custom header.
    assert_eq!(server.tools("secure").await, vec!["echo".to_string()]);

    let session = server.session().await;
    let result = server
        .invoke("secure", "echo", json!({"text": "with-header"}), &session)
        .await;
    assert_eq!(result["content"][0]["text"], "echo:with-header");
    assert_eq!(state.calls.lock().unwrap().as_slice(), ["with-header"]);

    let header_file = server.token_dir().join(hashed("secure", "headers.json"));
    assert_private(&header_file);
    let raw = std::fs::read_to_string(&header_file).unwrap();
    assert!(raw.contains("header-secret-123"));
    let spec = server.db_spec("secure");
    assert!(spec.contains("headers.json"), "{spec}");
    assert!(!spec.contains("header-secret-123"), "{spec}");

    // Removing the server cleans up the private header file.
    let Reply::Services(_) = server
        .ext_ok(Op::RemoveServer {
            name: "secure".into(),
        })
        .await
    else {
        panic!("expected services reply")
    };
    assert!(!header_file.exists());
    assert!(
        server
            .ext(Op::Tools {
                server: "secure".into(),
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn advanced_stdio_env_file_reaches_child_process_privately() {
    let server = Fixture::start().await;
    let script = server.dir.path().join("env_peer.py");
    let Reply::Services(services) = server
        .ext_ok(Op::AddServerAdvanced {
            name: "env-peer".into(),
            endpoint: McpEndpointInput::Stdio {
                command: format!("/usr/bin/python3 \"{}\"", script.display()),
            },
            secret: None,
            extra_headers: vec![],
            extra_env: vec![
                (
                    "CUSTOM_ENV".into(),
                    SecretString::new("env-secret-456".to_owned()),
                ),
                ("SECOND_ENV".into(), SecretString::new("two".to_owned())),
            ],
        })
        .await
    else {
        panic!("expected services reply")
    };
    let service = services
        .iter()
        .find(|service| service.name == "env-peer")
        .expect("added stdio service listed");
    assert_eq!(service.transport, "stdio");
    assert!(
        !serde_json::to_string(&services)
            .unwrap()
            .contains("env-secret-456")
    );

    assert_eq!(server.tools("env-peer").await, vec!["env".to_string()]);
    let session = server.session().await;
    let result = server.invoke("env-peer", "env", json!({}), &session).await;
    assert_eq!(result["content"][0]["text"], "env-secret-456|two");

    let env_file = server.token_dir().join(hashed("env-peer", "env.json"));
    assert_private(&env_file);
    assert!(
        std::fs::read_to_string(&env_file)
            .unwrap()
            .contains("env-secret-456")
    );
    let spec = server.db_spec("env-peer");
    assert!(spec.contains("env.json"), "{spec}");
    assert!(!spec.contains("env-secret-456"), "{spec}");

    // HOME override is rejected by the server validation.
    let override_home = server
        .ext(Op::AddServerAdvanced {
            name: "env-home".into(),
            endpoint: McpEndpointInput::Stdio {
                command: format!("/usr/bin/python3 \"{}\"", script.display()),
            },
            secret: None,
            extra_headers: vec![],
            extra_env: vec![("HOME".into(), SecretString::new("/tmp/evil".to_owned()))],
        })
        .await;
    assert!(override_home.is_err());
    assert!(
        !server
            .token_dir()
            .join(hashed("env-home", "env.json"))
            .exists()
    );
}

#[tokio::test]
async fn oauth_discovery_register_pkce_callback_tools_and_refresh() {
    let (state, base) = start_mock(|state| {
        state.oauth_required = true;
    })
    .await;
    let server = Fixture::start().await;
    let mcp_url = format!("{base}/mcp");

    // Static names cannot be overridden by OAuth.
    let reserved = server
        .ext(Op::StartMcpOAuth {
            name: "static_peer".into(),
            url: mcp_url.clone(),
        })
        .await;
    assert!(reserved.is_err());

    let Reply::McpOAuthStart(start) = server
        .ext_ok(Op::StartMcpOAuth {
            name: "oauthsrv".into(),
            url: mcp_url.clone(),
        })
        .await
    else {
        panic!("expected OAuth start reply")
    };
    assert_eq!(start.name, "oauthsrv");
    assert!(start.expires_at > aster_mcp::oauth::unix_now());
    assert_eq!(state.register_calls.load(Ordering::SeqCst), 1);
    let auth_url = reqwest::Url::parse(&start.auth_url).unwrap();
    let params: HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("client_id").map(String::as_str),
        Some("aster-client")
    );
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(params.get("state"), Some(&start.state));
    let redirect_uri = params
        .get("redirect_uri")
        .cloned()
        .expect("redirect_uri present");
    assert!(redirect_uri.starts_with("http://127.0.0.1:"));
    let challenge = params.get("code_challenge").cloned().unwrap();
    assert_eq!(challenge.len(), 43);

    // Wrong state is rejected and recorded.
    let bad_state = server
        .ext(Op::CompleteMcpOAuth {
            name: "oauthsrv".into(),
            url: mcp_url.clone(),
            callback_url: format!("{redirect_uri}?code=code-1&state=wrong"),
        })
        .await;
    assert!(bad_state.is_err());
    let Reply::McpOAuthState(status) = server
        .ext_ok(Op::McpOAuthStatus {
            name: "oauthsrv".into(),
        })
        .await
    else {
        panic!("expected OAuth status reply")
    };
    assert!(!status.completed);
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("state"))
    );

    // Unknown authorization code is rejected by the token endpoint.
    let bad_code = server
        .ext(Op::CompleteMcpOAuth {
            name: "oauthsrv".into(),
            url: mcp_url.clone(),
            callback_url: format!("{redirect_uri}?code=unknown-code&state={}", start.state),
        })
        .await;
    assert!(bad_code.is_err());

    // A code bound to a different PKCE challenge is rejected (wrong verifier).
    let browser = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let other_challenge = aster_mcp::oauth::challenge("not-the-pending-verifier");
    let forged = browser
        .get(format!(
            "{base}/authorize?response_type=code&client_id=aster-client&redirect_uri={redirect_uri}&state={}&code_challenge={other_challenge}&code_challenge_method=S256",
            start.state
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status().as_u16(), 302);
    let forged_location = forged
        .headers()
        .get(reqwest::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let forged_url = reqwest::Url::parse(&forged_location).unwrap();
    let forged_code = forged_url
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let wrong_verifier = server
        .ext(Op::CompleteMcpOAuth {
            name: "oauthsrv".into(),
            url: mcp_url.clone(),
            callback_url: format!("{redirect_uri}?code={forged_code}&state={}", start.state),
        })
        .await;
    assert!(wrong_verifier.is_err());

    // Simulate the browser: authorize endpoint redirects to the loopback
    // callback, which the background listener accepts and exchanges.
    let authorize = browser.get(&start.auth_url).send().await.unwrap();
    assert_eq!(authorize.status().as_u16(), 302);
    let location = authorize
        .headers()
        .get(reqwest::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let callback = browser.get(&location).send().await.unwrap();
    assert_eq!(callback.status().as_u16(), 200);
    assert!(
        callback
            .text()
            .await
            .unwrap()
            .contains("Authorization complete")
    );

    let mut completed = false;
    for _ in 0..200 {
        let Reply::McpOAuthState(status) = server
            .ext_ok(Op::McpOAuthStatus {
                name: "oauthsrv".into(),
            })
            .await
        else {
            panic!("expected OAuth status reply")
        };
        if let Some(error) = &status.error {
            panic!("unexpected OAuth error: {error}");
        }
        if status.completed && status.authenticated {
            completed = true;
            break;
        }
        sleep(Duration::from_millis(25)).await;
    }
    assert!(completed, "loopback OAuth callback did not complete");

    let oauth_file = server.token_dir().join(hashed("oauthsrv", "oauth.json"));
    assert_private(&oauth_file);
    let token_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&oauth_file).unwrap()).unwrap();
    assert!(
        token_json["access_token"]
            .as_str()
            .is_some_and(|v| !v.is_empty())
    );
    assert!(
        token_json["refresh_token"]
            .as_str()
            .is_some_and(|v| !v.is_empty())
    );
    assert_eq!(token_json["client_id"], "aster-client");
    assert_eq!(
        token_json["token_endpoint"].as_str(),
        Some(format!("{base}/token").as_str())
    );
    let first_access = token_json["access_token"].as_str().unwrap().to_owned();
    let first_refresh = token_json["refresh_token"].as_str().unwrap().to_owned();
    assert_eq!(
        state.current_access.lock().unwrap().as_str(),
        first_access.as_str()
    );
    let spec = server.db_spec("oauthsrv");
    assert!(spec.contains("oauth.json"), "{spec}");
    assert!(!spec.contains(&first_access), "{spec}");
    assert!(!spec.contains(&first_refresh), "{spec}");

    // MCP calls now succeed with the OAuth bearer token.
    assert_eq!(server.tools("oauthsrv").await, vec!["echo".to_string()]);
    let session = server.session().await;
    let result = server
        .invoke("oauthsrv", "echo", json!({"text": "oauth"}), &session)
        .await;
    assert_eq!(result["content"][0]["text"], "echo:oauth");

    // Force expiry and verify the next connection refreshes automatically and
    // persists the new access token while keeping the old refresh token.
    let mut expired = token_json.clone();
    expired["expires_at"] = json!(aster_mcp::oauth::unix_now() - 60);
    std::fs::write(&oauth_file, serde_json::to_vec(&expired).unwrap()).unwrap();
    std::fs::set_permissions(&oauth_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(state.refresh_calls.load(Ordering::SeqCst), 0);

    assert_eq!(server.tools("oauthsrv").await, vec!["echo".to_string()]);
    assert_eq!(state.refresh_calls.load(Ordering::SeqCst), 1);
    let refreshed: Value =
        serde_json::from_str(&std::fs::read_to_string(&oauth_file).unwrap()).unwrap();
    let new_access = refreshed["access_token"].as_str().unwrap().to_owned();
    assert_ne!(new_access, first_access);
    assert_eq!(
        state.current_access.lock().unwrap().as_str(),
        new_access.as_str()
    );
    assert_eq!(
        refreshed["refresh_token"].as_str(),
        Some(first_refresh.as_str())
    );
    assert!(refreshed["expires_at"].as_i64().unwrap() > aster_mcp::oauth::unix_now() + 3000);
    assert_private(&oauth_file);
}

#[tokio::test]
async fn remote_catalog_sync_install_offline_cache_and_disable() {
    let (state, base) = start_mock(|state| {
        state.catalog = catalog_body();
    })
    .await;
    let server = Fixture::start().await;
    let url = format!("{base}/catalog.json");

    assert!(
        server
            .ext(Op::SetRemoteCatalog {
                url: None,
                enabled: true,
            })
            .await
            .is_err()
    );
    assert!(
        server
            .ext(Op::SetRemoteCatalog {
                url: Some("ftp://example.test/catalog.json".into()),
                enabled: true,
            })
            .await
            .is_err()
    );
    assert!(server.ext(Op::SyncRemoteCatalog).await.is_err());

    let Reply::RemoteCatalogState(info) = server
        .ext_ok(Op::SetRemoteCatalog {
            url: Some(url.clone()),
            enabled: true,
        })
        .await
    else {
        panic!("expected remote catalog state")
    };
    assert!(info.enabled);
    assert_eq!(info.url.as_deref(), Some(url.as_str()));
    assert!(info.last_sync.is_some());
    assert!(info.error.is_none(), "{:?}", info.error);
    assert_eq!(info.count, 2, "bad-digest package must be skipped");

    let Reply::Catalog(packages) = server.ext_ok(Op::Catalog).await else {
        panic!("expected catalog")
    };
    let review = packages
        .iter()
        .find(|package| package.skill.name == "remote-review")
        .expect("remote package listed");
    assert_eq!(review.source, aster_protocol::PackageSource::Remote);
    assert_eq!(review.installed, None);
    assert_eq!(review.skill.version, 1);
    let review_digest = review.digest.clone();
    let brief = packages
        .iter()
        .find(|package| package.skill.name == "remote-brief")
        .expect("second remote package listed");
    assert_eq!(brief.source, aster_protocol::PackageSource::Remote);
    assert!(
        packages
            .iter()
            .all(|package| package.skill.name != "remote-bad")
    );
    assert!(
        packages
            .iter()
            .any(|package| package.skill.name == "code-review")
    );

    // Wrong digest cannot install; correct digest installs via local skill import.
    assert!(
        server
            .ext(Op::Install {
                name: "remote-review".into(),
                digest: "wrong".into(),
            })
            .await
            .is_err()
    );
    let Reply::Catalog(installed_packages) = server
        .ext_ok(Op::Install {
            name: "remote-review".into(),
            digest: review_digest.clone(),
        })
        .await
    else {
        panic!("expected catalog after install")
    };
    let installed = installed_packages
        .iter()
        .find(|package| package.skill.name == "remote-review")
        .expect("installed package present");
    assert_eq!(installed.installed, Some(1));
    assert_eq!(
        installed.skill.instructions,
        "Run remote-review with the given input."
    );

    // Offline sync keeps cached packages and reports the error state.
    state.catalog_fail.store(true, Ordering::SeqCst);
    let Reply::RemoteCatalogState(offline) = server.ext_ok(Op::SyncRemoteCatalog).await else {
        panic!("expected remote catalog state")
    };
    assert!(offline.enabled);
    assert_eq!(offline.count, 2);
    assert!(offline.error.is_some());
    assert!(offline.last_sync.is_some());
    let Reply::Catalog(cached) = server.ext_ok(Op::Catalog).await else {
        panic!("expected catalog")
    };
    assert!(
        cached
            .iter()
            .any(|package| package.skill.name == "remote-brief"
                && package.source == aster_protocol::PackageSource::Remote)
    );
    assert!(
        cached
            .iter()
            .any(|package| package.skill.name == "remote-review" && package.installed == Some(1))
    );

    // Disabling keeps the cache but stops syncing.
    let Reply::RemoteCatalogState(disabled) = server
        .ext_ok(Op::SetRemoteCatalog {
            url: None,
            enabled: false,
        })
        .await
    else {
        panic!("expected remote catalog state")
    };
    assert!(!disabled.enabled);
    assert_eq!(disabled.count, 2);
    assert!(server.ext(Op::SyncRemoteCatalog).await.is_err());
}
