//! Per-operation MCP connections. Only operator-configured endpoints are reachable.
//! The definition is rediscovered and compared on the connection used for tools/call.
mod headers;
mod http;
pub mod oauth;
pub mod remote;
mod sse;
mod stdio;

use anyhow::{Context, Result, bail, ensure};
use aster_protocol::Tool;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

static SLOTS: Semaphore = Semaphore::const_new(4);
const FRAME: usize = 1024 * 1024;
const BUDGET: usize = 4 * FRAME;
const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Protocol {
    #[default]
    #[serde(rename = "2025-11-25")]
    Legacy,
    #[serde(rename = "2026-07-28")]
    Modern,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Server {
    Stdio(stdio::Config),
    Http(http::Config),
}

/// Captures the whole wire definition, including fields hidden from clients.
#[derive(PartialEq)]
pub struct Checked {
    pub tool: Tool,
    signature: [u8; 32],
    output: Option<Value>,
    pub revision: String,
}

enum Wire {
    Local(Box<stdio::Pipe>),
    Remote(Box<http::Link>),
}

struct Connection {
    wire: Wire,
    revision: String,
    seq: u32,
}

enum Message {
    Result(Value),
    Respond(Value),
    Notification,
}

fn classify(mut msg: Value, seq: u32, modern: bool) -> Result<Message> {
    ensure!(msg["jsonrpc"] == "2.0", "invalid MCP JSON-RPC version");
    if let Some(method) = msg["method"].as_str() {
        ensure!(
            msg.get("result").is_none() && msg.get("error").is_none(),
            "unexpected response"
        );
        let Some(id) = msg.get("id") else {
            return Ok(Message::Notification);
        };
        ensure!(
            !modern && (id.is_i64() || id.is_string()),
            "unexpected MCP server request"
        );
        let mut reply = json!({"jsonrpc":"2.0","id":id});
        if method == "ping" {
            reply["result"] = json!({});
        } else {
            reply["error"] = json!({"code":-32601,"message":"Unsupported method"});
        }
        return Ok(Message::Respond(reply));
    }
    ensure!(
        msg["id"] == seq && msg["result"].is_object() && msg.get("error").is_none(),
        "unexpected or failed MCP response"
    );
    Ok(Message::Result(msg["result"].take()))
}

impl Connection {
    async fn ask(&mut self, method: &str, mut params: Value, tool: Option<&Tool>) -> Result<Value> {
        self.seq += 1;
        let modern = self.revision == MODERN;
        if modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": MODERN,
                "io.modelcontextprotocol/clientInfo":{"name":"Aster","version":env!("CARGO_PKG_VERSION")},
                "io.modelcontextprotocol/clientCapabilities": {}
            });
        }
        let request = json!({"jsonrpc":"2.0","id":self.seq,"method":method,"params":params});
        match &mut self.wire {
            Wire::Local(pipe) => pipe.ask(request, self.seq, modern).await,
            Wire::Remote(link) => link.ask(request, self.seq, &self.revision, tool).await,
        }
    }

    async fn initialize(&mut self) -> Result<()> {
        let hello = if self.revision == MODERN {
            let info = self.ask("server/discover", json!({}), None).await?;
            ensure!(
                info["supportedVersions"]
                    .as_array()
                    .is_some_and(|versions| versions.iter().any(|v| v == MODERN)),
                "unsupported MCP revision"
            );
            info
        } else {
            let init = self
                .ask(
                    "initialize",
                    json!({"protocolVersion":LEGACY,"capabilities":{},
                "clientInfo":{"name":"Aster","version":env!("CARGO_PKG_VERSION")}}),
                    None,
                )
                .await?;
            let version = init["protocolVersion"]
                .as_str()
                .context("no MCP protocol version")?;
            ensure!(
                matches!(version, LEGACY | "2025-06-18" | "2025-03-26")
                    || (version == "2024-11-05" && matches!(self.wire, Wire::Local(_))),
                "unsupported MCP revision"
            );
            self.revision = version.to_string();
            let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
            match &mut self.wire {
                Wire::Local(pipe) => pipe.write(ready).await?,
                Wire::Remote(link) => link.send(ready, version).await?,
            }
            init
        };
        ensure!(
            hello["capabilities"]["tools"].is_object(),
            "MCP tools are unavailable"
        );
        Ok(())
    }

    async fn discover(&mut self) -> Result<Vec<Checked>> {
        self.initialize().await?;
        let mut params = json!({});
        let mut result = Vec::new();
        let mut names = BTreeSet::new();
        let mut pages = BTreeSet::new();
        for _ in 0..16 {
            let page = self.ask("tools/list", params, None).await?;
            for raw in page["tools"].as_array().context("invalid tools page")? {
                let tool = serde_json::from_value::<Tool>(raw.clone())?;
                ensure!(
                    names.len() < 256
                        && !tool.name.trim().is_empty()
                        && tool.name.len() <= 512
                        && !tool.name.chars().any(char::is_control)
                        && names.insert(tool.name.clone())
                        && tool.schema.is_object(),
                    "invalid tool catalog"
                );
                if self.revision == MODERN
                    && matches!(self.wire, Wire::Remote(_))
                    && headers::parameters(&tool.schema, None).is_err()
                {
                    // A single invalid header annotation cannot disable unrelated tools.
                    continue;
                }
                let output = raw.get("outputSchema").cloned();
                ensure!(
                    output.as_ref().is_none_or(Value::is_object),
                    "invalid output schema"
                );
                result.push(Checked {
                    tool,
                    signature: Sha256::digest(serde_json::to_vec(raw)?).into(),
                    output,
                    revision: self.revision.clone(),
                });
            }
            if page["nextCursor"].is_null() {
                return Ok(result);
            }
            let cursor = page["nextCursor"].as_str().context("invalid cursor")?;
            ensure!(
                !cursor.is_empty() && pages.insert(cursor.to_string()),
                "repeated MCP cursor"
            );
            params = json!({"cursor":cursor});
        }
        bail!("too many pages")
    }

    async fn run(
        &mut self,
        invoke: Option<(&Checked, &Value)>,
    ) -> Result<(Vec<Checked>, Option<Value>)> {
        let tools = self.discover().await?;
        let Some((definition, args)) = invoke else {
            return Ok((tools, None));
        };
        ensure!(tools.contains(definition), "tool changed after approval");
        let answer = self
            .ask(
                "tools/call",
                json!({"name":definition.tool.name,"arguments":args}),
                Some(&definition.tool),
            )
            .await?;
        ensure!(
            answer["content"].is_array() && answer.get("isError").is_none_or(Value::is_boolean),
            "invalid MCP tool result"
        );
        if let Some(schema) = &definition.output
            && answer["isError"] != true
        {
            validate_value(schema.clone(), answer["structuredContent"].clone()).await?;
        }
        Ok((tools, Some(answer)))
    }
}

async fn validate_value(schema: Value, input: Value) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        // Remotely supplied schemas cannot load network or file resources.
        let validator = jsonschema::validator_for(&schema)
            .map_err(|_| anyhow::anyhow!("invalid MCP schema"))?;
        ensure!(validator.is_valid(&input), "MCP schema mismatch");
        Ok(())
    })
    .await?
}

impl Server {
    pub fn stdio(
        program: std::path::PathBuf,
        args: Vec<String>,
        cwd: std::path::PathBuf,
        home: Option<std::path::PathBuf>,
        protocol: Protocol,
    ) -> Self {
        Self::Stdio(stdio::Config::new(program, args, cwd, home, protocol))
    }

    pub fn http(
        url: String,
        bearer_file: Option<std::path::PathBuf>,
        ca_file: Option<std::path::PathBuf>,
        protocol: Protocol,
    ) -> Self {
        Self::Http(http::Config::new(url, bearer_file, ca_file, protocol))
    }

    /// Attach a private JSON map of extra HTTP headers (values are secrets).
    pub fn with_header_file(mut self, path: std::path::PathBuf) -> Self {
        if let Self::Http(config) = &mut self {
            config.set_header_file(path);
        }
        self
    }

    /// Attach a private OAuth token file used to obtain the bearer credential.
    pub fn with_oauth_file(mut self, path: std::path::PathBuf) -> Self {
        if let Self::Http(config) = &mut self {
            config.set_oauth_file(path);
        }
        self
    }

    /// Attach a private JSON map of extra stdio environment variables.
    pub fn with_env_file(mut self, path: std::path::PathBuf) -> Self {
        if let Self::Stdio(config) = &mut self {
            config.set_env_file(path);
        }
        self
    }

    pub fn transport_kind(&self) -> &'static str {
        match self {
            Self::Stdio(_) => "stdio",
            Self::Http(_) => "http",
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Stdio(config) => config.validate(),
            Self::Http(config) => config.validate(),
        }
    }
    pub fn describe(&self, name: &str) -> Result<aster_protocol::McpService> {
        let (transport, revision, authenticated) = match self {
            Self::Stdio(config) => ("stdio", config.protocol, false),
            Self::Http(config) => ("http", config.protocol, config.has_authentication()),
        };
        Ok(aster_protocol::McpService {
            name: name.to_owned(),
            transport: transport.to_owned(),
            origin: self.destination()?,
            protocol: if revision == Protocol::Modern {
                MODERN
            } else {
                LEGACY
            }
            .to_owned(),
            authenticated,
        })
    }
    pub fn destination(&self) -> Result<String> {
        match self {
            Self::Stdio(_) => Ok("stdio".into()),
            Self::Http(config) => config.origin(),
        }
    }
    async fn connect(
        &self,
        invoke: Option<(&Checked, &Value)>,
    ) -> Result<(Vec<Checked>, Option<Value>)> {
        let _permit = SLOTS.try_acquire()?;
        let (wire, protocol) = match self {
            Self::Stdio(config) => (Wire::Local(Box::new(config.open()?)), config.protocol),
            Self::Http(config) => (
                Wire::Remote(Box::new(config.open().await?)),
                config.protocol,
            ),
        };
        let mut client = Connection {
            wire,
            seq: 0,
            revision: match protocol {
                Protocol::Modern => MODERN,
                Protocol::Legacy => LEGACY,
            }
            .to_string(),
        };
        let result = timeout(Duration::from_secs(20), client.run(invoke)).await;
        match client.wire {
            Wire::Local(pipe) => pipe.close().await,
            Wire::Remote(link) => link.close(&client.revision).await,
        }
        result?
    }
    pub async fn list(&self) -> Result<Vec<Tool>> {
        Ok(self
            .connect(None)
            .await?
            .0
            .into_iter()
            .map(|entry| entry.tool)
            .collect())
    }
    pub async fn check(&self, name: &str, args: &Value) -> Result<Checked> {
        ensure!(
            args.is_object() && serde_json::to_vec(args)?.len() <= 65536,
            "invalid arguments"
        );
        let tool = self
            .connect(None)
            .await?
            .0
            .into_iter()
            .find(|t| t.tool.name == name)
            .context("unknown tool")?;
        validate_value(tool.tool.schema.clone(), args.clone()).await?;
        if tool.revision == MODERN && matches!(self, Self::Http(_)) {
            headers::parameters(&tool.tool.schema, Some(args))?;
        }
        Ok(tool)
    }
    pub fn mirrored_headers(&self, tool: &Checked, args: &Value) -> Result<Vec<String>> {
        if tool.revision == MODERN && matches!(self, Self::Http(_)) {
            let mut keys = headers::parameters(&tool.tool.schema, Some(args))?
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            keys.sort_unstable();
            return Ok(keys);
        }
        Ok(vec![])
    }
    pub async fn invoke(&self, tool: &Checked, args: &Value) -> Result<Value> {
        self.connect(Some((tool, args)))
            .await?
            .1
            .context("missing result")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn stdio_constructor_validates_and_roundtrips_optional_home() {
        let dir = tempfile::tempdir().unwrap();
        let program = std::env::current_exe().unwrap();
        let cwd = dir.path().to_path_buf();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let config = Server::stdio(
            program.clone(),
            vec!["--mode".into(), "rpc".into()],
            cwd.clone(),
            Some(home.clone()),
            Protocol::Legacy,
        );
        assert_eq!(config.transport_kind(), "stdio");
        config.validate().unwrap();
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("\"home\""), "{json}");
        let back: Server = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
        let service = back.describe("local").unwrap();
        assert_eq!(service.transport, "stdio");
        assert_eq!(service.origin, "stdio");
        assert_eq!(service.protocol, "2025-11-25");
        assert!(!service.authenticated);

        let program = program.to_str().unwrap();
        let cwd = cwd.to_str().unwrap();
        let static_config: Server =
            toml::from_str(&format!("program={program:?}\ncwd={cwd:?}\n")).unwrap();
        static_config.validate().unwrap();
        let value = serde_json::to_value(&static_config).unwrap();
        assert!(value.get("home").is_none(), "{value}");

        let relative_home = Server::stdio(
            PathBuf::from(program),
            vec![],
            PathBuf::from(cwd),
            Some(PathBuf::from("relative-home")),
            Protocol::Legacy,
        );
        assert!(relative_home.validate().is_err());
        let relative_cwd = Server::stdio(
            PathBuf::from(program),
            vec![],
            PathBuf::from("relative-cwd"),
            None,
            Protocol::Legacy,
        );
        assert!(relative_cwd.validate().is_err());
        let relative_program = Server::stdio(
            PathBuf::from("relative-program"),
            vec![],
            PathBuf::from(cwd),
            None,
            Protocol::Legacy,
        );
        assert!(relative_program.validate().is_err());
    }

    #[test]
    fn http_constructor_validates_and_roundtrips() {
        let config = Server::http(
            "https://example.org/mcp".into(),
            None,
            None,
            Protocol::Modern,
        );
        assert_eq!(config.transport_kind(), "http");
        config.validate().unwrap();
        let json = serde_json::to_string(&config).unwrap();
        assert!(json.contains("2026-07-28"), "{json}");
        assert!(!json.contains("bearer_file"), "{json}");
        let back: Server = serde_json::from_str(&json).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
        let service = back.describe("remote").unwrap();
        assert_eq!(service.transport, "http");
        assert_eq!(service.origin, "https://example.org");
        assert_eq!(service.protocol, "2026-07-28");
        assert!(!service.authenticated);

        for url in [
            "http://example.org/mcp",
            "https://example.org/mcp?token=dummy",
            "https://example.org/mcp#fragment",
            "file:///tmp/mcp",
            "http://localhost/mcp",
            "https://user:pass@example.org/mcp",
        ] {
            assert!(
                Server::http(url.into(), None, None, Protocol::Legacy)
                    .validate()
                    .is_err(),
                "{url}"
            );
        }
        assert!(
            Server::http(
                "http://127.0.0.1:9000/mcp".into(),
                None,
                None,
                Protocol::Legacy
            )
            .validate()
            .is_ok()
        );
    }
}
