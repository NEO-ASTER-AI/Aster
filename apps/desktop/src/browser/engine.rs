//! A small, typed browser controller. Isolated mode owns a disposable Chromium
//! profile; external mode attaches only to explicitly taken-over tabs of an
//! already running browser and never closes or resets that browser.
use super::{
    external, signin,
    transport::{Connection, ProtocolError},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpui::Bitmap;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use url::Url;

pub(super) const MAX_TABS: usize = 12;
const MAX_FIND_NODES: usize = 500;

fn next_match(current: usize, count: usize, delta: i32) -> Option<usize> {
    (count > 0).then(|| (current as i64 + i64::from(delta)).rem_euclid(count as i64) as usize)
}

fn match_candidates(first: usize, count: usize, delta: i32) -> Vec<usize> {
    let step = if delta < 0 { -1 } else { 1 };
    (0..count)
        .map(|offset| (first as i64 + offset as i64 * step).rem_euclid(count as i64) as usize)
        .collect()
}

fn recoverable_find_code(code: i64) -> bool {
    // -32000 covers stale/detached nodes; -32601 covers unsupported CDP methods.
    matches!(code, -32000 | -32601)
}

fn recoverable_find_error(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<ProtocolError>()
        .is_some_and(|protocol| recoverable_find_code(protocol.code))
}

async fn reveal_first_valid<T, E>(
    context: &mut T,
    candidates: Vec<(usize, i64)>,
    reveal: impl AsyncFn(&mut T, i64) -> std::result::Result<(), E>,
    recoverable: impl Fn(&E) -> bool,
) -> std::result::Result<Option<usize>, E> {
    for (index, node) in candidates {
        match reveal(context, node).await {
            Ok(()) => return Ok(Some(index)),
            Err(error) if recoverable(&error) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn highlight(node_id: i64) -> Value {
    json!({
        "nodeId":node_id,
        "highlightConfig":{
            "contentColor":{"r":255,"g":210,"b":0,"a":0.30},
            "borderColor":{"r":255,"g":150,"b":0,"a":0.9},
            "showInfo":false
        }
    })
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BrowserSource {
    Isolated,
    External(String),
}

impl BrowserSource {
    pub fn key(&self) -> String {
        match self {
            Self::Isolated => "isolated".to_owned(),
            Self::External(endpoint) => format!("external:{endpoint}"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    pub width: u16,
    pub height: u16,
}

pub(super) enum Command {
    Navigate(String),
    OpenLink(String),
    Takeover(Vec<String>),
    NewTab,
    Switch(String),
    Close,
    Travel(i32),
    Reload,
    Find(String),
    FindNext(i32),
    Click(u16, u16),
    Wheel(u16, u16, f32, f32),
    Key(&'static str, u8),
    Text(String),
    ImportCookies {
        browser: String,
        profile: String,
        cookies: Vec<signin::BroughtCookie>,
    },
    RemoveSite(String),
    HeldSites,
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
    pub find_count: usize,
    pub find_index: usize,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CookieOpKind {
    Import,
    Remove,
    Check,
}

pub(super) enum Reply {
    Frame(Frame),
    /// External browser connected, with no taken-over tab active.
    Empty,
    Cookies {
        kind: CookieOpKind,
        label: String,
        detail: String,
        written: usize,
        failed: usize,
        sites: Vec<String>,
        error: Option<String>,
    },
}

pub(super) struct Worker {
    pub sender: mpsc::Sender<Request>,
    pub receiver: mpsc::Receiver<Result<Reply>>,
}

impl Worker {
    pub fn start(waker: cpui::Waker, source: BrowserSource) -> Self {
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
                let mut browser = match Browser::start(source).await {
                    Ok(browser) => browser,
                    Err(error) => {
                        let _ = output.send(Err(error)).await;
                        waker.wake();
                        return;
                    }
                };
                while let Some(request) = requests.recv().await {
                    let cookie_op = matches!(
                        request.op,
                        Command::ImportCookies { .. } | Command::RemoveSite(_) | Command::HeldSites
                    );
                    let result = tokio::select! {
                        _ = output.closed() => break,
                        reply = browser.handle(request) => reply,
                    };
                    // Cookie operations report per-site failures in their reply and
                    // must not tear down an otherwise healthy browser session.
                    let failure = result.is_err() && !cookie_op;
                    if output.send(result).await.is_err() {
                        break;
                    }
                    waker.wake();
                    if failure {
                        break;
                    }
                }
                browser.shutdown().await;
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
    find_search_id: Option<String>,
    find_nodes: Vec<i64>,
    find_count: usize,
    find_index: usize,
    find_query: String,
}

impl Tab {
    fn clear_find_results(&mut self, keep_query: bool) {
        self.find_search_id = None;
        self.find_nodes.clear();
        self.find_count = 0;
        self.find_index = 0;
        if !keep_query {
            self.find_query.clear();
        }
    }

    fn refind_query(&self) -> Option<&str> {
        (self.find_nodes.is_empty() && !self.find_query.is_empty())
            .then_some(self.find_query.as_str())
    }
}

fn store_find_results(
    tab: &mut Tab,
    search_id: String,
    query: &str,
    total: usize,
    nodes: Vec<i64>,
) {
    tab.find_search_id = Some(search_id);
    tab.find_nodes = nodes;
    tab.find_count = total;
    tab.find_index = 0;
    tab.find_query = query.to_owned();
}

fn switch_target(tabs: &[Tab], id: &str, active: usize) -> Option<usize> {
    tabs.iter()
        .position(|tab| tab.id == id)
        .filter(|index| *index != active)
}

fn clean_label(raw: Option<&str>) -> String {
    raw.filter(|s| !s.is_empty() && *s != "about:blank")
        .unwrap_or("新标签页")
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect()
}

fn safe_display_url(url: &str) -> Result<String> {
    if url == "about:blank" || url.is_empty() {
        return Ok(String::new());
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return address(url);
    }
    // External tabs may legitimately sit on chrome://settings or similar pages.
    let parsed = Url::parse(url).context("不受支持的地址。")?;
    Ok(match parsed.host_str() {
        Some(host) => format!("{}://{host}", parsed.scheme()),
        None => format!("{}://", parsed.scheme()),
    })
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

struct Browser {
    transport: Connection,
    tabs: Vec<Tab>,
    active: usize,
    closing: Vec<String>,
    external: bool,
    css_extent: Option<Extent>,
    screencast_tabs: BTreeSet<String>,
    occluded_tabs: BTreeSet<String>,
}

impl Browser {
    async fn start(source: BrowserSource) -> Result<Self> {
        let (transport, external) = match &source {
            BrowserSource::Isolated => (Connection::open().await?, false),
            BrowserSource::External(input) => {
                let ws_url = external::resolve(input).await?;
                (Connection::open_external(&ws_url).await?, true)
            }
        };
        let mut browser = Self {
            transport,
            tabs: Vec::new(),
            active: 0,
            closing: Vec::new(),
            external,
            css_extent: None,
            screencast_tabs: BTreeSet::new(),
            occluded_tabs: BTreeSet::new(),
        };
        let setup = async {
            if !browser.external {
                browser
                    .transport
                    .call(
                        None,
                        "Browser.setDownloadBehavior",
                        json!({"behavior":"deny"}),
                    )
                    .await?;
            }
            browser.sync_tabs().await?;
            if !browser.external && browser.tabs.is_empty() {
                browser.new_tab().await?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if setup.is_err() {
            browser.shutdown().await;
            if external {
                anyhow::bail!("无法读取桌面浏览器标签列表，请确认远程调试连接可用后重试。");
            }
            anyhow::bail!(
                "无法启动浏览器。请以普通用户运行，并确认 Chrome 或 Edge 可在沙箱中启动。"
            );
        }
        Ok(browser)
    }

    async fn shutdown(&mut self) {
        if self.external {
            let sessions: Vec<String> = self.tabs.drain(..).map(|t| t.session).collect();
            let _ = tokio::time::timeout(Duration::from_millis(2500), async {
                for session in &sessions {
                    self.stop_external_capturer(session).await;
                }
                for session in sessions {
                    let _ = self
                        .transport
                        .call_timeout(
                            None,
                            "Target.detachFromTarget",
                            json!({"sessionId":session}),
                            Duration::from_millis(800),
                        )
                        .await;
                }
            })
            .await;
        }
        self.transport.close().await;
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
        if self.tabs.iter().any(|t| t.id == id) {
            return Ok(());
        }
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
        self.transport
            .call(Some(&session), "DOM.enable", json!({}))
            .await?;
        self.transport
            .call(Some(&session), "DOM.getDocument", json!({"depth":0}))
            .await?;
        self.transport
            .call(Some(&session), "Overlay.enable", json!({}))
            .await?;
        self.transport
            .call(Some(&session), "Network.enable", json!({}))
            .await?;
        self.tabs.push(Tab {
            id: id.into(),
            label: "新标签页".into(),
            session,
            extent: None,
            find_search_id: None,
            find_nodes: Vec::new(),
            find_count: 0,
            find_index: 0,
            find_query: String::default(),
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

    async fn takeover(&mut self, ids: Vec<String>) -> (Option<usize>, Option<String>) {
        if !self.external {
            return (None, Some("请先切换到外部标签模式。".into()));
        }
        let Ok(list) = self
            .transport
            .call(None, "Target.getTargets", json!({}))
            .await
        else {
            return (None, Some("无法读取外部标签列表。".into()));
        };
        let available: BTreeSet<&str> = list["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["type"] == "page" && p.get("subtype").is_none())
            .filter_map(|p| p["targetId"].as_str())
            .collect();
        let mut seen = BTreeSet::new();
        let mut first_added = None;
        let mut problem = None;
        for id in ids {
            if !seen.insert(id.clone()) || self.tabs.iter().any(|t| t.id == id) {
                continue;
            }
            if !available.contains(id.as_str()) {
                continue;
            }
            if self.tabs.len() >= MAX_TABS {
                problem.get_or_insert_with(|| "最多同时接管 12 个标签，请先释放部分标签。".into());
                break;
            }
            match self.attach(&id).await {
                Ok(()) => {
                    if first_added.is_none() {
                        first_added = Some(self.tabs.len() - 1);
                    }
                }
                Err(_) => {
                    problem.get_or_insert_with(|| {
                        "部分标签未能接管（可能已被 DevTools 占用或已关闭）。".into()
                    });
                }
            }
        }
        (first_added, problem)
    }

    async fn sync_tabs(&mut self) -> Result<()> {
        let list = self
            .transport
            .call(None, "Target.getTargets", json!({}))
            .await?;
        let pages = list["targetInfos"].as_array().context("没有标签页信息。")?;
        if self.external {
            // External mode only ever tracks tabs the user explicitly took over
            // (or created here). Never auto-attach or close other tabs.
            let previous = self.tabs.get(self.active).map(|t| t.id.clone());
            self.tabs.retain(|t| {
                pages.iter().any(|p| {
                    p["targetId"] == t.id && p["type"] == "page" && p.get("subtype").is_none()
                })
            });
            for tab in &mut self.tabs {
                if let Some(page) = pages.iter().find(|p| p["targetId"] == tab.id) {
                    tab.label = clean_label(page["title"].as_str());
                }
            }
            self.active = previous
                .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                .unwrap_or_else(|| self.active.min(self.tabs.len().saturating_sub(1)));
            return Ok(());
        }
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
                tab.label = clean_label(page["title"].as_str());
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
        if self.external {
            // Never resize or override the viewport of the user's real tab.
            return Ok(());
        }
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

    fn cookie_session(&self) -> Option<&str> {
        self.tabs.get(self.active).map(|t| t.session.as_str())
    }

    async fn jar_sites(&mut self) -> Result<Vec<String>> {
        let session = self.cookie_session().map(str::to_owned);
        let result = self
            .transport
            .call(session.as_deref(), "Network.getAllCookies", json!({}))
            .await?;
        Ok(signin::sites_with_cookies(&result).into_iter().collect())
    }

    async fn import_cookies(
        &mut self,
        browser: &str,
        profile: &str,
        cookies: Vec<signin::BroughtCookie>,
    ) -> Reply {
        if self.external {
            return Reply::Cookies {
                kind: CookieOpKind::Import,
                label: browser.to_owned(),
                detail: profile.to_owned(),
                written: 0,
                failed: 0,
                sites: Vec::new(),
                error: Some(
                    "外部标签模式直接使用日常浏览器自身的登录状态，请切换到独立浏览器后再导入。"
                        .into(),
                ),
            };
        }
        let now = now_secs();
        let entries: Vec<(String, Value)> = cookies
            .into_iter()
            .take(20_000)
            .filter_map(|cookie| {
                let site = signin::site_of(&cookie.host)?;
                if signin::is_google_site(&site) {
                    return None;
                }
                cookie.to_cdp(now).map(|params| (site, params))
            })
            .collect();
        if entries.is_empty() {
            return Reply::Cookies {
                kind: CookieOpKind::Import,
                label: browser.to_owned(),
                detail: profile.to_owned(),
                written: 0,
                failed: 0,
                sites: self.jar_sites().await.unwrap_or_default(),
                error: Some("所选 Cookie 已过期或格式无效。".into()),
            };
        }
        let session = self.cookie_session().map(str::to_owned);
        let mut written_sites = BTreeSet::new();
        let mut written = 0usize;
        let mut failed = 0usize;
        for chunk in entries.chunks(200) {
            let batch: Vec<Value> = chunk.iter().map(|(_, p)| p.clone()).collect();
            if self
                .transport
                .call(
                    session.as_deref(),
                    "Network.setCookies",
                    json!({"cookies": batch}),
                )
                .await
                .is_ok()
            {
                written += chunk.len();
                for (site, _) in chunk {
                    written_sites.insert(site.clone());
                }
            } else {
                for (_, params) in chunk {
                    match self
                        .transport
                        .call(session.as_deref(), "Network.setCookie", params.clone())
                        .await
                    {
                        Ok(value) if value["success"].as_bool() != Some(false) => {
                            written += 1;
                            if let Some(site) = params["url"]
                                .as_str()
                                .and_then(|u| Url::parse(u).ok())
                                .and_then(|u| u.host_str().map(str::to_owned))
                                .and_then(|h| signin::site_of(&h))
                            {
                                written_sites.insert(site);
                            }
                        }
                        _ => failed += 1,
                    }
                }
            }
        }
        let held: BTreeSet<String> = self
            .jar_sites()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        Reply::Cookies {
            kind: CookieOpKind::Import,
            label: browser.to_owned(),
            detail: profile.to_owned(),
            written,
            failed,
            sites: written_sites.intersection(&held).cloned().collect(),
            error: None,
        }
    }

    async fn remove_site(&mut self, site: &str) -> Reply {
        if self.external {
            return Reply::Cookies {
                kind: CookieOpKind::Remove,
                label: site.to_owned(),
                detail: String::new(),
                written: 0,
                failed: 0,
                sites: Vec::new(),
                error: Some("外部标签模式不会修改日常浏览器的 Cookie。".into()),
            };
        }
        let session = self.cookie_session().map(str::to_owned);
        let mut failed = 0usize;
        if let Ok(jar) = self
            .transport
            .call(session.as_deref(), "Network.getAllCookies", json!({}))
            .await
        {
            for params in signin::site_cookie_deletions(&jar, site)
                .into_iter()
                .take(2000)
            {
                if self
                    .transport
                    .call(session.as_deref(), "Network.deleteCookies", params)
                    .await
                    .is_err()
                {
                    failed += 1;
                }
            }
        }
        Reply::Cookies {
            kind: CookieOpKind::Remove,
            label: site.to_owned(),
            detail: String::new(),
            written: 0,
            failed,
            sites: self.jar_sites().await.unwrap_or_default(),
            error: None,
        }
    }

    async fn stop_external_capturer(&mut self, session: &str) {
        let _ = self
            .transport
            .call_timeout(
                Some(session),
                "Page.stopScreencast",
                json!({}),
                Duration::from_millis(500),
            )
            .await;
        let _ = self
            .transport
            .call_timeout(
                Some(session),
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": false}),
                Duration::from_millis(500),
            )
            .await;
    }

    async fn wake_external_compositor(&mut self, tab_id: &str) -> Option<String> {
        let session = self.tabs.iter().find(|t| t.id == tab_id)?.session.clone();
        let _ = self
            .transport
            .call_timeout(
                Some(&session),
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
                Duration::from_millis(800),
            )
            .await;
        if !self.screencast_tabs.contains(tab_id)
            && self
                .transport
                .call_timeout(
                    Some(&session),
                    "Page.startScreencast",
                    json!({"format":"jpeg","quality":84,"everyNthFrame":1}),
                    Duration::from_millis(800),
                )
                .await
                .is_ok()
        {
            self.screencast_tabs.insert(tab_id.to_owned());
        }
        self.transport
            .drain_events(Duration::from_millis(250))
            .await;
        self.transport.take_screencast(&session)
    }

    async fn capture_external(&mut self) -> Result<Value> {
        let tab_id = self.tabs.get(self.active).context("页面已关闭")?.id.clone();
        let session = self.tabs[self.active].session.clone();
        let params = json!({
            "format":"jpeg","quality":84,"fromSurface":true,"captureBeyondViewport":false
        });
        let known_occluded = self.occluded_tabs.contains(&tab_id);
        if known_occluded {
            self.wake_external_compositor(&tab_id).await;
        }
        let budget = if known_occluded { 1500 } else { 2000 };
        if let Ok(result) = self
            .capture_external_shot(&session, params.clone(), budget)
            .await
        {
            return Ok(result);
        }

        self.occluded_tabs.insert(tab_id.clone());
        let mut frame = self.wake_external_compositor(&tab_id).await;
        if let Ok(result) = self.capture_external_shot(&session, params, 1800).await {
            return Ok(result);
        }
        self.transport
            .drain_events(Duration::from_millis(150))
            .await;
        if let Some(data) = self.transport.take_screencast(&session) {
            frame = Some(data);
        }
        if let Some(data) = frame {
            return Ok(json!({"data": data}));
        }
        let view = json!({
            "format":"jpeg","quality":84,"fromSurface":false
        });
        self.capture_external_shot(&session, view, 1800).await
    }

    async fn capture_external_shot(
        &mut self,
        session: &str,
        params: Value,
        budget_ms: u64,
    ) -> Result<Value> {
        let result = self
            .transport
            .call_timeout(
                Some(session),
                "Page.captureScreenshot",
                params,
                Duration::from_millis(budget_ms),
            )
            .await?;
        ensure!(
            result["data"].as_str().is_some_and(|d| !d.is_empty()),
            "截图返回了空画面。"
        );
        Ok(result)
    }

    async fn find(&mut self, query: &str) -> Result<()> {
        let query = query.trim();
        self.clear_find().await?;
        if query.is_empty() || query.len() > 512 {
            return Ok(());
        }
        self.active("DOM.getDocument", json!({"depth":0})).await?;
        let result = self
            .active(
                "DOM.performSearch",
                json!({"query":query,"includeUserAgentShadowDOM":false}),
            )
            .await?;
        let Some(search_id) = result["searchId"].as_str() else {
            return Ok(());
        };
        let search_id = search_id.to_owned();
        let total = result["resultCount"]
            .as_u64()
            .unwrap_or_default()
            .try_into()
            .unwrap_or(usize::MAX);
        let results = if total == 0 {
            Vec::new()
        } else {
            let end = total.min(MAX_FIND_NODES);
            self.active(
                "DOM.getSearchResults",
                json!({"searchId":search_id,"fromIndex":0,"toIndex":end}),
            )
            .await?["nodeIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect::<Vec<_>>()
        };
        store_find_results(
            &mut self.tabs[self.active],
            search_id,
            query,
            total,
            results,
        );
        let candidates = self.tabs[self.active]
            .find_nodes
            .iter()
            .copied()
            .enumerate()
            .collect();
        if let Some(index) =
            reveal_first_valid(self, candidates, Self::reveal_match, recoverable_find_error).await?
        {
            self.tabs[self.active].find_index = index;
        }
        Ok(())
    }

    async fn reveal_match(&mut self, node: i64) -> Result<()> {
        if let Err(error) = self
            .active("DOM.scrollIntoViewIfNeeded", json!({"nodeId":node}))
            .await
            && !recoverable_find_error(&error)
        {
            return Err(error);
        }
        self.active("Overlay.highlightNode", highlight(node))
            .await?;
        Ok(())
    }

    async fn find_next(&mut self, delta: i32) -> Result<()> {
        if let Some(query) = self.tabs[self.active].refind_query() {
            let query = query.to_owned();
            return self.find(&query).await;
        }
        let tab = &self.tabs[self.active];
        let Some(first) = next_match(tab.find_index, tab.find_nodes.len(), delta) else {
            return Ok(());
        };
        let candidates = match_candidates(first, tab.find_nodes.len(), delta)
            .into_iter()
            .map(|index| (index, tab.find_nodes[index]))
            .collect();
        self.active("Overlay.hideHighlight", json!({})).await?;
        if let Some(index) =
            reveal_first_valid(self, candidates, Self::reveal_match, recoverable_find_error).await?
        {
            self.tabs[self.active].find_index = index;
        }
        Ok(())
    }

    async fn clear_find(&mut self) -> Result<()> {
        self.clear_find_results(false).await
    }

    async fn invalidate_find(&mut self) -> Result<()> {
        self.clear_find_results(true).await
    }

    async fn clear_find_results(&mut self, keep_query: bool) -> Result<()> {
        if self.tabs.get(self.active).is_none() {
            return Ok(());
        }
        let had_find = self.tabs.get(self.active).is_some_and(|tab| {
            tab.find_search_id.is_some() || !tab.find_nodes.is_empty() || tab.find_count > 0
        });
        if had_find {
            self.active("Overlay.hideHighlight", json!({})).await?;
        }
        let search_id = self.tabs[self.active].find_search_id.clone();
        if let Some(search_id) = search_id {
            self.active("DOM.discardSearchResults", json!({"searchId":search_id}))
                .await?;
        }
        self.tabs[self.active].clear_find_results(keep_query);
        Ok(())
    }

    async fn handle(&mut self, request: Request) -> Result<Reply> {
        match request.op {
            Command::ImportCookies {
                browser,
                profile,
                cookies,
            } => return Ok(self.import_cookies(&browser, &profile, cookies).await),
            Command::RemoveSite(site) => return Ok(self.remove_site(&site).await),
            Command::HeldSites => {
                return Ok(Reply::Cookies {
                    kind: CookieOpKind::Check,
                    label: String::new(),
                    detail: String::new(),
                    written: 0,
                    failed: 0,
                    sites: self.jar_sites().await.unwrap_or_default(),
                    error: None,
                });
            }
            _ => {}
        }

        let size = request.size;
        let mut error = None;
        let foreground = matches!(
            request.op,
            Command::NewTab
                | Command::Switch(_)
                | Command::Takeover(_)
                | Command::Navigate(_)
                | Command::OpenLink(_)
        );
        let target_matches = (!self.external
            || !self.tabs.is_empty()
            || matches!(
                request.op,
                Command::Navigate(_)
                    | Command::OpenLink(_)
                    | Command::NewTab
                    | Command::Takeover(_)
            ))
            && request
                .target
                .as_ref()
                .is_none_or(|id| self.tabs.get(self.active).is_some_and(|t| t.id == *id));
        let pointer_limit = if self.external {
            self.css_extent.unwrap_or(size)
        } else {
            size
        };
        self.resize(size).await?;
        if target_matches {
            let open_link = matches!(request.op, Command::OpenLink(_));
            match request.op {
                Command::Takeover(ids) => {
                    let (first_added, problem) = self.takeover(ids).await;
                    if let Some(index) = first_added {
                        self.active = index;
                    }
                    error = problem;
                }
                Command::NewTab => {
                    if !self.tabs.is_empty() {
                        self.clear_find().await?;
                    }
                    self.new_tab().await?;
                }
                Command::Switch(id) => {
                    if let Some(i) = switch_target(&self.tabs, &id, self.active) {
                        self.clear_find().await?;
                        self.active = i;
                    }
                }
                Command::Close => {
                    if self.external {
                        // Releasing a taken-over tab only detaches Aster from it;
                        // the page stays open in the user's browser.
                        if !self.tabs.is_empty() {
                            let _ = self.clear_find().await;
                            let tab = self.tabs.remove(self.active);
                            self.screencast_tabs.remove(&tab.id);
                            self.occluded_tabs.remove(&tab.id);
                            self.stop_external_capturer(&tab.session).await;
                            let _ = self
                                .transport
                                .call(
                                    None,
                                    "Target.detachFromTarget",
                                    json!({"sessionId":tab.session}),
                                )
                                .await;
                            self.active = self.active.min(self.tabs.len().saturating_sub(1));
                        }
                    } else if self.tabs.len() > 1 {
                        self.clear_find().await?;
                        let id = self.tabs.remove(self.active).id;
                        self.transport
                            .call(None, "Target.closeTarget", json!({"targetId":id}))
                            .await?;
                        self.closing.push(id);
                        self.active = self.active.min(self.tabs.len() - 1);
                        self.clear_find().await?;
                    }
                }
                Command::Navigate(url) | Command::OpenLink(url) => {
                    let url = address(&url)?;
                    if open_link && self.tabs.len() >= MAX_TABS {
                        error = Some("标签页已满，请关闭或释放一个标签页后重试。".into());
                    } else {
                        if self.tabs.is_empty() {
                            self.new_tab().await?;
                        } else if open_link {
                            self.clear_find().await?;
                            self.new_tab().await?;
                        }
                        if !self.tabs.is_empty() {
                            self.invalidate_find().await?;
                            let result = self.active("Page.navigate", json!({"url":url})).await?;
                            if result.get("errorText").is_some() {
                                error = Some("网页未能加载。请检查地址、网络或证书。".into());
                            }
                        }
                    }
                }
                Command::Reload if !self.tabs.is_empty() => {
                    self.invalidate_find().await?;
                    self.active("Page.reload", json!({})).await?;
                }
                Command::Find(query) if !self.tabs.is_empty() => self.find(&query).await?,
                Command::FindNext(delta) if !self.tabs.is_empty() => self.find_next(delta).await?,
                Command::Travel(delta) if !self.tabs.is_empty() => {
                    self.invalidate_find().await?;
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
                Command::Click(x, y)
                    if !self.tabs.is_empty()
                        && x < pointer_limit.width
                        && y < pointer_limit.height =>
                {
                    self.invalidate_find().await?;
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
                Command::Wheel(x, y, dx, dy)
                    if !self.tabs.is_empty()
                        && x < pointer_limit.width
                        && y < pointer_limit.height =>
                {
                    self.active(
                        "Input.dispatchMouseEvent",
                        json!({"type":"mouseWheel","x":x,"y":y,"deltaX":dx,"deltaY":dy}),
                    )
                    .await?;
                }
                Command::Text(text)
                    if !self.tabs.is_empty() && !text.is_empty() && text.len() <= 8192 =>
                {
                    self.invalidate_find().await?;
                    self.active("Input.insertText", json!({"text":text}))
                        .await?;
                }
                Command::Key(key, code) if !self.tabs.is_empty() => {
                    self.invalidate_find().await?;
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
            if self.external {
                return Ok(Reply::Empty);
            }
            self.new_tab().await?;
        }
        self.resize(size).await?;
        if !self.external || foreground {
            self.active("Page.bringToFront", json!({})).await?;
        }
        let nav = self.history().await?;
        let index = nav["currentIndex"].as_u64().unwrap_or_default() as usize;
        let url = nav["entries"][index]["url"].as_str().unwrap_or("");
        let normalized = safe_display_url(url)?;
        let result = if self.external {
            self.capture_external().await?
        } else {
            self.active(
                "Page.captureScreenshot",
                json!({
                    "format":"jpeg","quality":84,"fromSurface":true,"captureBeyondViewport":false
                }),
            )
            .await?
        };
        let jpeg = STANDARD.decode(result["data"].as_str().context("未收到网页画面。")?)?;
        let image = aster_context::decode_image(&jpeg, image::ImageFormat::Jpeg)?.into_rgba8();
        let frame_size = if self.external {
            let metrics = self.active("Page.getLayoutMetrics", json!({})).await.ok();
            let width = metrics
                .as_ref()
                .and_then(|m| {
                    m["cssLayoutViewport"]["clientWidth"]
                        .as_f64()
                        .or_else(|| m["layoutViewport"]["clientWidth"].as_f64())
                })
                .unwrap_or(image.width() as f64);
            let height = metrics
                .as_ref()
                .and_then(|m| {
                    m["cssLayoutViewport"]["clientHeight"]
                        .as_f64()
                        .or_else(|| m["layoutViewport"]["clientHeight"].as_f64())
                })
                .unwrap_or(image.height() as f64);
            let dims = Extent {
                width: width.round().clamp(1.0, 8191.0) as u16,
                height: height.round().clamp(1.0, 8191.0) as u16,
            };
            self.css_extent = Some(dims);
            dims
        } else {
            ensure!(
                (image.width(), image.height()) == (size.width as u32, size.height as u32),
                "画面尺寸已变化。"
            );
            size
        };
        let bitmap = Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
            .context("无效网页截图。")?;
        Ok(Reply::Frame(Frame {
            bitmap,
            jpeg,
            size: frame_size,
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
            find_count: self.tabs[self.active].find_count,
            find_index: self.tabs[self.active].find_index,
            error,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn test_tab(id: &str) -> Tab {
        Tab {
            id: id.into(),
            label: id.into(),
            session: format!("session-{id}"),
            extent: None,
            find_search_id: None,
            find_nodes: Vec::new(),
            find_count: 0,
            find_index: 0,
            find_query: String::default(),
        }
    }

    #[test]
    fn in_page_find_selection_wraps_and_handles_no_results() {
        assert_eq!(next_match(0, 3, -1), Some(2));
        assert_eq!(next_match(2, 3, 1), Some(0));
        assert_eq!(next_match(0, 0, 1), None);
        assert_eq!(match_candidates(2, 4, 1), vec![2, 3, 0, 1]);
        assert_eq!(match_candidates(1, 4, -1), vec![1, 0, 3, 2]);
        assert!(match_candidates(0, 0, 1).is_empty());
    }

    #[test]
    fn in_page_find_keeps_total_count_separate_from_cached_nodes() {
        let mut tab = test_tab("a");
        let nodes = (0..MAX_FIND_NODES as i64).collect::<Vec<_>>();
        store_find_results(&mut tab, "search-1".into(), "needle", 1234, nodes);
        assert_eq!(tab.find_count, 1234);
        assert_eq!(tab.find_nodes.len(), MAX_FIND_NODES);
        assert_eq!(tab.find_index, 0);
        tab.clear_find_results(false);
        assert_eq!(tab.find_count, 0);
        assert!(tab.find_search_id.is_none());
        assert!(tab.find_nodes.is_empty());
        assert_eq!(tab.find_index, 0);
        assert_eq!(tab.find_query, "");
    }

    #[test]
    fn in_page_find_invalidated_results_keep_query_for_find_next() {
        let mut tab = test_tab("a");
        store_find_results(&mut tab, "search-1".into(), "needle", 2, vec![10, 11]);
        tab.find_index = 1;

        // Click/Text/Key clear stale nodes and highlights but keep the query for FindNext.
        tab.clear_find_results(true);
        assert!(tab.find_search_id.is_none());
        assert!(tab.find_nodes.is_empty());
        assert_eq!(tab.find_count, 0);
        assert_eq!(tab.find_index, 0);
        assert_eq!(tab.find_query, "needle");
        assert_eq!(tab.refind_query(), Some("needle"));

        // A real zero-match search is valid state, not an error or stale node cache.
        store_find_results(&mut tab, "search-2".into(), "absent", 0, Vec::new());
        assert_eq!(tab.find_count, 0);
        assert!(tab.find_nodes.is_empty());
        assert_eq!(tab.find_query, "absent");
        assert_eq!(tab.refind_query(), Some("absent"));

        // Full clear (close bar or Find("")) drops the retained query too.
        tab.clear_find_results(false);
        assert_eq!(tab.find_query, "");
        assert_eq!(tab.refind_query(), None);

        // Cached nodes step normally instead of re-running performSearch.
        store_find_results(&mut tab, "search-3".into(), "needle", 2, vec![20, 21]);
        assert_eq!(tab.refind_query(), None);
    }

    struct RevealScript {
        tab: Tab,
        outcomes: VecDeque<std::result::Result<(), i64>>,
        attempts: Vec<i64>,
    }

    #[tokio::test]
    async fn in_page_find_reveal_skips_bad_nodes_without_losing_search_state() {
        let mut script = RevealScript {
            tab: test_tab("a"),
            outcomes: VecDeque::from([Err(-32000), Err(-32601), Ok(())]),
            attempts: Vec::new(),
        };
        store_find_results(
            &mut script.tab,
            "search-a".into(),
            "needle",
            12,
            vec![10, 11, 12],
        );
        let selected = reveal_first_valid(
            &mut script,
            vec![(0, 10), (1, 11), (2, 12)],
            |script: &mut RevealScript, node| {
                script.attempts.push(node);
                let outcome = script.outcomes.pop_front().unwrap_or(Err(-32000));
                async move { outcome }
            },
            |code: &i64| recoverable_find_code(*code),
        )
        .await;
        assert_eq!(selected, Ok(Some(2)));
        assert_eq!(script.attempts, vec![10, 11, 12]);

        script.outcomes = VecDeque::from([Err(-32000), Err(-32000), Err(-32000)]);
        script.attempts.clear();
        let selected = reveal_first_valid(
            &mut script,
            vec![(0, 10), (1, 11), (2, 12)],
            |script: &mut RevealScript, node| {
                script.attempts.push(node);
                let outcome = script.outcomes.pop_front().unwrap_or(Err(-32000));
                async move { outcome }
            },
            |code: &i64| recoverable_find_code(*code),
        )
        .await;
        assert_eq!(selected, Ok(None));
        assert_eq!(script.attempts, vec![10, 11, 12]);
        assert_eq!(script.tab.find_count, 12);
        assert_eq!(script.tab.find_nodes, vec![10, 11, 12]);
        assert_eq!(script.tab.find_search_id.as_deref(), Some("search-a"));

        script.outcomes = VecDeque::from([Err(-32603), Ok(())]);
        script.attempts.clear();
        let failed = reveal_first_valid(
            &mut script,
            vec![(0, 10), (1, 11)],
            |script: &mut RevealScript, node| {
                script.attempts.push(node);
                let outcome = script.outcomes.pop_front().unwrap_or(Err(-32000));
                async move { outcome }
            },
            |code: &i64| recoverable_find_code(*code),
        )
        .await;
        assert_eq!(failed, Err(-32603));
        assert_eq!(script.attempts, vec![10]);
        assert!(recoverable_find_code(-32000));
        assert!(recoverable_find_code(-32601));
        assert!(!recoverable_find_code(-32602));
        assert!(!recoverable_find_code(-32603));
    }

    #[test]
    fn in_page_find_switch_only_clears_a_departing_tab() {
        let mut tabs = vec![test_tab("a"), test_tab("b")];
        store_find_results(&mut tabs[0], "search-a".into(), "a", 8, vec![10, 11]);
        tabs[0].find_index = 1;
        store_find_results(&mut tabs[1], "search-b".into(), "b", 3, vec![20]);

        assert_eq!(switch_target(&tabs, "a", 0), None);
        assert_eq!(switch_target(&tabs, "missing", 0), None);
        assert_eq!(switch_target(&tabs, "b", 0), Some(1));

        tabs[0].clear_find_results(false);
        assert_eq!(tabs[0].find_count, 0);
        assert_eq!(tabs[0].find_index, 0);
        assert_eq!(tabs[1].find_count, 3);
        assert_eq!(tabs[1].find_nodes, vec![20]);
        assert_eq!(tabs[1].find_index, 0);
    }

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

    fn frame_of(reply: Reply) -> Frame {
        match reply {
            Reply::Frame(frame) => frame,
            _ => panic!("expected a frame reply"),
        }
    }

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
                    let body = "<!doctype html><title>Preview fixture</title><body style='margin:0;background:#29af66'><p style='margin:0;height:16px'>search needle</p><p style='margin:0;height:16px'>another search needle</p><input style='display:block;width:250px;height:80px' oninput='document.title=this.value'><a href='/next' style='display:block;padding:30px'>Next</a></body>";
                    let _=socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await;
                });
            }
        });
        let mut browser = Browser::start(BrowserSource::Isolated).await?;
        let request = |op| Request {
            op,
            size: Extent {
                width: 750,
                height: 480,
            },
            target: None,
        };
        let mut frame = frame_of(
            browser
                .handle(request(Command::Navigate(url.clone())))
                .await?,
        );
        for _ in 0..15 {
            if frame.tabs[0].1 == "Preview fixture" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
            frame = frame_of(browser.handle(request(Command::Refresh)).await?);
        }
        assert_eq!(frame.address, url);
        assert_eq!(frame.tabs[0].1, "Preview fixture");
        assert!(!browser.external);
        frame = frame_of(
            browser
                .handle(request(Command::Find("search needle".into())))
                .await?,
        );
        assert_eq!(frame.find_count, 2);
        frame = frame_of(browser.handle(request(Command::FindNext(1))).await?);
        assert_eq!(frame.find_index, 1);
        frame = frame_of(
            browser
                .handle(request(Command::Find("missing text".into())))
                .await?,
        );
        assert_eq!(frame.find_count, 0);
        let image = image::load_from_memory(&frame.jpeg)?;
        assert_eq!(image.width(), 750);
        let bg = image.to_rgb8().get_pixel(700, 415).0;
        assert!(bg[1] > 155 && bg[0] < 80 && bg[2] < 130, "{bg:?}");
        browser.handle(request(Command::Click(115, 45))).await?;
        let frame = frame_of(
            browser
                .handle(request(Command::Text("edited".into())))
                .await?,
        );
        assert_eq!(frame.tabs[0].1, "edited");

        let mut frame = frame_of(
            browser
                .handle(request(Command::Find("search needle".into())))
                .await?,
        );
        assert_eq!(frame.find_count, 2);
        frame = frame_of(browser.handle(request(Command::Click(115, 45))).await?);
        assert_eq!(frame.find_count, 0);
        assert!(browser.tabs[0].find_nodes.is_empty());
        assert_eq!(browser.tabs[0].find_query, "search needle");
        frame = frame_of(browser.handle(request(Command::FindNext(1))).await?);
        assert_eq!(frame.find_count, 2);

        frame = frame_of(browser.handle(request(Command::Text("!".into()))).await?);
        assert_eq!(frame.find_count, 0);
        frame = frame_of(browser.handle(request(Command::FindNext(1))).await?);
        assert_eq!(frame.find_count, 2);

        frame = frame_of(
            browser
                .handle(request(Command::Key("Backspace", 8)))
                .await?,
        );
        assert_eq!(frame.find_count, 0);
        frame = frame_of(
            browser
                .handle(request(Command::Find("search needle".into())))
                .await?,
        );
        assert_eq!(frame.find_count, 2);

        frame = frame_of(
            browser
                .handle(request(Command::Find("missing text".into())))
                .await?,
        );
        assert_eq!(frame.find_count, 0);
        frame = frame_of(browser.handle(request(Command::FindNext(1))).await?);
        assert_eq!(frame.find_count, 0);

        browser.handle(request(Command::Click(110, 150))).await?;
        tokio::time::sleep(Duration::from_millis(110)).await;
        let frame = frame_of(browser.handle(request(Command::Refresh)).await?);
        assert_eq!(frame.address, format!("{url}next"));
        assert!(frame.back);
        browser.handle(request(Command::Travel(-1))).await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let frame = frame_of(browser.handle(request(Command::Refresh)).await?);
        assert_eq!(frame.address, url);
        assert!(frame.forward);
        let first = frame.target;
        assert_eq!(
            frame_of(browser.handle(request(Command::NewTab)).await?)
                .tabs
                .len(),
            2
        );
        let frame = frame_of(browser.handle(request(Command::Switch(first))).await?);
        assert_eq!(frame.address, url);
        assert_eq!(
            frame_of(browser.handle(request(Command::Close)).await?)
                .tabs
                .len(),
            1
        );
        let linked = frame_of(
            browser
                .handle(request(Command::OpenLink(format!("{url}next"))))
                .await?,
        );
        assert_eq!(linked.tabs.len(), 2);
        assert_eq!(linked.address, format!("{url}next"));
        browser.shutdown().await;
        server.abort();
        Ok(())
    }

    struct ExternalChrome {
        child: tokio::process::Child,
        _profile: tempfile::TempDir,
        ws_url: String,
    }

    impl Drop for ExternalChrome {
        fn drop(&mut self) {
            let _ = self.child.start_kill();
        }
    }

    async fn launch_external_chrome() -> Result<ExternalChrome> {
        let profile = tempfile::Builder::new()
            .prefix("aster-ext-test-")
            .tempdir()?;
        let program = std::env::var("ASTER_BROWSER").unwrap_or_else(|_| "google-chrome".into());
        let stderr_file = std::fs::File::create(profile.path().join("chrome-stderr.log"))?;
        let mut cmd = tokio::process::Command::new(program);
        cmd.env_clear();
        for var in ["PATH", "LANG", "LC_ALL", "TZ", "DISPLAY", "SystemRoot"] {
            if let Some(value) = std::env::var_os(var) {
                cmd.env(var, value);
            }
        }
        cmd.env("HOME", profile.path())
            .env("TMPDIR", profile.path())
            .env("TMP", profile.path())
            .env("TEMP", profile.path())
            .arg(format!(
                "--user-data-dir={}",
                profile.path().join("profile").display()
            ))
            .args([
                "--remote-debugging-address=127.0.0.1",
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-default-browser-check",
                "--no-sandbox",
                "--disable-background-networking",
                "--disable-extensions",
                "--password-store=basic",
            ]);
        if std::env::var_os("ASTER_TEST_EXTERNAL_HEADED").is_none_or(|v| v.is_empty()) {
            cmd.arg("--headless=new");
        }
        cmd.arg("about:blank")
            .current_dir(profile.path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::from(stderr_file))
            .kill_on_drop(true);
        let mut child = cmd.spawn().context("启动外部测试 Chrome 失败")?;
        let locator = profile.path().join("profile").join("DevToolsActivePort");
        let log_path = profile.path().join("chrome-stderr.log");
        let ws_url = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(status) = child.try_wait()? {
                    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                    let tail: String = log
                        .chars()
                        .rev()
                        .take(600)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    anyhow::bail!("外部测试 Chrome 提前退出（{status}）：{tail}");
                }
                if let Ok(raw) = tokio::fs::read_to_string(&locator).await
                    && let Some(ws) = super::super::transport::parse_active_port(&raw)
                {
                    break Ok::<_, anyhow::Error>(ws);
                }
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
        })
        .await??;
        Ok(ExternalChrome {
            child,
            _profile: profile,
            ws_url,
        })
    }

    async fn fixture_server() -> (String, tokio::task::JoinHandle<()>) {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handle = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0u8; 2048];
                    let n = socket.read(&mut request).await.unwrap_or(0);
                    let path = std::str::from_utf8(&request[..n])
                        .ok()
                        .and_then(|s| s.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let body = if path.starts_with("/b") {
                        "<!doctype html><title>Private B</title><body style='background:#2244aa'>Private tab B</body>"
                    } else {
                        "<!doctype html><title>External A</title><body style='margin:0;background:#ffffff'><button style='position:absolute;left:120px;top:80px;width:140px;height:50px' onclick=\"document.title='clicked-external'\">Go</button></body>"
                    };
                    let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                });
            }
        });
        (origin, handle)
    }

    #[tokio::test]
    #[ignore = "requires local Chrome under a test profile"]
    async fn external_takeover_only_touches_selected_tabs() -> Result<()> {
        let mut ext = launch_external_chrome().await?;
        let (origin, server) = fixture_server().await;
        let url_a = format!("{origin}/a");
        let url_b = format!("{origin}/b");
        let mut observer = Connection::open_external(&ext.ws_url)
            .await
            .context("step: open observer")?;
        let mut target_ids = Vec::new();
        for url in [&url_a, &url_b] {
            let r = observer
                .call(None, "Target.createTarget", json!({"url": url}))
                .await?;
            target_ids.push(r["targetId"].as_str().unwrap().to_owned());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let id_a = target_ids[0].clone();
        let id_b = target_ids[1].clone();

        let mut browser = Browser::start(BrowserSource::External(ext.ws_url.clone()))
            .await
            .context("step: start external engine browser")?;
        assert!(
            browser.tabs.is_empty(),
            "external mode must never auto-attach tabs"
        );
        let request = |op| Request {
            op,
            size: Extent {
                width: 800,
                height: 500,
            },
            target: None,
        };
        assert!(matches!(
            browser
                .handle(request(Command::Refresh))
                .await
                .context("step: initial refresh")?,
            Reply::Empty
        ));

        let frame = frame_of(
            browser
                .handle(request(Command::Takeover(vec![id_a.clone()])))
                .await
                .context("step: takeover A")?,
        );
        assert!(browser.external);
        assert_eq!(
            frame.tabs.len(),
            1,
            "only taken-over tab may be listed: {:?}",
            frame.tabs
        );
        assert_eq!(frame.target, id_a);
        assert_eq!(
            frame.address.trim_end_matches('/'),
            url_a.trim_end_matches('/')
        );
        assert!(image::load_from_memory(&frame.jpeg)?.width() > 0);

        // A passive refresh from Aster must not steal foreground tab focus in Chrome.
        observer
            .call(None, "Target.activateTarget", json!({"targetId": id_b}))
            .await
            .context("step: activate B")?;
        browser
            .handle(request(Command::Refresh))
            .await
            .context("step: passive refresh while B active")?;
        if std::env::var_os("ASTER_TEST_EXTERNAL_HEADED").is_some_and(|v| !v.is_empty()) {
            let visibility = browser
                .active(
                    "Runtime.evaluate",
                    json!({"expression":"document.visibilityState","returnByValue":true}),
                )
                .await?;
            assert_eq!(
                visibility["result"]["value"].as_str(),
                Some("hidden"),
                "passive refresh must not bring external tab to front"
            );
        }

        // Input coordinates map to the external page's real CSS viewport.
        let mut clicked = false;
        for _ in 0..20 {
            browser.handle(request(Command::Click(190, 105))).await?;
            tokio::time::sleep(Duration::from_millis(60)).await;
            let f = frame_of(browser.handle(request(Command::Refresh)).await?);
            if f.tabs.iter().any(|(_, title)| title == "clicked-external") {
                clicked = true;
                break;
            }
        }
        assert!(
            clicked,
            "clicking external page at CSS coordinates should reach button"
        );

        // External mode must refuse cookie imports and cookie removal.
        browser
            .active(
                "Network.setCookie",
                json!({"name":"external_only","value":"keep-me","url":url_a}),
            )
            .await?;
        let cookie_fixture = signin::BroughtCookie {
            host: ".example.com".into(),
            name: "must_not_write".into(),
            value: "nope".into(),
            path: "/".into(),
            secure: false,
            http_only: true,
            expires: None,
            same_site: signin::SameSite::Lax,
            last_used: 0,
        };
        let reply = browser
            .handle(request(Command::ImportCookies {
                browser: "test".into(),
                profile: "test".into(),
                cookies: vec![cookie_fixture],
            }))
            .await?;
        assert!(matches!(reply, Reply::Cookies { error: Some(_), .. }));
        let reply = browser
            .handle(request(Command::RemoveSite("example.org".into())))
            .await?;
        assert!(matches!(reply, Reply::Cookies { error: Some(_), .. }));
        let ext_jar = browser.active("Network.getAllCookies", json!({})).await?;
        let ext_cookies = ext_jar["cookies"].as_array().unwrap();
        assert!(ext_cookies.iter().any(|c| c["value"] == "keep-me"));
        assert!(!ext_cookies.iter().any(|c| c["value"] == "nope"));

        // New tab in external mode, then release it: the real tab must stay open.
        let frame = frame_of(browser.handle(request(Command::NewTab)).await?);
        assert_eq!(frame.tabs.len(), 2);
        let created_id = frame.target.clone();
        let frame = frame_of(browser.handle(request(Command::Close)).await?);
        assert_eq!(frame.tabs.len(), 1);
        assert_ne!(frame.target, created_id);
        assert_eq!(frame.target, id_a);

        browser.shutdown().await;
        assert!(
            ext.child.try_wait()?.is_none(),
            "external browser must still run after detach"
        );
        let list = observer.call(None, "Target.getTargets", json!({})).await?;
        let remaining: Vec<&str> = list["targetInfos"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["targetId"].as_str())
            .collect();
        for id in [&id_a, &id_b, &created_id] {
            assert!(
                remaining.contains(&id.as_str()),
                "tab {id} must not be closed by Aster"
            );
        }
        for id in [&id_a, &id_b, &created_id] {
            let _ = observer
                .call(None, "Target.closeTarget", json!({"targetId": id}))
                .await;
        }
        observer.close().await;
        let _ = ext.child.kill().await;
        server.abort();
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires local Chrome under a test profile"]
    async fn isolated_imports_and_removes_only_chosen_site_cookies() -> Result<()> {
        let mut browser = Browser::start(BrowserSource::Isolated).await?;
        let now = now_secs();
        let make = |host: &str, value: &str| signin::BroughtCookie {
            host: host.into(),
            name: "sid".into(),
            value: value.into(),
            path: "/".into(),
            secure: false,
            http_only: true,
            expires: Some(now + 3600.0),
            same_site: signin::SameSite::Lax,
            last_used: 0,
        };
        let request = |op| Request {
            op,
            size: Extent {
                width: 640,
                height: 480,
            },
            target: None,
        };
        let reply = browser
            .handle(request(Command::ImportCookies {
                browser: "fixture".into(),
                profile: "fixture".into(),
                cookies: vec![
                    make(".example.com", "secret-one"),
                    make("app.other.org", "secret-two"),
                    make(".google.com", "google-should-not-import"),
                ],
            }))
            .await?;
        let Reply::Cookies {
            written,
            sites,
            error,
            ..
        } = reply
        else {
            panic!("expected cookies reply");
        };
        assert!(error.is_none(), "{error:?}");
        assert_eq!(written, 2);
        assert!(sites.contains(&"example.com".to_owned()));
        assert!(sites.contains(&"other.org".to_owned()));
        assert!(!sites.contains(&"google.com".to_owned()));

        let session = browser.cookie_session().map(str::to_owned);
        let jar = browser
            .transport
            .call(session.as_deref(), "Network.getAllCookies", json!({}))
            .await?;
        let cookies = jar["cookies"].as_array().unwrap();
        assert!(cookies.iter().any(|c| c["value"] == "secret-one"));
        assert!(cookies.iter().any(|c| c["value"] == "secret-two"));
        assert!(
            !cookies
                .iter()
                .any(|c| c["value"] == "google-should-not-import")
        );

        let reply = browser
            .handle(request(Command::RemoveSite("example.com".into())))
            .await?;
        assert!(matches!(reply, Reply::Cookies { .. }));
        let session = browser.cookie_session().map(str::to_owned);
        let jar = browser
            .transport
            .call(session.as_deref(), "Network.getAllCookies", json!({}))
            .await?;
        let cookies = jar["cookies"].as_array().unwrap();
        assert!(!cookies.iter().any(|c| c["value"] == "secret-one"));
        assert!(cookies.iter().any(|c| c["value"] == "secret-two"));

        browser.shutdown().await;
        Ok(())
    }
}
