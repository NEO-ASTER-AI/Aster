mod entry;
use super::*;
use crate::design::{heading, page, panel, state};
use crate::preferences::SavedServer;
use aster_protocol::{AuditEntry, Credential, Device, Enrollment, Invitation};
use cpui::Bitmap;
use std::sync::mpsc as channel;
use url::Url;

const ROLES: [(Role, &str); 4] = [
    (Role::Viewer, "查看"),
    (Role::Operator, "操作"),
    (Role::Reviewer, "审批"),
    (Role::Maintainer, "维护（含终端）"),
];

pub fn user_error(message: &str) -> String {
    if message.contains("401 ") {
        return "凭据未获授权、待批准或已撤销。".into();
    }
    if message.contains("403 ") {
        return "当前设备没有执行此操作的权限。".into();
    }
    if message.contains("400 ") {
        return "服务器拒绝了操作，请检查输入、权限和当前状态。".into();
    }
    if message.contains("SSH") {
        return "SSH 连接失败，请检查 OpenSSH 别名、可信主机密钥、登录凭据与 Server 端口。".into();
    }
    if message.contains("error sending request") {
        return "无法连接服务器，请检查地址、网络与 TLS 证书。".into();
    }
    message.to_owned()
}

struct Ticket {
    value: Invitation,
    link: String,
    image: Bitmap,
}
enum ConnectionResult {
    Pair(String, Credential),
    Ticket(Ticket),
    Connected(String, Host),
}

struct Connection {
    host: Host,
    workspace: Option<ParkedWorkspace>,
}

struct ParkedWorkspace {
    main: ParkedPane,
    companions: Vec<ParkedPane>,
    grid: layout::Grid,
}

struct ParkedPane {
    pane: u8,
    selected: Option<String>,
    project: String,
    new_project: String,
    agent: String,
    drafts: BTreeMap<String, String>,
    side_drafts: BTreeMap<String, String>,
    composer: composer::Composer,
    editors: BTreeMap<String, workspace::Panel>,
    pending: Option<Call>,
}

#[derive(Default)]
pub struct Account {
    /// Only explicit remote launches without a token need the standalone sign-in flow.
    pub login_required: bool,
    adding_computer: bool,
    pub url: String,
    token: String,
    pairing: bool,
    records: BTreeMap<String, Connection>,
    pub saved: Vec<SavedServer>,
    editing_server: Option<(String, String)>,
    forgetting_server: Option<String>,
    endpoint: String,
    /// The user typed the invitation address, so a suggestion must not replace it.
    endpoint_touched: bool,
    role: Role,
    ticket: Option<Ticket>,
    refreshing: Option<std::time::Instant>,
    invite_id: String,
    code: String,
    name: String,
    link: String,
    fingerprint: String,
    /// The user typed the device name, so the default must not replace it.
    name_touched: bool,
    /// Addresses offered on the Add Computer form, read once per connection.
    candidates: Option<Vec<(String, String)>>,
    pub devices: Vec<Device>,
    pub audit: Vec<AuditEntry>,
    job: Option<channel::Receiver<anyhow::Result<ConnectionResult>>>,
    revoke: Option<Device>,
}

fn valid_origin(value: &str) -> anyhow::Result<()> {
    let url = Url::parse(value)?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "请输入 HTTPS 源地址"
    );
    Ok(())
}
fn ticket(value: Invitation, endpoint: String) -> anyhow::Result<Ticket> {
    let mut address = Url::parse("aster://pair")?;
    if !endpoint.trim().is_empty() {
        valid_origin(endpoint.trim())?;
        address
            .query_pairs_mut()
            .append_pair("host", endpoint.trim());
    }
    address
        .query_pairs_mut()
        .append_pair("id", &value.id)
        .append_pair("code", &value.code);
    let link = address.to_string();
    let image = background::qr(&link)?;
    Ok(Ticket { link, value, image })
}

/// A name a host or device field accepts: at most 128 bytes and free of control characters.
fn usable_name(value: &str) -> bool {
    value.len() <= 128 && !value.chars().any(char::is_control)
}

/// This machine's name for defaults: the `HOSTNAME` environment variable, else `USER`. It reads
/// the environment only and never starts a process.
fn device_name(hostname: Option<&str>, user: Option<&str>) -> String {
    [hostname, user]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn local_name() -> String {
    let hostname = std::env::var("HOSTNAME").ok();
    let user = std::env::var("USER").ok();
    device_name(hostname.as_deref(), user.as_deref())
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// The 主机名称 to suggest for `address` while the user has not named it: the host of its URL, or
/// `local` when the address has no host or points at the loopback interface. Empty when neither
/// gives a name the field accepts.
fn suggested_name(address: &str, local: &str) -> String {
    let host = Url::parse(address)
        .ok()
        .and_then(|url| url.host().map(|host| host.to_string()));
    let name = match host {
        Some(host) if !is_loopback(&host) => host,
        _ => local.to_owned(),
    };
    if usable_name(&name) {
        name
    } else {
        String::new()
    }
}

/// The current connection as the host an invitation carries, when it already is a valid HTTPS
/// origin. `None` otherwise: an address the invited devices can reach is never guessed.
fn invite_origin(current: &str) -> Option<String> {
    let origin = current.trim();
    valid_origin(origin).ok().map(|()| origin.to_owned())
}

/// What the 服务地址 field still needs, or `None` when it already names a scheme. The field is
/// never rewritten: this only tells which scheme to add.
fn address_hint(value: &str) -> Option<&'static str> {
    let value = value.trim();
    if value.is_empty() || value.contains("://") {
        return None;
    }
    Some(
        "地址缺少协议：请在前面加上 https:// 或 ssh://，例如 https://host:8787 或 ssh://别名:8787。",
    )
}

/// An OpenSSH alias an `ssh://` address accepts, as `aster-host` parses it: no wildcard or
/// negated pattern names one host.
fn usable_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 253
        && alias
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && alias
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// The `Host` aliases of an OpenSSH client configuration, in the order they appear.
fn ssh_aliases(config: &str) -> Vec<String> {
    let mut aliases: Vec<String> = Vec::new();
    for line in config.lines() {
        let mut words = line.split_whitespace();
        if !words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("host"))
        {
            continue;
        }
        for alias in words.filter(|word| usable_alias(word)) {
            if !aliases.iter().any(|known| known == alias) {
                aliases.push(alias.to_owned());
            }
        }
    }
    aliases
}

/// Addresses offered on the Add Computer form besides the saved ones: this machine's Aster Server
/// addresses and the `Host` aliases of `~/.ssh/config`. It reads one file, starts no ssh and
/// opens no connection.
fn address_candidates(local: Option<&str>, config: &str) -> Vec<(String, String)> {
    let mut candidates: Vec<(String, String)> = Vec::new();
    let mut offer = |title: String, address: String| {
        if !candidates.iter().any(|(_, known)| *known == address) {
            candidates.push((title, address));
        }
    };
    if let Some(local) = local.map(str::trim).filter(|local| !local.is_empty()) {
        offer("本机内嵌主机".into(), local.to_owned());
    }
    offer(
        format!("本机 {LOCAL_SERVER_PORT}"),
        format!("http://127.0.0.1:{LOCAL_SERVER_PORT}"),
    );
    for alias in ssh_aliases(config) {
        offer(
            format!("SSH 别名 {alias}"),
            format!("ssh://{alias}:{LOCAL_SERVER_PORT}"),
        );
    }
    candidates
}

/// The loopback port an Aster Server listens on unless its configuration says otherwise.
const LOCAL_SERVER_PORT: u16 = 8787;

/// The text of `~/.ssh/config`, or empty when it cannot be read.
fn ssh_config() -> String {
    let Some(home) = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()) else {
        return String::new();
    };
    std::fs::read_to_string(home.join(".ssh").join("config")).unwrap_or_default()
}

impl Account {
    pub fn remember(&mut self, url: &str, host: &Host) {
        self.records.insert(
            url.into(),
            Connection {
                host: host.clone(),
                workspace: None,
            },
        );
        if self.saved.iter().all(|server| server.address != url) {
            self.saved.push(SavedServer {
                address: url.into(),
                ..Default::default()
            });
        }
    }
    /// Only live, authenticated connections. Saved addresses alone are never searched.
    pub(crate) fn search_targets(&self, current: &str) -> impl Iterator<Item = (&str, &Host)> {
        self.records
            .iter()
            .filter(move |(address, _)| address.as_str() != current)
            .map(|(address, record)| (address.as_str(), &record.host))
    }

    pub(crate) fn connected_host(&self, address: &str) -> Option<&Host> {
        self.records.get(address).map(|record| &record.host)
    }

    pub fn name(&self, url: &str) -> Option<&str> {
        self.saved
            .iter()
            .find(|s| s.address == url && !s.name.is_empty())
            .map(|s| s.name.as_str())
    }
    pub fn save_position(&mut self, url: &str, session: Option<String>, project: &str) {
        if let Some(server) = self.saved.iter_mut().find(|server| server.address == url) {
            server.selected = session;
            server.project = project.into();
        }
    }
    /// Fills the 服务地址 field from a candidate the user picked, as typing the address does.
    pub(super) fn fill_address(&mut self, address: String) {
        self.url = address;
        self.token.clear();
        self.fingerprint.clear();
        if !self.invite_id.is_empty() {
            self.code.clear();
            self.invite_id.clear();
        }
    }
    pub(crate) fn leave_computer_settings(&mut self) {
        // A claimed invitation cannot be used again. Keep its credential until the
        // user connects or explicitly goes back to the list.
        if self.adding_computer && self.job.is_none() && self.fingerprint.is_empty() {
            self.choose_origin(String::new());
            self.adding_computer = false;
        }
    }
    pub(super) fn choose_origin(&mut self, address: String) {
        self.url = address;
        self.token.clear();
        self.fingerprint.clear();
        self.invite_id.clear();
        self.code.clear();
        self.link.clear();
        self.pairing = false;
    }
    pub fn invalidate(&mut self, address: &str) {
        self.records.remove(address);
    }
    pub fn invite(&mut self, ui: &Ui<'_>, value: Invitation) {
        let endpoint = self.endpoint.clone();
        self.start(ui, move || {
            Ok(ConnectionResult::Ticket(ticket(value, endpoint)?))
        });
    }
    fn start(
        &mut self,
        ui: &Ui<'_>,
        task: impl FnOnce() -> anyhow::Result<ConnectionResult> + Send + 'static,
    ) {
        let waker = ui.waker();
        let (sender, receiver) = channel::channel();
        self.job = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(task());
            waker.wake();
        });
    }
    pub fn clear_invite(&mut self) {
        self.ticket = None;
    }
    fn parse(&mut self) -> anyhow::Result<()> {
        let link = Url::parse(self.link.trim())?;
        anyhow::ensure!(
            link.scheme() == "aster" && link.host_str() == Some("pair"),
            "配对链接格式无效"
        );
        let fields: BTreeMap<_, _> = link.query_pairs().collect();
        let id = fields
            .get("id")
            .ok_or_else(|| anyhow::anyhow!("缺少邀请 ID"))?;
        Uuid::parse_str(id)?;
        let code = fields
            .get("code")
            .ok_or_else(|| anyhow::anyhow!("缺少配对码"))?;
        anyhow::ensure!(
            code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
            "配对码应为六位数字"
        );
        if let Some(endpoint) = fields.get("host") {
            valid_origin(endpoint)?;
            self.url = endpoint.to_string();
            self.token.clear();
            self.fingerprint.clear();
        }
        self.invite_id = id.to_string();
        self.code = code.to_string();
        self.link.clear();
        Ok(())
    }
}
impl Desktop {
    fn park_pane(&mut self) -> ParkedPane {
        let selected = self
            .view
            .active
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(|| self.initial.clone());
        self.park_session(selected.as_deref());
        self.composer.switch();
        ParkedPane {
            pane: self.pane,
            selected,
            project: self.project.clone(),
            new_project: self.new_project.clone(),
            agent: self.agent.clone(),
            drafts: mem::take(&mut self.drafts),
            side_drafts: mem::take(&mut self.shelf.drafts),
            composer: mem::take(&mut self.composer),
            editors: mem::take(&mut self.editors),
            pending: self
                .pending
                .take()
                .or_else(|| self.resume_submission.take()),
        }
    }

    fn restore_pane(&mut self, pane: ParkedPane) {
        self.pane = pane.pane;
        self.initial = pane.selected;
        self.project = pane.project;
        self.new_project = pane.new_project;
        self.agent = pane.agent;
        self.drafts = pane.drafts;
        self.shelf.drafts = pane.side_drafts;
        if self
            .initial
            .as_deref()
            .is_none_or(|key| key == composer::NEW_SESSION)
        {
            self.draft = self
                .drafts
                .remove(composer::NEW_SESSION)
                .unwrap_or_default();
            if !self.draft.is_empty() || self.initial.is_some() {
                self.initial = Some(composer::NEW_SESSION.to_owned());
            }
        }
        self.composer = pane.composer;
        self.editors = pane.editors;
        self.resume_submission = pane.pending;
    }

    fn park_workspace(&mut self) {
        if !self.account.records.contains_key(&self.address) {
            return;
        }
        let main = self.park_pane();
        self.account
            .save_position(&self.address, main.selected.clone(), &main.project);
        let companions = self.companions.iter_mut().map(Desktop::park_pane).collect();
        let grid = mem::take(&mut self.grid);
        if let Some(record) = self.account.records.get_mut(&self.address) {
            record.workspace = Some(ParkedWorkspace {
                main,
                companions,
                grid,
            });
        }
    }

    fn switch_host(&mut self, host: Host, url: String, resume: bool) {
        self.park_workspace();
        let mut records = mem::take(&mut self.account.records);
        let workspace = if resume {
            records
                .get_mut(&url)
                .and_then(|record| record.workspace.take())
        } else {
            None
        };
        let mut next = Desktop::new(host, url);
        next.managed_address = self.managed_address.take();
        next.local_agents = self.local_agents.take();
        next.dark = self.dark;
        next.follow_system = self.follow_system;
        next.width = self.width;
        next.fixed_sidebar = self.fixed_sidebar;
        next.zoom = self.zoom;
        next.collapsed = self.collapsed;
        next.split_width = self.split_width;
        next.changes = self.changes.take();
        next.account.saved = mem::take(&mut self.account.saved);
        if let Some(server) = next
            .account
            .saved
            .iter()
            .find(|server| server.address == next.address)
        {
            next.nav.layout.clone_from(&server.sidebar);
            next.initial = server.selected.clone();
            next.project.clone_from(&server.project);
        } else if next.address == self.address && self.view.version.is_empty() {
            next.initial = self.initial.take();
            next.project = mem::take(&mut self.project);
        }
        if let Some(workspace) = workspace {
            next.restore_pane(workspace.main);
            next.grid = workspace.grid;
            for pane in workspace.companions {
                let mut split = Desktop::new(next.current.clone(), next.address.clone());
                split.managed_address.clone_from(&next.managed_address);
                split.local_agents.clone_from(&next.local_agents);
                split.dark = next.dark;
                split.restore_pane(pane);
                next.companions.push(split);
            }
        }
        next.account.records = records;
        next.account.url = next.address.clone();
        next.account.remember(&next.address, &next.current);
        *self = next;
    }

    pub fn choose_server(&mut self, address: String) {
        if let Some(record) = self.account.records.get(&address) {
            self.switch_host(record.host.clone(), address, true);
        } else {
            self.account.choose_origin(address);
            self.account.adding_computer = true;
            self.open_computers();
        }
    }
    pub fn connection_updates(&mut self) {
        if self.page == Page::Devices
            && self.view.role == Role::Admin
            && self
                .account
                .refreshing
                .is_none_or(|when| when.elapsed() >= std::time::Duration::from_secs(3))
        {
            self.account.refreshing = Some(std::time::Instant::now());
            let _ = self.actions.try_send(Action::Run(Call::Devices));
        }
        let Some(job) = &self.account.job else { return };
        let received = match job.try_recv() {
            Ok(data) => data,
            Err(channel::TryRecvError::Empty) => return,
            Err(channel::TryRecvError::Disconnected) => Err(anyhow::anyhow!("连接任务已终止")),
        };
        self.account.job = None;
        match received {
            Ok(ConnectionResult::Connected(url, host)) => self.switch_host(host, url, false),
            Ok(ConnectionResult::Ticket(t)) => {
                self.account.ticket = Some(t);
                self.error.clear();
            }
            Ok(ConnectionResult::Pair(url, key)) => {
                self.account.pairing = false;
                self.account.url = url;
                self.account.fingerprint = key.fingerprint;
                self.account.token = key.token;
                self.account.invite_id.clear();
                self.account.code.clear();
                self.account.link.clear();
                self.notice = "已领取凭据。请在主机上核对指纹并批准，然后点击连接。".into();
                self.error.clear();
            }
            Err(e) => self.error = user_error(&e.to_string()),
        }
    }
    pub(crate) fn open_computers(&mut self) {
        self.settings_tab = "hosts".into();
        self.settings_query.clear();
        self.open(Page::Settings);
    }

    pub(crate) fn computer_settings(&mut self, ui: &mut Ui<'_>) -> bool {
        let t = ui.theme();
        if self.account.adding_computer {
            self.add_computer_form(ui);
            return true;
        }
        let a = &mut self.account;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(format!("电脑 · {}", a.saved.len()))
                .font_medium()
                .w_fill();
            let mut theme = design::soft_primary_theme(t, true, self.dark);
            theme.radius_sm = 7.;
            if ui.with_theme(theme, |ui| {
                ui.button("添加电脑")
                    .icon(I::Plus)
                    .small()
                    .primary()
                    .clicked()
            }) {
                a.choose_origin(String::new());
                a.adding_computer = true;
            }
        });
        let mut activate = None;
        panel(ui, |ui| {
            for (index, server) in a.saved.iter().enumerate() {
                if index > 0 {
                    ui.row().w_fill().h(1.).bg(t.border).children(|_| {});
                }
                ui.key(&server.address, |ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(9)
                        .py(4)
                        .children(|ui| {
                            let current = self.address == server.address;
                            let local = self.managed_address.as_ref() == Some(&server.address);
                            let connected = a.records.contains_key(&server.address);
                            ui.icon(if local { I::Laptop } else { I::Monitor }).size(17);
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.text(server.label()).font_medium().truncate().w_fill();
                                let detail = if local {
                                    "本机"
                                } else if !server.name.is_empty() {
                                    &server.address
                                } else if connected {
                                    "已连接"
                                } else {
                                    "已保存"
                                };
                                ui.text(detail).text_sm().muted().truncate().w_fill();
                            });
                            if icon(ui, "编辑电脑名称", I::Edit) {
                                let name = if server.name.is_empty() {
                                    suggested_name(&server.address, &local_name())
                                } else {
                                    server.name.clone()
                                };
                                a.editing_server = Some((server.address.clone(), name));
                                ui.open_dialog(("server-name", self.pane));
                            }
                            if current && !self.offline {
                                ui.text("当前使用").text_sm().text_color(t.success);
                            } else if ui
                                .button(if !connected {
                                    "连接"
                                } else if current {
                                    "重新连接"
                                } else {
                                    "切换"
                                })
                                .outline()
                                .small()
                                .clicked()
                            {
                                activate = Some(server.address.clone());
                            }
                            if !current && !local && icon(ui, "移除电脑", I::Trash) {
                                a.forgetting_server = Some(server.address.clone());
                                ui.open_dialog(("forget-server", self.pane));
                            }
                        });
                });
            }
        });
        if let Some(address) = activate {
            self.choose_server(address);
        }
        false
    }

    fn add_computer_form(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let a = &mut self.account;
        ui.row().w_fill().items_center().children(|ui| {
            ui.text("添加电脑").font_medium().w_fill();
            if ui
                .button("返回列表")
                .small()
                .ghost()
                .disabled(a.job.is_some())
                .clicked()
            {
                a.choose_origin(String::new());
                a.adding_computer = false;
            }
        });
        panel(ui, |ui| {
            a.form(ui, &mut self.error, false);
            if !self.error.is_empty() {
                ui.text(&self.error).text_color(t.danger).text_sm().w_fill();
            } else if !a.fingerprint.is_empty() {
                ui.text(&self.notice).text_sm().w_fill();
            }
        });
        let mut fill = None;
        let busy = a.job.is_some();
        let candidates = a.candidates.get_or_insert_with(|| {
            address_candidates(self.managed_address.as_deref(), &ssh_config())
        });
        let mut available = candidates
            .iter()
            .filter(|(_, address)| !a.saved.iter().any(|server| server.address == *address))
            .peekable();
        if available.peek().is_some() {
            panel(ui, |ui| {
                label(ui, "候选地址");
                for (title, address) in available {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        if ui
                            .button(title)
                            .icon(I::Server)
                            .outline()
                            .small()
                            .disabled(busy)
                            .clicked()
                        {
                            fill = Some(address.clone());
                        }
                        ui.text(address)
                            .mono()
                            .text_sm()
                            .muted()
                            .truncate()
                            .w_fill();
                    });
                }
            });
        }
        if let Some(address) = fill {
            a.fill_address(address);
            self.error.clear();
        }
    }

    pub fn host_dialogs(&mut self, ui: &mut Ui<'_>) {
        let name_key = ("server-name", self.pane);
        ui.dialog(name_key).title("编辑电脑名称").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let Some((address, name)) = &mut self.account.editing_server else {
                return;
            };
            let enter = ui
                .text_input(name)
                .w_fill()
                .autofocus()
                .placeholder("电脑名称")
                .submitted();
            let valid = usable_name(name);
            if (ui.button("保存").primary().disabled(!valid).clicked() || enter) && valid {
                if let Some(server) = self
                    .account
                    .saved
                    .iter_mut()
                    .find(|server| &server.address == address)
                {
                    server.name = name.trim().into();
                }
                self.account.editing_server = None;
                ui.close_dialog(name_key);
            }
        });
        let remove_key = ("forget-server", self.pane);
        ui.dialog(remove_key).title("移除此电脑？").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let Some(address) = &self.account.forgetting_server else {
                return;
            };
            ui.text(address).selectable().w_fill();
            ui.text("这会清除此窗口的连接凭据、草稿和最近位置。")
                .muted()
                .text_sm();
            ui.row().gap(8).justify_end().w_fill().children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    ui.close_dialog(remove_key);
                }
                if ui.button("移除").danger().clicked() {
                    self.account
                        .saved
                        .retain(|server| &server.address != address);
                    self.account.records.remove(address);
                    ui.close_dialog(remove_key);
                }
            });
        });
    }
    pub fn devices(&mut self, ui: &mut Ui<'_>) {
        ui.request_repaint_after(std::time::Duration::from_secs(2));
        if self.account.ticket.as_ref().is_some_and(|ticket| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .is_ok_and(|now| now.as_secs() as i64 >= ticket.value.expires)
        }) {
            self.account.ticket = None;
        }
        let mut action = None;
        let mut go = false;
        let current = invite_origin(&self.address);
        if !self.account.endpoint_touched
            && self.account.endpoint.is_empty()
            && let Some(origin) = &current
        {
            self.account.endpoint = origin.clone();
        }
        let account = &mut self.account;
        page(ui, |ui| {
            heading(
                ui,
                "设备与授权",
                &format!("当前连接权限  ·  {}", self.view.role.name()),
            );
            if self.view.role != Role::Admin {
                ui.text("设备邀请和授权由主机管理员管理。").muted();
                if ui.button("电脑设置").outline().clicked() {
                    go = true;
                }
                return;
            }
            panel(ui, |ui| {
                ui.text("邀请新设备").font_semibold();
                if ui
                    .text_input(&mut account.endpoint)
                    .w_fill()
                    .icon(I::Globe)
                    .placeholder("设备可访问的 HTTPS 地址，可选")
                    .changed()
                {
                    account.endpoint_touched = true;
                }
                ui.text(if current.is_some() {
                    "已预填当前连接的 HTTPS 地址；清空即改为手动配对。"
                } else {
                    "当前连接不是可用的 HTTPS 地址，无法推断设备可访问的地址；留空即手动配对。"
                })
                .muted()
                .text_sm()
                .w_fill();
                ui.row().w_fill().gap(8).children(|ui| {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut account.role, &ROLES).w_fill()
                    );
                    if ui.button("生成邀请").primary().icon(I::Plus).clicked() {
                        if !account.endpoint.is_empty() && valid_origin(&account.endpoint).is_err()
                        {
                            self.error = "请填写有效的 HTTPS 地址，或留空手动配对。".into();
                        } else {
                            action = Some(Call::Invite { role: account.role });
                        }
                    }
                });
                if let Some(ticket) = &account.ticket {
                    ui.column().w_fill().items_center().gap(8).children(|ui| {
                        let size = ticket.image.size().0 as f32;
                        ui.image(&ticket.image)
                            .size(size, size)
                            .alt("一次性设备邀请");
                        ui.text(&ticket.value.code)
                            .mono()
                            .text_size(24)
                            .font_bold()
                            .selectable();
                        ui.text(&ticket.value.id).mono().text_sm().selectable();
                        ui.text("五分钟内仅可领取一次，须核对指纹。")
                            .text_sm()
                            .muted();
                        if ui.button("复制配对链接").icon(I::Copy).outline().clicked() {
                            ui.copy_text(&ticket.link);
                        }
                    });
                    if ui.button("隐藏邀请").ghost().small().clicked() {
                        account.ticket = None;
                    }
                }
            });
            ui.row().gap(8).w_fill().children(|ui| {
                ui.text("已登记设备").font_semibold().text_size(17).w_fill();
                if ui.button("刷新设备").small().icon(I::Refresh).clicked() {
                    action = Some(Call::Devices);
                }
            });
            if account.devices.is_empty() {
                ui.text("当前没有登记的设备。").text_sm().muted();
            }
            for d in &account.devices {
                ui.key(&d.id, |ui| {
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(9).children(|ui| {
                            ui.icon(I::Smartphone).size(18);
                            ui.text(&d.name).font_semibold().truncate().w_fill();
                            state(ui, &d.state);
                        });
                        ui.text(&d.fingerprint)
                            .mono()
                            .text_sm()
                            .selectable()
                            .w_fill();
                        ui.row().gap(8).w_fill().children(|ui| {
                            let mut role = d.role;
                            if d.state == "active" {
                                if crate::navigation::popup_select!(
                                    ui,
                                    ui.select(&mut role, &ROLES).w_fill()
                                )
                                .changed()
                                {
                                    action = Some(Call::DeviceRole {
                                        id: d.id.clone(),
                                        role,
                                    });
                                }
                            } else {
                                ui.text(role.name()).text_sm().muted();
                                ui.spacer();
                            }
                            if d.state == "pending"
                                && d.kind == "token"
                                && ui.button("指纹一致，批准").primary().small().clicked()
                            {
                                action = Some(Call::AuthorizeDevice {
                                    id: d.id.clone(),
                                    fingerprint: d.fingerprint.clone(),
                                });
                            }
                            if matches!(d.state.as_str(), "pending" | "active")
                                && ui.button("撤销").outline().small().clicked()
                            {
                                account.revoke = Some(d.clone());
                                ui.open_dialog("revoke");
                            }
                        });
                    })
                });
            }
            if !account.audit.is_empty() {
                ui.text("最近的安全记录").font_semibold();
                for row in account.audit.iter().take(20) {
                    ui.text(format!(
                        "#{}  {}  ·  {}  →  {}",
                        row.seq, row.action, row.actor, row.target
                    ))
                    .text_sm()
                    .muted()
                    .selectable()
                    .w_fill();
                }
            }
        });
        ui.dialog("revoke").title("撤销设备授权").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            if let Some(d) = &account.revoke {
                ui.text(format!(
                    "撤销“{}”的访问权限？正在执行的任务会继续运行。",
                    d.name
                ))
                .w_fill();
                if ui.button("确认撤销").danger().clicked() {
                    action = Some(Call::PairRevoke { id: d.id.clone() });
                    ui.close_dialog("revoke");
                }
            }
        });
        if let Some(call) = action {
            self.run(call);
        }
        if go {
            self.open_computers();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as Widget, Setup};

    fn hosts_app(address: &str) -> (Desktop, mpsc::Receiver<Action>) {
        let mut app = Desktop::new(Host::new(address, String::new()).unwrap(), address.into());
        app.host = None;
        app.open_computers();
        let (sender, receiver) = mpsc::channel(12);
        app.actions = sender;
        (app, receiver)
    }

    #[test]
    fn invitation_uses_https_and_drops_previous_token() {
        let invite = Invitation {
            id: Uuid::new_v4().to_string(),
            code: "012345".into(),
            role: Role::Viewer,
            expires: i64::MAX,
        };
        let ticket = ticket(invite, "https://host.example.org:443".into()).unwrap();
        assert!(ticket.image.size().0 > 160);
        let mut form = Account {
            link: ticket.link,
            token: "previous".into(),
            ..Default::default()
        };
        form.parse().unwrap();
        assert_eq!(form.invite_id, ticket.value.id);
        assert_eq!(form.code, "012345");
        assert!(form.token.is_empty());
        assert!(valid_origin("http://example.org").is_err());
        assert!(valid_origin("https://user@example.org").is_err());
    }

    #[test]
    fn connection_host_name_suggestion_uses_the_url_host_or_the_machine_name() {
        assert_eq!(
            suggested_name("https://host.example.org:8443", "box"),
            "host.example.org"
        );
        assert_eq!(suggested_name("ssh://dev:8787", "box"), "dev");
        assert_eq!(suggested_name("http://127.0.0.1:8787", "box"), "box");
        assert_eq!(suggested_name("http://localhost:8787", "box"), "box");
        assert_eq!(suggested_name("host:8787", "box"), "box");
        assert_eq!(
            suggested_name("https://host.example.org", &"x".repeat(200)),
            "host.example.org"
        );
        assert_eq!(
            suggested_name("http://127.0.0.1:8787", &"x".repeat(200)),
            ""
        );
        assert_eq!(suggested_name("http://127.0.0.1:8787", "box\nname"), "");
        assert!(usable_name("名字"));
        assert!(!usable_name(&"x".repeat(129)));
        assert!(!usable_name("line\nbreak"));
    }

    #[test]
    fn connection_device_name_prefers_hostname_then_user() {
        assert_eq!(device_name(Some("box"), Some("ada")), "box");
        assert_eq!(device_name(Some("  "), Some(" ada ")), "ada");
        assert_eq!(device_name(None, Some("ada")), "ada");
        assert_eq!(device_name(None, None), "");
    }

    #[test]
    fn connection_invite_endpoint_prefills_only_a_current_https_origin() {
        assert_eq!(
            invite_origin("https://host.example.org:8443").as_deref(),
            Some("https://host.example.org:8443")
        );
        assert_eq!(
            invite_origin(" https://host.example.org ").as_deref(),
            Some("https://host.example.org")
        );
        assert_eq!(invite_origin("http://127.0.0.1:8787"), None);
        assert_eq!(invite_origin("ssh://dev:8787"), None);
        assert_eq!(invite_origin("https://host.example.org/path"), None);
    }

    #[test]
    fn connection_address_hint_asks_for_a_scheme_and_rewrites_nothing() {
        assert!(address_hint("host:8787").is_some());
        assert!(address_hint("example.org").is_some());
        assert!(address_hint("//host:8787").is_some());
        assert!(address_hint("").is_none());
        assert!(address_hint("   ").is_none());
        assert!(address_hint("https://host.example.org").is_none());
        assert!(address_hint(" http://127.0.0.1:8787 ").is_none());
        assert!(address_hint("ssh://dev:8787").is_none());
    }

    #[test]
    fn connection_candidates_offer_local_ports_and_ssh_aliases_only() {
        let config = "# comment\nHost dev prod_02\n  HostName 10.0.0.1\n  Port 22\nHost *\nHost !bad\nhost = weird\nHostName ignored.example\n";
        assert_eq!(ssh_aliases(config), ["dev", "prod_02", "weird"]);
        let candidates = address_candidates(Some("http://127.0.0.1:41234"), config);
        let addresses: Vec<&str> = candidates
            .iter()
            .map(|(_, address)| address.as_str())
            .collect();
        assert_eq!(
            addresses,
            [
                "http://127.0.0.1:41234",
                "http://127.0.0.1:8787",
                "ssh://dev:8787",
                "ssh://prod_02:8787",
                "ssh://weird:8787",
            ]
        );
        let repeated = address_candidates(Some("http://127.0.0.1:8787"), "Host dev\nHost dev\n");
        let addresses: Vec<&str> = repeated
            .iter()
            .map(|(_, address)| address.as_str())
            .collect();
        assert_eq!(addresses, ["http://127.0.0.1:8787", "ssh://dev:8787"]);
        assert!(address_candidates(None, "").len() == 1);
    }

    #[test]
    fn expired_access_returns_to_workspace_and_offers_computer_settings() {
        let (mut app, _actions) = hosts_app("https://work.example.org");
        app.open(Page::Overview);
        app.account.remember(&app.address, &app.current);
        let (sender, updates) = mpsc::channel(8);
        app.updates = updates;
        sender
            .try_send(Update::Offline("HTTP 401 Unauthorized".into()))
            .unwrap();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert_eq!(window.app.page, Page::Thread);
        assert!(!window.app.settings_open);
        assert!(window.find(Widget::Button, "访问令牌").is_none());
        window.click(Widget::Button, "连接设置");
        window.frame();
        assert_eq!(window.app.settings_tab, "hosts");
        window.click(Widget::Button, "连接");
        window.frame();
        assert_eq!(window.app.account.url, "https://work.example.org");
        assert!(window.find(Widget::Button, "访问令牌").is_some());
    }

    #[test]
    fn computer_settings_hide_local_endpoint_and_only_prompt_for_credentials_on_demand() {
        let (mut app, _actions) = hosts_app("http://127.0.0.1:53823");
        app.managed_address = Some(app.address.clone());
        app.account.remember(&app.address, &app.current);
        app.account.saved[0].name = "这台电脑".into();
        let remote = "https://work.example.org";
        app.account.saved.push(SavedServer {
            address: remote.into(),
            name: "工作电脑".into(),
            ..Default::default()
        });
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(Widget::Label, "电脑 · 2").is_some());
        // The scope picker and the computer list both identify the local host.
        assert_eq!(
            window
                .all(Widget::Label)
                .iter()
                .filter(|item| item.name() == Some("本机"))
                .count(),
            2
        );
        assert!(window.find(Widget::Label, "当前使用").is_some());
        assert!(window.find(Widget::Label, "服务地址").is_none());
        assert!(window.find(Widget::Button, "访问令牌").is_none());
        window.click(Widget::Button, "连接");
        window.frame();
        assert_eq!(window.app.account.url, remote);
        assert!(window.app.settings_open);
        window.click(Widget::Button, "邀请配对");
        window.frame();
        assert!(window.find(Widget::Button, "申请配对").is_some());
        window.click(Widget::Button, "返回列表");
        window.frame();
        assert!(window.find(Widget::Button, "添加电脑").is_some());
        assert!(!window.app.account.pairing);
        assert!(window.app.account.url.is_empty());
        window.click(Widget::Button, "移除电脑");
        window.frame();
        window.click(Widget::Button, "移除");
        window.frame();
        assert_eq!(window.app.account.saved.len(), 1);
        assert_eq!(window.app.account.saved[0].address, window.app.address);
        assert!(window.find(Widget::Button, "移除电脑").is_none());
    }

    #[test]
    fn connection_add_computer_fills_the_address_from_a_candidate() {
        let (mut app, _actions) = hosts_app("http://127.0.0.1:8787");
        app.account.saved = vec![SavedServer {
            address: "https://saved.example.org".into(),
            ..Default::default()
        }];
        app.account.url = "https://typed.example.org".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(Widget::Button, "本机 8787").is_none());
        window.click(Widget::Button, "添加电脑");
        window.frame();
        assert!(window.app.account.url.is_empty());
        assert!(window.find(Widget::Button, "本机 8787").is_some());
        assert!(window.find(Widget::Button, "本机内嵌主机").is_none());
        window.click(Widget::Button, "本机 8787");
        window.frame();
        assert_eq!(window.app.account.url, "http://127.0.0.1:8787");
        window.click(Widget::Button, "关闭设置");
        window.frame();
        window.app.open_computers();
        window.frame();
        assert!(window.find(Widget::Button, "添加电脑").is_some());
        assert!(window.find(Widget::Label, "服务地址").is_none());
    }

    #[test]
    fn connection_invite_panel_prefills_the_current_https_address() {
        let address = "https://host.example.org:8443";
        let mut app = Desktop::new(Host::new(address, String::new()).unwrap(), address.into());
        app.host = None;
        app.page = Page::Devices;
        app.view.role = Role::Admin;
        let (sender, _receiver) = mpsc::channel(12);
        app.actions = sender;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert_eq!(window.app.account.endpoint, address);
        assert!(
            window
                .find(
                    Widget::Label,
                    "已预填当前连接的 HTTPS 地址；清空即改为手动配对。"
                )
                .is_some()
        );
    }

    #[test]
    fn connection_invite_panel_says_blank_means_manual_pairing() {
        let address = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(address, String::new()).unwrap(), address.into());
        app.host = None;
        app.page = Page::Devices;
        app.view.role = Role::Admin;
        let (sender, _receiver) = mpsc::channel(12);
        app.actions = sender;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.app.account.endpoint.is_empty());
        assert!(
            window
                .find(
                    Widget::Label,
                    "当前连接不是可用的 HTTPS 地址，无法推断设备可访问的地址；留空即手动配对。"
                )
                .is_some()
        );
    }

    #[test]
    fn connection_host_name_dialog_opens_with_a_suggestion() {
        let (mut app, _actions) = hosts_app("http://127.0.0.1:8787");
        app.account.saved = vec![SavedServer {
            address: "https://host.example.org:8443".into(),
            ..Default::default()
        }];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(Widget::Button, "编辑电脑名称");
        window.frame();
        let (_, name) = window
            .app
            .account
            .editing_server
            .clone()
            .expect("the name dialog is open");
        assert_eq!(name, "host.example.org");
        let typed = window
            .all(Widget::TextInput)
            .into_iter()
            .find(|input| input.node.value() == Some("host.example.org"))
            .expect("the suggestion is in the field");
        window.click_at(typed.center());
        window.type_text("备份");
        window.click(Widget::Button, "保存");
        window.frame();
        let saved = &window.app.account.saved[0].name;
        assert!(saved.contains("备份"), "the user edit is kept: {saved}");
        assert_ne!(saved, "host.example.org");
    }
}
