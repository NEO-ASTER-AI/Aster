//! Request-scoped MCP Streamable HTTP. Each approval gets a new discovery
//! connection. A failed POST is never retried, including after session loss.
use super::{BUDGET, FRAME, MODERN, Message, Protocol, classify, headers, oauth, sse::Events};
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::Tool;
use reqwest::{
    Client, Method, RequestBuilder, Response, StatusCode, Url,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{io::AsyncReadExt, time::timeout};

const VERSION: &str = "mcp-protocol-version";
const SESSION: &str = "mcp-session-id";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bearer_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    header_file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oauth_file: Option<PathBuf>,
    #[serde(default)]
    pub(super) protocol: Protocol,
}

pub(super) struct Link {
    url: Url,
    client: Client,
    session: Option<HeaderValue>,
    remaining: usize,
}

fn validate_file(path: &Path, limit: u64, secret: bool) -> Result<()> {
    let info = path.symlink_metadata()?;
    ensure!(
        path.is_absolute() && info.is_file() && info.len() > 0 && info.len() <= limit,
        "MCP needs an absolute, non-empty regular file within the size limit"
    );
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            info.permissions().mode() & 0o077 == 0,
            "MCP token must be private to its owner"
        );
    }
    #[cfg(not(unix))]
    let _ = secret;
    Ok(())
}

async fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut contents = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(limit + 1)
        .read_to_end(&mut contents)
        .await?;
    ensure!(contents.len() <= limit as usize, "file too large");
    Ok(contents)
}

impl Config {
    pub(super) fn new(
        url: String,
        bearer_file: Option<PathBuf>,
        ca_file: Option<PathBuf>,
        protocol: Protocol,
    ) -> Self {
        Self {
            url,
            bearer_file,
            ca_file,
            header_file: None,
            oauth_file: None,
            protocol,
        }
    }
    pub(super) fn set_header_file(&mut self, path: PathBuf) {
        self.header_file = Some(path);
    }
    pub(super) fn set_oauth_file(&mut self, path: PathBuf) {
        self.oauth_file = Some(path);
    }
    fn endpoint(&self) -> Result<Url> {
        let url = Url::parse(&self.url)?;
        let local = url
            .host_str()
            .and_then(|s| s.trim_matches(['[', ']']).parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && local && self.ca_file.is_none()),
            "MCP requires HTTPS except for literal loopback IP addresses"
        );
        ensure!(
            url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && url.query().is_none()
                && self.url.len() <= 4096
                && !self
                    .url
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            "invalid MCP endpoint"
        );
        Ok(url)
    }

    pub(super) fn has_authentication(&self) -> bool {
        self.bearer_file.is_some() || self.oauth_file.is_some() || self.header_file.is_some()
    }

    pub(super) fn origin(&self) -> Result<String> {
        Ok(self.endpoint()?.origin().ascii_serialization())
    }

    pub(super) fn validate(&self) -> Result<()> {
        self.endpoint()?;
        if let Some(file) = &self.ca_file {
            validate_file(file, 65536, false)?;
        }
        if let Some(file) = &self.bearer_file {
            validate_file(file, 8192, true)?;
        }
        ensure!(
            !(self.bearer_file.is_some() && self.oauth_file.is_some()),
            "MCP server cannot configure both bearer_file and oauth_file"
        );
        if let Some(file) = &self.header_file {
            validate_file(file, 65536, true)?;
        }
        if let Some(file) = &self.oauth_file {
            validate_file(file, 16384, true)?;
        }
        Ok(())
    }

    async fn load_default_headers(&self) -> Result<reqwest::header::HeaderMap> {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(path) = &self.bearer_file {
            let bytes = read_file(path, 8192).await?;
            let value = std::str::from_utf8(&bytes)?.trim_end_matches(['\n', '\r']);
            ensure!(
                !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic()),
                "invalid MCP token"
            );
            let mut header = HeaderValue::from_str(&format!("Bearer {value}"))?;
            header.set_sensitive(true);
            headers.insert(AUTHORIZATION, header);
        }
        if let Some(path) = &self.header_file {
            let bytes = read_file(path, 65536).await?;
            let values: BTreeMap<String, String> =
                serde_json::from_slice(&bytes).context("invalid MCP header file")?;
            ensure!(values.len() <= 64, "too many MCP headers");
            for (key, value) in values {
                ensure!(
                    key.len() <= 128 && !key.is_empty(),
                    "invalid MCP header name"
                );
                let name =
                    HeaderName::from_bytes(key.as_bytes()).context("invalid MCP header name")?;
                ensure!(
                    name != AUTHORIZATION || headers.get(AUTHORIZATION).is_none(),
                    "MCP header file cannot override a configured Authorization credential"
                );
                ensure!(
                    value.len() <= 8192 && !value.contains(['\r', '\n', '\0']),
                    "invalid MCP header value"
                );
                let mut header =
                    HeaderValue::from_str(&value).context("invalid MCP header value")?;
                header.set_sensitive(true);
                headers.insert(name, header);
            }
        }
        if let Some(path) = &self.oauth_file {
            ensure!(
                headers.get(AUTHORIZATION).is_none(),
                "MCP server cannot combine OAuth with another Authorization credential"
            );
            let mut token = oauth::load_token(path)?;
            oauth::refresh_if_due(path, &mut token).await?;
            ensure!(
                !token.access_token.is_empty()
                    && token
                        .access_token
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic()),
                "invalid MCP OAuth token"
            );
            let mut header = HeaderValue::from_str(&format!("Bearer {}", token.access_token))?;
            header.set_sensitive(true);
            headers.insert(AUTHORIZATION, header);
        }
        Ok(headers)
    }

    pub(super) async fn open(&self) -> Result<Link> {
        self.validate()?;
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(20));
        if let Some(path) = &self.ca_file {
            let ca = reqwest::Certificate::from_pem(&read_file(path, 65536).await?)?;
            builder = builder
                .tls_built_in_root_certs(false)
                .add_root_certificate(ca);
        }
        let headers = self.load_default_headers().await?;
        if !headers.is_empty() {
            builder = builder.default_headers(headers);
        }
        Ok(Link {
            client: builder.build()?,
            url: self.endpoint()?,
            session: None,
            remaining: BUDGET,
        })
    }
}

impl Link {
    fn request(&self, method: Method, revision: Option<&str>) -> RequestBuilder {
        let mut request = self
            .client
            .request(method, self.url.clone())
            .header(ACCEPT, "application/json, text/event-stream");
        if let Some(version) = revision {
            request = request.header(VERSION, version);
        }
        if let Some(id) = &self.session {
            request = request.header(SESSION, id.clone());
        }
        request
    }

    fn budget(&mut self, size: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(size)
            .context("MCP response budget exceeded")?;
        Ok(())
    }

    pub(super) async fn send(&mut self, message: Value, revision: &str) -> Result<()> {
        let mut response = self
            .request(Method::POST, Some(revision))
            .json(&message)
            .send()
            .await?;
        ensure!(
            response.status() == StatusCode::ACCEPTED && response.chunk().await?.is_none(),
            "MCP acknowledgement expected"
        );
        Ok(())
    }

    async fn start(
        &mut self,
        request: Value,
        version: &str,
        tool: Option<&Tool>,
    ) -> Result<Response> {
        let method = request["method"].as_str().context("missing MCP method")?;
        let initialize = method == "initialize";
        let mut post = self.request(Method::POST, (!initialize).then_some(version));
        if version == MODERN {
            post = post.header("mcp-method", method);
            if let Some(tool) = tool {
                post = post
                    .header("mcp-name", headers::encode(&tool.name)?)
                    .headers(headers::parameters(
                        &tool.schema,
                        Some(&request["params"]["arguments"]),
                    )?);
            }
        }
        let body = serde_json::to_vec(&request)?;
        ensure!(body.len() <= FRAME, "MCP request too large");
        let response = post
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await?;
        ensure!(
            response.status() == StatusCode::OK,
            "MCP request failed ({})",
            response.status()
        );
        if let Some(id) = response.headers().get(SESSION) {
            ensure!(
                response.headers().get_all(SESSION).iter().count() == 1
                    && (1..=512).contains(&id.len())
                    && id.as_bytes().iter().all(u8::is_ascii_graphic),
                "invalid MCP session ID"
            );
            if initialize {
                let mut id = id.clone();
                id.set_sensitive(true);
                self.session = Some(id);
            } else {
                ensure!(
                    self.session.as_ref() == Some(id),
                    "unexpected MCP session change"
                );
            }
        }
        Ok(response)
    }

    pub(super) async fn ask(
        &mut self,
        request: Value,
        seq: u32,
        version: &str,
        tool: Option<&Tool>,
    ) -> Result<Value> {
        let mut response = self.start(request, version, tool).await?;
        let mime = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            .context("MCP content type required")?;
        let modern = version == MODERN;
        if mime.eq_ignore_ascii_case("application/json") {
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                self.budget(chunk.len())?;
                ensure!(body.len() + chunk.len() <= FRAME, "MCP frame too large");
                body.extend_from_slice(&chunk);
            }
            return match classify(serde_json::from_slice(&body)?, seq, modern)? {
                Message::Result(value) => Ok(value),
                _ => bail!("expected a single MCP response"),
            };
        }
        ensure!(
            mime.eq_ignore_ascii_case("text/event-stream"),
            "invalid MCP response type"
        );
        let mut events = Events::default();
        let mut count = 0;
        while let Some(chunk) = response.chunk().await? {
            self.budget(chunk.len())?;
            for &byte in &chunk {
                let Some(msg) = events.push(byte)? else {
                    continue;
                };
                count += 1;
                ensure!(count <= 128, "too many notifications");
                match classify(msg, seq, modern)? {
                    Message::Notification => {}
                    Message::Respond(reply) => self.send(reply, version).await?,
                    Message::Result(value) => return Ok(value),
                }
            }
        }
        bail!("MCP stream ended without a response")
    }

    pub(super) async fn close(self, version: &str) {
        if self.session.is_some() {
            let _ = timeout(
                Duration::from_millis(700),
                self.request(Method::DELETE, Some(version)).send(),
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Server;

    #[test]
    fn endpoint_may_only_be_selected_from_local_configuration() {
        for address in [
            "https://example.org/mcp",
            "http://127.0.0.1:9987/mcp",
            "http://[::1]/mcp",
        ] {
            let config: Server = toml::from_str(&format!("url={address:?}")).unwrap();
            config.validate().unwrap();
        }
        for address in [
            "https://u:p@example.org/mcp",
            "http://example.org/mcp",
            "file:///foo",
            "https://example.org/mcp?token=dummy",
            "https://example.org/mcp#abc",
            "http://localhost",
        ] {
            let config: Server = toml::from_str(&format!("url={address:?}")).unwrap();
            assert!(config.validate().is_err(), "{address}");
        }
        assert!(
            toml::from_str::<Server>("url='https://example.org'\nprogram='/tmp/bin'\ncwd='/'")
                .is_err()
        );
        assert!(toml::from_str::<Server>("url='https://example.org'\nbearer='raw'").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn credential_must_be_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "one-use").unwrap();
        let config: Server =
            toml::from_str(&format!("url='https://example.org'\nbearer_file={path:?}")).unwrap();
        for (mode, ok) in [(0o644, false), (0o640, false), (0o600, true), (0o400, true)] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(config.validate().is_ok(), ok);
        }
    }
}
