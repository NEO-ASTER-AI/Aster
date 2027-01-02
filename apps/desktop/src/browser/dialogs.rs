//! Dialogs for external tab takeover and bringing sign-in cookies, plus the
//! once-per-frame pump that moves background results into browser worker jobs.
use super::*;
use experience::BrowserEngine;
use signin::{SignInSite, SiteGroup, SourceInfo, list_sites, list_sources, read_cookies};
use std::collections::BTreeSet;
use std::sync::mpsc as std_mpsc;

const TAKEOVER_KEY: &str = "browser-takeover";
const SIGNIN_KEY: &str = "bring-sign-ins";

#[derive(Default)]
pub(super) struct TakeoverState {
    pub endpoint: String,
    pub restart: bool,
    pub opened: bool,
    pub scanning: bool,
    pub scan_rx: Option<std_mpsc::Receiver<Result<external::ExternalListing, String>>>,
    pub ws_url: String,
    pub label: String,
    pub tabs: Vec<external::ExternalTab>,
    pub checked: BTreeSet<String>,
    pub attached: BTreeSet<String>,
    pub query: String,
    pub error: String,
    pub discovered: Vec<(String, String)>,
}

#[derive(Default)]
pub(super) struct SignInState {
    pub restart_sources: bool,
    pub opened: bool,
    pub loading_sources: bool,
    pub sources_rx: Option<std_mpsc::Receiver<Vec<SourceInfo>>>,
    pub sources: Vec<SourceInfo>,
    pub source_id: String,
    pub profile_id: String,
    pub sites: Vec<SignInSite>,
    pub sites_loading: bool,
    pub sites_rx: Option<std_mpsc::Receiver<Result<Vec<SignInSite>, String>>>,
    pub checked: BTreeSet<String>,
    pub reading: bool,
    pub read_rx: Option<std_mpsc::Receiver<Result<Vec<signin::BroughtCookie>, String>>>,
    pub read_meta: Option<(String, String, String)>,
    pub error: String,
}

fn spawn_job<T: Send + 'static>(
    waker: cpui::Waker,
    job: impl FnOnce() -> T + Send + 'static,
) -> std_mpsc::Receiver<T> {
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let value = job();
        let _ = tx.send(value);
        waker.wake();
    });
    rx
}

fn tokio_rt() -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

impl Browser {
    fn start_takeover_scan(&mut self, waker: cpui::Waker, endpoint: String) {
        self.takeover.scan_rx = Some(spawn_job(waker, move || {
            let rt = tokio_rt().map_err(|e| e.to_string())?;
            rt.block_on(external::list_tabs(&endpoint))
                .map_err(|e| format!("{e:#}"))
        }));
        self.takeover.scanning = true;
        self.takeover.error.clear();
    }

    fn start_signin_sources(&mut self, waker: cpui::Waker) {
        self.signin.sources_rx = Some(spawn_job(waker, list_sources));
        self.signin.loading_sources = true;
        self.signin.error.clear();
    }

    fn start_signin_sites(&mut self, waker: cpui::Waker) {
        let browser = self.signin.source_id.clone();
        let profile = self.signin.profile_id.clone();
        if browser.is_empty() || profile.is_empty() {
            self.signin.sites.clear();
            self.signin.checked.clear();
            return;
        }
        self.signin.sites_rx = Some(spawn_job(waker, move || {
            list_sites(&browser, &profile).map_err(|e| format!("{e:#}"))
        }));
        self.signin.sites_loading = true;
        self.signin.sites.clear();
        self.signin.checked.clear();
        self.signin.error.clear();
    }

    fn sync_signin_selection(&mut self, waker: cpui::Waker) {
        let current_valid = self
            .signin
            .sources
            .iter()
            .find(|s| s.id == self.signin.source_id && s.unavailable.is_none())
            .is_some_and(|s| s.profiles.iter().any(|p| p.id == self.signin.profile_id));
        if current_valid {
            return;
        }
        for source in self
            .signin
            .sources
            .iter()
            .filter(|s| s.unavailable.is_none())
        {
            if let Some(profile) = source.profiles.first() {
                self.signin.source_id = source.id.clone();
                self.signin.profile_id = profile.id.clone();
                self.start_signin_sites(waker);
                return;
            }
        }
        self.signin.source_id.clear();
        self.signin.profile_id.clear();
        self.signin.sites.clear();
        self.signin.checked.clear();
    }

    fn poll_dialog_jobs(&mut self, ui: &mut Ui<'_>) {
        let waker = ui.waker();
        if let Some(rx) = &self.takeover.scan_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.takeover.scanning = false;
                    self.takeover.scan_rx = None;
                    match result {
                        Ok(listing) => {
                            self.takeover.ws_url = listing.ws_url;
                            self.takeover.label = listing.label;
                            self.takeover.tabs = listing.tabs;
                            let available: BTreeSet<&str> =
                                self.takeover.tabs.iter().map(|t| t.id.as_str()).collect();
                            self.takeover
                                .checked
                                .retain(|id| available.contains(id.as_str()));
                            self.takeover.error.clear();
                        }
                        Err(error) => {
                            self.takeover.ws_url.clear();
                            self.takeover.label.clear();
                            self.takeover.tabs.clear();
                            self.takeover.checked.clear();
                            self.takeover.error = error;
                        }
                    }
                }
                Err(std_mpsc::TryRecvError::Disconnected) => {
                    self.takeover.scanning = false;
                    self.takeover.scan_rx = None;
                    self.takeover.error = "标签扫描线程意外结束。".into();
                }
                Err(std_mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.signin.sources_rx {
            match rx.try_recv() {
                Ok(sources) => {
                    self.signin.loading_sources = false;
                    self.signin.sources_rx = None;
                    self.signin.sources = sources;
                    self.sync_signin_selection(waker.clone());
                }
                Err(std_mpsc::TryRecvError::Disconnected) => {
                    self.signin.loading_sources = false;
                    self.signin.sources_rx = None;
                    self.signin.error = "浏览器来源扫描意外中断。".into();
                }
                Err(std_mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.signin.sites_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.signin.sites_loading = false;
                    self.signin.sites_rx = None;
                    match result {
                        Ok(sites) => {
                            self.signin.checked =
                                signin::default_picks(&sites).into_iter().collect();
                            self.signin.sites = sites;
                            self.signin.error.clear();
                        }
                        Err(error) => {
                            self.signin.sites.clear();
                            self.signin.checked.clear();
                            self.signin.error = error;
                        }
                    }
                }
                Err(std_mpsc::TryRecvError::Disconnected) => {
                    self.signin.sites_loading = false;
                    self.signin.sites_rx = None;
                    self.signin.error = "站点列表读取意外中断。".into();
                }
                Err(std_mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.signin.read_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.signin.reading = false;
                    self.signin.read_rx = None;
                    match result {
                        Ok(cookies) if cookies.is_empty() => {
                            self.signin.error =
                                "所选网站没有可导入的有效 Cookie（密码和 passkey 不会被导入）。"
                                    .into();
                        }
                        Ok(cookies) => {
                            if let Some((_, browser_name, profile_name)) =
                                self.signin.read_meta.take()
                            {
                                self.pending_cookies = Some((cookies, browser_name, profile_name));
                            }
                            ui.close_dialog(SIGNIN_KEY);
                        }
                        Err(error) => {
                            self.signin.error = error;
                        }
                    }
                }
                Err(std_mpsc::TryRecvError::Disconnected) => {
                    self.signin.reading = false;
                    self.signin.read_rx = None;
                    self.signin.error = "Cookie 读取意外中断。".into();
                }
                Err(std_mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn deliver_pending_cookies(&mut self, ui: &mut Ui<'_>) {
        let Some((cookies, browser, profile)) = self.pending_cookies.take() else {
            return;
        };
        if self.engine != BrowserEngine::Isolated {
            self.cookie_message =
                "外部标签模式使用日常浏览器自身的登录状态；请切换到独立浏览器后再导入。".into();
            return;
        }
        if self.try_send_command(
            ui,
            Command::ImportCookies {
                browser,
                profile,
                cookies,
            },
        ) {
            self.cookie_writes_pending += 1;
            self.cookie_message = "正在把 Cookie 写入会话浏览器…".into();
        } else {
            self.cookie_message = "无法写入会话浏览器，请稍后重试。".into();
        }
    }

    fn check_held_sites(&mut self, ui: &mut Ui<'_>) {
        if self.brought.is_empty()
            || self.cookie_writes_pending > 0
            || self.signin.reading
            || self.pending_cookies.is_some()
            || self.worker.is_none()
            || self.worker_source.as_deref() != Some("isolated")
        {
            return;
        }
        if self
            .last_held_check
            .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        self.last_held_check = Some(Instant::now());
        self.try_send_command(ui, Command::HeldSites);
    }

    pub(crate) fn pump(&mut self, ui: &mut Ui<'_>, options: experience::Experience) {
        if !self.engine_loaded {
            self.engine = options.browser_engine;
            self.engine_loaded = true;
        }
        self.poll_dialog_jobs(ui);
        self.receive(options.refresh_ms());
        self.deliver_pending_cookies(ui);
        self.check_held_sites(ui);
    }

    fn begin_takeover_scan(&mut self, waker: cpui::Waker, endpoint: String) {
        self.takeover.endpoint = endpoint.clone();
        self.takeover.checked.clear();
        self.takeover.attached = self
            .frame
            .as_ref()
            .map(|f| f.tabs.iter().map(|(id, _)| id.clone()).collect())
            .unwrap_or_default();
        self.takeover
            .checked
            .extend(self.takeover.attached.iter().cloned());
        self.start_takeover_scan(waker, endpoint);
    }

    fn begin_signin_read(&mut self, waker: cpui::Waker) {
        let Some(source) = self
            .signin
            .sources
            .iter()
            .find(|s| s.id == self.signin.source_id && s.unavailable.is_none())
        else {
            self.signin.error = "请先选择可用的浏览器来源。".into();
            return;
        };
        let Some(profile) = source
            .profiles
            .iter()
            .find(|p| p.id == self.signin.profile_id)
        else {
            self.signin.error = "请先选择浏览器配置。".into();
            return;
        };
        let browser_id = source.id.clone();
        let browser_name = source.name.clone();
        let profile_id = profile.id.clone();
        let profile_name = profile.name.clone();
        let sites: Vec<String> = self.signin.checked.iter().cloned().collect();
        if sites.is_empty() {
            return;
        }
        self.signin.reading = true;
        self.signin.error.clear();
        self.signin.read_meta = Some((browser_id.clone(), browser_name, profile_name));
        self.signin.read_rx = Some(spawn_job(waker, move || {
            read_cookies(&browser_id, &profile_id, &sites).map_err(|e| format!("{e:#}"))
        }));
    }
}

fn start_takeover_button(ui: &mut Ui<'_>, label: &str, scanning: bool) -> bool {
    let button = if scanning {
        ui.button("正在连接…").small().outline().disabled(true)
    } else {
        ui.button(label).small().outline()
    };
    button.clicked()
}

impl Desktop {
    pub(crate) fn browser_overlays(&mut self, ui: &mut Ui<'_>) {
        let takeover_open = ui.is_dialog_open(TAKEOVER_KEY);
        if takeover_open && (!self.browser.takeover.opened || self.browser.takeover.restart) {
            self.browser.takeover.opened = true;
            self.browser.takeover.restart = false;
            self.browser.takeover.discovered = external::discover()
                .into_iter()
                .map(|d| {
                    let port = url::Url::parse(&d.ws_url)
                        .ok()
                        .and_then(|u| u.port())
                        .map(|p| p.to_string())
                        .unwrap_or_default();
                    (format!("{} · {port}", d.label), d.ws_url)
                })
                .collect();
            let endpoint = self.browser.takeover.endpoint.clone();
            self.browser.begin_takeover_scan(ui.waker(), endpoint);
        }
        if !takeover_open {
            self.browser.takeover.opened = false;
        }

        let signin_open = ui.is_dialog_open(SIGNIN_KEY);
        if signin_open
            && (!self.browser.signin.opened || self.browser.signin.restart_sources)
            && !self.browser.signin.reading
        {
            self.browser.signin.opened = true;
            self.browser.signin.restart_sources = false;
            self.browser.start_signin_sources(ui.waker());
        }
        if !signin_open {
            self.browser.signin.opened = false;
        }

        self.takeover_dialog(ui);
        self.signin_dialog(ui);
    }

    fn takeover_dialog(&mut self, ui: &mut Ui<'_>) {
        if !ui.is_dialog_open(TAKEOVER_KEY) {
            return;
        }
        let mut close = false;
        let mut confirm = false;
        let mut scan_endpoint: Option<String> = None;
        ui.dialog(TAKEOVER_KEY)
            .title("接管外部标签")
            .children(|ui| {
                ui.text("只接管你勾选的外部标签页。未选中的日常标签不会被列出给会话，释放或断开连接也不会关闭原网页。")
                    .text_sm()
                    .muted()
                    .w_fill();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let input = ui
                        .text_input(&mut self.browser.takeover.endpoint)
                        .placeholder("自动检测，或 127.0.0.1:9222 / ws://…")
                        .w_fill()
                        .response();
                    if input.submitted() {
                        scan_endpoint = Some(self.browser.takeover.endpoint.clone());
                    }
                    if start_takeover_button(ui, "扫描标签", self.browser.takeover.scanning)
                        && !self.browser.takeover.scanning
                    {
                        scan_endpoint = Some(self.browser.takeover.endpoint.clone());
                    }
                });
                if !self.browser.takeover.discovered.is_empty() {
                    ui.row().w_fill().gap(5).items_center().children(|ui| {
                        ui.text("检测到：").text_sm().muted();
                        let mut picked = None;
                        for (label, ws) in self.browser.takeover.discovered.iter().take(4) {
                            if ui.button(label).small().ghost().clicked() {
                                picked = Some(ws.clone());
                            }
                        }
                        if let Some(ws) = picked {
                            scan_endpoint = Some(ws);
                        }
                    });
                }
                if self.browser.takeover.scanning {
                    ui.text("正在连接桌面浏览器…若 Chrome 弹出“允许远程调试”提示，请点击允许。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                if !self.browser.takeover.error.is_empty() {
                    let danger = ui.theme().danger;
                    ui.text(&self.browser.takeover.error)
                        .text_sm()
                        .text_color(danger)
                        .w_fill()
                        .line_height(18.);
                }
                if !self.browser.takeover.label.is_empty() {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(format!(
                            "{} · {} 个标签 · 已选 {}",
                            self.browser.takeover.label,
                            self.browser.takeover.tabs.len(),
                            self.browser.takeover.checked.len()
                        ))
                        .text_sm()
                        .w_fill()
                        .line_clamp(1);
                        if ui.button("全选可见").small().ghost().clicked() {
                            let query = self.browser.takeover.query.trim().to_lowercase();
                            for tab in &self.browser.takeover.tabs {
                                if query.is_empty()
                                    || tab.title.to_lowercase().contains(&query)
                                    || tab.host.to_lowercase().contains(&query)
                                {
                                    self.browser.takeover.checked.insert(tab.id.clone());
                                }
                            }
                        }
                        if ui.button("清空").small().ghost().clicked() {
                            self.browser.takeover.checked.clear();
                        }
                    });
                    if self.browser.takeover.tabs.len() > 6 {
                        ui.text_input(&mut self.browser.takeover.query)
                            .placeholder("按标题或域名筛选")
                            .w_fill()
                            .response();
                    }
                    let query = self.browser.takeover.query.trim().to_lowercase();
                    let visible: Vec<usize> = self
                        .browser
                        .takeover
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            query.is_empty()
                                || t.title.to_lowercase().contains(&query)
                                || t.host.to_lowercase().contains(&query)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    ui.scroll().w_fill().max_h(280.).gap(3).children(|ui| {
                        if visible.is_empty() {
                            ui.text(if self.browser.takeover.tabs.is_empty() {
                                "该浏览器当前没有可接管的网页标签。"
                            } else {
                                "没有匹配的标签。"
                            })
                            .text_sm()
                            .muted();
                        }
                        for index in visible {
                            let id = self.browser.takeover.tabs[index].id.clone();
                            let title = self.browser.takeover.tabs[index].title.clone();
                            let host = self.browser.takeover.tabs[index].host.clone();
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                let mut checked = self.browser.takeover.checked.contains(&id);
                                if ui
                                    .checkbox(&mut checked, "")
                                    .aria_label(title.clone())
                                    .changed()
                                {
                                    if checked {
                                        self.browser.takeover.checked.insert(id.clone());
                                    } else {
                                        self.browser.takeover.checked.remove(&id);
                                    }
                                }
                                ui.column().w_fill().gap(1).children(|ui| {
                                    ui.text(title).text_sm().font_medium().w_fill().line_clamp(1);
                                    ui.text(host).text_sm().muted().line_clamp(1);
                                });
                            });
                        }
                    });
                }
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        close = true;
                    }
                    ui.spacer();
                    let can_confirm = !self.browser.takeover.checked.is_empty()
                        && !self.browser.takeover.scanning;
                    if ui
                        .button(format!("接管所选标签 ({})", self.browser.takeover.checked.len()))
                        .primary()
                        .disabled(!can_confirm)
                        .clicked()
                        && can_confirm
                    {
                        confirm = true;
                    }
                });
            });
        if let Some(endpoint) = scan_endpoint {
            self.browser.begin_takeover_scan(ui.waker(), endpoint);
        }
        if ui.dialog_dismissed(TAKEOVER_KEY) || close {
            ui.close_dialog(TAKEOVER_KEY);
        }
        if confirm {
            let ids: Vec<String> = self
                .browser
                .takeover
                .checked
                .iter()
                .filter(|id| self.browser.takeover.tabs.iter().any(|t| &t.id == *id))
                .cloned()
                .collect();
            let endpoint = if !self.browser.takeover.ws_url.is_empty() {
                self.browser.takeover.ws_url.clone()
            } else {
                self.browser.takeover.endpoint.clone()
            };
            self.browser.external_label = self.browser.takeover.label.clone();
            ui.close_dialog(TAKEOVER_KEY);
            self.start_external_takeover(ui, endpoint, ids);
        }
    }

    fn start_external_takeover(&mut self, ui: &mut Ui<'_>, endpoint: String, ids: Vec<String>) {
        self.set_browser_engine(BrowserEngine::External);
        self.browser.debugger = endpoint.clone();
        self.browser.auto_connect_tried = true;
        self.browser
            .start_worker(ui, BrowserSource::External(endpoint));
        let command = if ids.is_empty() {
            Command::Refresh
        } else {
            Command::Takeover(ids)
        };
        let _ = self.browser.try_send_command(ui, command);
        self.open(Page::Browser);
    }

    fn signin_dialog(&mut self, ui: &mut Ui<'_>) {
        if !ui.is_dialog_open(SIGNIN_KEY) {
            return;
        }
        let mut close = false;
        let mut start_read = false;
        let mut selection_changed: Option<(String, String)> = None;
        ui.dialog(SIGNIN_KEY)
            .title("从其他浏览器带来登录")
            .children(|ui| {
                ui.text("复制你选网站的 Cookie 到独立会话浏览器。密码和 passkey 留在原处；Google 登录与浏览器绑定，无法带来。登录状态随会话浏览器关闭或清除数据而失效。")
                    .text_sm()
                    .muted()
                    .w_fill()
                    .line_height(18.);

                let mut options: Vec<(String, String)> = Vec::new();
                for source in self
                    .browser
                    .signin
                    .sources
                    .iter()
                    .filter(|s| s.unavailable.is_none())
                {
                    for profile in &source.profiles {
                        options.push((
                            format!("{}\0{}", source.id, profile.id),
                            format!("{} · {} · {} 个网站", source.name, profile.name, profile.sites),
                        ));
                    }
                }
                if self.browser.signin.loading_sources && options.is_empty() {
                    ui.text("正在扫描本机浏览器…").text_sm().muted();
                } else if options.is_empty() {
                    ui.text("未找到可读取的 Firefox 或其他浏览器登录配置。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    let mut current = format!(
                        "{}\0{}",
                        self.browser.signin.source_id, self.browser.signin.profile_id
                    );
                    let changed = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut current, &options).w_fill()
                    )
                    .changed();
                    if changed && let Some((browser, profile)) = current.split_once('\0') {
                        selection_changed = Some((browser.to_owned(), profile.to_owned()));
                    }
                    if let Some(email) = self
                        .browser
                        .signin
                        .sources
                        .iter()
                        .find(|s| s.id == self.browser.signin.source_id)
                        .and_then(|s| {
                            s.profiles
                                .iter()
                                .find(|p| p.id == self.browser.signin.profile_id)
                        })
                        .and_then(|p| p.email.as_deref())
                    {
                        ui.text(email).text_sm().muted().w_fill().line_clamp(1);
                    }
                }

                for source in &self.browser.signin.sources {
                    if let Some(reason) = source.unavailable {
                        ui.text(format!("{}：{reason}", source.name))
                            .text_sm()
                            .muted()
                            .w_fill()
                            .line_height(16.);
                    }
                }
                if self
                    .browser
                    .signin
                    .sources
                    .iter()
                    .any(|s| s.id == self.browser.signin.source_id && s.keychain)
                {
                    ui.text("读取此浏览器的 Cookie 时，macOS 会弹出钥匙串授权提示。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }

                if self.browser.signin.sites_loading {
                    ui.text("正在读取站点列表…").text_sm().muted();
                }
                if !self.browser.signin.sites.is_empty() {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(format!(
                            "选择网站（已选 {} 个）",
                            self.browser.signin.checked.len()
                        ))
                        .text_size(13.)
                        .font_medium()
                        .w_fill();
                        if ui.button("全选非 Google 站点").small().ghost().clicked() {
                            self.browser.signin.checked = signin::bringable(
                                &self
                                    .browser
                                    .signin
                                    .sites
                                    .iter()
                                    .map(|s| s.site.clone())
                                    .collect::<Vec<_>>(),
                            );
                        }
                        if ui.button("清空").small().ghost().clicked() {
                            self.browser.signin.checked.clear();
                        }
                    });
                    ui.text("默认勾选近 30 天使用的普通网站。邮箱、银行和单点登录站点请按需手动选择。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.scroll().w_fill().max_h(260.).gap(4).children(|ui| {
                        for (group, heading) in [
                            (SiteGroup::Recent, "最近使用"),
                            (SiteGroup::Other, "其他网站"),
                            (SiteGroup::Held, "邮箱 / 银行 / 单点登录"),
                        ] {
                            let group_sites: Vec<(String, Option<&'static str>)> = self
                                .browser
                                .signin
                                .sites
                                .iter()
                                .filter(|s| s.group == group)
                                .map(|s| (s.site.clone(), s.kind))
                                .collect();
                            if group_sites.is_empty() {
                                continue;
                            }
                            ui.text(heading).text_sm().font_medium().muted();
                            for (site, kind) in group_sites {
                                let mut checked = self.browser.signin.checked.contains(&site);
                                ui.row().w_fill().gap(8).items_center().children(|ui| {
                                    if ui
                                        .checkbox(&mut checked, "")
                                        .aria_label(site.clone())
                                        .changed()
                                    {
                                        if checked {
                                            self.browser.signin.checked.insert(site.clone());
                                        } else {
                                            self.browser.signin.checked.remove(&site);
                                        }
                                    }
                                    ui.text(&site).text_sm().w_fill();
                                    if let Some(kind) = kind {
                                        let label = match kind {
                                            "email" => "邮箱",
                                            "banking" => "银行",
                                            _ => "单点登录",
                                        };
                                        ui.text(label).text_sm().muted();
                                    }
                                });
                            }
                        }
                    });
                    let google: Vec<&str> = self
                        .browser
                        .signin
                        .sites
                        .iter()
                        .filter(|s| s.group == SiteGroup::Google)
                        .map(|s| s.site.as_str())
                        .collect();
                    if !google.is_empty() {
                        ui.text(format!("不可导入（Google 绑定原浏览器）：{}", google.join("、")))
                            .text_sm()
                            .muted()
                            .w_fill()
                            .line_height(16.);
                    }
                }
                if !self.browser.signin.error.is_empty() {
                    let danger = ui.theme().danger;
                    ui.text(&self.browser.signin.error)
                        .text_sm()
                        .text_color(danger)
                        .w_fill()
                        .line_height(18.);
                }
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        close = true;
                    }
                    ui.spacer();
                    let disabled = self.browser.signin.checked.is_empty()
                        || self.browser.signin.reading
                        || self.browser.signin.sites_loading;
                    let label = if self.browser.signin.reading {
                        "正在读取…".to_owned()
                    } else {
                        format!("带来所选登录 ({})", self.browser.signin.checked.len())
                    };
                    if ui.button(label).primary().disabled(disabled).clicked() && !disabled {
                        start_read = true;
                    }
                });
            });
        if let Some((browser, profile)) = selection_changed {
            self.browser.signin.source_id = browser;
            self.browser.signin.profile_id = profile;
            self.browser.start_signin_sites(ui.waker());
        }
        if start_read {
            self.browser.begin_signin_read(ui.waker());
        }
        if ui.dialog_dismissed(SIGNIN_KEY) || close {
            ui.close_dialog(SIGNIN_KEY);
        }
    }
}
