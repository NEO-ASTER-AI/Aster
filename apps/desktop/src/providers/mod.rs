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

#[derive(Default)]
pub struct Editor {
    kind: Kind,
    name: String,
    base: String,
    secret: String,
    models: String,
    efforts: String,
    batch: bool,
    choices: Vec<String>,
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
            if ui.select(&mut index, &options).w_fill().changed() && index != 0 {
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
    fn program(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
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

    fn form(&mut self, ui: &mut Ui<'_>, key: (&str, u8)) -> Option<Job> {
        let mut job = None;
        let pending = self.receiver.is_some();
        let t = ui.theme();
        let mut close = false;
        let mut remove_request = false;
        let height = (ui.window_size().1 - 222.).clamp(152., 525.);
        let remove = self.removing.is_some();
        let editing = self.editing.is_some();
        let display_name = self.name.clone();
        let kind_caption = match self.kind {
            Kind::Chat => "模型服务",
            Kind::Acp => "ACP",
            Kind::Text => "文本 CLI",
        };
        let title = if remove {
            "移除本机 Agent"
        } else if editing {
            "编辑本机 Agent"
        } else {
            "添加本机 Agent"
        };
        ui.dialog(key).title(title).children(|ui|{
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
                    if ui.tabs(&mut self.kind,&[(Kind::Chat,"模型服务"),(Kind::Acp,"ACP"),(Kind::Text,"文本 CLI")]).changed() {
                        self.confirmed=false;
                        self.error.clear();
                    }
                    label(ui,"显示名称");
                    ui.text_input(&mut self.name).w_fill().placeholder("为这个 Agent 命名");
                }
                if self.kind==Kind::Chat{self.chat(ui,&mut job)}else{self.program(ui)}
            });
            if !self.error.is_empty(){ui.text(&self.error).text_sm().w_fill().line_clamp(3).text_color(t.danger);}
            ui.row().w_fill().gap(8).items_center().justify_end().children(|ui|{
                if pending {ui.text("处理中…").text_sm().muted();}
                close=ui.button("取消").ghost().disabled(pending).clicked();
                if let Some(item)=&self.removing {
                    if ui.button("移除此 Agent").danger().disabled(pending).clicked(){
                        job=Some(Job::Remove(item.name.clone()));
                    }
                }else if editing {
                    if ui.button("移除此 Agent…").danger().disabled(pending).clicked(){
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
                }else if ui.button("添加 Agent").primary().disabled(pending||self.name.trim().is_empty()||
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
        ui.column()
            .fill()
            .p(24)
            .items_center()
            .justify_center()
            .gap(14)
            .children(|ui| {
                ui.image(logo()).size(44, 44).alt("Aster");
                ui.text("添加第一个 Agent").text_size(20).font_semibold();
                ui.text("连接模型服务，或选择这台电脑上的 ACP 或命令行助手。")
                    .text_sm()
                    .muted();
                ui.row().items_center().gap(10).children(|ui| {
                    if ui.button("添加 Agent").icon(I::Plus).primary().clicked() {
                        self.provider_settings(ui, None);
                    }
                    if ui.button("连接其他主机").outline().clicked() {
                        self.open(Page::Hosts);
                    }
                });
            });
    }

    pub(crate) fn provider_access(&self) -> Option<&Local> {
        self.local_agents.as_ref().filter(|_| {
            !self.offline
                && self.view.role == Role::Admin
                && self.managed_address.as_deref() == Some(&self.address)
        })
    }
    pub(crate) fn provider_settings(&mut self, ui: &mut Ui<'_>, agent: Option<&str>) {
        let Some(local) = self.provider_access() else {
            return;
        };
        if self.provider_form.receiver.is_some() {
            return;
        }
        self.provider_form = match agent {
            Some(name) => {
                let Some(profile) = local.profile(name) else {
                    return;
                };
                Editor {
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
                }
            }
            None => Editor {
                base: "http://127.0.0.1:11434/v1".into(),
                ..Default::default()
            },
        };
        ui.open_dialog(("local-provider", self.pane));
    }
    pub(crate) fn provider_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("local-provider", self.pane);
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
        let form = &mut self.provider_form;
        if let Some(rx) = &form.receiver {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => (),
                result => {
                    form.receiver = None;
                    match result {
                        Ok(Ok(Outcome::Models(models))) => {
                            form.choices = models;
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
                            self.provider_form = Editor::default();
                            if let Some(name) = &updated {
                                self.reset_agent_models(name);
                            }
                            self.dispatch(Action::Refresh);
                            self.notice = match changed {
                                Outcome::Removed => "已移除本机 Agent。",
                                Outcome::Added(_) => "已添加本机 Agent。可以开始会话了。",
                                Outcome::Updated(_) => {
                                    "已保存本机 Agent 配置。新提交的任务使用新配置；正在运行的进程不会重启，已排队任务可能需要重新提交。"
                                }
                                Outcome::Models(_) => "已读取模型列表。",
                            }
                            .into();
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
        if let Some(job) = form.form(ui, key) {
            form.start(ui, local, job);
        }
    }
}
