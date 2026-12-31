//! A small, typed browser controller. There is no general-purpose command
//! endpoint, no script evaluator, and the host never receives the profile.
use super::transport::{Connection, ProtocolError};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpui::Bitmap;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;

pub(super) const MAX_TABS: usize = 12;

pub(super) fn address(input: &str) -> Result<String> {
    let input = input.trim();
    ensure!(
        !input.is_empty() && input.len() < 4096 && !input.contains(['\r', '\n', '\t', '\\']),
        "请输入有效的网页地址。"
    );
    let address = if input.contains("://") {
        Url::parse(input)?
    } else {
        let name = input.split('/').next().unwrap_or_default();
        let local = name
            .split(':')
            .next()
            .is_some_and(|s| s == "localhost" || s.parse::<std::net::Ipv4Addr>().is_ok())
            || name.starts_with("[::1]");
        Url::parse(&format!(
            "{}://{input}",
            if local { "http" } else { "https" }
        ))?
    };
    ensure!(
        matches!(address.scheme(), "http" | "https")
            && address.has_host()
            && address.username().is_empty()
            && address.password().is_none(),
        "仅支持未嵌入凭据的 HTTP 或 HTTPS 地址。"
    );
    Ok(address.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    pub width: u16,
    pub height: u16,
}

pub(super) enum Command {
    Navigate(String),
    NewTab,
    Switch(String),
    Close,
    Travel(i32),
    Reload,
    Click(u16, u16),
    Wheel(u16, u16, f32, f32),
    Key(&'static str, u8),
    Text(String),
    Refresh,
}

pub(super) struct Request {
    pub op: Command,
    pub size: Extent,
    pub target: Option<String>,
}

pub(super) struct Frame {
    pub bitmap: Bitmap,
    pub jpeg: Vec<u8>,
    pub size: Extent,
    pub address: String,
    pub back: bool,
    pub forward: bool,
    pub target: String,
    pub tabs: Vec<(String, String)>,
    pub error: Option<String>,
}

pub(super) struct Worker {
    pub sender: mpsc::Sender<Request>,
    pub receiver: mpsc::Receiver<Result<Frame>>,
}

impl Worker {
    pub fn start(waker: cpui::Waker) -> Self {
        let (sender, mut requests) = mpsc::channel::<Request>(20);
        let (output, receiver) = mpsc::channel(3);
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let mut browser = match Browser::start().await {
                    Ok(browser) => browser,
                    Err(error) => {
                        let _ = output.send(Err(error)).await;
                        waker.wake();
                        return;
                    }
                };
                while let Some(request) = requests.recv().await {
                    let result = tokio::select! {
                        _ = output.closed() => break,
                        reply = browser.handle(request) => reply,
                    };
                    let failure = result.is_err();
                    if output.send(result).await.is_err() {
                        break;
                    }
                    waker.wake();
                    if failure {
                        break;
                    }
                }
                browser.transport.close().await;
            });
        });
        Self { sender, receiver }
    }
}

struct Tab {
    id: String,
    label: String,
    session: String,
    extent: Option<Extent>,
}

struct Browser {
    transport: Connection,
    tabs: Vec<Tab>,
    active: usize,
    closing: Vec<String>,
}

impl Browser {
    async fn start() -> Result<Self> {
        let mut browser = Self {
            transport: Connection::open().await?,
            tabs: Vec::new(),
            active: 0,
            closing: Vec::new(),
        };
        let setup = async {
            browser
                .transport
                .call(
                    None,
                    "Browser.setDownloadBehavior",
                    json!({"behavior":"deny"}),
                )
                .await?;
            browser.sync_tabs().await?;
            if browser.tabs.is_empty() {
                browser.new_tab().await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if setup.is_err() {
            browser.transport.close().await;
            anyhow::bail!(
                "无法启动浏览器。请以普通用户运行，并确认 Chrome 或 Edge 可在沙箱中启动。"
            );
        }
        Ok(browser)
    }

    async fn active(&mut self, method: &'static str, params: Value) -> Result<Value> {
        let session = &self.tabs.get(self.active).context("页面已关闭")?.session;
        self.transport
            .call(Some(session.as_str()), method, params)
            .await
    }

    // A cross-origin navigation can swap renderers between Page.navigate
    // and the next read. Only retry an observation, never clicks or input.
    async fn history(&mut self) -> Result<Value> {
        for delay in [15, 35, 70, 130, 250, 500] {
            match self.active("Page.getNavigationHistory", json!({})).await {
                Ok(history) => return Ok(history),
                Err(e)
                    if e.downcast_ref::<ProtocolError>()
                        .is_some_and(|p| p.code == -32000) =>
                {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                Err(e) => return Err(e),
            }
        }
        self.active("Page.getNavigationHistory", json!({})).await
    }

    async fn attach(&mut self, id: &str) -> Result<()> {
        let result = self
            .transport
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId":id,"flatten":true}),
            )
            .await?;
        let session = result["sessionId"]
            .as_str()
            .context("无法打开标签页。")?
            .to_owned();
        self.tabs.push(Tab {
            id: id.into(),
            label: "新标签页".into(),
            session,
            extent: None,
        });
        Ok(())
    }

    async fn new_tab(&mut self) -> Result<()> {
        if self.tabs.len() >= MAX_TABS {
            return Ok(());
        }
        let result = self
            .transport
            .call(None, "Target.createTarget", json!({"url":"about:blank"}))
            .await?;
        self.attach(result["targetId"].as_str().context("创建标签页失败。")?)
            .await?;
        self.active = self.tabs.len() - 1;
        Ok(())
    }

    async fn sync_tabs(&mut self) -> Result<()> {
        let list = self
            .transport
            .call(None, "Target.getTargets", json!({}))
            .await?;
        let pages = list["targetInfos"].as_array().context("没有标签页信息。")?;
        self.closing.retain(|id| {
            pages
                .iter()
                .any(|p| p["targetId"].as_str() == Some(id.as_str()))
        });
        let previous = self.tabs.get(self.active).map(|t| t.id.clone());
        self.tabs
            .retain(|t| pages.iter().any(|row| row["targetId"] == t.id));
        let mut added = None;
        for page in pages
            .iter()
            .filter(|p| p["type"] == "page" && p.get("subtype").is_none())
        {
            let Some(id) = page["targetId"].as_str() else {
                continue;
            };
            if self.closing.iter().any(|key| key == id) {
                continue;
            }
            if !self.tabs.iter().any(|t| t.id == id) {
                if self.tabs.len() >= MAX_TABS {
                    self.transport
                        .call(None, "Target.closeTarget", json!({"targetId":id}))
                        .await?;
                    continue;
                }
                self.attach(id).await?;
                added = Some(self.tabs.len() - 1);
            }
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                let label = page["title"]
                    .as_str()
                    .filter(|s| !s.is_empty() && *s != "about:blank")
                    .unwrap_or("新标签页");
                tab.label = label.chars().filter(|c| !c.is_control()).take(80).collect();
            }
        }
        self.active = added
            .or_else(|| {
                self.tabs
                    .iter()
                    .position(|t| Some(&t.id) == previous.as_ref())
            })
            .unwrap_or(0);
        Ok(())
    }

    async fn resize(&mut self, size: Extent) -> Result<()> {
        ensure!(
            (280..=1920).contains(&size.width) && (160..=1400).contains(&size.height),
            "无效的视口尺寸。"
        );
        if self
            .tabs
            .get(self.active)
            .is_some_and(|t| t.extent != Some(size))
        {
            self.active(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width":size.width, "height":size.height, "deviceScaleFactor":1, "mobile":false
                }),
            )
            .await?;
            self.tabs[self.active].extent = Some(size);
        }
        Ok(())
    }

    async fn handle(&mut self, request: Request) -> Result<Frame> {
        let size = request.size;
        let mut error = None;
        let target_matches = request
            .target
            .as_ref()
            .is_none_or(|id| self.tabs.get(self.active).is_some_and(|t| t.id == *id));
        self.resize(size).await?;
        if target_matches {
            match request.op {
                Command::NewTab => self.new_tab().await?,
                Command::Switch(id) => {
                    if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                        self.active = i;
                    }
                }
                Command::Close => {
                    if self.tabs.len() > 1 {
                        let id = self.tabs.remove(self.active).id;
                        self.transport
                            .call(None, "Target.closeTarget", json!({"targetId":id}))
                            .await?;
                        self.closing.push(id);
                        self.active = self.active.min(self.tabs.len() - 1);
                    }
                }
                Command::Navigate(url) => {
                    let url = address(&url)?;
                    let result = self.active("Page.navigate", json!({"url":url})).await?;
                    if result.get("errorText").is_some() {
                        error = Some("网页未能加载。请检查地址、网络或证书。".into());
                    }
                }
                Command::Reload => {
                    self.active("Page.reload", json!({})).await?;
                }
                Command::Travel(delta) => {
                    let history = self.history().await?;
                    if let Some(pos) = history["currentIndex"]
                        .as_i64()
                        .map(|n| n + i64::from(delta))
                        && let Ok(index) = usize::try_from(pos)
                        && let Some(id) = history["entries"][index]["id"].as_i64()
                    {
                        self.active("Page.navigateToHistoryEntry", json!({"entryId":id}))
                            .await?;
                    }
                }
                Command::Click(x, y) if x < size.width && y < size.height => {
                    for kind in ["mousePressed", "mouseReleased"] {
                        self.active(
                            "Input.dispatchMouseEvent",
                            json!({
                                "type":kind, "button":"left", "clickCount":1, "x":x,"y":y
                            }),
                        )
                        .await?;
                    }
                }
                Command::Wheel(x, y, dx, dy) if x < size.width && y < size.height => {
                    self.active(
                        "Input.dispatchMouseEvent",
                        json!({"type":"mouseWheel","x":x,"y":y,"deltaX":dx,"deltaY":dy}),
                    )
                    .await?;
                }
                Command::Text(text) if !text.is_empty() && text.len() <= 8192 => {
                    self.active("Input.insertText", json!({"text":text}))
                        .await?;
                }
                Command::Key(key, code) => {
                    for kind in ["rawKeyDown", "keyUp"] {
                        self.active(
                            "Input.dispatchKeyEvent",
                            json!({
                                "type":kind,"key":key,"code":key,"windowsVirtualKeyCode":code
                            }),
                        )
                        .await?;
                    }
                }
                _ => (),
            }
        }
        self.sync_tabs().await?;
        if self.tabs.is_empty() {
            self.new_tab().await?;
        }
        self.resize(size).await?;
        self.active("Page.bringToFront", json!({})).await?;
        let nav = self.history().await?;
        let index = nav["currentIndex"].as_u64().unwrap_or_default() as usize;
        let url = nav["entries"][index]["url"].as_str().unwrap_or("");
        let normalized = if url == "about:blank" {
            String::new()
        } else {
            ensure!(
                url.starts_with("http://") || url.starts_with("https://"),
                "网页导航到不受支持的地址。"
            );
            address(url)?
        };
        let result = self
            .active(
                "Page.captureScreenshot",
                json!({
                    "format":"jpeg","quality":84,"fromSurface":true,"captureBeyondViewport":false
                }),
            )
            .await?;
        let jpeg = STANDARD.decode(result["data"].as_str().context("未收到网页画面。")?)?;
        let image = aster_context::decode_image(&jpeg, image::ImageFormat::Jpeg)?.into_rgba8();
        ensure!(
            (image.width(), image.height()) == (size.width as u32, size.height as u32),
            "画面尺寸已变化。"
        );
        let bitmap = Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
            .context("无效网页截图。")?;
        Ok(Frame {
            bitmap,
            jpeg,
            size,
            address: normalized,
            back: index > 0,
            forward: nav["entries"]
                .as_array()
                .is_some_and(|entries| index + 1 < entries.len()),
            target: self.tabs[self.active].id.clone(),
            tabs: self
                .tabs
                .iter()
                .map(|t| (t.id.clone(), t.label.clone()))
                .collect(),
            error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls_are_http_only_and_localhost_is_easy_to_open() {
        assert_eq!(address("localhost:5173").unwrap(), "http://localhost:5173/");
        assert_eq!(
            address("example.org/docs").unwrap(),
            "https://example.org/docs"
        );
        for invalid in [
            "file:///tmp/test",
            "javascript:alert(1)",
            "chrome://settings",
            "https://x:y@example.org/",
            "data:text/html,hi",
            "\n",
        ] {
            assert!(address(invalid).is_err(), "{invalid}");
        }
    }

    // This exercises the installed browser without a user profile, external
    // website, credentials or a publicly accessible debugging port.
    #[tokio::test]
    #[ignore = "requires local Chrome or Chromium under a normal user account"]
    async fn isolated_browser_navigates_renders_types_and_switches_tabs() -> Result<()> {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/", listener.local_addr()?);
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0u8; 4096];
                    let _ = socket.read(&mut request).await;
                    let body = "<!doctype html><title>Preview fixture</title><body style='margin:0;background:#29af66'><input style='width:250px;height:80px' oninput='document.title=this.value'><a href='/next' style='display:block;padding:30px'>Next</a></body>";
                    let _=socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await;
                });
            }
        });
        let mut browser = Browser::start().await?;
        let request = |op| Request {
            op,
            size: Extent {
                width: 750,
                height: 480,
            },
            target: None,
        };
        let mut frame = browser
            .handle(request(Command::Navigate(url.clone())))
            .await?;
        for _ in 0..15 {
            if frame.tabs[0].1 == "Preview fixture" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
            frame = browser.handle(request(Command::Refresh)).await?;
        }
        assert_eq!(frame.address, url);
        assert_eq!(frame.tabs[0].1, "Preview fixture");
        let image = image::load_from_memory(&frame.jpeg)?;
        assert_eq!(image.width(), 750);
        let bg = image.to_rgb8().get_pixel(700, 415).0;
        assert!(bg[1] > 155 && bg[0] < 80 && bg[2] < 130, "{bg:?}");
        browser.handle(request(Command::Click(115, 45))).await?;
        let frame = browser
            .handle(request(Command::Text("edited".into())))
            .await?;
        assert_eq!(frame.tabs[0].1, "edited");
        browser.handle(request(Command::Click(110, 115))).await?;
        tokio::time::sleep(Duration::from_millis(110)).await;
        let frame = browser.handle(request(Command::Refresh)).await?;
        assert_eq!(frame.address, format!("{url}next"));
        assert!(frame.back);
        browser.handle(request(Command::Travel(-1))).await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let frame = browser.handle(request(Command::Refresh)).await?;
        assert_eq!(frame.address, url);
        assert!(frame.forward);
        let first = frame.target;
        assert_eq!(
            browser.handle(request(Command::NewTab)).await?.tabs.len(),
            2
        );
        let frame = browser.handle(request(Command::Switch(first))).await?;
        assert_eq!(frame.address, url);
        assert_eq!(browser.handle(request(Command::Close)).await?.tabs.len(), 1);
        browser.transport.close().await;
        server.abort();
        Ok(())
    }
}
