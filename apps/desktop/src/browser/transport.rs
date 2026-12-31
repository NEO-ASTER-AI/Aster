//! The profile is disposable. Chromium is always launched as an independent
//! child and never attaches to another browser or the user's normal profile.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const MAX_PACKET: usize = 16 * 1024 * 1024;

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
struct Stream {
    reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    writer: tokio::process::ChildStdin,
}
#[cfg(unix)]
impl Stream {
    async fn open(program: &Path, root: &Path) -> Result<(Child, Self)> {
        // Chrome consumes its protocol on fds 3 and 4. The script is a
        // constant, with only the browser executable and flags as argv.
        // No page address, script or user input is interpolated by the shell.
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"exec "$@" 3<&0 4>&1 </dev/null >/dev/null"#,
            "aster-preview",
        ])
        .arg(program)
        .arg("--remote-debugging-pipe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
        let mut child = launch(&mut cmd, root)?;
        let reader = tokio::io::BufReader::new(child.stdout.take().context("浏览器输出未打开")?);
        let writer = child.stdin.take().context("浏览器输入未打开")?;
        Ok((child, Self { reader, writer }))
    }
    async fn write(&mut self, mut data: Vec<u8>) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        data.push(0);
        self.writer.write_all(&data).await?;
        self.writer.flush().await?;
        Ok(())
    }
    async fn read(&mut self) -> Result<Vec<u8>> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt};
        let mut data = Vec::new();
        (&mut self.reader)
            .take(MAX_PACKET as u64)
            .read_until(0, &mut data)
            .await?;
        ensure!(data.pop() == Some(0), "浏览器连接中断或响应过大。");
        Ok(data)
    }
}

#[cfg(windows)]
struct Stream(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
);
#[cfg(windows)]
impl Stream {
    async fn open(program: &Path, root: &Path) -> Result<(Child, Self)> {
        let mut cmd = Command::new(program);
        cmd.creation_flags(0x08000000)
            .args([
                "--remote-debugging-address=127.0.0.1",
                "--remote-debugging-port=0",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        let mut child = launch(&mut cmd, root)?;
        let locator = root.join("profile").join("DevToolsActivePort");
        let url = timeout(Duration::from_secs(9), async {
            loop {
                ensure!(child.try_wait()?.is_none(), "浏览器提前退出。");
                if let Ok(info) = tokio::fs::read_to_string(&locator).await {
                    let mut lines = info.lines();
                    if let (Some(port), Some(key)) = (lines.next(), lines.next())
                        && let Ok(port) = port.parse::<u16>()
                        && let Some(id) = key.strip_prefix("/devtools/browser/")
                        && uuid::Uuid::parse_str(id).is_ok()
                    {
                        return Ok::<_, anyhow::Error>(format!("ws://127.0.0.1:{port}{key}"));
                    }
                }
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
        })
        .await??;
        let (wire, _) = tokio_tungstenite::connect_async(url).await?;
        Ok((child, Self(wire)))
    }
    async fn write(&mut self, data: Vec<u8>) -> Result<()> {
        use futures_util::SinkExt;
        self.0
            .send(tokio_tungstenite::tungstenite::Message::Text(
                String::from_utf8(data)?.into(),
            ))
            .await?;
        Ok(())
    }
    async fn read(&mut self) -> Result<Vec<u8>> {
        use futures_util::StreamExt;
        while let Some(packet) = self.0.next().await {
            let packet = packet?;
            ensure!(packet.len() < MAX_PACKET, "浏览器响应过大。");
            if packet.is_text() {
                return Ok(packet.into_data().to_vec());
            }
        }
        bail!("浏览器连接已关闭。")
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
    stream: Stream,
    child: Child,
    _profile: tempfile::TempDir,
}

impl Connection {
    pub async fn open() -> Result<Self> {
        let program = program()?;
        let profile = tempfile::Builder::new().prefix("aster-web-").tempdir()?;
        let (child, stream) = Stream::open(&program, profile.path()).await?;
        Ok(Self {
            id: 0,
            stream,
            child,
            _profile: profile,
        })
    }
    pub async fn call(
        &mut self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> Result<Value> {
        self.id += 1;
        let mut command = json!({"id":self.id, "method":method,"params":params});
        if let Some(session) = session {
            command["sessionId"] = session.into();
        }
        timeout(Duration::from_secs(12), async {
            self.stream.write(serde_json::to_vec(&command)?).await?;
            loop {
                let packet: Value = serde_json::from_slice(&self.stream.read().await?)?;
                if packet["id"].as_u64() != Some(self.id) {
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
        .context("浏览器响应超时。")?
    }
    pub async fn close(&mut self) {
        let _ = timeout(
            Duration::from_secs(1),
            self.call(None, "Browser.close", json!({})),
        )
        .await;
        if timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }
}
