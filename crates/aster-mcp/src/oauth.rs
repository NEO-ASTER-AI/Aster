//! MCP OAuth 2.1 discovery, PKCE S256, dynamic client registration and
//! token refresh (RFC 9728 / RFC 8414 / RFC 7591).
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, Response, Url, header::ACCEPT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::io::Read;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_DOCUMENT: usize = 256 * 1024;
const MAX_TOKEN_FILE: u64 = 16384;

/// Persisted OAuth credential for one MCP server. Stored only in a 0600
/// private file referenced by `oauth_file` in the server spec.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: i64,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
}

/// Discovered authorization server metadata plus the MCP resource identifier.
#[derive(Clone, Debug)]
pub struct Metadata {
    pub resource: Option<String>,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
}

/// RFC 7591 dynamic client registration result.
#[derive(Clone, Debug)]
pub struct RegisteredClient {
    pub client_id: String,
    pub client_secret: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<i64>,
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn random_bytes(len: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    #[cfg(unix)]
    if let Ok(mut file) = std::fs::File::open("/dev/urandom")
        && file.read_exact(&mut buf).is_ok()
    {
        return Ok(buf);
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = Sha256::new();
    let mut index = 0u64;
    while index * 32 < len as u64 {
        hasher.update(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_le_bytes());
        hasher.update(index.to_le_bytes());
        index += 1;
    }
    let digest = hasher.finalize();
    for slot in 0..len {
        buf[slot] = digest[slot % digest.len()];
    }
    Ok(buf)
}

/// 32 random bytes encoded as unpadded base64url: a valid PKCE verifier or state.
pub fn random_token() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes(32)?))
}

/// PKCE S256 code challenge for a verifier.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// A reqwest client for OAuth discovery and token traffic.
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(15))
        .build()?)
}

async fn read_limited(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    if let Some(length) = response.content_length() {
        ensure!(length <= limit as u64, "response too large");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(body.len() + chunk.len() <= limit, "response too large");
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Validate an absolute http(s) URL without credentials or whitespace.
pub fn validate_endpoint_url(value: &str, what: &str) -> Result<Url> {
    ensure!(
        value.len() <= 4096 && !value.chars().any(|c| c.is_whitespace() || c.is_control()),
        "invalid {what}"
    );
    let url = Url::parse(value).with_context(|| format!("invalid {what}"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "invalid {what}"
    );
    // OAuth/MCP endpoints must use https, except literal loopback / localhost for local development.
    let host_str = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    let ip = host_str.parse::<std::net::IpAddr>().ok();
    let is_loopback = match &ip {
        Some(ip) => ip.is_loopback(),
        None => host_str.eq_ignore_ascii_case("localhost"),
    };
    ensure!(
        url.scheme() == "https" || is_loopback,
        "{what} 必须使用 https（或本机回环地址）"
    );
    if let Some(ip) = &ip {
        match ip {
            std::net::IpAddr::V4(v4) => {
                let oct = v4.octets();
                ensure!(
                    !(oct[0] == 169 && oct[1] == 254)
                        && !v4.is_unspecified()
                        && !v4.is_broadcast()
                        && !v4.is_multicast(),
                    "{what} 指向不允许的链路本地或保留地址"
                );
            }
            std::net::IpAddr::V6(v6) => {
                ensure!(
                    !v6.is_unicast_link_local() && !v6.is_unspecified() && !v6.is_multicast(),
                    "{what} 指向不允许的链路本地或保留地址"
                );
            }
        }
    }
    Ok(url)
}

async fn get_json(client: &Client, url: &Url) -> Result<Value> {
    let response = client
        .get(url.clone())
        .header(ACCEPT, "application/json")
        .send()
        .await?;
    ensure!(
        response.status().is_success(),
        "metadata request failed ({})",
        response.status()
    );
    let body = read_limited(response, MAX_DOCUMENT).await?;
    let value: Value = serde_json::from_slice(&body).context("invalid metadata JSON")?;
    ensure!(value.is_object(), "invalid metadata document");
    Ok(value)
}

fn header_parameter(header: &str, key: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let mut search = 0;
    while let Some(offset) = lower[search..].find(key) {
        let index = search + offset;
        let boundary = index == 0
            || matches!(
                lower.as_bytes()[index - 1],
                b' ' | b',' | b';' | b'\t' | b'=' | b'('
            );
        let after = &header[index + key.len()..];
        if boundary && let Some(rest) = after.trim_start().strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                let end = rest.find('"')?;
                let value = &rest[..end];
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            } else {
                let end = rest.find([',', ' ', '\t', ';']).unwrap_or(rest.len());
                if end > 0 {
                    return Some(rest[..end].to_owned());
                }
            }
        }
        search = index + key.len();
        if search >= lower.len() {
            break;
        }
    }
    None
}

fn protected_resource_candidates(base: &Url) -> Vec<Url> {
    let origin = base.origin().ascii_serialization();
    let path = base.path().trim_end_matches('/');
    let mut urls = Vec::new();
    if path.is_empty() {
        urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
    } else {
        urls.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
        urls.push(format!("{origin}/.well-known/oauth-protected-resource"));
    }
    urls.into_iter()
        .filter_map(|raw| Url::parse(&raw).ok())
        .collect()
}

fn authorization_server_candidates(issuer: &Url) -> Vec<Url> {
    let origin = issuer.origin().ascii_serialization();
    let path = issuer.path().trim_end_matches('/');
    let mut raw = Vec::new();
    if path.is_empty() {
        raw.push(format!("{origin}/.well-known/oauth-authorization-server"));
        raw.push(format!("{origin}/.well-known/openid-configuration"));
    } else {
        raw.push(format!(
            "{origin}/.well-known/oauth-authorization-server{path}"
        ));
        raw.push(format!("{origin}/.well-known/openid-configuration{path}"));
        raw.push(format!("{origin}/.well-known/oauth-authorization-server"));
        raw.push(format!("{origin}/.well-known/openid-configuration"));
    }
    raw.into_iter()
        .filter_map(|value| Url::parse(&value).ok())
        .collect()
}

/// RFC 9728 + RFC 8414 discovery for an MCP HTTP endpoint.
pub async fn discover(client: &Client, mcp_url: &str) -> Result<Metadata> {
    let base = validate_endpoint_url(mcp_url, "MCP endpoint")?;
    let mut candidates = Vec::new();
    if let Ok(response) = client
        .get(base.clone())
        .header(ACCEPT, "application/json, text/event-stream")
        .send()
        .await
        && response.status() == reqwest::StatusCode::UNAUTHORIZED
        && let Some(header) = response
            .headers()
            .get(reqwest::header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
        && let Some(raw) = header_parameter(header, "resource_metadata")
        && let Ok(url) = validate_endpoint_url(&raw, "resource metadata URL")
    {
        candidates.push(url);
    }
    for url in protected_resource_candidates(&base) {
        if !candidates.contains(&url) {
            candidates.push(url);
        }
    }
    let mut protected = None;
    for url in &candidates {
        if let Ok(value) = get_json(client, url).await {
            protected = Some(value);
            break;
        }
    }
    let protected = protected.context("could not discover OAuth protected resource metadata")?;
    let issuer_raw = protected["authorization_servers"]
        .as_array()
        .and_then(|servers| servers.first())
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .context("protected resource metadata does not list an authorization server")?;
    let issuer = validate_endpoint_url(issuer_raw, "authorization server URL")?;
    let mut server_metadata = None;
    for url in authorization_server_candidates(&issuer) {
        if let Ok(value) = get_json(client, &url).await {
            server_metadata = Some(value);
            break;
        }
    }
    let server_metadata =
        server_metadata.context("could not discover authorization server metadata")?;
    let methods = server_metadata["code_challenge_methods_supported"]
        .as_array()
        .context("authorization server does not advertise PKCE support")?;
    ensure!(
        methods.iter().any(|value| value == "S256"),
        "authorization server does not support PKCE S256"
    );
    let authorization_endpoint = server_metadata["authorization_endpoint"]
        .as_str()
        .context("authorization server metadata missing authorization_endpoint")?;
    validate_endpoint_url(authorization_endpoint, "authorization endpoint")?;
    let token_endpoint = server_metadata["token_endpoint"]
        .as_str()
        .context("authorization server metadata missing token_endpoint")?;
    validate_endpoint_url(token_endpoint, "token endpoint")?;
    let registration_endpoint = match server_metadata["registration_endpoint"].as_str() {
        Some(value) if !value.is_empty() => {
            validate_endpoint_url(value, "registration endpoint")?;
            Some(value.to_owned())
        }
        _ => None,
    };
    let resource = protected["resource"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| Some(mcp_url.to_owned()));
    Ok(Metadata {
        resource,
        issuer: issuer.as_str().trim_end_matches('/').to_owned(),
        authorization_endpoint: authorization_endpoint.to_owned(),
        token_endpoint: token_endpoint.to_owned(),
        registration_endpoint,
    })
}

/// RFC 7591 dynamic client registration for a public client.
pub async fn register(
    client: &Client,
    endpoint: &str,
    redirect_uri: &str,
) -> Result<RegisteredClient> {
    let request = serde_json::json!({
        "client_name": "Aster",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    let response = client
        .post(endpoint)
        .header(ACCEPT, "application/json")
        .json(&request)
        .send()
        .await?;
    let status = response.status();
    let body = read_limited(response, MAX_DOCUMENT).await?;
    ensure!(status.is_success(), "client registration failed ({status})");
    let value: Value = serde_json::from_slice(&body).context("invalid registration response")?;
    let client_id = value["client_id"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        })
        .context("registration response missing client_id")?
        .to_owned();
    let client_secret = value["client_secret"]
        .as_str()
        .filter(|value| {
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        })
        .map(str::to_owned);
    Ok(RegisteredClient {
        client_id,
        client_secret,
    })
}

/// Build the authorization URL with PKCE S256 parameters.
pub fn authorization_url(
    metadata: &Metadata,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    resource: Option<&str>,
) -> Result<String> {
    let mut url =
        validate_endpoint_url(&metadata.authorization_endpoint, "authorization endpoint")?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("response_type", "code");
        pairs.append_pair("client_id", client_id);
        pairs.append_pair("redirect_uri", redirect_uri);
        pairs.append_pair("state", state);
        pairs.append_pair("code_challenge", challenge);
        pairs.append_pair("code_challenge_method", "S256");
        if let Some(resource) = resource {
            pairs.append_pair("resource", resource);
        }
    }
    Ok(url.to_string())
}

fn valid_token(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && value.bytes().all(|byte| byte.is_ascii_graphic())
}

async fn parse_token_response(response: Response, what: &str) -> Result<TokenResponse> {
    let status = response.status();
    let body = read_limited(response, MAX_DOCUMENT).await?;
    ensure!(status.is_success(), "{what} failed ({status})");
    let value: Value = serde_json::from_slice(&body).context("invalid token response")?;
    let access_token = value["access_token"]
        .as_str()
        .filter(|value| valid_token(value, 8192))
        .context("token response missing access_token")?
        .to_owned();
    let refresh_token = value["refresh_token"]
        .as_str()
        .filter(|value| valid_token(value, 8192))
        .map(str::to_owned);
    let expires_in = value["expires_in"]
        .as_i64()
        .or_else(|| {
            value["expires_in"]
                .as_str()
                .and_then(|raw| raw.parse::<i64>().ok())
        })
        .filter(|seconds| (1..=31_536_000).contains(seconds));
    Ok(TokenResponse {
        access_token,
        refresh_token,
        expires_in,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn exchange_code(
    client: &Client,
    token_endpoint: &str,
    code: &str,
    redirect_uri: &str,
    client_id: &str,
    client_secret: Option<&str>,
    verifier: &str,
    resource: Option<&str>,
) -> Result<TokenResponse> {
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", verifier),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    if let Some(resource) = resource {
        form.push(("resource", resource));
    }
    let response = client
        .post(token_endpoint)
        .header(ACCEPT, "application/json")
        .form(&form)
        .send()
        .await?;
    parse_token_response(response, "token exchange").await
}

pub async fn refresh_token(
    client: &Client,
    token_endpoint: &str,
    refresh: &str,
    client_id: &str,
    client_secret: Option<&str>,
    resource: Option<&str>,
) -> Result<TokenResponse> {
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
        ("client_id", client_id),
    ];
    if let Some(secret) = client_secret {
        form.push(("client_secret", secret));
    }
    if let Some(resource) = resource {
        form.push(("resource", resource));
    }
    let response = client
        .post(token_endpoint)
        .header(ACCEPT, "application/json")
        .form(&form)
        .send()
        .await?;
    parse_token_response(response, "token refresh").await
}

/// Load a persisted token file, enforcing owner-only permissions.
pub fn load_token(path: &Path) -> Result<Token> {
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_file()
            && !info.file_type().is_symlink()
            && info.len() > 0
            && info.len() <= MAX_TOKEN_FILE,
        "invalid MCP OAuth token file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            info.permissions().mode() & 0o077 == 0,
            "MCP OAuth token must be private to its owner"
        );
    }
    let raw = std::fs::read_to_string(path)?;
    let token: Token = serde_json::from_str(&raw).context("invalid MCP OAuth token file")?;
    ensure!(
        valid_token(&token.access_token, 8192)
            && token.token_endpoint.len() <= 4096
            && token.client_id.len() <= 512,
        "invalid MCP OAuth token file"
    );
    Ok(token)
}

static TEMP: AtomicU64 = AtomicU64::new(0);

/// Atomically replace a token file, keeping it owner-only (0600).
pub fn save_token(path: &Path, token: &Token) -> Result<()> {
    let dir: PathBuf = path
        .parent()
        .context("invalid MCP OAuth token path")?
        .to_path_buf();
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .context("invalid MCP OAuth token path")?;
    ensure!(
        path.is_absolute() && !name.is_empty() && !name.contains('/') && !name.contains('\\'),
        "invalid MCP OAuth token path"
    );
    let raw = serde_json::to_vec(token)?;
    let temp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::SeqCst)
    ));
    let result = (|| -> Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&raw)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        #[cfg(unix)]
        if let Ok(directory) = std::fs::File::open(&dir) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    let metadata = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.permissions().mode() & 0o077 == 0,
            "MCP OAuth token must be private to its owner"
        );
    }
    #[cfg(not(unix))]
    let _ = metadata;
    Ok(())
}

/// Refresh an expired (or soon expiring) access token in place and persist it.
static REFRESH_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

pub async fn refresh_if_due(path: &Path, token: &mut Token) -> Result<()> {
    if token.expires_at - unix_now() >= 30 {
        return Ok(());
    }
    let Some(refresh) = token
        .refresh_token
        .clone()
        .filter(|value| valid_token(value, 8192))
    else {
        return Ok(());
    };
    let _guard = REFRESH_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    // Re-read after acquiring the lock: another concurrent caller may already have refreshed the file.
    if let Ok(fresh) = load_token(path) {
        *token = fresh;
        if token.expires_at - unix_now() >= 30 {
            return Ok(());
        }
    }
    let client = client()?;
    let response = refresh_token(
        &client,
        &token.token_endpoint,
        &refresh,
        &token.client_id,
        token.client_secret.as_deref(),
        token.resource.as_deref(),
    )
    .await
    .context("MCP OAuth token refresh failed")?;
    token.access_token = response.access_token;
    if response.refresh_token.is_some() {
        token.refresh_token = response.refresh_token;
    }
    token.expires_at = unix_now() + response.expires_in.unwrap_or(3600);
    save_token(path, token)?;
    Ok(())
}

/// Extract query parameters from an authorization callback URL.
pub fn callback_parameters(
    callback: &str,
) -> Result<(Option<String>, Option<String>, Option<String>)> {
    let raw = callback.trim();
    ensure!(!raw.is_empty(), "回调地址为空");
    if !raw.contains("://") {
        ensure!(
            raw.len() <= 2048 && !raw.chars().any(char::is_control),
            "invalid authorization code"
        );
        return Ok((Some(raw.to_owned()), None, None));
    }
    let url = Url::parse(raw).context("回调地址格式无效")?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "error_description" if error.is_none() => error = Some(value.into_owned()),
            _ => {}
        }
    }
    if error.as_deref().is_some_and(str::is_empty) {
        error = None;
    }
    Ok((code, state, error))
}

/// Parse the first line of an HTTP request into its target path and query.
pub fn request_target(raw: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(raw).context("invalid callback request")?;
    let line = text.lines().next().context("empty callback request")?;
    let mut parts = line.split_whitespace();
    let method = parts.next().context("missing callback method")?;
    ensure!(method == "GET", "callback requires GET");
    let target = parts.next().context("missing callback target")?;
    ensure!(
        target.starts_with('/') && target.len() <= 4096 && !target.chars().any(char::is_control),
        "invalid callback target"
    );
    Ok(target.to_owned())
}

pub struct LoopbackCallback {
    pub path: String,
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

pub fn parse_loopback_target(target: &str) -> Result<LoopbackCallback> {
    let url =
        Url::parse(&format!("http://127.0.0.1{target}")).context("invalid callback target")?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "error_description" if error.is_none() => error = Some(value.into_owned()),
            _ => {}
        }
    }
    Ok(LoopbackCallback {
        path: url.path().to_owned(),
        code,
        state,
        error,
    })
}

/// Reject a token file that is unreadable or unparseable before use.
pub fn ensure_readable(path: &Path) -> Result<()> {
    let _ = load_token(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1rFWgxrWqYg4t5E";
        assert_eq!(
            challenge(verifier),
            "NET7pG7p4_2liVyRfvabNjR3Uib6vmMcU_f6itOD_5k"
        );
    }

    #[test]
    fn random_tokens_are_distinct_and_url_safe() {
        let first = random_token().unwrap();
        let second = random_token().unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), 43);
        assert!(
            first
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        );
    }

    #[test]
    fn header_parameter_reads_quoted_and_bare_values() {
        assert_eq!(
            header_parameter(
                r#"Bearer resource_metadata="https://example.test/.well-known/oauth-protected-resource/mcp", scope="read""#,
                "resource_metadata"
            ),
            Some("https://example.test/.well-known/oauth-protected-resource/mcp".into())
        );
        assert_eq!(
            header_parameter(
                "Bearer resource_metadata=https://example.test/meta",
                "resource_metadata"
            ),
            Some("https://example.test/meta".into())
        );
        assert_eq!(
            header_parameter("Bearer scope=\"read\"", "resource_metadata"),
            None
        );
    }

    #[test]
    fn callback_parameters_extract_code_state_and_error() {
        let (code, state, error) =
            callback_parameters("http://127.0.0.1:5555/callback?code=abc&state=xyz").unwrap();
        assert_eq!(code.as_deref(), Some("abc"));
        assert_eq!(state.as_deref(), Some("xyz"));
        assert!(error.is_none());
        let (code, state, error) =
            callback_parameters("http://127.0.0.1:5555/callback?error=access_denied&state=xyz")
                .unwrap();
        assert!(code.is_none());
        assert_eq!(state.as_deref(), Some("xyz"));
        assert_eq!(error.as_deref(), Some("access_denied"));
        let (code, state, error) = callback_parameters("plain-code").unwrap();
        assert_eq!(code.as_deref(), Some("plain-code"));
        assert!(state.is_none() && error.is_none());
        assert!(callback_parameters("  ").is_err());
    }

    #[test]
    fn loopback_target_requires_get_and_absolute_path() {
        let target =
            request_target(b"GET /callback?code=one&state=two HTTP/1.1\r\nHost: x\r\n\r\n")
                .unwrap();
        let callback = parse_loopback_target(&target).unwrap();
        assert_eq!(callback.path, "/callback");
        assert_eq!(callback.code.as_deref(), Some("one"));
        assert_eq!(callback.state.as_deref(), Some("two"));
        assert!(callback.error.is_none());
        assert!(request_target(b"POST /callback HTTP/1.1\r\n").is_err());
        assert!(request_target(b"GET relative HTTP/1.1\r\n").is_err());
    }

    #[test]
    fn token_file_roundtrips_with_owner_only_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.oauth.json");
        let token = Token {
            access_token: "access-one".into(),
            refresh_token: Some("refresh-one".into()),
            expires_at: 1234567890,
            token_endpoint: "https://example.test/token".into(),
            client_id: "aster-client".into(),
            client_secret: None,
            resource: Some("https://example.test/mcp".into()),
        };
        save_token(&path, &token).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let loaded = load_token(&path).unwrap();
        assert_eq!(loaded.access_token, "access-one");
        assert_eq!(loaded.refresh_token.as_deref(), Some("refresh-one"));
        assert_eq!(loaded.expires_at, 1234567890);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_token(&path).is_err());
        }
    }

    #[test]
    fn oauth_endpoint_urls_require_https_or_loopback_and_block_metadata_ranges() {
        assert!(validate_endpoint_url("https://auth.example.com/token", "token endpoint").is_ok());
        assert!(validate_endpoint_url("http://127.0.0.1:8080/token", "token endpoint").is_ok());
        assert!(validate_endpoint_url("http://localhost:8080/token", "token endpoint").is_ok());
        assert!(validate_endpoint_url("http://example.com/token", "token endpoint").is_err());
        assert!(
            validate_endpoint_url("http://169.254.169.254/latest/meta-data", "token endpoint")
                .is_err()
        );
        assert!(validate_endpoint_url("https://169.254.169.254/latest", "token endpoint").is_err());
        assert!(validate_endpoint_url("http://[fe80::1]/token", "token endpoint").is_err());
        assert!(validate_endpoint_url("http://0.0.0.0/token", "token endpoint").is_err());
    }

    #[tokio::test]
    async fn concurrent_refresh_if_due_refreshes_only_once_on_server() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrd};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let hits_srv = std::sync::Arc::clone(&hits);
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let counter = std::sync::Arc::clone(&hits_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let mut total = 0usize;
                    loop {
                        match sock.read(&mut buf[total..]).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                total += n;
                                let text = String::from_utf8_lossy(&buf[..total]);
                                if let Some(pos) = text.find("\r\n\r\n") {
                                    let cl = text[..pos]
                                        .lines()
                                        .find_map(|l| {
                                            l.to_ascii_lowercase()
                                                .strip_prefix("content-length:")
                                                .and_then(|v| v.trim().parse::<usize>().ok())
                                        })
                                        .unwrap_or(0);
                                    if total >= pos + 4 + cl {
                                        break;
                                    }
                                }
                                if total == buf.len() {
                                    break;
                                }
                            }
                        }
                    }
                    counter.fetch_add(1, AtomicOrd::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                    let body = r#"{"access_token":"fresh-access-token-123","refresh_token":"fresh-refresh-123","expires_in":3600}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token.json");
        let initial = Token {
            access_token: "old-access-token".into(),
            refresh_token: Some("refresh-token-1".into()),
            expires_at: unix_now() - 5,
            token_endpoint: format!("http://{addr}/token"),
            client_id: "client-123".into(),
            client_secret: None,
            resource: None,
        };
        save_token(&path, &initial).unwrap();

        let mut handles = Vec::new();
        for _ in 0..4 {
            let p = path.clone();
            handles.push(tokio::spawn(async move {
                let mut tok = load_token(&p).unwrap();
                refresh_if_due(&p, &mut tok).await.unwrap();
                tok.access_token
            }));
        }
        for h in handles {
            assert_eq!(h.await.unwrap(), "fresh-access-token-123");
        }
        assert_eq!(
            hits.load(AtomicOrd::SeqCst),
            1,
            "concurrent callers must share one refresh via lock + disk recheck"
        );
        let stored = load_token(&path).unwrap();
        assert_eq!(stored.access_token, "fresh-access-token-123");
        server.abort();
    }
}
