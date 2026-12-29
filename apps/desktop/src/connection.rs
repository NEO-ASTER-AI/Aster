use super::*;
use crate::design::{heading, page, panel, state};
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
#[derive(Default)]
pub struct Account {
    pub url: String,
    token: String,
    records: Vec<(String, Host)>,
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
        self.records.retain(|(key, _)| key != url);
        self.records.push((url.into(), host.clone()));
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
        }
        self.invite_id = id.to_string();
        self.code = code.to_string();
        self.link.clear();
        Ok(())
    }
}
impl Desktop {
    fn switch_host(&mut self, host: Host, url: String) {
        let changes = self.changes.take();
        let records = mem::take(&mut self.account.records);
        let mut next = Desktop::new(host, url);
        next.dark = self.dark;
        next.width = self.width;
        next.collapsed = self.collapsed;
        next.changes = changes;
        next.account.records = records;
        next.account.url = next.address.clone();
        next.account.remember(&next.address, &next.current);
        *self = next;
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
            Ok(ConnectionResult::Connected(url, host)) => self.switch_host(host, url),
            Ok(ConnectionResult::Ticket(t)) => {
                self.account.ticket = Some(t);
                self.error.clear();
            }
            Ok(ConnectionResult::Pair(url, key)) => {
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
        let mut remove = None;
        let a = &mut self.account;
        let busy = a.job.is_some();
        page(ui, |ui| {
            heading(
                ui,
                "连接服务器",
                "凭据仅在当前窗口内使用。支持 HTTPS 或本机 OpenSSH 配置中的主机别名。",
            );
            if !a.records.is_empty() {
                panel(ui, |ui| {
                    label(ui, "本次打开的服务器");
                    for (index, (url, host)) in a.records.iter().enumerate() {
                        ui.row().w_fill().gap(9).children(|ui| {
                            ui.icon(I::Server).size(16);
                            ui.text(url).w_fill().truncate();
                            if ui
                                .button(if self.address == *url {
                                    "重新连接"
                                } else {
                                    "切换"
                                })
                                .outline()
                                .small()
                                .clicked()
                            {
                                activate = Some((host.clone(), url.clone()));
                            }
                            if self.address != *url && icon(ui, "移除服务器", I::Trash) {
                                remove = Some(index);
                            }
                        });
                    }
                });
            }
            panel(ui, |ui| {
                label(ui, "服务地址");
                if ui
                    .text_input(&mut a.url)
                    .icon(I::Globe)
                    .placeholder("https://host.example.org 或 ssh://dev:8787")
                    .w_fill()
                    .changed()
                {
                    a.token.clear();
                    a.fingerprint.clear();
                }
                if a.url.starts_with("ssh://") {
                    ui.text("端口指远端 Aster Server。SSH 用户和登录端口由 OpenSSH 配置决定。")
                        .muted()
                        .w_fill();
                }
                label(ui, "访问令牌");
                ui.text_input(&mut a.token)
                    .icon(I::Key)
                    .password()
                    .w_fill()
                    .placeholder("输入独立设备令牌，或在下方配对");
                if !a.fingerprint.is_empty() {
                    ui.text(format!("设备指纹  {}", a.fingerprint))
                        .mono()
                        .selectable()
                        .w_fill();
                }
                if ui
                    .button("连接")
                    .primary()
                    .disabled(busy || a.token.is_empty())
                    .icon(I::LogIn)
                    .clicked()
                {
                    let token = a.token.clone();
                    let url = a.url.trim().to_owned();
                    a.start(ui, move || {
                        let host = Host::new(&url, token)?;
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()?
                            .block_on(host.call(Call::Status))?;
                        Ok(ConnectionResult::Connected(url, host))
                    });
                }
            });
            panel(ui, |ui| {
                ui.text("使用一次性邀请").font_semibold();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text_input(&mut a.link)
                        .icon(I::Link)
                        .password()
                        .placeholder("粘贴 aster://pair 链接")
                        .w_fill();
                    if ui.button("读取链接").outline().clicked()
                        && let Err(e) = a.parse()
                    {
                        self.error = e.to_string();
                    }
                });
                ui.text_input(&mut a.name).placeholder("设备名称").w_fill();
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text_input(&mut a.invite_id)
                        .placeholder("邀请 ID")
                        .w_fill();
                    ui.text_input(&mut a.code)
                        .password()
                        .placeholder("六位码")
                        .w(108);
                });
                ui.text("请先确认上方的目标地址。领取凭据后，需要管理员再次确认本机指纹。")
                    .text_sm()
                    .muted()
                    .w_fill();
                if ui
                    .button("申请配对")
                    .icon(I::ShieldCheck)
                    .disabled(
                        busy || a.code.len() != 6
                            || a.invite_id.is_empty()
                            || a.name.trim().is_empty(),
                    )
                    .clicked()
                {
                    let url = a.url.trim().to_owned();
                    let request = Enrollment {
                        id: a.invite_id.clone(),
                        code: a.code.clone(),
                        name: a.name.clone(),
                    };
                    a.start(ui, move || {
                        let host = Host::new(&url, String::new())?;
                        let key = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()?
                            .block_on(host.enroll(request))?;
                        Ok(ConnectionResult::Pair(url, key))
                    });
                }
            });
        });
        if let Some(index) = remove {
            a.records.remove(index);
        }
        if let Some((host, url)) = activate {
            self.switch_host(host, url);
        }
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
                if ui.button("连接其他服务器").outline().clicked() {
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
                    ui.select(&mut account.role, &ROLES).w_fill();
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
                                if ui.select(&mut role, &ROLES).w_fill().changed() {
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
