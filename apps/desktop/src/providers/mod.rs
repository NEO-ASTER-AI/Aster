//! Local-only enrollment for the host bundled with the desktop.
mod storage;
use super::*;
use anyhow::{Context, Result, ensure};
use cpui::FileDialog;
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};
pub use storage::Local;
pub(crate) use storage::{Kind, Profile};
use storage::{SecretUpdate, validate_secret, validate_url};

fn values(s: &str) -> Vec<String> {
    let mut result = Vec::new();
    for s in s
        .split([',', '，', '\n'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if !result.iter().any(|v| v == s) {
            result.push(s.to_owned());
        }
    }
    result
}

const SCAN_PORTS: [u16; 7] = [11434, 1234, 8000, 8080, 5000, 1337, 11435];
const SCAN_TIMEOUT: Duration = Duration::from_millis(500);
const SCAN_LIMIT: usize = 64 * 1024;
const EFFORT_CHIPS: [&str; 3] = ["low", "medium", "high"];

fn model_ids(data: &serde_json::Value) -> Vec<String> {
    let mut models = Vec::new();
    for id in data["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|obj| obj["id"].as_str())
    {
        if !id.trim().is_empty()
            && id.len() <= 256
            && !id
                .chars()
                .any(|c| c.is_control() || matches!(c, ',' | '，'))
            && !models.iter().any(|s| s == id)
        {
            models.push(id.to_owned());
        }
        if models.len() == 256 {
            break;
        }
    }
    models
}

/// One local service that answered an unauthenticated `/models` request.
#[derive(Clone, Debug, PartialEq)]
struct Scanned {
    base: String,
    models: Vec<String>,
    name: String,
}

fn suggested_name(base: &str) -> String {
    match url::Url::parse(base)
        .ok()
        .and_then(|url| url.port_or_known_default())
    {
        Some(port) => format!("本机模型服务 {port}"),
        None => "本机模型服务".to_owned(),
    }
}

/// Turns an environment endpoint into a base that passes the same validation as a typed
/// address: loopback HTTP or HTTPS, no credentials, no query or fragment, ending in `/v1`.
fn normalize_env_base(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 || raw.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    let mut url = url::Url::parse(&with_scheme).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = url.path().trim_end_matches('/').to_owned();
    if !path.ends_with("/v1") {
        url.set_path(&format!("{path}/v1"));
    }
    let normalized = url.to_string().trim_end_matches('/').to_owned();
    validate_url(&normalized).ok()?;
    aster_runtime::validate_chat_base_url(&normalized).ok()?;
    Some(normalized)
}

/// Opening the form must never send a request to a host the user did not name.
/// Only loopback answers are offered; a remote endpoint still has to be typed.
fn is_loopback_base(base: &str) -> bool {
    match url::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
    {
        Some(host) => {
            let host = host.trim_matches(['[', ']']);
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        None => false,
    }
}

/// Loopback candidates plus any environment endpoint that normalizes to a loopback base.
fn local_candidates() -> Vec<String> {
    let mut bases: Vec<String> = SCAN_PORTS
        .iter()
        .map(|port| format!("http://127.0.0.1:{port}/v1"))
        .collect();
    for key in ["OPENAI_BASE_URL", "OPENAI_API_BASE", "OLLAMA_HOST"] {
        let Some(base) = std::env::var(key)
            .ok()
            .and_then(|raw| normalize_env_base(&raw))
            .filter(|base| is_loopback_base(base))
        else {
            continue;
        };
        if !bases.iter().any(|known| known == &base) {
            bases.push(base);
        }
    }
    bases
}

/// One unauthenticated probe. Anything that is not a small, valid model list is dropped.
async fn probe(base: String) -> Option<Scanned> {
    validate_url(&base).ok()?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(SCAN_TIMEOUT)
        .build()
        .ok()?;
    let mut reply = client
        .get(format!("{}/models", base.trim_end_matches('/')))
        .send()
        .await
        .ok()?;
    if !reply.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(piece) = reply.chunk().await.ok()? {
        if bytes.len() + piece.len() > SCAN_LIMIT {
            return None;
        }
        bytes.extend_from_slice(&piece);
    }
    let data: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let models = model_ids(&data);
    if models.is_empty() {
        return None;
    }
    Some(Scanned {
        name: suggested_name(&base),
        base,
        models,
    })
}

/// Probes every candidate at once and keeps the answers in candidate order, deduplicated.
async fn scan_bases(bases: Vec<String>) -> Vec<Scanned> {
    let mut jobs = tokio::task::JoinSet::new();
    for (index, base) in bases.into_iter().enumerate() {
        jobs.spawn(async move { (index, probe(base).await) });
    }
    let mut found = Vec::new();
    while let Some(joined) = jobs.join_next().await {
        if let Ok((index, Some(item))) = joined {
            found.push((index, item));
        }
    }
    found.sort_by_key(|(index, _)| *index);
    let mut unique: Vec<Scanned> = Vec::new();
    for (_, item) in found {
        if !unique.iter().any(|known| known.base == item.base) {
            unique.push(item);
        }
    }
    unique
}

/// Chips only add or remove the three standard efforts; anything typed by hand stays.
fn merge_effort_chips(current: &str, pressed: &[&str]) -> String {
    let mut merged: Vec<String> = values(current)
        .into_iter()
        .filter(|value| {
            !EFFORT_CHIPS.contains(&value.as_str()) || pressed.contains(&value.as_str())
        })
        .collect();
    for chip in pressed {
        if !merged.iter().any(|value| value.as_str() == *chip) {
            merged.push((*chip).to_owned());
        }
    }
    merged.join(", ")
}

/// An empty model field takes every model the service returned, the first staying the default.
fn fill_models(field: &mut String, models: &[String]) {
    if field.trim().is_empty() && !models.is_empty() {
        *field = models.join(", ");
    }
}

/// Installed harnesses prefill the discovered path, its registry arguments and a name.
fn harness_prefill(info: &aster_protocol::HarnessInfo) -> Option<(String, String, String)> {
    if !info.installed || info.path.trim().is_empty() {
        return None;
    }
    let args = aster_runtime::harness(&info.id)?.args;
    Some((
        crate::agents::harness_label(info).to_owned(),
        info.path.clone(),
        args.join("\n"),
    ))
}

async fn discover(base: String, key: String) -> Result<Vec<String>> {
    validate_url(&base)?;
    validate_secret(&key)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut request = client.get(format!("{}/models", base.trim_end_matches('/')));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let mut reply = request
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("无法连接模型服务，请检查地址和网络。"))?;
    ensure!(
        reply.status().is_success(),
        "无法读取模型列表，服务返回 HTTP {}。",
        reply.status().as_u16()
    );
    let mut bytes = vec![];
    while let Some(piece) = reply
        .chunk()
        .await
        .map_err(|_| anyhow::anyhow!("读取模型列表失败。"))?
    {
        ensure!(bytes.len() + piece.len() <= 1024 * 1024, "模型列表过大。");
        bytes.extend_from_slice(&piece);
    }
    let data: serde_json::Value =
        serde_json::from_slice(&bytes).context("服务返回的模型列表格式不正确。")?;
    let models = model_ids(&data);
    ensure!(!models.is_empty(), "未找到模型，请手动填写模型 ID。");
    Ok(models)
}

enum DiscoverKey {
    None,
    Provided(String),
    Stored(String),
}

enum Job {
    Discover {
        base: String,
        auth: DiscoverKey,
    },
    Scan,
    Add(Profile, String),
    Update {
        name: String,
        expected: Profile,
        profile: Profile,
        secret: SecretUpdate,
    },
    Remove(String),
}
enum Outcome {
    Models(Vec<String>),
    Scanned(Vec<Scanned>),
    Added(String),
    Updated(String),
    Removed,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SecretMode {
    #[default]
    Keep,
    Replace,
    Clear,
}

/// Which entry opened the form. An Agent runs a local program; a provider is a
/// model endpoint the Agents borrow. They are different things and never share
/// a dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Target {
    #[default]
    Agent,
    Provider,
}

impl Target {
    fn dialog_id(self) -> &'static str {
        match self {
            Target::Agent => "local-agent",
            Target::Provider => "local-provider",
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Target::Agent => "本机 Agent",
            Target::Provider => "模型服务商",
        }
    }
    fn of(kind: Kind) -> Self {
        if kind == Kind::Chat {
            Target::Provider
        } else {
            Target::Agent
        }
    }
}

#[derive(Default)]
pub struct Editor {
    target: Target,
    kind: Kind,
    name: String,
    base: String,
    secret: String,
    models: String,
    efforts: String,
    batch: bool,
    choices: Vec<String>,
    found: Vec<Scanned>,
    scanned: bool,
    program: String,
    args: String,
    confirmed: bool,
    advanced: bool,
    editing: Option<Profile>,
    secret_mode: SecretMode,
    removing: Option<Profile>,
    error: String,
    receiver: Option<Receiver<Result<Outcome>>>,
}
impl Editor {
    #[cfg(test)]
    pub(crate) fn is_pending(&self) -> bool {
        self.receiver.is_some()
    }
    fn start(&mut self, ui: &mut Ui<'_>, local: Local, job: Job) {
        let (tx, rx) = mpsc::sync_channel(1);
        let wake = ui.waker();
        if std::thread::Builder::new()
            .name("aster-enroll".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| {
                        rt.block_on(async {
                            Ok(match job {
                                Job::Discover { base, auth } => {
                                    let key = match auth {
                                        DiscoverKey::None => String::new(),
                                        DiscoverKey::Provided(key) => key,
                                        DiscoverKey::Stored(name) => {
                                            local.stored_key(&name).await?
                                        }
                                    };
                                    Outcome::Models(discover(base, key).await?)
                                }
                                Job::Scan => Outcome::Scanned(scan_bases(local_candidates()).await),
                                Job::Add(spec, key) => {
                                    Outcome::Added(local.install(spec, key).await?)
                                }
                                Job::Update {
                                    name,
                                    expected,
                                    profile,
                                    secret,
                                } => {
                                    local.update(&name, &expected, profile, secret).await?;
                                    Outcome::Updated(name)
                                }
                                Job::Remove(name) => {
                                    local.remove(&name).await?;
                                    Outcome::Removed
                                }
                            })
                        })
                    });
                let _ = tx.send(result);
                wake.wake();
            })
            .is_ok()
        {
            self.receiver = Some(rx);
            self.error.clear();
        } else {
            self.error = "暂时无法启动配置服务。".into();
        }
    }

    fn chat(&mut self, ui: &mut Ui<'_>, job: &mut Option<Job>) {
        let mut scan = false;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if ui.button("扫描本机服务").outline().small().clicked() {
                scan = true;
            }
            if self.scanned && self.found.is_empty() {
                ui.text("未发现本机服务，可手动填写地址。")
                    .text_sm()
                    .muted();
            }
        });
        if !self.found.is_empty() {
            label(ui, "已发现的本机服务 · 点击填入");
            let mut picked = None;
            for (index, item) in self.found.iter().enumerate() {
                if ui
                    .button(format!("{}（{} 个模型）", item.base, item.models.len()))
                    .outline()
                    .small()
                    .w_fill()
                    .clicked()
                {
                    picked = Some(index);
                }
                ui.text(item.models.join("、"))
                    .text_sm()
                    .muted()
                    .w_fill()
                    .line_clamp(2);
            }
            if let Some(index) = picked {
                let item = self.found[index].clone();
                self.apply_scanned(&item);
            }
        }
        if scan {
            self.scanned = true;
            *job = Some(Job::Scan);
        }
        let editing_keyed = self
            .editing
            .as_ref()
            .is_some_and(|profile| profile.kind == Kind::Chat && profile.keyed);
        let original_base = self
            .editing
            .as_ref()
            .filter(|profile| profile.kind == Kind::Chat)
            .map(|profile| profile.base_url.clone());
        label(ui, "服务地址");
        if ui
            .text_input(&mut self.base)
            .placeholder("http://127.0.0.1:11434/v1")
            .w_fill()
            .changed()
        {
            self.choices.clear();
            self.secret.clear();
            self.error.clear();
        }
        let base_changed = original_base.is_some_and(|old| old != self.base.trim());
        if editing_keyed {
            label(ui, "API 密钥 · 已保存，不会显示");
            if ui
                .tabs(
                    &mut self.secret_mode,
                    &[
                        (SecretMode::Keep, "保留密钥"),
                        (SecretMode::Replace, "替换密钥"),
                        (SecretMode::Clear, "清除密钥"),
                    ],
                )
                .changed()
            {
                if self.secret_mode != SecretMode::Replace {
                    self.secret.clear();
                }
                self.choices.clear();
                self.error.clear();
            }
            if self.secret_mode == SecretMode::Replace {
                label(ui, "新 API 密钥");
                if ui
                    .text_input(&mut self.secret)
                    .password()
                    .w_fill()
                    .placeholder("输入新密钥；留空将保留现有密钥")
                    .changed()
                {
                    self.choices.clear();
                    self.error.clear();
                }
            }
            if base_changed && self.secret_mode == SecretMode::Keep {
                let danger = ui.theme().danger;
                ui.text("服务地址已变更：旧密钥不会发送到新地址。请选择“替换密钥”并输入新密钥，或选择“清除密钥”。")
                    .text_color(danger)
                    .text_sm()
                    .w_fill();
            } else if self.secret_mode == SecretMode::Clear {
                ui.text("保存后将删除已保存的密钥，改为无密钥访问。")
                    .text_sm()
                    .muted()
                    .w_fill();
            } else if self.secret_mode == SecretMode::Keep {
                ui.text("留空默认保留现有密钥，已保存的密钥不会显示。")
                    .text_sm()
                    .muted()
                    .w_fill();
            } else {
                ui.text("输入新密钥后将替换已保存的密钥。")
                    .text_sm()
                    .muted()
                    .w_fill();
            }
            if ui
                .button("读取模型")
                .outline()
                .disabled(self.base.trim().is_empty())
                .clicked()
            {
                let base = self.base.trim().to_owned();
                let auth = if !self.secret.trim().is_empty() {
                    Some(DiscoverKey::Provided(self.secret.trim().to_owned()))
                } else if self.secret_mode == SecretMode::Clear {
                    Some(DiscoverKey::None)
                } else if base_changed {
                    self.error =
                        "服务地址已变更，请先输入新密钥或选择清除密钥后再读取模型。".into();
                    None
                } else {
                    self.editing
                        .as_ref()
                        .map(|profile| DiscoverKey::Stored(profile.name.clone()))
                };
                if let Some(auth) = auth {
                    *job = Some(Job::Discover { base, auth });
                }
            }
        } else {
            if self.editing.is_some() {
                label(ui, "API 密钥 · 当前未使用，留空保持无密钥");
            } else {
                label(ui, "API 密钥 · 本机服务可留空");
            }
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui
                    .text_input(&mut self.secret)
                    .password()
                    .w_fill()
                    .changed()
                {
                    self.choices.clear();
                    self.error.clear();
                }
                if ui
                    .button("读取模型")
                    .outline()
                    .disabled(self.base.trim().is_empty())
                    .clicked()
                {
                    let auth = if self.secret.trim().is_empty() {
                        DiscoverKey::None
                    } else {
                        DiscoverKey::Provided(self.secret.trim().to_owned())
                    };
                    *job = Some(Job::Discover {
                        base: self.base.trim().to_owned(),
                        auth,
                    });
                }
            });
        }
        label(ui, "模型 ID · 首个为默认，多个用逗号分隔");
        if !self.choices.is_empty() {
            let mut index = 0;
            let mut options = vec![(0, "从服务返回的模型中添加")];
            options.extend(
                self.choices
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (i + 1, id.as_str())),
            );
            if crate::navigation::popup_select!(ui, ui.select(&mut index, &options).w_fill())
                .changed()
                && index != 0
            {
                let mut ids = values(&self.models);
                let id = &self.choices[index - 1];
                if !ids.contains(id) {
                    ids.push(id.clone())
                }
                self.models = ids.join(", ");
            }
        }
        ui.text_input(&mut self.models)
            .w_fill()
            .clearable()
            .placeholder("填写服务提供的模型名称");
        if ui
            .button(if self.advanced {
                "收起更多设置"
            } else {
                "更多设置"
            })
            .ghost()
            .small()
            .clicked()
        {
            self.advanced = !self.advanced;
        }
        if self.advanced {
            label(ui, "可选推理强度 · 留空使用模型默认值");
            let mut chips: Vec<&str> = EFFORT_CHIPS
                .iter()
                .copied()
                .filter(|chip| {
                    values(&self.efforts)
                        .iter()
                        .any(|value| value.as_str() == *chip)
                })
                .collect();
            let changed = ui.multi_toggle_group(&mut chips).small().children(|group| {
                for chip in EFFORT_CHIPS {
                    let _ = group.item(chip, chip);
                }
            });
            if changed {
                let merged = merge_effort_chips(&self.efforts, &chips);
                self.efforts = merged;
            }
            ui.text_input(&mut self.efforts)
                .placeholder("low, medium, high")
                .w_fill();
            ui.checkbox(&mut self.batch, "使用非流式响应");
        }
        ui.text(
            "兼容 Chat Completions。消息、历史和所选附件会发往该地址。密钥单独保存在本机用户目录。",
        )
        .w_fill()
        .text_sm()
        .muted();
    }
    fn apply_scanned(&mut self, item: &Scanned) {
        self.base = item.base.clone();
        self.models = item.models.join(", ");
        self.choices = item.models.clone();
        // A scanned address is another endpoint; never carry a typed key over to it.
        self.secret.clear();
        self.error.clear();
        if self.editing.is_none() && self.name.trim().is_empty() {
            self.name = item.name.clone();
        }
    }

    fn apply_harness(&mut self, info: &aster_protocol::HarnessInfo) {
        if let Some((name, program, args)) = harness_prefill(info) {
            self.program = program;
            self.args = args;
            if self.editing.is_none() && self.name.trim().is_empty() {
                self.name = name;
            }
            // A discovered program is never trusted on the user's behalf.
            self.confirmed = false;
            self.error.clear();
        }
    }

    fn program(&mut self, ui: &mut Ui<'_>, harnesses: &[aster_protocol::HarnessInfo]) {
        let t = ui.theme();
        let installed: Vec<&aster_protocol::HarnessInfo> = harnesses
            .iter()
            .filter(|info| info.installed && !info.path.trim().is_empty())
            .collect();
        if !installed.is_empty() {
            label(ui, "已发现的 Harness");
            let mut index = 0;
            let mut options = vec![(0usize, "选择已发现的 Harness")];
            options.extend(
                installed
                    .iter()
                    .enumerate()
                    .map(|(i, info)| (i + 1, crate::agents::harness_label(info))),
            );
            if crate::navigation::popup_select!(ui, ui.select(&mut index, &options).w_fill())
                .changed()
                && index != 0
            {
                let info = installed[index - 1];
                self.apply_harness(info);
            }
        }
        label(ui, "可执行程序");
        ui.row().gap(6).w_fill().children(|ui| {
            if ui
                .text_input(&mut self.program)
                .placeholder("本机程序的完整路径")
                .w_fill()
                .changed()
            {
                self.confirmed = false;
            }
            if icon(ui, "选择程序", I::FolderOpen) {
                ui.show_file_dialog(
                    "agent-executable",
                    FileDialog::open_file().title("选择受信任的 Agent 程序"),
                );
            }
        });
        label(ui, "启动参数 · 每行一个，不经过 Shell 展开");
        if ui
            .textarea(&mut self.args)
            .mono()
            .w_fill()
            .multiline(3)
            .changed()
        {
            self.confirmed = false;
        }
        ui.text(if self.kind == Kind::Acp {
            "通过标准输入和输出使用 Agent Client Protocol。"
        } else {
            "每轮启动一次。程序从标准输入接收文本，并将回答写入标准输出。"
        })
        .text_sm()
        .muted()
        .w_fill();
        ui.text("程序以你的本机账户运行，有权发起任务的已连接设备也能调用它。只添加可信的 Agent，切勿选择命令解释器。").text_color(t.warning).text_sm().w_fill();
        ui.checkbox(&mut self.confirmed, "我信任此程序，并允许它处理会话请求");
    }

    fn secret_update(&self) -> SecretUpdate {
        if self.kind != Kind::Chat {
            return SecretUpdate::Keep;
        }
        if self
            .editing
            .as_ref()
            .is_some_and(|profile| profile.kind == Kind::Chat && profile.keyed)
            && self.secret_mode == SecretMode::Clear
        {
            return SecretUpdate::Clear;
        }
        let secret = self.secret.trim();
        if secret.is_empty() {
            SecretUpdate::Keep
        } else {
            SecretUpdate::Replace(secret.to_owned())
        }
    }

    fn profile(&self, secret: &SecretUpdate) -> Profile {
        let chat = self.kind == Kind::Chat;
        let keyed = chat
            && match secret {
                SecretUpdate::Keep => self.editing.as_ref().is_some_and(|profile| profile.keyed),
                SecretUpdate::Replace(_) => true,
                SecretUpdate::Clear => false,
            };
        Profile {
            name: self.editing.as_ref().map_or_else(
                || self.name.trim().to_owned(),
                |profile| profile.name.clone(),
            ),
            kind: self.kind,
            base_url: if chat {
                self.base.trim().to_owned()
            } else {
                String::new()
            },
            keyed,
            models: if chat { values(&self.models) } else { vec![] },
            efforts: if chat { values(&self.efforts) } else { vec![] },
            stream: !self.batch,
            program: if chat {
                Default::default()
            } else {
                self.program.trim().into()
            },
            args: if chat {
                Vec::new()
            } else {
                self.args.lines().map(str::to_owned).collect()
            },
        }
    }

    fn form(
        &mut self,
        ui: &mut Ui<'_>,
        key: (&str, u8),
        harnesses: &[aster_protocol::HarnessInfo],
    ) -> Option<Job> {
        let mut job = None;
        let pending = self.receiver.is_some();
        let t = ui.theme();
        let mut close = false;
        let mut remove_request = false;
        let height = (ui.window_size().1 - 222.).clamp(152., 525.);
        let remove = self.removing.is_some();
        let editing = self.editing.is_some();
        let display_name = self.name.clone();
        // The entry decides what this form may create: an Agent never becomes a
        // model endpoint and a provider never becomes a program.
        match self.target {
            Target::Provider => self.kind = Kind::Chat,
            Target::Agent if self.kind == Kind::Chat => self.kind = Kind::Acp,
            Target::Agent => {}
        }
        let kind_caption = match self.kind {
            Kind::Chat => "模型服务",
            Kind::Acp => "ACP",
            Kind::Text => "文本 CLI",
        };
        let noun = self.target.noun();
        let title = if remove {
            format!("移除{noun}")
        } else if editing {
            format!("编辑{noun}")
        } else {
            format!("添加{noun}")
        };
        ui.dialog(key).title(title).children(|ui|{
            crate::navigation::PopupScope::open(ui);
            ui.scroll().w_fill().max_h(height).gap(8).disabled(pending).children(|ui|{
                if let Some(item)=&self.removing {
                    ui.text(&item.name).font_semibold().w_fill();
                    if item.kind==Kind::Chat {
                        ui.text(&item.base_url).mono().text_sm().selectable().w_fill();
                        ui.text(item.models.join("、")).w_fill().line_clamp(5);
                    }else{
                        ui.text(item.program.display().to_string()).mono().text_sm().selectable().w_fill();
                    }
                    ui.text("移除后本机会删除该配置和密钥。原会话记录保留，可分叉至其他 Agent 继续。原名称会保留，避免旧会话被转交给新服务。").w_fill().text_sm().muted();
                    return
                }
                if editing {
                    label(ui,"显示名称");
                    ui.text(&display_name).font_semibold().w_fill();
                    label(ui,"类型");
                    ui.text(kind_caption).w_fill();
                    ui.text("名称和类型不可修改。").w_fill().text_sm().muted();
                } else {
                    if self.target == Target::Agent {
                        if ui.tabs(&mut self.kind,&[(Kind::Acp,"ACP"),(Kind::Text,"文本 CLI")]).changed() {
                            self.confirmed=false;
                            self.error.clear();
                        }
                    } else {
                        ui.text("OpenAI 兼容的模型服务地址。添加后它的模型会出现在使用它的 Agent 的模型菜单里。")
                            .w_fill().text_sm().muted();
                    }
                    label(ui,"显示名称");
                    ui.text_input(&mut self.name).w_fill().placeholder(
                        if self.target == Target::Agent { "为这个 Agent 命名" } else { "为这个模型服务商命名" });
                }
                if self.kind==Kind::Chat{self.chat(ui,&mut job)}else{self.program(ui,harnesses)}
            });
            if !self.error.is_empty(){ui.text(&self.error).text_sm().w_fill().line_clamp(3).text_color(t.danger);}
            ui.row().w_fill().gap(8).items_center().justify_end().children(|ui|{
                if pending {ui.text("处理中…").text_sm().muted();}
                close=ui.button("取消").ghost().disabled(pending).clicked();
                if let Some(item)=&self.removing {
                    if ui.button(format!("移除此{noun}")).danger().disabled(pending).clicked(){
                        job=Some(Job::Remove(item.name.clone()));
                    }
                }else if editing {
                    if ui.button(format!("移除此{noun}…")).danger().disabled(pending).clicked(){
                        remove_request=true;
                    }
                    if ui.button("保存修改").primary().disabled(pending||self.name.trim().is_empty()||
                        if self.kind==Kind::Chat{self.models.trim().is_empty()||self.base.trim().is_empty()}else{!self.confirmed||self.program.trim().is_empty()}).clicked(){
                        let secret=self.secret_update();
                        let profile=self.profile(&secret);
                        if let Some(original)=&self.editing {
                            job=Some(Job::Update{name:original.name.clone(),expected:original.clone(),profile,secret});
                        }
                    }
                }else if ui.button(format!("添加{noun}")).primary().disabled(pending||self.name.trim().is_empty()||
                    if self.kind==Kind::Chat{self.models.trim().is_empty()||self.base.trim().is_empty()}else{!self.confirmed||self.program.trim().is_empty()}).clicked(){
                    let secret=self.secret_update();
                    let profile=self.profile(&secret);
                    let key=match secret{SecretUpdate::Replace(key)=>key,_=>String::new()};
                    job=Some(Job::Add(profile,key));
                }
            });
        });
        if remove_request {
            self.removing = self.editing.clone();
            self.error.clear();
        }
        if close {
            ui.close_dialog(key);
        }
        job
    }
}

impl Desktop {
    pub(crate) fn provider_welcome(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let dark = t.is_dark();
        let (w, h) = ui.window_size();
        let wide = w >= 920. && h >= 560.;
        ui.row()
            .fill()
            .bg(design::app_bg(dark))
            .p(if wide { 28. } else { 14. })
            .gap(28.)
            .items_center()
            .justify_center()
            .children(|ui| {
                let left_width = if wide {
                    (w * 0.42).clamp(380., 500.)
                } else {
                    (w - 48.).max(240.)
                };
                ui.column()
                    .w(left_width)
                    .h_fill()
                    .children(|ui| self.provider_welcome_left(ui, wide));
                if wide {
                    self.provider_welcome_art(ui, dark, t.accent);
                }
            });
    }

    fn provider_welcome_left(&mut self, ui: &mut Ui<'_>, wide: bool) {
        let t = ui.theme();
        let dark = t.is_dark();
        ui.scroll()
            .w_fill()
            .fill()
            .items_center()
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(480.)
                    .gap(16)
                    .py(if wide { 24. } else { 8. })
                    .children(|ui| {
                        self.provider_welcome_steps(ui, t);
                        ui.column().gap(8).w_fill().children(|ui| {
                            ui.text("添加第一个 Agent")
                                .text_size(26)
                                .font_semibold()
                                .letter_spacing(-0.4);
                            ui.text(
                                "Agent 是这台电脑上的一个程序；模型服务商是它用的模型地址。两者分开添加。",
                            )
                            .text_sm()
                            .muted()
                            .line_height(21)
                            .w_fill();
                        });
                        self.provider_welcome_harnesses(ui, t, dark);
                        ui.text(if self.provider_access().is_some() {
                            "添加 Agent 后，就可以在这台电脑上开始会话。"
                        } else {
                            "如需切换电脑，请前往「设置 → 电脑」。"
                        })
                        .text_size(11.5)
                        .muted()
                        .line_height(18)
                        .w_fill();
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            if self.provider_access().is_some() {
                                let mut theme = design::soft_primary_theme(t, true, dark);
                                theme.radius = 10.;
                                theme.control_height = 32.;
                                if ui.with_theme(theme, |ui| {
                                    ui.button("添加 Agent").primary().icon(I::Plus).clicked()
                                }) {
                                    self.local_agent_settings(ui, None);
                                }
                                if ui.button("配置模型服务商").ghost().clicked() {
                                    self.provider_settings(ui, None);
                                }
                            }
                        });
                    });
            });
    }

    fn provider_welcome_steps(&self, ui: &mut Ui<'_>, t: cpui::Theme) {
        ui.row().items_center().gap(4).children(|ui| {
            for (bw, active) in [(24i32, false), (24, false), (34, true)] {
                let color = if active {
                    t.accent
                } else {
                    t.border_strong.alpha(0.35)
                };
                ui.canvas(bw, 3).paint(move |p| {
                    p.rounded(cpui::Rect::new(0., 0., bw as f32, 3.), 1.5, color);
                });
            }
            ui.text("首次使用 · 智能体设置").text_sm().muted();
        });
    }

    fn provider_welcome_harnesses(&mut self, ui: &mut Ui<'_>, t: cpui::Theme, dark: bool) {
        let disconnected = self.offline;
        ui.column()
            .w_fill()
            .bg(design::chip_bg(dark))
            .rounded(14)
            .p(14)
            .gap(10)
            .children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text("本机 Harness").text_sm().font_semibold().w_fill();
                    if !self.offline
                        && ui
                            .button("重新加载环境")
                            .small()
                            .ghost()
                            .icon(I::Refresh)
                            .clicked()
                    {
                        self.dispatch(Action::Rescan);
                    }
                });
                if disconnected {
                    ui.text("主机已断开，当前显示的是上次发现的 Harness。重新连接后才能刷新。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    if ui.button("连接主机").small().outline().clicked() {
                        self.open_computers();
                    }
                } else if self.view.harnesses.is_empty() {
                    ui.text("尚未发现可用的 Harness。安装后重新扫描，或添加自定义程序。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    let mut items = crate::agents::harness_groups(&self.view.harnesses);
                    items.sort_by(|a, b| {
                        let a_installed = self.view.harnesses[a.representative].installed;
                        let b_installed = self.view.harnesses[b.representative].installed;
                        (!a_installed, &a.label).cmp(&(!b_installed, &b.label))
                    });
                    let indices: Vec<usize> = items
                        .into_iter()
                        .take(4)
                        .map(|group| group.representative)
                        .collect();
                    for index in indices {
                        let info = self.view.harnesses[index].clone();
                        self.provider_welcome_harness_row(ui, &info, t, dark);
                    }
                }
                if ui
                    .button("查看 Harness 目录与安装方式")
                    .small()
                    .ghost()
                    .w_fill()
                    .clicked()
                {
                    self.open_fleet_view(crate::agents::FleetView::Harness);
                }
            });
    }

    fn provider_welcome_harness_row(
        &mut self,
        ui: &mut Ui<'_>,
        info: &aster_protocol::HarnessInfo,
        t: cpui::Theme,
        dark: bool,
    ) {
        let icon_bg = design::chip_bg(dark);
        let icon_color = if info.installed {
            t.accent
        } else {
            t.muted_foreground
        };
        let mut install_target: Option<String> = None;
        ui.row()
            .w_fill()
            .gap(10)
            .items_center()
            .bg(design::composer_card(dark))
            .rounded(10)
            .p(9)
            .children(|ui| {
                ui.row()
                    .w(32)
                    .h(32)
                    .items_center()
                    .justify_center()
                    .bg(icon_bg)
                    .rounded(8)
                    .children(|ui| {
                        ui.icon(if info.installed { I::Terminal } else { I::Cpu })
                            .size(16)
                            .text_color(icon_color);
                    });
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(crate::agents::harness_label(info))
                        .text_sm()
                        .font_medium()
                        .truncate();
                    let sub = if info.version.is_empty() {
                        info.protocol.clone()
                    } else {
                        format!("v{}", info.version)
                    };
                    ui.text(sub).text_size(11).muted().truncate();
                });
                if info.installed {
                    ui.text("已安装").text_sm().text_color(t.success);
                } else {
                    ui.text("未安装").text_sm().muted();
                    if ui
                        .button("安装方式")
                        .small()
                        .ghost()
                        .tooltip("查看安装说明；Aster 不会自动安装软件")
                        .clicked()
                    {
                        install_target = Some(info.id.clone());
                    }
                }
            });
        if let Some(id) = install_target {
            self.open_harness_detail(&id);
        }
    }

    fn provider_welcome_art(&self, ui: &mut Ui<'_>, dark: bool, accent: cpui::Color) {
        let t = ui.theme();
        let card = design::composer_card(dark);
        let line_strong = t.border_strong.alpha(0.4);
        let line_soft = t.border_strong.alpha(0.24);
        ui.column()
            .w_fill()
            .h(400.)
            .bg(if dark {
                cpui::Color::hex(0x182130)
            } else {
                cpui::Color::hex(0xeff4fc)
            })
            .rounded(20)
            .items_center()
            .justify_center()
            .children(|ui| {
                ui.canvas(330, 280).paint(move |p| {
                    p.rounded(cpui::Rect::new(28., 34., 236., 112.), 16., card.alpha(0.75));
                    p.rounded(cpui::Rect::new(52., 58., 92., 10.), 5., accent.alpha(0.35));
                    p.rounded(cpui::Rect::new(52., 82., 176., 8.), 4., line_strong);
                    p.rounded(cpui::Rect::new(52., 102., 140., 8.), 4., line_soft);
                    p.rounded(cpui::Rect::new(62., 126., 232., 112.), 16., card);
                    p.rounded(cpui::Rect::new(82., 148., 168., 9.), 4.5, line_strong);
                    p.rounded(cpui::Rect::new(82., 170., 112., 7.), 3.5, line_soft);
                    p.rounded(cpui::Rect::new(82., 204., 96., 18.), 9., accent.alpha(0.14));
                    p.rounded(cpui::Rect::new(257., 202., 22., 22.), 11., accent);
                    p.rounded(cpui::Rect::new(36., 210., 116., 40.), 12., card);
                    p.rounded(cpui::Rect::new(52., 224., 12., 12.), 6., t.success);
                    p.rounded(cpui::Rect::new(74., 225., 58., 9.), 4.5, line_strong);
                });
                ui.text("本地运行 · 权限可控 · 随时审批")
                    .text_sm()
                    .muted()
                    .text_size(12);
            });
    }

    pub(crate) fn provider_access(&self) -> Option<&Local> {
        self.local_agents.as_ref().filter(|_| {
            !self.offline
                && self.view.role == Role::Admin
                && self.managed_address.as_deref() == Some(&self.address)
        })
    }
    pub(crate) fn local_form_denied(&self, what: &str) -> String {
        if self.view.role != Role::Admin {
            format!("{what}配置仅管理员可用。")
        } else if self.managed_address.as_deref() != Some(&self.address) {
            format!("远程主机的{what}请在该主机的配置文件中管理。")
        } else {
            format!("主机尚未连接，暂时无法配置{what}。")
        }
    }

    fn open_local_form(
        &mut self,
        ui: &mut Ui<'_>,
        local: Local,
        profile: Option<Profile>,
        target: Target,
    ) {
        if self.provider_form.receiver.is_some() {
            return;
        }
        self.provider_form = match profile {
            Some(profile) => Editor {
                target,
                kind: profile.kind,
                name: profile.name.clone(),
                base: profile.base_url.clone(),
                models: profile.models.join(", "),
                efforts: profile.efforts.join(", "),
                batch: !profile.stream,
                program: profile.program.display().to_string(),
                args: profile.args.join("\n"),
                confirmed: profile.kind != Kind::Chat,
                editing: Some(profile),
                ..Default::default()
            },
            None => {
                let mut form = Editor {
                    target,
                    kind: if target == Target::Provider {
                        Kind::Chat
                    } else {
                        Kind::Acp
                    },
                    base: if target == Target::Provider {
                        "http://127.0.0.1:11434/v1".into()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                };
                // A new provider starts with one local scan; the user can scan again.
                if target == Target::Provider && !form.scanned {
                    form.scanned = true;
                    form.start(ui, local, Job::Scan);
                }
                form
            }
        };
        ui.open_dialog((self.provider_form.target.dialog_id(), self.pane));
    }

    /// Entry for a local Agent: a discovered Harness or a custom program.
    /// Editing a model endpoint routes to the provider entry instead.
    pub(crate) fn local_agent_settings(&mut self, ui: &mut Ui<'_>, agent: Option<&str>) {
        let Some(local) = self.provider_access().cloned() else {
            self.error = self.local_form_denied("本机 Agent");
            return;
        };
        let profile = agent.and_then(|name| local.profile(name));
        // Editing always opens the entry that owns the stored profile.
        let target = profile
            .as_ref()
            .map_or(Target::Agent, |p| Target::of(p.kind));
        self.open_local_form(ui, local, profile, target);
    }

    /// Entry for a model endpoint. Editing a local Agent routes to the Agent entry.
    pub(crate) fn provider_settings(&mut self, ui: &mut Ui<'_>, name: Option<&str>) {
        let Some(local) = self.provider_access().cloned() else {
            self.error = self.local_form_denied("模型服务商");
            return;
        };
        let profile = name.and_then(|name| local.profile(name));
        let target = profile
            .as_ref()
            .map_or(Target::Provider, |p| Target::of(p.kind));
        self.open_local_form(ui, local, profile, target);
    }
    pub(crate) fn provider_dialog_open(&self, ui: &Ui<'_>) -> bool {
        ui.is_dialog_open((self.provider_form.target.dialog_id(), self.pane))
    }

    pub(crate) fn provider_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = (self.provider_form.target.dialog_id(), self.pane);
        let opened = ui.is_dialog_open(key);
        if !opened && self.provider_form.receiver.is_none() {
            if !self.provider_form.secret.is_empty() {
                self.provider_form = Editor::default();
            }
            return;
        }
        let Some(local) = self.provider_access().cloned() else {
            self.provider_form = Editor::default();
            ui.close_dialog(key);
            return;
        };
        let harnesses: Vec<aster_protocol::HarnessInfo> = self
            .view
            .harnesses
            .iter()
            .filter(|info| info.installed)
            .cloned()
            .collect();
        let form = &mut self.provider_form;
        if let Some(rx) = &form.receiver {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => (),
                result => {
                    form.receiver = None;
                    match result {
                        Ok(Ok(Outcome::Models(models))) => {
                            fill_models(&mut form.models, &models);
                            form.choices = models;
                        }
                        Ok(Ok(Outcome::Scanned(found))) => {
                            form.found = found;
                            form.scanned = true;
                        }
                        Ok(Ok(changed)) => {
                            ui.close_dialog(key);
                            if let Outcome::Added(name) = &changed
                                && self.view.active.is_none()
                            {
                                self.agent.clone_from(name);
                                self.new_project.clear();
                            }
                            let updated = match &changed {
                                Outcome::Updated(name) => Some(name.clone()),
                                _ => None,
                            };
                            let target = form.target;
                            self.provider_form = Editor::default();
                            if let Some(name) = &updated {
                                self.reset_agent_models(name);
                            }
                            self.dispatch(Action::Refresh);
                            let noun = target.noun();
                            self.notice = match changed {
                                Outcome::Removed => format!("已移除{noun}。"),
                                Outcome::Added(_) => {
                                    if target == Target::Agent {
                                        "已添加本机 Agent。可以开始会话了。".to_owned()
                                    } else {
                                        format!("已添加{noun}。它的模型现在可以选择了。")
                                    }
                                }
                                Outcome::Updated(_) => {
                                    format!(
                                        "已保存{noun}配置。新提交的任务使用新配置；正在运行的进程不会重启，已排队任务可能需要重新提交。"
                                    )
                                }
                                Outcome::Models(_) => "已读取模型列表。".to_owned(),
                                Outcome::Scanned(_) => "已扫描本机服务。".to_owned(),
                            };
                            return;
                        }
                        Ok(Err(e)) => form.error = e.to_string(),
                        Err(_) => form.error = "配置操作意外中止。".into(),
                    }
                }
            }
        }
        if !opened {
            return;
        }
        if ui
            .input()
            .shortcuts
            .contains(&Shortcut::command(cpui::Key::Enter))
        {
            ui.take_key(cpui::Key::Enter);
        }
        if let Some([path]) = ui.file_dialog_result("agent-executable")
            && let Some(path) = path.to_str()
        {
            form.program = path.into();
            form.confirmed = false;
        }
        if let Some(job) = form.form(ui, key, &harnesses) {
            form.start(ui, local, job);
        }
    }
}

#[cfg(test)]
mod welcome_tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn welcome_app() -> Desktop {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.page = Page::Thread;
        app.view.harnesses = vec![
            aster_protocol::HarnessInfo {
                id: "pi".into(),
                label: "Pi（RPC）".into(),
                command: "pi".into(),
                protocol: "pi-rpc".into(),
                provider: "Pi".into(),
                supported: true,
                installed: true,
                version: "1.12.0".into(),
                path: "/usr/local/bin/pi".into(),
                install_hint: "安装 pi".into(),
            },
            aster_protocol::HarnessInfo {
                id: "claude".into(),
                label: "Claude Code".into(),
                command: "claude".into(),
                protocol: "acp".into(),
                provider: "Anthropic".into(),
                supported: true,
                installed: false,
                version: String::new(),
                path: String::new(),
                install_hint: "安装 Claude Code".into(),
            },
        ];
        app
    }

    struct WelcomeOnly(Desktop);

    impl cpui::App for WelcomeOnly {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.provider_welcome(ui);
        }
    }

    struct SettingsProbe(Desktop, bool);

    impl cpui::App for SettingsProbe {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.1 {
                self.0.provider_settings(ui, None);
                self.1 = false;
            }
        }
    }

    #[test]
    fn provider_welcome_lists_real_harnesses_without_unauthorized_add_button() {
        let mut window = Harness::with(Setup::new().size(1100, 700), WelcomeOnly(welcome_app()));
        window.frame();
        assert!(window.find(TestRole::Button, "连接其他主机").is_none());
        assert!(window.find(TestRole::Button, "添加 Agent").is_none());
        assert!(
            window
                .all(TestRole::Label)
                .iter()
                .any(|l| l.name() == Some("Pi"))
        );
        assert!(
            window
                .all(TestRole::Label)
                .iter()
                .any(|l| l.name() == Some("已安装"))
        );
        assert!(
            window
                .all(TestRole::Label)
                .iter()
                .any(|l| l.name() == Some("未安装"))
        );

        let mut narrow = Harness::with(
            Setup::new().size(560, 480).theme(design::theme(true)),
            WelcomeOnly(welcome_app()),
        );
        narrow.app.0.dark = true;
        narrow.frame();
        assert!(narrow.find(TestRole::Button, "连接其他主机").is_none());
    }

    struct WelcomeThenAgents(Desktop);

    impl cpui::App for WelcomeThenAgents {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.0.page == Page::Agents {
                self.0.agents(ui);
            } else {
                self.0.provider_welcome(ui);
            }
        }
    }

    #[test]
    fn uninstalled_harness_install_method_deep_links_to_install_instructions() {
        let mut window = Harness::with(
            Setup::new().size(1100, 700),
            WelcomeThenAgents(welcome_app()),
        );
        window.frame();
        window.click(TestRole::Button, "安装方式");
        window.frame();
        assert_eq!(window.app.0.page, Page::Agents);
        assert_eq!(window.app.0.fleet.view, crate::agents::FleetView::Harness);
        assert_eq!(
            window.app.0.fleet.detail,
            Some(crate::agents::FleetDetail::Harness("claude".into()))
        );
        assert!(window.find(TestRole::Dialog, "安装方式").is_none());
        assert!(
            window
                .all(TestRole::Label)
                .iter()
                .any(|label| label.name() == Some("安装 Claude Code"))
        );
    }

    #[test]
    fn welcome_harness_directory_entry_opens_harness_catalog_view() {
        let mut window = Harness::with(Setup::new().size(1100, 700), WelcomeOnly(welcome_app()));
        window.frame();
        window.click(TestRole::Button, "查看 Harness 目录与安装方式");
        assert_eq!(window.app.0.page, Page::Agents);
        assert_eq!(window.app.0.fleet.view, crate::agents::FleetView::Harness);
        assert!(window.app.0.fleet.detail.is_none());
    }

    #[test]
    fn disconnected_welcome_offers_a_reconnect_path() {
        let mut app = welcome_app();
        app.offline = true;
        let mut window = Harness::with(Setup::new().size(1100, 700), WelcomeOnly(app));
        window.frame();
        assert!(window.find(TestRole::Button, "重新扫描").is_none());
        window.click(TestRole::Button, "连接主机");
        assert!(window.app.0.settings_open);
        assert_eq!(window.app.0.settings_tab, "hosts");
    }

    #[test]
    fn provider_settings_without_access_sets_actionable_error() {
        let mut app = welcome_app();
        app.view.role = Role::Operator;
        let mut window = Harness::with(Setup::new().size(1000, 700), SettingsProbe(app, false));
        window.frame();
        window.app.1 = true;
        window.frame();
        assert!(!window.app.0.error.is_empty());
        assert!(window.find(TestRole::Dialog, "添加模型服务商").is_none());
        assert!(window.find(TestRole::Dialog, "添加本机 Agent").is_none());
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn harness_info(
        id: &str,
        label: &str,
        path: &str,
        installed: bool,
    ) -> aster_protocol::HarnessInfo {
        aster_protocol::HarnessInfo {
            id: id.into(),
            label: label.into(),
            command: id.into(),
            protocol: "acp".into(),
            provider: "Pi".into(),
            supported: true,
            installed,
            version: "1.12.0".into(),
            path: path.into(),
            install_hint: "安装".into(),
        }
    }

    fn scanned() -> Scanned {
        Scanned {
            base: "http://127.0.0.1:1234/v1".into(),
            models: vec!["alpha".into(), "beta".into()],
            name: "本机模型服务 1234".into(),
        }
    }

    struct FormProbe(Editor, Vec<aster_protocol::HarnessInfo>);

    impl cpui::App for FormProbe {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let key = (self.0.target.dialog_id(), 0u8);
            ui.open_dialog(key);
            let _ = self.0.form(ui, key, &self.1);
        }
    }

    /// Serves `count` identical `/v1/models` replies and returns what each request asked for.
    fn serve_models(count: usize, body: String) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut seen = Vec::new();
            for _ in 0..count {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                loop {
                    let read = socket.read(&mut buffer).unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&request).to_lowercase());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes());
                let _ = socket.flush();
            }
            seen
        });
        (format!("http://{addr}/v1"), handle)
    }

    #[tokio::test]
    async fn scan_reads_loopback_models_without_credentials_and_deduplicates() {
        let body =
            r#"{"data":[{"id":"alpha"},{"id":"beta"},{"id":"alpha"},{"id":"  "}]}"#.to_owned();
        let (base, server) = serve_models(2, body);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_base = format!("http://{}/v1", closed.local_addr().unwrap());
        drop(closed);
        let found = scan_bases(vec![base.clone(), base.clone(), closed_base]).await;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].base, base);
        assert_eq!(found[0].models, ["alpha", "beta"]);
        assert_eq!(found[0].name, suggested_name(&base));
        let requests = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(requests.len(), 2);
        for request in &requests {
            assert!(request.starts_with("get /v1/models"), "{request}");
            assert!(!request.contains("authorization"), "{request}");
            assert!(!request.contains("api-key"), "{request}");
        }
    }

    #[tokio::test]
    async fn scan_drops_a_reply_over_the_response_limit() {
        let filler = "x".repeat(SCAN_LIMIT + 1024);
        let (base, server) = serve_models(1, format!(r#"{{"data":[{{"id":"{filler}"}}]}}"#));
        assert!(scan_bases(vec![base]).await.is_empty());
        let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    }

    #[test]
    fn environment_endpoints_are_normalized_and_unsafe_ones_rejected() {
        assert_eq!(
            normalize_env_base("127.0.0.1:11434").as_deref(),
            Some("http://127.0.0.1:11434/v1")
        );
        assert_eq!(
            normalize_env_base("http://localhost:1234/v1").as_deref(),
            Some("http://localhost:1234/v1")
        );
        assert_eq!(
            normalize_env_base("https://gateway.example/api").as_deref(),
            Some("https://gateway.example/api/v1")
        );
        // A remote endpoint may be typed and read on demand, but opening the
        // form never probes it on the user's behalf.
        assert!(!is_loopback_base("https://gateway.example/api/v1"));
        assert!(is_loopback_base("http://127.0.0.1:11434/v1"));
        assert!(is_loopback_base("http://localhost:1234/v1"));
        assert!(is_loopback_base("http://[::1]:8080/v1"));
        assert!(validate_url("http://example.com/v1").is_err());
        for bad in [
            "http://example.com:11434",
            "https://name:secret@example.com/v1",
            "https://example.com/v1?key=1",
            "file:///v1",
            "not a url",
            "",
        ] {
            assert!(normalize_env_base(bad).is_none(), "{bad}");
        }
        for base in local_candidates() {
            assert!(validate_url(&base).is_ok(), "{base}");
        }
        for port in SCAN_PORTS {
            assert!(
                local_candidates().contains(&format!("http://127.0.0.1:{port}/v1")),
                "{port}"
            );
        }
    }

    #[test]
    fn a_read_model_list_fills_only_an_empty_field() {
        let mut empty = String::new();
        fill_models(&mut empty, &["alpha".into(), "beta".into()]);
        assert_eq!(empty, "alpha, beta");
        let mut typed = "custom".to_owned();
        fill_models(&mut typed, &["alpha".into()]);
        assert_eq!(typed, "custom");
    }

    #[test]
    fn effort_chips_toggle_the_standard_values_and_keep_custom_ones() {
        assert_eq!(merge_effort_chips("", &["low"]), "low");
        assert_eq!(
            merge_effort_chips("low, medium, xhigh", &["medium"]),
            "medium, xhigh"
        );
        assert_eq!(
            merge_effort_chips("xhigh", &["low", "high"]),
            "xhigh, low, high"
        );
        assert_eq!(merge_effort_chips("low", &[]), "");
    }

    #[test]
    fn a_discovered_harness_prefills_program_and_args_but_never_trust() {
        let info = harness_info("pi", "Pi（RPC）", "/usr/local/bin/pi", true);
        let mut editor = Editor {
            kind: Kind::Acp,
            confirmed: true,
            ..Default::default()
        };
        editor.apply_harness(&info);
        assert_eq!(editor.program, "/usr/local/bin/pi");
        assert_eq!(editor.args, "--mode\nrpc");
        assert_eq!(editor.name, "Pi");
        assert!(!editor.confirmed);

        let mut named = Editor {
            kind: Kind::Text,
            name: "我的 CLI".into(),
            ..Default::default()
        };
        named.apply_harness(&info);
        assert_eq!(named.name, "我的 CLI");
        assert!(!named.confirmed);

        let mut skipped = Editor {
            kind: Kind::Acp,
            ..Default::default()
        };
        skipped.apply_harness(&harness_info("pi", "Pi（RPC）", "", false));
        assert!(skipped.program.is_empty());
        assert!(skipped.args.is_empty());
    }

    #[test]
    fn clicking_a_scanned_service_fills_base_models_and_a_suggested_name() {
        let editor = Editor {
            target: Target::Provider,
            found: vec![scanned()],
            scanned: true,
            ..Default::default()
        };
        let mut window = Harness::with(Setup::new().size(1000, 900), FormProbe(editor, vec![]));
        window.frame();
        assert!(window.find(TestRole::Button, "扫描本机服务").is_some());
        window.click(TestRole::Button, "http://127.0.0.1:1234/v1（2 个模型）");
        window.frame();
        assert_eq!(window.app.0.base, "http://127.0.0.1:1234/v1");
        assert_eq!(window.app.0.models, "alpha, beta");
        assert_eq!(window.app.0.choices, ["alpha", "beta"]);
        assert_eq!(window.app.0.name, "本机模型服务 1234");
    }

    #[test]
    fn a_scanned_service_keeps_a_name_the_user_already_typed() {
        let editor = Editor {
            target: Target::Provider,
            name: "我的服务".into(),
            secret: "typed-key".into(),
            found: vec![scanned()],
            scanned: true,
            ..Default::default()
        };
        let mut window = Harness::with(Setup::new().size(1000, 900), FormProbe(editor, vec![]));
        window.frame();
        window.click(TestRole::Button, "http://127.0.0.1:1234/v1（2 个模型）");
        window.frame();
        assert_eq!(window.app.0.name, "我的服务");
        assert_eq!(window.app.0.base, "http://127.0.0.1:1234/v1");
        assert!(window.app.0.secret.is_empty());
    }

    #[test]
    fn the_two_entries_never_offer_each_other() {
        // The Agent entry: programs only, no endpoint fields and no scan.
        let agent = Harness::with(
            Setup::new().size(1000, 900),
            FormProbe(
                Editor::default(),
                vec![harness_info("pi", "Pi", "/bin/pi", true)],
            ),
        );
        let mut agent = agent;
        agent.frame();
        assert!(agent.find(TestRole::Dialog, "添加本机 Agent").is_some());
        assert!(agent.find(TestRole::Button, "扫描本机服务").is_none());
        assert!(agent.find(TestRole::Button, "读取模型").is_none());
        assert!(agent.find(TestRole::Button, "选择程序").is_some());
        assert!(agent.app.0.kind == Kind::Acp);

        // The provider entry: an endpoint only, no program and no kind tabs.
        let mut provider = Harness::with(
            Setup::new().size(1000, 900),
            FormProbe(
                Editor {
                    target: Target::Provider,
                    kind: Kind::Acp,
                    ..Default::default()
                },
                vec![harness_info("pi", "Pi", "/bin/pi", true)],
            ),
        );
        provider.frame();
        assert!(provider.find(TestRole::Dialog, "添加模型服务商").is_some());
        assert!(provider.find(TestRole::Button, "扫描本机服务").is_some());
        assert!(provider.find(TestRole::Button, "选择程序").is_none());
        assert!(provider.app.0.kind == Kind::Chat);
    }

    #[test]
    fn editing_routes_to_the_entry_that_owns_the_profile() {
        assert_eq!(Target::of(Kind::Chat), Target::Provider);
        assert_eq!(Target::of(Kind::Acp), Target::Agent);
        assert_eq!(Target::of(Kind::Text), Target::Agent);
        assert_eq!(Target::Agent.dialog_id(), "local-agent");
        assert_eq!(Target::Provider.dialog_id(), "local-provider");
    }
}
