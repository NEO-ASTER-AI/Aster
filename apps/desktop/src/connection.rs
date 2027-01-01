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
    pub url: String,
    token: String,
    pairing: bool,
    records: BTreeMap<String, Connection>,
    pub saved: Vec<SavedServer>,
    editing_server: Option<(String, String)>,
    forgetting_server: Option<String>,
    endpoint: String,
    role: Role,
    ticket: Option<Ticket>,
    refreshing: Option<std::time::Instant>,
    invite_id: String,
    code: String,
    name: String,
    link: String,
    fingerprint: String,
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
            self.open(Page::Hosts);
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
    pub fn hosts(&mut self, ui: &mut Ui<'_>) {
        let mut activate = None;
        let a = &mut self.account;
        page(ui, |ui| {
            heading(ui, "连接主机", "支持 HTTPS、本机连接和 OpenSSH 主机别名。");
            if !a.saved.is_empty() {
                panel(ui, |ui| {
                    label(ui, "已保存主机");
                    for server in &a.saved {
                        ui.key(&server.address, |ui| {
                            ui.row().w_fill().items_center().gap(9).children(|ui| {
                                let connected = a.records.contains_key(&server.address);
                                ui.icon(I::Server).size(16);
                                ui.column().w_fill().gap(3).children(|ui| {
                                    ui.text(server.label()).font_medium().truncate().w_fill();
                                    if !server.name.is_empty() {
                                        ui.text(&server.address)
                                            .text_sm()
                                            .muted()
                                            .truncate()
                                            .w_fill();
                                    }
                                });
                                if icon(ui, "编辑主机名称", I::Edit) {
                                    a.editing_server =
                                        Some((server.address.clone(), server.name.clone()));
                                    ui.open_dialog(("server-name", self.pane));
                                }
                                if ui
                                    .button(if !connected {
                                        "连接"
                                    } else if self.address == server.address {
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
                                if self.address != server.address && icon(ui, "移除主机", I::Trash)
                                {
                                    a.forgetting_server = Some(server.address.clone());
                                    ui.open_dialog(("forget-server", self.pane));
                                }
                            });
                        });
                    }
                });
            }
            panel(ui, |ui| a.form(ui, &mut self.error, false));
        });
        if let Some(address) = activate {
            self.choose_server(address);
        }
    }
    pub fn host_dialogs(&mut self, ui: &mut Ui<'_>) {
        let name_key = ("server-name", self.pane);
        ui.dialog(name_key).title("编辑主机名称").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let Some((address, name)) = &mut self.account.editing_server else {
                return;
            };
            let enter = ui
                .text_input(name)
                .w_fill()
                .autofocus()
                .placeholder("主机名称")
                .submitted();
            let valid = name.len() <= 128 && !name.chars().any(char::is_control);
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
        ui.dialog(remove_key).title("移除此主机？").children(|ui| {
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
        let account = &mut self.account;
        page(ui, |ui| {
            heading(
                ui,
                "设备与授权",
                &format!("当前连接权限  ·  {}", self.view.role.name()),
            );
            if self.view.role != Role::Admin {
                ui.text("设备邀请和授权由主机管理员管理。").muted();
                if ui.button("连接其他主机").outline().clicked() {
                    go = true;
                }
                return;
            }
            panel(ui, |ui| {
                ui.text("邀请新设备").font_semibold();
                ui.text_input(&mut account.endpoint)
                    .w_fill()
                    .icon(I::Globe)
                    .placeholder("设备可访问的 HTTPS 地址，可选");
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
            self.open(Page::Hosts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
