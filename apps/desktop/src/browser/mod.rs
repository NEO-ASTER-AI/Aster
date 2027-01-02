//! A local session browser can be used side by side with a session. It either
//! owns a disposable Chromium profile or attaches to explicitly taken-over tabs
//! of the user's external browser. Nothing is sent to the selected host until
//! the user attaches and submits a frame.
mod dialogs;
mod engine;
mod external;
mod links;
pub(crate) mod signin;
mod transport;
use super::*;
use cpui::Key;
use dialogs::{SignInState, TakeoverState};
use engine::{
    BrowserSource, Command, CookieOpKind, Extent, Frame, MAX_TABS, Reply, Request, Worker,
};
use experience::BrowserEngine;
pub(crate) use links::reply_url;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BroughtSite {
    pub site: String,
    pub browser: String,
    pub profile: String,
}

pub struct Browser {
    worker: Option<Worker>,
    worker_source: Option<String>,
    frame: Option<Frame>,
    address: String,
    edited: bool,
    pending: usize,
    next: Option<Instant>,
    problem: String,
    paused: bool,
    last_action: Option<Instant>,
    links: links::Links,
    find_open: bool,
    find_query: String,
    last_size: Extent,
    pub side: bool,
    pub(crate) confirm_clear: bool,
    pub(crate) engine: BrowserEngine,
    engine_loaded: bool,
    pub(crate) debugger: String,
    external_empty: bool,
    external_label: String,
    auto_connect_tried: bool,
    pub(crate) brought: Vec<BroughtSite>,
    cookie_writes_pending: usize,
    pub(crate) cookie_message: String,
    last_held_check: Option<Instant>,
    pending_cookies: Option<(Vec<signin::BroughtCookie>, String, String)>,
    takeover: TakeoverState,
    signin: SignInState,
}

enum Event {
    Close,
    Expand,
    Attach(Vec<u8>),
}

const KEYS: [(Key, &str, u8); 13] = [
    (Key::Backspace, "Backspace", 8),
    (Key::Delete, "Delete", 46),
    (Key::Tab, "Tab", 9),
    (Key::Enter, "Enter", 13),
    (Key::Escape, "Escape", 27),
    (Key::Left, "ArrowLeft", 37),
    (Key::Up, "ArrowUp", 38),
    (Key::Right, "ArrowRight", 39),
    (Key::Down, "ArrowDown", 40),
    (Key::Home, "Home", 36),
    (Key::End, "End", 35),
    (Key::PageUp, "PageUp", 33),
    (Key::PageDown, "PageDown", 34),
];

impl Default for Browser {
    fn default() -> Self {
        Self {
            worker: None,
            worker_source: None,
            frame: None,
            address: String::new(),
            edited: false,
            pending: 0,
            next: None,
            problem: String::new(),
            paused: false,
            last_action: None,
            links: links::Links::default(),
            find_open: false,
            find_query: String::new(),
            last_size: Extent {
                width: 800,
                height: 600,
            },
            side: false,
            confirm_clear: false,
            engine: BrowserEngine::Isolated,
            engine_loaded: false,
            debugger: String::new(),
            external_empty: false,
            external_label: String::new(),
            auto_connect_tried: false,
            brought: Vec::new(),
            cookie_writes_pending: 0,
            cookie_message: String::new(),
            last_held_check: None,
            pending_cookies: None,
            takeover: TakeoverState::default(),
            signin: SignInState::default(),
        }
    }
}

impl Browser {
    pub(crate) fn clear_data(&mut self) {
        *self = Self::default();
    }

    /// Drops the active CDP connection. In external mode this only detaches
    /// from taken-over tabs and never closes their pages or the browser.
    fn disconnect_session(&mut self) {
        self.worker = None;
        self.worker_source = None;
        self.frame = None;
        self.external_empty = false;
        self.pending = 0;
        self.next = None;
        self.paused = false;
        self.find_open = false;
        self.find_query.clear();
        self.cookie_writes_pending = 0;
        self.pending_cookies = None;
        self.brought.clear();
        self.last_held_check = None;
    }

    pub(crate) fn set_engine(&mut self, engine: BrowserEngine) {
        if self.engine != engine || self.worker.is_some() {
            self.disconnect_session();
        }
        self.engine = engine;
        self.engine_loaded = true;
        self.problem.clear();
        self.auto_connect_tried = false;
        self.cookie_message.clear();
    }

    pub(crate) fn external_connected(&self) -> bool {
        self.worker.is_some()
            && self
                .worker_source
                .as_deref()
                .is_some_and(|key| key.starts_with("external:"))
    }

    pub(crate) fn cookie_busy(&self) -> bool {
        self.cookie_writes_pending > 0 || self.signin.reading
    }

    pub(crate) fn request_takeover(&mut self, ui: &mut Ui<'_>) {
        self.takeover.endpoint = self.debugger.clone();
        self.takeover.restart = true;
        ui.open_dialog("browser-takeover");
    }

    pub(crate) fn request_signin(&mut self, ui: &mut Ui<'_>) {
        self.signin.restart_sources = true;
        ui.open_dialog("bring-sign-ins");
    }

    pub(crate) fn remove_brought(&mut self, ui: &mut Ui<'_>, site: &str) {
        if self.cookie_writes_pending > 0 {
            return;
        }
        let isolated = self
            .worker_source
            .as_deref()
            .is_some_and(|key| key == "isolated");
        if isolated && self.worker.is_some() {
            self.cookie_message = format!("正在移除 {site} 的登录状态…");
            if self.try_send_command(ui, Command::RemoveSite(site.to_owned())) {
                self.cookie_writes_pending += 1;
            }
        } else {
            self.brought.retain(|b| b.site != site);
            self.cookie_message = format!("已移除 {site} 的登录状态记录。");
        }
    }

    pub(crate) fn open_find(&mut self) {
        if self.frame.is_some() {
            self.find_open = true;
        }
    }

    fn start_worker(&mut self, ui: &mut Ui<'_>, source: BrowserSource) {
        let previous_isolated = self
            .worker_source
            .as_deref()
            .is_some_and(|key| key == "isolated");
        self.worker = None;
        self.worker_source = Some(source.key());
        self.frame = None;
        self.external_empty = false;
        self.pending = 0;
        self.next = None;
        self.paused = false;
        if previous_isolated {
            self.brought.clear();
            self.cookie_message.clear();
        }
        self.worker = Some(Worker::start(ui.waker(), source));
    }

    fn try_send_command(&mut self, ui: &mut Ui<'_>, op: Command) -> bool {
        let wants_isolated = matches!(
            op,
            Command::ImportCookies { .. } | Command::RemoveSite(_) | Command::HeldSites
        );
        if wants_isolated {
            if self.external_connected() {
                return false;
            }
            if self.worker.is_none() || self.worker_source.as_deref() != Some("isolated") {
                self.start_worker(ui, BrowserSource::Isolated);
            }
        } else if self.worker.is_none() {
            let source = match self.engine {
                BrowserEngine::Isolated => BrowserSource::Isolated,
                BrowserEngine::External => BrowserSource::External(self.debugger.clone()),
            };
            self.start_worker(ui, source);
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let target = if matches!(op, Command::OpenLink(_) | Command::Takeover(_)) {
            None
        } else {
            self.frame.as_ref().map(|f| f.target.clone())
        };
        if worker
            .sender
            .try_send(Request {
                op,
                size: self.last_size,
                target,
            })
            .is_ok()
        {
            self.pending += 1;
            true
        } else {
            self.problem = "操作过快，请稍后重试。".into();
            false
        }
    }

    fn send(&mut self, ui: &mut Ui<'_>, op: Command, size: Extent) {
        if matches!(op, Command::Navigate(_) | Command::OpenLink(_)) {
            self.problem.clear();
            self.edited = false;
            self.paused = false;
        }
        self.last_size = size;
        self.try_send_command(ui, op);
    }

    fn receive(&mut self, refresh_ms: u64) {
        let mut disconnected = false;
        if let Some(worker) = &mut self.worker {
            while let Ok(reply) = worker.receiver.try_recv() {
                self.pending = self.pending.saturating_sub(1);
                match reply {
                    Ok(Reply::Frame(frame)) => {
                        if !self.edited
                            || self
                                .frame
                                .as_ref()
                                .is_some_and(|old| old.target != frame.target)
                        {
                            self.address.clone_from(&frame.address);
                            self.edited = false;
                        }
                        if let Some(message) = &frame.error {
                            self.problem.clone_from(message);
                        } else {
                            self.problem.clear();
                        }
                        self.external_empty = false;
                        self.frame = Some(frame);
                        self.next = Some(Instant::now() + Duration::from_millis(refresh_ms));
                    }
                    Ok(Reply::Empty) => {
                        self.frame = None;
                        self.external_empty = true;
                        self.next = None;
                    }
                    Ok(Reply::Cookies {
                        kind,
                        label,
                        detail,
                        written,
                        failed,
                        sites,
                        error,
                    }) => match kind {
                        CookieOpKind::Import => {
                            self.cookie_writes_pending =
                                self.cookie_writes_pending.saturating_sub(1);
                            if let Some(error) = error {
                                self.cookie_message = error;
                            } else if sites.is_empty() && written == 0 {
                                self.cookie_message = format!(
                                    "未能带来 {detail} 的登录状态{}。",
                                    if failed > 0 {
                                        format!("（{failed} 个 Cookie 被浏览器拒绝）")
                                    } else {
                                        "，所选 Cookie 可能已失效或未被接受".to_owned()
                                    }
                                );
                            } else {
                                for site in &sites {
                                    if let Some(existing) =
                                        self.brought.iter_mut().find(|b| &b.site == site)
                                    {
                                        existing.browser = label.clone();
                                        existing.profile = detail.clone();
                                    } else {
                                        self.brought.push(BroughtSite {
                                            site: site.clone(),
                                            browser: label.clone(),
                                            profile: detail.clone(),
                                        });
                                    }
                                }
                                self.brought.sort_by(|a, b| a.site.cmp(&b.site));
                                let count = sites.len();
                                self.cookie_message = if failed > 0 {
                                    format!(
                                        "已带来 {count} 个网站的登录状态（{written} 个 Cookie 写入成功，{failed} 个被拒绝）。"
                                    )
                                } else {
                                    format!(
                                        "已带来 {count} 个网站的登录状态（写入 {written} 个 Cookie）。"
                                    )
                                };
                            }
                        }
                        CookieOpKind::Remove => {
                            self.cookie_writes_pending =
                                self.cookie_writes_pending.saturating_sub(1);
                            self.brought.retain(|b| b.site != label);
                            self.cookie_message = if let Some(error) = error {
                                error
                            } else if failed > 0 {
                                format!("部分 {label} Cookie 未能移除，可重试。")
                            } else {
                                format!("会话浏览器已退出 {label}。")
                            };
                        }
                        CookieOpKind::Check => {
                            if error.is_none() {
                                self.brought.retain(|b| sites.contains(&b.site));
                            }
                        }
                    },
                    Err(error) => {
                        self.problem = error.to_string();
                        disconnected = true;
                        break;
                    }
                }
            }
            if !disconnected && worker.receiver.is_closed() {
                self.problem = "浏览器连接已断开。请重新连接或打开网页。".into();
                disconnected = true;
            }
        }
        if disconnected {
            self.disconnect_session();
        }
    }

    fn viewport(&mut self, ui: &mut Ui<'_>, size: Extent, commands: &mut Vec<Command>) {
        let t = ui.theme();
        let mut open_takeover = false;
        let is_external = self.engine == BrowserEngine::External;
        let connected = self.worker.is_some();
        ui.column()
            .fill()
            .bg(t.muted)
            .rounded(8)
            .border(1, t.border)
            .overflow_hidden()
            .justify_center()
            .items_center()
            .children(|ui| {
                let Some(frame) = &self.frame else {
                    ui.column()
                        .w_fill()
                        .p(16)
                        .gap(9)
                        .items_center()
                        .children(|ui| {
                            ui.icon(I::Globe).size(32).text_color(t.muted_foreground);
                            let title = if is_external {
                                if connected {
                                    "尚未接管外部标签"
                                } else {
                                    "正在连接桌面浏览器…"
                                }
                            } else if connected {
                                "正在打开网页…"
                            } else {
                                "输入网址，开始浏览"
                            };
                            ui.text(title).font_semibold();
                            ui.text(if is_external {
                                "只接管你选择的标签页；其余日常标签不会被列出、读取或关闭。断开连接也会保留原网页。"
                            } else {
                                "使用独立的临时浏览器配置。关闭后清除本次浏览数据。"
                            })
                            .text_sm()
                            .muted()
                            .w_fill();
                            if is_external
                                && ui
                                    .button("选择外部标签…")
                                    .small()
                                    .outline()
                                    .icon(I::Globe)
                                    .clicked()
                            {
                                open_takeover = true;
                            }
                        });
                    return;
                };
                let (w, h) = (frame.size.width as f32, frame.size.height as f32);
                let scale = ((size.width as f32 - 3.) / w)
                    .min(size.height as f32 / h)
                    .clamp(0.05, 1.);
                ui.stack().w(w * scale).h(h * scale).children(|ui| {
                    ui.image(&frame.bitmap)
                        .size(w * scale, h * scale)
                        .alt("网页内容");
                    let keys = KEYS.map(|(key, _, _)| key);
                    let area = ui
                        .canvas(w * scale, h * scale)
                        .track_pointer()
                        .keys(&keys)
                        .ime()
                        .aria_label("浏览网页，可单击、滚动或键入内容")
                        .paint(|_| {});
                    if let Some(point) = ui.pointer()
                        && let Some((x, y)) = remote::map_position(
                            point,
                            area.rect(),
                            (frame.size.width, frame.size.height),
                        )
                    {
                        if area.clicked() {
                            ui.focus(&area);
                            commands.push(Command::Click(x, y));
                        }
                        if area.hovered() {
                            let input = ui.input();
                            let factor = if input.scroll_notches { -72. } else { -1. };
                            if input.scroll != 0. || input.scroll_x != 0. {
                                commands.push(Command::Wheel(
                                    x,
                                    y,
                                    input.scroll_x * factor,
                                    input.scroll * factor,
                                ));
                            }
                        }
                    }
                    for (key, name, code) in KEYS {
                        if ui.key_pressed_on(&area, key) {
                            commands.push(Command::Key(name, code));
                        }
                    }
                    if let Some(ime) = ui.ime_on(&area) {
                        let text = ime.text();
                        if !text.is_empty() {
                            if text.len() <= 8192 {
                                commands.push(Command::Text(text.to_owned()));
                            } else {
                                self.problem = "单次输入不能超过 8 KiB。".into();
                            }
                        }
                    }
                });
            });
        if open_takeover {
            self.request_takeover(ui);
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        can_attach: bool,
        options: experience::Experience,
    ) -> Option<Event> {
        if !self.engine_loaded {
            self.engine = options.browser_engine;
            self.engine_loaded = true;
        }
        let is_external = self.engine == BrowserEngine::External;
        if is_external && self.worker.is_none() && !self.auto_connect_tried {
            self.auto_connect_tried = true;
            self.try_send_command(ui, Command::Refresh);
        }
        let idle = self.last_action.is_some_and(|last| {
            options.browser_idle_seconds > 0
                && last.elapsed() >= Duration::from_secs(options.browser_idle_seconds.into())
        });
        let mut event = None;
        let mut commands = Vec::new();
        if let Some(url) = self.links.navigate.take() {
            self.address.clone_from(&url);
            self.find_open = false;
            self.find_query.clear();
            commands.push(if self.worker.is_some() {
                Command::OpenLink(url)
            } else {
                Command::Navigate(url)
            });
        }
        let size = Extent {
            width: (ui.available_width() - 8.).clamp(280., 1920.) as u16,
            height: (ui.window_size().1
                - if self.side { 214. } else { 208. }
                - if self.find_open { 34. } else { 0. })
            .clamp(160., 1400.) as u16,
        };
        ui.row().w_fill().items_center().gap(5).children(|ui| {
            if let Some(frame) = &self.frame {
                let mut tab = frame.target.clone();
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut tab, &frame.tabs).small().w_fill()
                )
                .changed()
                {
                    commands.push(Command::Switch(tab));
                    self.find_open = false;
                    self.find_query.clear();
                }
                if frame.tabs.len() < MAX_TABS && icon(ui, "新标签页", I::Plus) {
                    commands.push(Command::NewTab);
                    self.find_open = false;
                    self.find_query.clear();
                }
                if (frame.tabs.len() > 1 || is_external)
                    && icon(
                        ui,
                        if is_external {
                            "释放标签（保留网页）"
                        } else {
                            "关闭标签页"
                        },
                        I::Close,
                    )
                {
                    commands.push(Command::Close);
                    self.find_open = false;
                    self.find_query.clear();
                }
                if icon(
                    ui,
                    if self.paused || idle {
                        "恢复实时预览"
                    } else {
                        "暂停实时预览"
                    },
                    if self.paused || idle {
                        I::Play
                    } else {
                        I::Pause
                    },
                ) {
                    self.paused = !(self.paused || idle);
                    self.last_action = Some(Instant::now());
                    self.next = None;
                }
                if can_attach && icon(ui, "将网页截图加入草稿", I::Camera) {
                    event = Some(Event::Attach(frame.jpeg.clone()));
                }
            } else {
                ui.text(if is_external {
                    "桌面浏览器"
                } else {
                    "本机浏览器"
                })
                .font_semibold()
                .w_fill();
            }
            if is_external && ui.button("接管标签").small().ghost().clicked() {
                self.request_takeover(ui);
            }
            if self.side && icon(ui, "全屏浏览", I::Expand) {
                event = Some(Event::Expand);
            }
            if icon(
                ui,
                if is_external {
                    "断开外部浏览器连接"
                } else {
                    "关闭浏览器"
                },
                I::Power,
            ) {
                event = Some(Event::Close);
            }
        });
        ui.row().w_fill().items_center().gap(4).children(|ui| {
            let nav = self.frame.as_ref();
            for (name, symbol, allowed, op) in [
                (
                    "后退一页",
                    I::ArrowLeft,
                    nav.is_some_and(|f| f.back),
                    Command::Travel(-1),
                ),
                (
                    "前进一页",
                    I::ArrowRight,
                    nav.is_some_and(|f| f.forward),
                    Command::Travel(1),
                ),
                ("重新加载", I::Refresh, nav.is_some(), Command::Reload),
            ] {
                if ui
                    .button(name)
                    .small()
                    .ghost()
                    .icon(symbol)
                    .icon_only()
                    .tooltip(name)
                    .disabled(!allowed)
                    .clicked()
                {
                    commands.push(op);
                    self.edited = false;
                }
            }
            let input = ui
                .text_input(&mut self.address)
                .placeholder("输入网址或 localhost:端口")
                .w_fill()
                .response();
            if input.changed() {
                self.edited = true;
            }
            if ui.shortcut_pressed(Shortcut::command('l')) {
                ui.focus(&input);
            }
            if input.submitted() || icon(ui, "打开网址", I::ArrowRight) {
                match engine::address(&self.address) {
                    Ok(url) => commands.push(Command::Navigate(url)),
                    Err(_) => self.problem = "请输入 HTTP 或 HTTPS 地址，不要附带登录凭据。".into(),
                }
            }
            if let Some(f) = nav
                && icon(ui, "复制网址", I::Copy)
            {
                ui.copy_text(&f.address);
            }
            if nav.is_some() && icon(ui, "在页面中查找", I::Search) {
                self.find_open = !self.find_open;
                if self.find_open {
                    commands.push(Command::Find(self.find_query.clone()));
                } else {
                    self.find_query.clear();
                    commands.push(Command::Find(String::new()));
                }
            }
        });
        if self.frame.is_some() && self.find_open {
            ui.row().w_fill().items_center().gap(5).children(|ui| {
                let input = ui
                    .text_input(&mut self.find_query)
                    .placeholder("查找页面文字")
                    .autofocus()
                    .w_fill()
                    .response();
                if input.changed() {
                    commands.push(Command::Find(self.find_query.clone()));
                }
                if input.submitted() {
                    commands.push(Command::FindNext(if ui.input().shift { -1 } else { 1 }));
                }
                let (count, index) = self
                    .frame
                    .as_ref()
                    .map_or((0, 0), |f| (f.find_count, f.find_index));
                let can_step = count > 0 || !self.find_query.trim().is_empty();
                ui.text(if count == 0 {
                    "无匹配项".to_owned()
                } else {
                    format!("{} / {}", index + 1, count)
                })
                .text_sm()
                .muted();
                if ui
                    .button("上一个匹配项")
                    .small()
                    .ghost()
                    .icon(I::ChevronUp)
                    .icon_only()
                    .tooltip("上一个匹配项（Shift+Enter）")
                    .disabled(!can_step)
                    .clicked()
                {
                    commands.push(Command::FindNext(-1));
                }
                if ui
                    .button("下一个匹配项")
                    .small()
                    .ghost()
                    .icon(I::ChevronDown)
                    .icon_only()
                    .tooltip("下一个匹配项（Enter）")
                    .disabled(!can_step)
                    .clicked()
                {
                    commands.push(Command::FindNext(1));
                }
                if icon(ui, "关闭页面查找", I::Close) {
                    self.find_open = false;
                    self.find_query.clear();
                    commands.push(Command::Find(String::new()));
                }
            });
        }
        if !self.problem.is_empty() {
            let danger = ui.theme().danger;
            ui.row().gap(6).items_center().w_fill().children(|ui| {
                ui.text(&self.problem)
                    .text_sm()
                    .text_color(danger)
                    .w_fill()
                    .line_clamp(2);
                if icon(ui, "关闭错误提示", I::Close) {
                    self.problem.clear();
                }
            });
        }
        self.viewport(ui, size, &mut commands);
        self.last_size = size;
        if !commands.is_empty() {
            self.last_action = Some(Instant::now());
        }
        if self.frame.is_some() && self.worker.is_some() && commands.is_empty() && self.pending == 0
        {
            let wait = self
                .next
                .map(|when| when.saturating_duration_since(Instant::now()))
                .unwrap_or_default();
            if !self.paused && !idle {
                if wait.is_zero() {
                    commands.push(Command::Refresh);
                } else {
                    ui.request_repaint_after(wait);
                }
            }
        }
        for op in commands {
            self.send(ui, op, size);
        }
        event
    }
}

impl Desktop {
    pub(crate) fn clear_browser_data(&mut self) {
        self.browser.clear_data();
        if self.page == Page::Browser {
            self.open(Page::Thread);
        }
    }

    pub(crate) fn set_browser_engine(&mut self, engine: BrowserEngine) {
        self.browser.set_engine(engine);
        let experience = self.experience();
        if let Some(saver) = &mut self.changes {
            saver.update(Preferences {
                experience: experience::Experience {
                    browser_engine: engine,
                    ..experience
                },
                ..saver.last.clone()
            });
        }
    }

    pub(crate) fn open_browser(&mut self) {
        self.browser.side = !self.experience().full_browser
            && self.page == Page::Thread
            && self.view.active.is_some()
            && !self.split_active;
        if self.browser.side {
            self.panel.activate_chat();
        } else {
            self.open(Page::Browser);
        }
    }

    pub(crate) fn show_browser(&mut self, ui: &mut Ui<'_>) {
        self.show_browser_mode(ui, false);
    }

    pub(crate) fn show_dock_browser(&mut self, ui: &mut Ui<'_>) {
        self.show_browser_mode(ui, true);
    }

    fn show_browser_mode(&mut self, ui: &mut Ui<'_>, in_dock: bool) {
        let can_attach =
            self.view.role.can_run() && self.view.active.as_ref().is_none_or(|s| !s.archived);
        let side = in_dock || self.page == Page::Thread;
        self.browser.side = side;
        let mut output = None;
        ui.column()
            .fill()
            .p(if side { 4 } else { 14 })
            .gap(7)
            .children(|ui| {
                output = self.browser.show(ui, can_attach, self.experience());
            });
        match output {
            Some(Event::Close) => self.clear_browser_data(),
            Some(Event::Expand) => {
                self.browser.side = false;
                self.open(Page::Browser);
            }
            Some(Event::Attach(jpeg)) => {
                let session = self
                    .view
                    .active
                    .as_ref()
                    .map_or_else(|| composer::NEW_SESSION.to_owned(), |s| s.id.clone());
                self.dispatch(Action::Collect(session, composer::Source::Screenshot(jpeg)));
                if !side {
                    self.open(Page::Thread);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_data_resets_browser_session_and_confirmation() {
        let mut browser = Browser {
            side: true,
            address: "https://example.org".into(),
            edited: true,
            pending: 2,
            paused: true,
            find_open: true,
            problem: "failed".into(),
            confirm_clear: true,
            ..Default::default()
        };
        browser.clear_data();
        assert!(!browser.side);
        assert!(browser.address.is_empty());
        assert!(!browser.edited);
        assert_eq!(browser.pending, 0);
        assert!(!browser.paused);
        assert!(!browser.find_open);
        assert!(browser.problem.is_empty());
        assert!(!browser.confirm_clear);
        assert!(browser.worker.is_none());
        assert!(browser.frame.is_none());
    }

    fn settings_browser_app() -> (Desktop, mpsc::Receiver<crate::background::Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, rx) = mpsc::channel(12);
        app.actions = actions;
        let (_updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "0.2.1".into();
        app.page = Page::Settings;
        app.settings_tab = "browser".into();
        app.changes = Some(Saver::detached(Preferences::default()));
        (app, rx)
    }

    fn click_settings_button(window: &mut cpui_test::Harness<Desktop>, name: &str) {
        use cpui_test::Role;
        let button = window.get(Role::Button, name);
        let rect = button.rect();
        if rect.w <= 0. || rect.h <= 0. {
            // A clipped button is still in the accessibility tree.
            let panel = (800., 420.);
            window.scroll_at(panel, 0., button.center().1 - panel.1);
            window.settle();
        }
        window.click(Role::Button, name);
    }

    #[test]
    fn external_mode_switch_persists_and_opens_takeover_over_settings() {
        use cpui_test::{Harness, Role, Setup};
        let (app, _rx) = settings_browser_app();
        let mut window = Harness::with(Setup::new().size(1240, 900), app);
        window.settle();
        assert_eq!(
            window.app.experience().browser_engine,
            BrowserEngine::Isolated
        );
        window.click(Role::Switch, "与日常浏览器隔离");
        window.settle();
        assert_eq!(window.app.browser.engine, BrowserEngine::External);
        assert_eq!(
            window.app.experience().browser_engine,
            BrowserEngine::External
        );
        let saved = toml::to_string(&window.app.changes.as_ref().unwrap().last).unwrap();
        let prefs: Preferences = toml::from_str(&saved).unwrap();
        assert_eq!(prefs.experience.browser_engine, BrowserEngine::External);
        assert!(window.find(Role::Label, "桌面浏览器连接").is_some());
        assert!(window.find(Role::Label, "仅接管你选择的标签").is_some());
        assert!(window.find(Role::Button, "选择标签…").is_some());
        // Importing into the external browser is never allowed.
        assert!(window.get(Role::Button, "带来登录…").node.is_disabled());
        click_settings_button(&mut window, "带来登录…");
        window.frame();
        assert!(window.find(Role::Dialog, "从其他浏览器带来登录").is_none());

        click_settings_button(&mut window, "选择标签…");
        window.frame();
        window.frame();
        assert!(window.find(Role::Dialog, "接管外部标签").is_some());
        // Opening auto-starts a scan; while running, the action is the busy button.
        assert!(
            window.find(Role::Button, "扫描标签").is_some()
                || window.find(Role::Button, "正在连接…").is_some()
        );
        assert!(window.find(Role::Button, "取消").is_some());
        // Settings modal is still open underneath the takeover dialog.
        assert_eq!(window.app.page, Page::Settings);
        window.click(Role::Button, "取消");
        window.frame();
        assert!(window.find(Role::Dialog, "接管外部标签").is_none());

        window.click(Role::Switch, "与日常浏览器隔离");
        window.settle();
        assert_eq!(window.app.browser.engine, BrowserEngine::Isolated);
    }

    #[test]
    fn signin_dialog_opens_locally_and_closes_cleanly() {
        use cpui_test::{Harness, Role, Setup};
        let (app, mut rx) = settings_browser_app();
        let mut window = Harness::with(Setup::new().size(1240, 900), app);
        window.settle();
        click_settings_button(&mut window, "带来登录…");
        window.frame();
        window.frame();
        assert!(window.find(Role::Dialog, "从其他浏览器带来登录").is_some());
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(25));
            window.frame();
        }
        assert!(window.find(Role::Button, "取消").is_some());
        window.click(Role::Button, "取消");
        window.frame();
        assert!(window.find(Role::Dialog, "从其他浏览器带来登录").is_none());
        assert_eq!(window.app.page, Page::Settings);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cookie_reply_updates_and_prunes_brought_sites_without_disk_state() {
        use tokio::sync::mpsc as tokio_mpsc;
        let (tx_req, _rx_req) = tokio_mpsc::channel(4);
        let (tx_out, rx_out) = tokio_mpsc::channel(4);
        let mut browser = Browser {
            worker_source: Some("isolated".into()),
            worker: Some(Worker {
                sender: tx_req,
                receiver: rx_out,
            }),
            cookie_writes_pending: 1,
            pending: 2,
            ..Default::default()
        };
        // A passive background check reply in the stream must not consume the import state.
        tx_out
            .try_send(Ok(Reply::Cookies {
                kind: CookieOpKind::Check,
                label: String::new(),
                detail: String::new(),
                written: 0,
                failed: 0,
                sites: Vec::new(),
                error: None,
            }))
            .unwrap();
        tx_out
            .try_send(Ok(Reply::Cookies {
                kind: CookieOpKind::Import,
                label: "Firefox".into(),
                detail: "default".into(),
                written: 2,
                failed: 0,
                sites: vec!["example.org".into()],
                error: None,
            }))
            .unwrap();
        browser.receive(375);
        assert_eq!(browser.brought.len(), 1);
        assert_eq!(browser.brought[0].site, "example.org");
        assert_eq!(browser.brought[0].browser, "Firefox");
        assert_eq!(browser.cookie_writes_pending, 0);
        assert_eq!(browser.pending, 0);

        browser.cookie_writes_pending = 1;
        tx_out
            .try_send(Ok(Reply::Cookies {
                kind: CookieOpKind::Remove,
                label: "example.org".into(),
                detail: String::new(),
                written: 0,
                failed: 0,
                sites: Vec::new(),
                error: None,
            }))
            .unwrap();
        browser.receive(375);
        assert!(browser.brought.is_empty());
        assert_eq!(browser.cookie_writes_pending, 0);
        assert!(browser.cookie_message.contains("退出 example.org"));
    }

    struct TestChild(std::process::Child);
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn start_test_http() -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).ok();
                        let mut buf = [0u8; 2048];
                        let n = socket.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                        let body = if path.starts_with("/b") {
                            "<!doctype html><title>Private Beta</title><body>private</body>"
                        } else {
                            "<!doctype html><title>External Alpha</title><body style='background:#eef'>alpha</body>"
                        };
                        let _ = write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        });
        (origin, stop)
    }

    #[test]
    #[ignore = "requires local Chrome under a normal user account"]
    fn settings_takeover_external_tabs_end_to_end() {
        use cpui_test::{Harness, Role, Setup};
        let profile = tempfile::Builder::new()
            .prefix("aster-ui-ext-")
            .tempdir()
            .unwrap();
        let mut cmd = std::process::Command::new("google-chrome");
        cmd.env_clear();
        for var in ["PATH", "LANG", "TZ"] {
            if let Some(v) = std::env::var_os(var) {
                cmd.env(var, v);
            }
        }
        cmd.env("HOME", profile.path())
            .env("TMPDIR", profile.path())
            .arg(format!(
                "--user-data-dir={}",
                profile.path().join("profile").display()
            ))
            .args([
                "--remote-debugging-address=127.0.0.1",
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-extensions",
                "--password-store=basic",
                "--headless=new",
            ])
            .arg("about:blank")
            .current_dir(profile.path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = cmd.spawn().unwrap();
        let mut chrome = TestChild(child);
        let locator = profile.path().join("profile").join("DevToolsActivePort");
        let mut ws_url = None;
        for _ in 0..200 {
            if let Ok(raw) = std::fs::read_to_string(&locator)
                && let Some(ws) = transport::parse_active_port(&raw)
            {
                ws_url = Some(ws);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let ws_url = ws_url.expect("Chrome DevToolsActivePort");
        let port = url::Url::parse(&ws_url).unwrap().port().unwrap();

        let (origin, stop) = start_test_http();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut observer = transport::Connection::open_external(&ws_url).await.unwrap();
            for suffix in ["a", "b"] {
                observer
                    .call(
                        None,
                        "Target.createTarget",
                        serde_json::json!({"url": format!("{origin}/{suffix}")}),
                    )
                    .await
                    .unwrap();
            }
            observer.close().await;
        });
        std::thread::sleep(Duration::from_millis(400));

        let (mut app, _rx) = settings_browser_app();
        app.browser.debugger = format!("127.0.0.1:{port}");
        let mut window = Harness::with(Setup::new().size(1240, 900), app);
        window.settle();
        window.click(Role::Switch, "与日常浏览器隔离");
        window.settle();
        window.click(Role::Button, "选择标签…");
        window.frame();
        window.frame();
        assert!(window.find(Role::Dialog, "接管外部标签").is_some());

        for _ in 0..200 {
            window.frame();
            std::thread::sleep(Duration::from_millis(50));
            if !window.app.browser.takeover.scanning && !window.app.browser.takeover.tabs.is_empty()
            {
                break;
            }
        }
        window.frame();
        let scanned_titles: Vec<String> = window
            .app
            .browser
            .takeover
            .tabs
            .iter()
            .map(|t| t.title.clone())
            .collect();
        assert!(
            scanned_titles.iter().any(|t| t == "External Alpha"),
            "expected External Alpha in scan, got {scanned_titles:?} error={}",
            window.app.browser.takeover.error
        );
        assert!(
            window.app.browser.takeover.checked.is_empty(),
            "external tabs must not be preselected"
        );

        window.click(Role::CheckBox, "External Alpha");
        window.frame();
        assert_eq!(window.app.browser.takeover.checked.len(), 1);
        window.click(Role::Button, "接管所选标签 (1)");
        window.frame();
        assert_eq!(window.app.page, Page::Browser);

        for _ in 0..200 {
            window.frame();
            std::thread::sleep(Duration::from_millis(60));
            if window
                .app
                .browser
                .frame
                .as_ref()
                .is_some_and(|f| !f.tabs.is_empty())
            {
                break;
            }
        }
        let frame = window
            .app
            .browser
            .frame
            .as_ref()
            .expect("external frame rendered");
        assert!(window.app.browser.external_connected());
        assert_eq!(
            frame.tabs.len(),
            1,
            "only selected external tab listed: {:?}",
            frame.tabs
        );
        assert_eq!(frame.tabs[0].1, "External Alpha");
        assert!(frame.address.ends_with("/a"));

        window.click(Role::Button, "断开外部浏览器连接");
        for _ in 0..5 {
            window.frame();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(window.app.browser.worker.is_none());
        assert!(
            chrome.0.try_wait().unwrap().is_none(),
            "external Chrome must stay running"
        );

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(chrome);
    }

    #[test]
    #[ignore = "requires local Chrome under a normal user account"]
    fn settings_bring_firefox_login_end_to_end() {
        use cpui_test::{Harness, Role, Setup};
        let home = std::path::PathBuf::from(
            std::env::var_os("HOME").expect("HOME provided by test runner"),
        );
        let ff_root = home.join(".mozilla/firefox");
        let ff_profile = ff_root.join("Profiles/test.default");
        std::fs::create_dir_all(&ff_profile).unwrap();
        std::fs::write(
            ff_root.join("profiles.ini"),
            "[Profile0]\nName=Work FF\nIsRelative=1\nPath=Profiles/test.default\nDefault=1\n",
        )
        .unwrap();
        {
            let conn = rusqlite::Connection::open(ff_profile.join("cookies.sqlite")).unwrap();
            conn.execute_batch(
                "CREATE TABLE moz_cookies (
                     host TEXT, name TEXT, value TEXT, path TEXT, expiry INTEGER,
                     isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER,
                     lastAccessed INTEGER, originAttributes TEXT
                 );",
            )
            .unwrap();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            let future = (now as i64 + 3600) * 1_000_000;
            let now_us = (now * 1_000_000.0) as i64;
            for (host, val) in [
                (".example.org", "firefox-imported-secret-42"),
                (".google.com", "google-must-not-import"),
            ] {
                conn.execute(
                    "INSERT INTO moz_cookies VALUES (?1, 'sid', ?2, '/', ?3, 0, 1, 1, ?4, '')",
                    rusqlite::params![host, val, future, now_us],
                )
                .unwrap();
            }
        }

        let (app, _rx) = settings_browser_app();
        let mut window = Harness::with(Setup::new().size(1240, 900), app);
        window.settle();
        click_settings_button(&mut window, "带来登录…");
        window.frame();

        for _ in 0..100 {
            window.frame();
            std::thread::sleep(Duration::from_millis(40));
            let s = &window.app.browser.signin;
            if !s.loading_sources && !s.sites_loading && !s.sites.is_empty() {
                break;
            }
        }
        window.frame();
        assert_eq!(
            window
                .app
                .browser
                .signin
                .checked
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["example.org".to_owned()],
            "only recent non-Google site is default-picked"
        );
        window.click(Role::Button, "带来所选登录 (1)");
        window.frame();

        for _ in 0..300 {
            window.frame();
            std::thread::sleep(Duration::from_millis(50));
            if window
                .app
                .browser
                .brought
                .iter()
                .any(|b| b.site == "example.org")
            {
                break;
            }
        }
        assert_eq!(
            window.app.browser.brought.len(),
            1,
            "brought sites: {:?}",
            window.app.browser.brought
        );
        assert_eq!(window.app.browser.brought[0].site, "example.org");
        assert!(
            window
                .app
                .browser
                .cookie_message
                .contains("已带来 1 个网站")
        );

        click_settings_button(&mut window, "移除 example.org 的登录状态");
        for _ in 0..200 {
            window.frame();
            std::thread::sleep(Duration::from_millis(40));
            if window.app.browser.brought.is_empty() {
                break;
            }
        }
        assert!(window.app.browser.brought.is_empty());
    }
}
