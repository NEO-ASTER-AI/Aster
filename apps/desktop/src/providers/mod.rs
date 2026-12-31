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
use storage::{Kind, Profile, validate_secret, validate_url};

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

enum Job {
    Discover(String, String),
    Add(Profile, String),
    Remove(String),
}
enum Outcome {
    Models(Vec<String>),
    Added(String),
    Removed,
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
    removing: Option<Profile>,
    error: String,
    receiver: Option<Receiver<Result<Outcome>>>,
}
impl Editor {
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
                                Job::Discover(base, key) => {
                                    Outcome::Models(discover(base, key).await?)
                                }
                                Job::Add(spec, key) => {
                                    Outcome::Added(local.install(spec, key).await?)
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
        label(ui, "服务地址");
        if ui
            .text_input(&mut self.base)
            .placeholder("http://127.0.0.1:11434/v1")
            .w_fill()
            .changed()
        {
            self.choices.clear();
            self.secret.clear();
        }
        label(ui, "API 密钥 · 本机服务可留空");
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            if ui
                .text_input(&mut self.secret)
                .password()
                .w_fill()
                .changed()
            {
                self.choices.clear();
            }
            if ui
                .button("读取模型")
                .outline()
                .disabled(self.base.trim().is_empty())
                .clicked()
            {
                *job = Some(Job::Discover(
                    self.base.trim().to_owned(),
                    self.secret.trim().to_owned(),
                ));
            }
        });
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

    fn profile(&self) -> Profile {
        let chat = self.kind == Kind::Chat;
        Profile {
            name: self.name.trim().to_owned(),
            kind: self.kind,
            base_url: if chat {
                self.base.trim().to_owned()
            } else {
                String::new()
            },
            keyed: chat && !self.secret.trim().is_empty(),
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
        let height = (ui.window_size().1 - 222.).clamp(152., 525.);
        let remove = self.removing.is_some();
        ui.dialog(key).title(if remove{"本机 Agent 设置"}else{"添加本机 Agent"}).children(|ui|{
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
                if ui.tabs(&mut self.kind,&[(Kind::Chat,"模型服务"),(Kind::Acp,"ACP"),(Kind::Text,"文本 CLI")]).changed() {
                    self.confirmed=false;
                    self.error.clear();
                }
                label(ui,"显示名称");
                ui.text_input(&mut self.name).w_fill().placeholder("为这个 Agent 命名");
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
                }else if ui.button("添加 Agent").primary().disabled(pending||self.name.trim().is_empty()||
                    if self.kind==Kind::Chat{self.models.trim().is_empty()||self.base.trim().is_empty()}else{!self.confirmed||self.program.trim().is_empty()}).clicked(){
                    let secret=if self.kind==Kind::Chat{self.secret.trim().to_owned()}else{String::new()};
                    job=Some(Job::Add(self.profile(),secret));
                }
            });
        });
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
        let removing = agent.and_then(|name| local.profile(name));
        self.provider_form = Editor {
            base: "http://127.0.0.1:11434/v1".into(),
            removing,
            ..Default::default()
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
                            self.provider_form = Editor::default();
                            self.dispatch(Action::Refresh);
                            self.notice = if matches!(changed, Outcome::Removed) {
                                "已移除本机 Agent。"
                            } else {
                                "已添加本机 Agent。可以开始会话了。"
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
