//! Bounded, per-operation stdio connections to trusted local MCP servers.
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::Tool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    sync::Semaphore,
    time::timeout,
};

static SLOTS: Semaphore = Semaphore::const_new(4);
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: PathBuf,
}
struct Connection {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    seq: u32,
    remaining: u64,
}
impl Connection {
    async fn write(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }
    async fn ask(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        self.write(json!({"jsonrpc":"2.0","id":self.seq,"method":method,"params":params}))
            .await?;
        for _ in 0..128 {
            let mut line = Vec::new();
            let n = (&mut self.output)
                .take(self.remaining.min(1_048_576))
                .read_until(b'\n', &mut line)
                .await?;
            ensure!(
                line.last() == Some(&b'\n'),
                "invalid MCP frame or size limit"
            );
            self.remaining -= n as u64;
            let mut reply: Value = serde_json::from_slice(&line)?;
            ensure!(reply["jsonrpc"] == "2.0", "invalid RPC");
            if let Some(method) = reply["method"].as_str() {
                if !reply["id"].is_null() {
                    let mut response = json!({"jsonrpc":"2.0","id":reply["id"]});
                    if method == "ping" {
                        response["result"] = json!({})
                    } else {
                        response["error"] = json!({"code":-32601,"message":"Unsupported method"})
                    }
                    self.write(response).await?;
                }
                continue;
            }
            ensure!(
                reply["id"] == self.seq
                    && reply["result"].is_object()
                    && reply.get("error").is_none(),
                "invalid or failed RPC"
            );
            return Ok(reply["result"].take());
        }
        bail!("too many notifications")
    }
    async fn discover(&mut self) -> Result<Vec<Tool>> {
        let init=self.ask("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Aster","version":env!("CARGO_PKG_VERSION")}})).await?;
        ensure!(
            matches!(
                init["protocolVersion"].as_str(),
                Some("2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05")
            ) && init["capabilities"]["tools"].is_object(),
            "unsupported MCP server"
        );
        self.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let mut params = json!({});
        let mut result = Vec::new();
        let mut names = BTreeSet::new();
        for _ in 0..16 {
            let mut page = self.ask("tools/list", params).await?;
            for tool in serde_json::from_value::<Vec<Tool>>(page["tools"].take())? {
                ensure!(
                    result.len() < 256
                        && !tool.name.is_empty()
                        && names.insert(tool.name.clone())
                        && tool.schema.is_object(),
                    "invalid tool catalog"
                );
                result.push(tool);
            }
            if page["nextCursor"].is_null() {
                return Ok(result);
            }
            params = json!({"cursor":page["nextCursor"].as_str().context("invalid cursor")?});
        }
        bail!("too many pages")
    }
}
impl Server {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.program.is_absolute()
                && self.program.is_file()
                && self.cwd.is_absolute()
                && self.cwd.is_dir(),
            "invalid MCP server configuration"
        );
        Ok(())
    }
    async fn connect(&self, invoke: Option<(&Tool, &Value)>) -> Result<(Vec<Tool>, Option<Value>)> {
        let _permit = SLOTS.try_acquire()?;
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for name in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "LANG",
            "TMPDIR",
            "TEMP",
            "TMP",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command.spawn()?;
        let mut rpc = Connection {
            input: child.stdin.take().context("stdin")?,
            output: BufReader::new(child.stdout.take().context("stdout")?),
            seq: 0,
            remaining: 4 * 1024 * 1024,
        };
        let result = timeout(Duration::from_secs(20), async {
            let tools = rpc.discover().await?;
            let value = if let Some((tool, args)) = invoke {
                ensure!(tools.contains(tool), "tool changed after approval");
                let result = rpc
                    .ask("tools/call", json!({"name":tool.name,"arguments":args}))
                    .await?;
                ensure!(result["content"].is_array(), "invalid tool result");
                Some(result)
            } else {
                None
            };
            Ok((tools, value))
        })
        .await;
        drop(rpc);
        if timeout(Duration::from_millis(350), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        result?
    }
    pub async fn list(&self) -> Result<Vec<Tool>> {
        Ok(self.connect(None).await?.0)
    }
    pub async fn check(&self, name: &str, args: &Value) -> Result<Tool> {
        ensure!(
            args.is_object() && serde_json::to_vec(args)?.len() <= 65536,
            "invalid arguments"
        );
        let tool = self
            .list()
            .await?
            .into_iter()
            .find(|t| t.name == name)
            .context("unknown tool")?;
        let input = args.clone();
        tokio::task::spawn_blocking(move || {
            // Network and file resolvers are disabled in Cargo.toml.
            let validator = jsonschema::validator_for(&tool.schema)
                .map_err(|_| anyhow::anyhow!("invalid tool schema"))?;
            ensure!(validator.is_valid(&input), "tool arguments rejected");
            Ok(tool)
        })
        .await?
    }
    pub async fn invoke(&self, tool: &Tool, args: &Value) -> Result<Value> {
        self.connect(Some((tool, args)))
            .await?
            .1
            .context("missing result")
    }
}
