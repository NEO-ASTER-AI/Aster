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
    Find(String),
    FindNext(i32),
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
    pub find_count: usize,
    pub find_index: usize,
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
        self.transport
            .call(Some(&session), "DOM.enable", json!({}))
            .await?;
        self.transport
            .call(Some(&session), "DOM.getDocument", json!({"depth":0}))
            .await?;
        self.transport
            .call(Some(&session), "Overlay.enable", json!({}))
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
                Command::NewTab => {
                    self.clear_find().await?;
                    self.new_tab().await?;
                }
                Command::Switch(id) => {
                    if let Some(i) = switch_target(&self.tabs, &id, self.active) {
                        self.clear_find().await?;
                        self.active = i;
                    }
                }
                Command::Close => {
                    if self.tabs.len() > 1 {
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
                Command::Navigate(url) => {
                    self.invalidate_find().await?;
                    let url = address(&url)?;
                    let result = self.active("Page.navigate", json!({"url":url})).await?;
                    if result.get("errorText").is_some() {
                        error = Some("网页未能加载。请检查地址、网络或证书。".into());
                    }
                }
                Command::Reload => {
                    self.invalidate_find().await?;
                    self.active("Page.reload", json!({})).await?;
                }
                Command::Find(query) => self.find(&query).await?,
                Command::FindNext(delta) => self.find_next(delta).await?,
                Command::Travel(delta) => {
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
                Command::Click(x, y) if x < size.width && y < size.height => {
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
                Command::Wheel(x, y, dx, dy) if x < size.width && y < size.height => {
                    self.active(
                        "Input.dispatchMouseEvent",
                        json!({"type":"mouseWheel","x":x,"y":y,"deltaX":dx,"deltaY":dy}),
                    )
                    .await?;
                }
                Command::Text(text) if !text.is_empty() && text.len() <= 8192 => {
                    self.invalidate_find().await?;
                    self.active("Input.insertText", json!({"text":text}))
                        .await?;
                }
                Command::Key(key, code) => {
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
            find_count: self.tabs[self.active].find_count,
            find_index: self.tabs[self.active].find_index,
            error,
        })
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
                    let body = "<!doctype html><title>Preview fixture</title><body style='margin:0;background:#29af66'><p style='margin:0;height:16px'>search needle</p><p style='margin:0;height:16px'>another search needle</p><input style='display:block;width:250px;height:80px' oninput='document.title=this.value'><a href='/next' style='display:block;padding:30px'>Next</a></body>";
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
        frame = browser
            .handle(request(Command::Find("search needle".into())))
            .await?;
        assert_eq!(frame.find_count, 2);
        frame = browser.handle(request(Command::FindNext(1))).await?;
        assert_eq!(frame.find_index, 1);
        frame = browser
            .handle(request(Command::Find("missing text".into())))
            .await?;
        assert_eq!(frame.find_count, 0);
        let image = image::load_from_memory(&frame.jpeg)?;
        assert_eq!(image.width(), 750);
        let bg = image.to_rgb8().get_pixel(700, 415).0;
        assert!(bg[1] > 155 && bg[0] < 80 && bg[2] < 130, "{bg:?}");
        browser.handle(request(Command::Click(115, 45))).await?;
        let frame = browser
            .handle(request(Command::Text("edited".into())))
            .await?;
        assert_eq!(frame.tabs[0].1, "edited");

        let mut frame = browser
            .handle(request(Command::Find("search needle".into())))
            .await?;
        assert_eq!(frame.find_count, 2);
        frame = browser.handle(request(Command::Click(115, 45))).await?;
        assert_eq!(frame.find_count, 0);
        assert!(browser.tabs[0].find_nodes.is_empty());
        assert_eq!(browser.tabs[0].find_query, "search needle");
        frame = browser.handle(request(Command::FindNext(1))).await?;
        assert_eq!(frame.find_count, 2);

        frame = browser.handle(request(Command::Text("!".into()))).await?;
        assert_eq!(frame.find_count, 0);
        frame = browser.handle(request(Command::FindNext(1))).await?;
        assert_eq!(frame.find_count, 2);

        frame = browser
            .handle(request(Command::Key("Backspace", 8)))
            .await?;
        assert_eq!(frame.find_count, 0);
        frame = browser
            .handle(request(Command::Find("search needle".into())))
            .await?;
        assert_eq!(frame.find_count, 2);

        frame = browser
            .handle(request(Command::Find("missing text".into())))
            .await?;
        assert_eq!(frame.find_count, 0);
        frame = browser.handle(request(Command::FindNext(1))).await?;
        assert_eq!(frame.find_count, 0);

        browser.handle(request(Command::Click(110, 150))).await?;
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
