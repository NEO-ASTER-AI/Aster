//! CDP transport. An isolated session browser owns a child Chromium process and a
//! disposable profile. An external connection only borrows a loopback WebSocket
//! endpoint and never owns the browser process, its profile or its tabs.
use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    time::timeout,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

const MAX_PACKET: usize = 16 * 1024 * 1024;
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

fn program() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("ASTER_BROWSER") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && path.is_file(),
            "ASTER_BROWSER 需要指向可执行文件的绝对路径。"
        );
        return Ok(path);
    }
    #[cfg(target_os = "macos")]
    for name in [
        "Google Chrome",
        "Microsoft Edge",
        "Chromium",
        "Brave Browser",
    ] {
        let path = PathBuf::from(format!("/Applications/{name}.app/Contents/MacOS/{name}"));
        if path.is_file() {
            return Ok(path);
        }
    }
    #[cfg(windows)]
    for key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(key) {
            for file in [
                r"Microsoft\Edge\Application\msedge.exe",
                r"Google\Chrome\Application\chrome.exe",
                r"Chromium\Application\chrome.exe",
            ] {
                let path = PathBuf::from(&base).join(file);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    #[cfg(unix)]
    if let Some(paths) = std::env::var_os("PATH") {
        for folder in std::env::split_paths(&paths).filter(|p| p.is_absolute()) {
            for name in [
                "google-chrome-stable",
                "google-chrome",
                "chromium",
                "chromium-browser",
                "microsoft-edge",
                "brave-browser",
            ] {
                let path = folder.join(name);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    bail!("找不到 Chrome、Chromium 或 Edge。请安装浏览器，或用 ASTER_BROWSER 指定路径。");
}

fn launch(cmd: &mut Command, root: &Path) -> Result<Child> {
    cmd.env_clear();
    for var in [
        "PATH",
        "LANG",
        "LC_ALL",
        "TZ",
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
    ] {
        if let Some(value) = std::env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd.env("HOME", root)
        .env("USERPROFILE", root)
        .env("TMPDIR", root)
        .env("TEMP", root)
        .env("TMP", root)
        .current_dir(root)
        .arg(format!(
            "--user-data-dir={}",
            root.join("profile").display()
        ))
        .args([
            "--headless",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--disable-component-update",
            "--disable-default-apps",
            "--disable-breakpad",
            "--password-store=basic",
            "--disable-notifications",
            "about:blank",
        ])
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd.spawn()
        .context("无法启动浏览器，请检查安装和执行权限。")
}

#[cfg(unix)]
struct PipeStream {
    reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    writer: tokio::process::ChildStdin,
}

struct Owned {
    child: Child,
    _profile: tempfile::TempDir,
}

enum Wire {
    #[cfg(unix)]
    Pipe(PipeStream),
    Socket(Socket),
}

impl Wire {
    async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        match self {
            #[cfg(unix)]
            Self::Pipe(pipe) => {
                use tokio::io::AsyncWriteExt;
                let mut data = data;
                data.push(0);
                pipe.writer.write_all(&data).await?;
                pipe.writer.flush().await?;
                Ok(())
            }
            Self::Socket(socket) => {
                ensure!(
                    String::from_utf8_lossy(&data).len() < MAX_PACKET,
                    "浏览器请求过大。"
                );
                socket
                    .send(Message::Text(String::from_utf8(data)?.into()))
                    .await?;
                Ok(())
            }
        }
    }

    async fn read(&mut self) -> Result<Vec<u8>> {
        match self {
            #[cfg(unix)]
            Self::Pipe(pipe) => {
                use tokio::io::{AsyncBufReadExt, AsyncReadExt};
                let mut data = Vec::new();
                (&mut pipe.reader)
                    .take(MAX_PACKET as u64)
                    .read_until(0, &mut data)
                    .await?;
                ensure!(data.pop() == Some(0), "浏览器连接中断或响应过大。");
                Ok(data)
            }
            Self::Socket(socket) => {
                while let Some(packet) = socket.next().await {
                    let packet = packet?;
                    ensure!(packet.len() < MAX_PACKET, "浏览器响应过大。");
                    if packet.is_text() {
                        return Ok(packet.into_data().to_vec());
                    }
                }
                bail!("浏览器连接已关闭。")
            }
        }
    }

    async fn close(&mut self) {
        match self {
            #[cfg(unix)]
            Self::Pipe(_) => {}
            Self::Socket(socket) => {
                let _ = timeout(Duration::from_secs(1), socket.close(None)).await;
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct ProtocolError {
    method: &'static str,
    pub code: i64,
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never forward the browser's error body. It can contain page text
        // and the address of a redirect with sensitive query parameters.
        write!(f, "浏览器未能完成操作（{}，{}）。", self.method, self.code)
    }
}

impl std::error::Error for ProtocolError {}

pub(super) struct Connection {
    id: u64,
    wire: Wire,
    owner: Option<Owned>,
    screencast: HashMap<String, String>,
}

impl Connection {
    pub async fn open() -> Result<Self> {
        let program = program()?;
        let profile = tempfile::Builder::new().prefix("aster-web-").tempdir()?;
        #[cfg(unix)]
        {
            let mut cmd = Command::new("/bin/sh");
            cmd.args([
                "-c",
                r#"exec "$@" 3<&0 4>&1 </dev/null >/dev/null"#,
                "aster-preview",
            ])
            .arg(&program)
            .arg("--remote-debugging-pipe")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
            let mut child = launch(&mut cmd, profile.path())?;
            let reader =
                tokio::io::BufReader::new(child.stdout.take().context("浏览器输出未打开")?);
            let writer = child.stdin.take().context("浏览器输入未打开")?;
            Ok(Self {
                id: 0,
                wire: Wire::Pipe(PipeStream { reader, writer }),
                owner: Some(Owned {
                    child,
                    _profile: profile,
                }),
                screencast: HashMap::new(),
            })
        }
        #[cfg(windows)]
        {
            let mut cmd = Command::new(&program);
            cmd.creation_flags(0x08000000)
                .args([
                    "--remote-debugging-address=127.0.0.1",
                    "--remote-debugging-port=0",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            let mut child = launch(&mut cmd, profile.path())?;
            let locator = profile.path().join("profile").join("DevToolsActivePort");
            let url = timeout(Duration::from_secs(9), async {
                loop {
                    ensure!(child.try_wait()?.is_none(), "浏览器提前退出。");
                    if let Ok(info) = tokio::fs::read_to_string(&locator).await
                        && let Some(ws) = parse_active_port(&info)
                    {
                        return Ok::<_, anyhow::Error>(ws);
                    }
                    tokio::time::sleep(Duration::from_millis(75)).await;
                }
            })
            .await??;
            let (wire, _) = timeout(Duration::from_secs(10), connect_async(url.as_str()))
                .await
                .context("浏览器连接超时。")??;
            Ok(Self {
                id: 0,
                wire: Wire::Socket(wire),
                owner: Some(Owned {
                    child,
                    _profile: profile,
                }),
                screencast: HashMap::new(),
            })
        }
    }

    pub async fn open_external(ws_url: &str) -> Result<Self> {
        // Chrome 144+ may ask the user to allow remote debugging in a system
        // prompt on the first connection; give the user time to approve it.
        let (wire, _) = timeout(Duration::from_secs(45), connect_async(ws_url))
            .await
            .context("等待远程调试授权超时。请在浏览器弹窗中点击“允许”后重试。")?
            .context("无法连接到桌面浏览器的远程调试端口，请确认已开启远程调试。")?;
        Ok(Self {
            id: 0,
            wire: Wire::Socket(wire),
            owner: None,
            screencast: HashMap::new(),
        })
    }

    pub async fn call(
        &mut self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> Result<Value> {
        self.call_timeout(session, method, params, Duration::from_secs(12))
            .await
    }

    pub async fn call_timeout(
        &mut self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
        wait: Duration,
    ) -> Result<Value> {
        self.id += 1;
        let command_id = self.id;
        let mut command = json!({"id":command_id, "method":method,"params":params});
        if let Some(session) = session {
            command["sessionId"] = session.into();
        }
        timeout(wait, async {
            self.wire.write(serde_json::to_vec(&command)?).await?;
            loop {
                let packet: Value = serde_json::from_slice(&self.wire.read().await?)?;
                if packet["method"].as_str() == Some("Page.screencastFrame") {
                    self.handle_screencast(&packet).await?;
                    continue;
                }
                if packet["id"].as_u64() != Some(command_id) {
                    continue;
                }
                if let Some(error) = packet.get("error") {
                    return Err(ProtocolError {
                        method,
                        code: error["code"].as_i64().unwrap_or_default(),
                    }
                    .into());
                }
                return Ok::<_, anyhow::Error>(
                    packet.get("result").cloned().unwrap_or(Value::Null),
                );
            }
        })
        .await
        .with_context(|| format!("浏览器响应超时（{method}）。"))?
    }

    async fn handle_screencast(&mut self, packet: &Value) -> Result<()> {
        let params = &packet["params"];
        if let Some(frame_session) = params["sessionId"].as_i64() {
            self.id += 1;
            let ack = json!({
                "id": self.id,
                "method": "Page.screencastFrameAck",
                "params": {"sessionId": frame_session},
            });
            let mut ack = ack;
            if let Some(target_session) = packet["sessionId"].as_str() {
                ack["sessionId"] = target_session.into();
            }
            self.wire.write(serde_json::to_vec(&ack)?).await?;
        }
        if let Some(data) = params["data"].as_str()
            && data.len() < MAX_PACKET
        {
            let key = packet["sessionId"].as_str().unwrap_or_default().to_owned();
            if self.screencast.len() >= 16 {
                self.screencast.clear();
            }
            self.screencast.insert(key, data.to_owned());
        }
        Ok(())
    }

    /// Reads incoming events (and ACKs screencast frames) for a bounded window.
    pub async fn drain_events(&mut self, duration: Duration) {
        let deadline = tokio::time::Instant::now() + duration;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let Ok(Ok(raw)) = timeout(deadline - now, self.wire.read()).await else {
                break;
            };
            let Ok(packet) = serde_json::from_slice::<Value>(&raw) else {
                continue;
            };
            if packet["method"].as_str() == Some("Page.screencastFrame") {
                let _ = self.handle_screencast(&packet).await;
            }
        }
    }

    pub fn take_screencast(&mut self, session: &str) -> std::option::Option<String> {
        self.screencast.remove(session)
    }

    pub async fn close(&mut self) {
        if self.owner.is_some() {
            let _ = timeout(
                Duration::from_secs(1),
                self.call(None, "Browser.close", json!({})),
            )
            .await;
            if let Some(owner) = &mut self.owner
                && timeout(Duration::from_secs(2), owner.child.wait())
                    .await
                    .is_err()
            {
                let _ = owner.child.kill().await;
            }
        } else {
            // External browser: only close this CDP client socket. Never send
            // Browser.close, which would close the user's whole browser.
            self.wire.close().await;
        }
    }
}

pub(super) fn parse_active_port(raw: &str) -> Option<String> {
    let mut lines = raw.lines().map(str::trim).filter(|line| !line.is_empty());
    let port = lines.next()?.parse::<u16>().ok()?;
    let key = lines.next()?;
    let id = key.strip_prefix("/devtools/browser/")?;
    if port == 0 || !safe_ws_id(id) {
        return None;
    }
    Some(format!("ws://127.0.0.1:{port}{key}"))
}

pub(super) fn safe_ws_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
