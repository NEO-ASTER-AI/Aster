//! Advanced dynamic MCP administration: custom HTTP headers, stdio
//! environment files, and OAuth authorization (PKCE S256 + dynamic client
//! registration + loopback callback or manual paste).
use super::*;
use anyhow::{Context, Result, bail, ensure};
use aster_mcp::oauth;
use aster_protocol::{
    ExtensionAction as Op, McpEndpointInput, McpOAuthStart, McpOAuthState, Reply, SecretString,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};

#[derive(Clone)]
struct PendingOAuth {
    name: String,
    url: String,
    state: String,
    verifier: String,
    client_id: String,
    client_secret: Option<String>,
    redirect_uri: String,
    token_endpoint: String,
    resource: Option<String>,
    expires_at: i64,
    completed: bool,
    error: Option<String>,
}

static PENDING: OnceLock<Mutex<HashMap<String, PendingOAuth>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<String, PendingOAuth>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn record_error(name: &str, error: String) {
    let mut map = pending().lock().await;
    if let Some(entry) = map.get_mut(name) {
        entry.error = Some(error);
        entry.completed = false;
    }
}

fn valid_header_name(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn parse_headers(items: Vec<(String, SecretString)>) -> Result<BTreeMap<String, String>> {
    ensure!(items.len() <= 64, "too many MCP headers");
    let mut headers = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for (key, value) in items {
        ensure!(key == key.trim(), "invalid MCP header name");
        ensure!(valid_header_name(&key), "invalid MCP header name");
        ensure!(
            seen.insert(key.to_ascii_lowercase()),
            "duplicate MCP header name"
        );
        let value = value.as_str().to_owned();
        ensure!(
            !value.is_empty()
                && value.len() <= 8192
                && value
                    .bytes()
                    .all(|byte| byte == b'\t' || (0x20..=0x7e).contains(&byte)),
            "invalid MCP header value"
        );
        headers.insert(key, value);
    }
    Ok(headers)
}

fn parse_env(items: Vec<(String, SecretString)>) -> Result<BTreeMap<String, String>> {
    ensure!(items.len() <= 64, "too many MCP environment variables");
    let mut env = BTreeMap::new();
    for (key, value) in items {
        ensure!(key == key.trim(), "invalid MCP environment variable name");
        ensure!(
            !key.is_empty()
                && key.len() <= 128
                && !key.contains('=')
                && !key.contains('\0')
                && !key.chars().any(char::is_control),
            "invalid MCP environment variable name"
        );
        ensure!(
            key != "HOME" && key != "npm_config_cache",
            "MCP environment cannot override HOME or npm_config_cache"
        );
        ensure!(
            !env.contains_key(&key),
            "duplicate MCP environment variable name"
        );
        let value = value.as_str().to_owned();
        ensure!(
            value.len() <= 8192 && !value.contains('\0'),
            "invalid MCP environment variable value"
        );
        env.insert(key, value);
    }
    Ok(env)
}

async fn add_server_advanced(
    api: &Api,
    actor: String,
    name: String,
    endpoint: McpEndpointInput,
    secret: Option<SecretString>,
    extra_headers: Vec<(String, SecretString)>,
    extra_env: Vec<(String, SecretString)>,
) -> Result<Reply> {
    super::extensions::validate_name(&name)?;
    let headers = parse_headers(extra_headers)?;
    let env = parse_env(extra_env)?;
    match &endpoint {
        McpEndpointInput::Http { .. } => ensure!(
            env.is_empty(),
            "HTTP MCP servers do not support environment variables"
        ),
        McpEndpointInput::Stdio { .. } => ensure!(
            headers.is_empty(),
            "stdio MCP servers do not support custom HTTP headers"
        ),
    }
    super::extensions::add_server_with(
        api,
        actor,
        name,
        endpoint,
        secret,
        (!headers.is_empty()).then_some(headers),
        (!env.is_empty()).then_some(env),
    )
    .await
}

struct IssuedOAuth {
    path: PathBuf,
    existed: bool,
}

async fn complete_token_exchange(
    entry: &PendingOAuth,
    code: &str,
    token_dir: &Path,
) -> Result<IssuedOAuth> {
    let client = oauth::client()?;
    let response = oauth::exchange_code(
        &client,
        &entry.token_endpoint,
        code,
        &entry.redirect_uri,
        &entry.client_id,
        entry.client_secret.as_deref(),
        &entry.verifier,
        entry.resource.as_deref(),
    )
    .await?;
    let token = oauth::Token {
        access_token: response.access_token,
        refresh_token: response.refresh_token,
        expires_at: oauth::unix_now() + response.expires_in.unwrap_or(3600),
        token_endpoint: entry.token_endpoint.clone(),
        client_id: entry.client_id.clone(),
        client_secret: entry.client_secret.clone(),
        resource: entry.resource.clone(),
    };
    let path = super::extensions::oauth_file_path(token_dir, &entry.name);
    let existed = path.exists();
    let filename = path
        .file_name()
        .and_then(|value| value.to_str())
        .context("invalid OAuth token path")?
        .to_owned();
    let raw = serde_json::to_string(&token)?;
    let written = super::extensions::write_private_file(token_dir, &filename, &raw)?;
    Ok(IssuedOAuth {
        path: written,
        existed,
    })
}

fn oauth_server_spec(entry: &PendingOAuth, token_path: PathBuf) -> aster_mcp::Server {
    aster_mcp::Server::http(entry.url.clone(), None, None, aster_mcp::Protocol::Legacy)
        .with_oauth_file(token_path)
}

async fn respond(stream: &mut TcpStream, status: u16, message: &str) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Error",
    };
    let body = message.as_bytes();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

async fn serve_loopback_callback(
    listener: TcpListener,
    expected: PendingOAuth,
    db: Store,
    mcp: Arc<McpRegistry>,
    actor: String,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        let accepted = tokio::time::timeout_at(deadline, listener.accept()).await;
        let Ok(Ok((mut stream, _peer))) = accepted else {
            record_error(&expected.name, "OAuth 回调监听超时或失败".into()).await;
            return;
        };
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        let read = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let count = stream.read(&mut chunk).await?;
                if count == 0 {
                    break Ok::<(), std::io::Error>(());
                }
                buffer.extend_from_slice(&chunk[..count]);
                if buffer.len() > 16384 {
                    break Ok(());
                }
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break Ok(());
                }
            }
        })
        .await;
        if !matches!(read, Ok(Ok(()))) || buffer.len() > 16384 {
            let _ = respond(&mut stream, 400, "Bad Request").await;
            continue;
        }
        let target = match oauth::request_target(&buffer) {
            Ok(target) => target,
            Err(_) => {
                let _ = respond(&mut stream, 400, "Bad Request").await;
                continue;
            }
        };
        let callback = match oauth::parse_loopback_target(&target) {
            Ok(parsed) => parsed,
            Err(_) => {
                let _ = respond(&mut stream, 400, "Bad Request").await;
                continue;
            }
        };
        if callback.path != "/callback" {
            let _ = respond(&mut stream, 404, "Not Found").await;
            continue;
        }
        if let Some(error) = callback.error {
            record_error(&expected.name, format!("授权服务器返回错误：{error}")).await;
            let _ = respond(&mut stream, 400, "Authorization failed").await;
            return;
        }
        if callback.state.as_deref() != Some(expected.state.as_str()) {
            record_error(&expected.name, "授权回调 state 不匹配，已拒绝".into()).await;
            let _ = respond(&mut stream, 400, "Invalid state").await;
            continue;
        }
        let Some(code) = callback.code.filter(|value| !value.is_empty()) else {
            record_error(&expected.name, "授权回调缺少授权码".into()).await;
            let _ = respond(&mut stream, 400, "Missing code").await;
            continue;
        };
        let issued = match complete_token_exchange(&expected, &code, &mcp.token_dir).await {
            Ok(issued) => issued,
            Err(error) => {
                record_error(&expected.name, format!("{error:#}")).await;
                let _ = respond(&mut stream, 400, "Token exchange failed").await;
                return;
            }
        };
        let spec = oauth_server_spec(&expected, issued.path.clone());
        let stored = async {
            spec.validate()?;
            super::extensions::upsert_dynamic_server_storage(
                &db,
                &mcp,
                &actor,
                &expected.name,
                spec,
                "mcp_oauth_authorized",
            )
            .await
        }
        .await;
        match stored {
            Ok(()) => {
                let _ = respond(
                    &mut stream,
                    200,
                    "Authorization complete. You can close this window.",
                )
                .await;
                let mut map = pending().lock().await;
                if let Some(entry) = map.get_mut(&expected.name) {
                    entry.completed = true;
                    entry.error = None;
                }
                return;
            }
            Err(error) => {
                if !issued.existed {
                    let _ = std::fs::remove_file(&issued.path);
                }
                record_error(&expected.name, format!("{error:#}")).await;
                let _ = respond(&mut stream, 400, "Could not save credentials").await;
                return;
            }
        }
    }
}

async fn start_oauth(api: &Api, actor: String, name: String, url: String) -> Result<Reply> {
    super::extensions::validate_name(&name)?;
    ensure!(
        !api.mcp.is_static(&name),
        "MCP server name is reserved by static configuration"
    );
    aster_mcp::Server::http(url.clone(), None, None, aster_mcp::Protocol::Legacy).validate()?;
    let client = oauth::client()?;
    let metadata = oauth::discover(&client, &url).await?;
    let registration = metadata
        .registration_endpoint
        .clone()
        .context("authorization server does not support dynamic client registration")?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("could not bind OAuth callback listener")?;
    let address = listener.local_addr()?;
    let redirect_uri = format!("http://127.0.0.1:{}/callback", address.port());
    let registered = oauth::register(&client, &registration, &redirect_uri).await?;
    let verifier = oauth::random_token()?;
    let state = oauth::random_token()?;
    let challenge = oauth::challenge(&verifier);
    let auth_url = oauth::authorization_url(
        &metadata,
        &registered.client_id,
        &redirect_uri,
        &state,
        &challenge,
        metadata.resource.as_deref(),
    )?;
    let expires_at = oauth::unix_now() + 600;
    let entry = PendingOAuth {
        name: name.clone(),
        url: url.clone(),
        state: state.clone(),
        verifier,
        client_id: registered.client_id,
        client_secret: registered.client_secret,
        redirect_uri,
        token_endpoint: metadata.token_endpoint.clone(),
        resource: metadata.resource.clone(),
        expires_at,
        completed: false,
        error: None,
    };
    {
        let mut map = pending().lock().await;
        map.insert(name.clone(), entry.clone());
    }
    let db = api.db.clone();
    let mcp = api.mcp.clone();
    let task_actor = actor.clone();
    tokio::spawn(async move {
        serve_loopback_callback(listener, entry, db, mcp, task_actor).await;
    });
    if let Err(error) = api.db.log(actor, "mcp_oauth_started", name.clone()).await {
        tracing::warn!(%error, server = %name, "could not record MCP OAuth start audit");
    }
    Ok(Reply::McpOAuthStart(McpOAuthStart {
        name,
        auth_url,
        state,
        expires_at,
    }))
}

async fn complete_oauth_inner(
    api: &Api,
    actor: &str,
    entry: &PendingOAuth,
    callback_url: &str,
) -> Result<String> {
    let (code, state, error) = oauth::callback_parameters(callback_url)?;
    if let Some(error) = error {
        bail!("授权服务器返回错误：{error}");
    }
    let code = code
        .filter(|value| !value.is_empty())
        .context("回调地址缺少授权码 code")?;
    if callback_url.trim().contains("://") {
        let state = state.context("回调地址缺少 state，已拒绝")?;
        ensure!(state == entry.state, "授权回调 state 不匹配，已拒绝");
    }
    let issued = complete_token_exchange(entry, &code, &api.mcp.token_dir).await?;
    let spec = oauth_server_spec(entry, issued.path.clone());
    if let Err(error) = spec.validate() {
        if !issued.existed {
            let _ = std::fs::remove_file(&issued.path);
        }
        return Err(error);
    }
    if let Err(error) =
        super::extensions::upsert_dynamic_server(api, actor, &entry.name, spec).await
    {
        if !issued.existed {
            let _ = std::fs::remove_file(&issued.path);
        }
        return Err(error);
    }
    Ok(entry.state.clone())
}

async fn complete_oauth(
    api: &Api,
    actor: String,
    name: String,
    url: String,
    callback_url: String,
) -> Result<Reply> {
    super::extensions::validate_name(&name)?;
    ensure!(
        !api.mcp.is_static(&name),
        "MCP server name is reserved by static configuration"
    );
    let entry = {
        let map = pending().lock().await;
        map.get(&name).cloned()
    }
    .context("请先点击 OAuth 授权开始授权流程")?;
    ensure!(entry.url == url, "地址与发起授权时不一致，请重新发起授权");
    ensure!(
        oauth::unix_now() <= entry.expires_at,
        "OAuth 授权已过期，请重新发起授权"
    );
    if entry.completed {
        return Ok(Reply::McpOAuthState(McpOAuthState {
            name,
            state: entry.state,
            completed: true,
            error: None,
            authenticated: true,
        }));
    }
    match complete_oauth_inner(api, &actor, &entry, &callback_url).await {
        Ok(state) => {
            {
                let mut map = pending().lock().await;
                if let Some(current) = map.get_mut(&name) {
                    current.completed = true;
                    current.error = None;
                }
            }
            Ok(Reply::McpOAuthState(McpOAuthState {
                name,
                state,
                completed: true,
                error: None,
                authenticated: true,
            }))
        }
        Err(error) => {
            record_error(&name, format!("{error:#}")).await;
            Err(error)
        }
    }
}

async fn oauth_status(api: &Api, name: String) -> Result<Reply> {
    super::extensions::validate_name(&name)?;
    let (state, completed, error) = {
        let map = pending().lock().await;
        match map.get(&name) {
            Some(entry) => (entry.state.clone(), entry.completed, entry.error.clone()),
            None => (String::new(), false, None),
        }
    };
    let path = super::extensions::oauth_file_path(&api.mcp.token_dir, &name);
    let authenticated = oauth::load_token(&path).is_ok()
        || api
            .mcp
            .get(&name)
            .and_then(|spec| spec.describe(&name).ok())
            .is_some_and(|service| service.authenticated);
    Ok(Reply::McpOAuthState(McpOAuthState {
        name,
        state,
        completed,
        error,
        authenticated,
    }))
}

pub async fn handle(api: &Api, actor: String, op: Op) -> Result<Reply> {
    match op {
        Op::AddServerAdvanced {
            name,
            endpoint,
            secret,
            extra_headers,
            extra_env,
        } => {
            add_server_advanced(api, actor, name, endpoint, secret, extra_headers, extra_env).await
        }
        Op::StartMcpOAuth { name, url } => start_oauth(api, actor, name, url).await,
        Op::CompleteMcpOAuth {
            name,
            url,
            callback_url,
        } => complete_oauth(api, actor, name, url, callback_url).await,
        Op::McpOAuthStatus { name } => oauth_status(api, name).await,
        _ => bail!("unsupported MCP admin action"),
    }
}
