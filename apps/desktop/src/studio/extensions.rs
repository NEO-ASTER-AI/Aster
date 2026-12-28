use super::*;
use aster_protocol::{ExtensionAction as Op, Package, Routine, Tool};

fn ext(action: Op) -> Call {
    Call::Extension { action }
}
#[derive(Default)]
pub(super) struct Extensions {
    catalog: Vec<Package>,
    expand: String,
    input: String,
    routines: Vec<Routine>,
    name: String,
    prompt: String,
    interval: usize,
    key: Option<(String, String)>,
    servers: Vec<String>,
    server: String,
    tools: Vec<Tool>,
    selected: usize,
    arguments: String,
    result: String,
    remove: Option<String>,
}
impl Extensions {
    pub(super) fn receive(&mut self, op: Op, reply: Reply) -> Vec<Call> {
        match reply {
            Reply::Catalog(items) => self.catalog = items,
            Reply::Routines(items) => {
                if matches!(op, Op::Create { .. }) {
                    self.name.clear();
                    self.prompt.clear()
                }
                if let Some((id, _)) = &self.key
                    && !items.iter().any(|r| &r.id == id && r.webhook)
                {
                    self.key = None
                }
                self.routines = items;
            }
            Reply::Hook { key } => {
                if let Op::Webhook { id, .. } = op {
                    self.key = Some((id, key))
                }
                return vec![ext(Op::Routines)];
            }
            Reply::Triggered { .. } => return vec![ext(Op::Routines)],
            Reply::Servers(servers) => {
                if !servers.contains(&self.server) {
                    self.server.clear();
                    self.tools.clear()
                }
                self.servers = servers;
            }
            Reply::Tools(items) => {
                if matches!(op,Op::Tools{server} if server==self.server) {
                    self.tools = items;
                    self.selected = 0;
                    self.arguments = "{}".into();
                }
            }
            Reply::ToolResult(value) => {
                self.result = serde_json::to_string_pretty(&value).unwrap_or_default()
            }
            _ => (),
        }
        vec![]
    }
    pub(super) fn skills(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        heading(
            ui,
            "技能目录",
            "来自本机或远程主机管理员的指令模板。安装前请检查完整指令。",
        );
        if self.catalog.is_empty() {
            panel(ui, |ui| {
                named(
                    ui,
                    "没有可用技能",
                    "在 Server 配置的 [[skills]] 中声明模板，重启后刷新。",
                    I::Package,
                )
            });
        }
        for pkg in &self.catalog {
            let skill = &pkg.skill;
            ui.key(&skill.name, |ui| {
                panel(ui, |ui| {
                    let active = self.expand == skill.name;
                    let installed = pkg.installed == Some(skill.version);
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        named(ui, &skill.name, &skill.description, I::Package);
                        let tone = if installed {
                            ui.theme().success
                        } else {
                            ui.theme().accent
                        };
                        badge(
                            ui,
                            &format!(
                                "{} v{}",
                                if installed { "已安装" } else { "可用" },
                                skill.version
                            ),
                            tone,
                        );
                        if ui
                            .button(if active { "收起" } else { "查看" })
                            .small()
                            .outline()
                            .clicked()
                        {
                            self.expand = if active {
                                String::new()
                            } else {
                                skill.name.clone()
                            };
                            self.input.clear();
                        }
                    });
                    if active {
                        ui.text(&skill.instructions).selectable().w_fill();
                        ui.text(&pkg.digest)
                            .muted()
                            .text_size(11)
                            .selectable()
                            .w_fill();
                        if installed && view.role.can_run() {
                            ui.textarea(&mut self.input)
                                .multiline(2)
                                .placeholder("传给技能的输入")
                                .w_fill();
                        }
                        ui.row().w_fill().gap(9).items_center().children(|ui| {
                            if view.role == Role::Admin {
                                if pkg.installed.is_some()
                                    && ui.button("卸载").small().outline().clicked()
                                {
                                    out.call(ext(Op::Uninstall {
                                        name: skill.name.clone(),
                                    }))
                                }
                                if !installed
                                    && ui
                                        .button(if pkg.installed.is_some() {
                                            "升级"
                                        } else {
                                            "安装"
                                        })
                                        .primary()
                                        .clicked()
                                {
                                    out.call(ext(Op::Install {
                                        name: skill.name.clone(),
                                        digest: pkg.digest.clone(),
                                    }))
                                }
                            }
                            if let Some(s) = view
                                .active
                                .as_ref()
                                .filter(|s| !s.archived && installed && view.role.can_run())
                            {
                                ui.spacer();
                                if ui
                                    .button("在当前会话运行")
                                    .icon(I::Play)
                                    .primary()
                                    .clicked()
                                {
                                    out.call(ext(Op::UseSkill {
                                        name: skill.name.clone(),
                                        session: s.id.clone(),
                                        input: self.input.clone(),
                                        request_id: Uuid::new_v4().to_string(),
                                    }));
                                }
                            }
                        });
                    }
                })
            });
        }
    }
    pub(super) fn bots(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        heading(
            ui,
            "自动化",
            "任务保存在服务器。已错过的周期会合并，手动运行也会进入会话队列。",
        );
        if let Some(s) = view
            .active
            .as_ref()
            .filter(|s| view.role == Role::Admin && !s.archived)
        {
            panel(ui, |ui| {
                named(
                    ui,
                    "创建任务",
                    &format!("{}  ·  {}", s.title, s.agent),
                    I::Clock,
                );
                ui.text_input(&mut self.name)
                    .w_fill()
                    .placeholder("任务名称");
                ui.textarea(&mut self.prompt)
                    .multiline(2)
                    .w_fill()
                    .placeholder("每次执行的固定指令");
                ui.row().w_fill().gap(9).items_center().children(|ui| {
                    ui.select(
                        &mut self.interval,
                        &[
                            (0, "仅手动或 Webhook"),
                            (1, "每 15 分钟"),
                            (2, "每小时"),
                            (3, "每 24 小时"),
                        ],
                    )
                    .w_fill();
                    if ui
                        .button("创建任务")
                        .primary()
                        .disabled(self.name.trim().is_empty() || self.prompt.trim().is_empty())
                        .clicked()
                    {
                        out.call(ext(Op::Create {
                            name: self.name.clone(),
                            session: s.id.clone(),
                            prompt: self.prompt.clone(),
                            seconds: [0, 900, 3600, 86400][self.interval],
                        }))
                    }
                });
            });
        }
        for r in &self.routines {
            ui.key(&r.id, |ui| {
                panel(ui, |ui| {
                    let period = if r.seconds == 0 {
                        "手动".into()
                    } else {
                        format!("每 {} 秒", r.seconds)
                    };
                    let title = view
                        .sessions
                        .iter()
                        .find(|s| s.id == r.session)
                        .map(|s| s.title.as_str())
                        .unwrap_or("已归档");
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        named(ui, &r.name, &format!("{title}  ·  {period}"), I::Clock);
                        if !r.enabled {
                            label(ui, "已停用")
                        }
                        if let Some(v) = &r.last_state {
                            state(ui, v)
                        }
                        if icon(ui, "打开会话", I::ArrowRight) {
                            out.session = Some(r.session.clone())
                        }
                    });
                    ui.text(&r.prompt).w_fill().selectable();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if view.role == Role::Admin {
                            if icon(ui, "删除任务", I::Trash) {
                                self.remove = Some(r.id.clone());
                                ui.open_dialog("delete-routine")
                            }
                            if ui
                                .button(if r.enabled { "停用" } else { "启用" })
                                .small()
                                .outline()
                                .clicked()
                            {
                                out.call(ext(Op::Enable {
                                    id: r.id.clone(),
                                    enabled: !r.enabled,
                                }))
                            }
                            if ui
                                .button(if r.webhook {
                                    "撤销 Webhook"
                                } else {
                                    "创建 Webhook"
                                })
                                .small()
                                .outline()
                                .clicked()
                            {
                                out.call(ext(Op::Webhook {
                                    id: r.id.clone(),
                                    enabled: !r.webhook,
                                }))
                            }
                        }
                        if view.role.can_run() && r.enabled {
                            ui.spacer();
                            if ui
                                .button("立即运行")
                                .icon(I::Play)
                                .small()
                                .primary()
                                .clicked()
                            {
                                out.call(ext(Op::Trigger {
                                    id: r.id.clone(),
                                    request_id: Uuid::new_v4().to_string(),
                                }))
                            }
                        }
                    });
                    if let Some((id, key)) = &self.key
                        && id == &r.id
                    {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("POST /v1/hook  ·  仅此处可复制凭据")
                                .w_fill()
                                .muted();
                            if ui.button("复制密钥").small().outline().clicked() {
                                ui.copy_text(key)
                            }
                        });
                        if ui.button("隐藏密钥").ghost().small().clicked() {
                            self.key = None
                        }
                    }
                })
            });
        }
        ui.dialog("delete-routine")
            .title("删除任务并撤销 Webhook")
            .children(|ui| {
                ui.text("已提交的会话任务将继续执行。");
                if ui.button("确认删除").primary().clicked()
                    && let Some(id) = self.remove.take()
                {
                    out.call(ext(Op::Remove { id }));
                    ui.close_dialog("delete-routine");
                }
            });
    }
    pub(super) fn mcp(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        heading(
            ui,
            "MCP 工具",
            "发现管理员配置的本地服务。工具调用需要在会话内单独批准。",
        );
        if !view.role.can_review() {
            label(ui, "当前角色无工具管理权限");
            return;
        }
        panel(ui, |ui| {
            if self.servers.is_empty() {
                named(
                    ui,
                    "尚未发现服务",
                    "请在 Server 配置中添加 [mcp.名称] 并重启。",
                    I::Modules,
                )
            }
            for name in &self.servers {
                ui.key(name, |ui| {
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        named(ui, name, "stdio", I::Modules);
                        if ui.button("发现工具").outline().clicked() {
                            self.server = name.clone();
                            self.tools.clear();
                            out.call(ext(Op::Tools {
                                server: name.clone(),
                            }));
                        }
                    });
                });
            }
        });
        if !self.tools.is_empty() {
            panel(ui, |ui| {
                let options: Vec<_> = self
                    .tools
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, t.name.as_str()))
                    .collect();
                if ui.select(&mut self.selected, &options).w_fill().changed() {
                    self.arguments = "{}".into()
                }
                let tool = &self.tools[self.selected];
                ui.text(&tool.description).w_fill();
                label(ui, "输入约束");
                ui.text(tool.schema.to_string())
                    .muted()
                    .w_fill()
                    .selectable();
                ui.textarea(&mut self.arguments)
                    .multiline(3)
                    .placeholder("JSON 对象")
                    .w_fill();
                if let Some(s) = view.active.as_ref().filter(|s| !s.archived)
                    && ui.button("提交审批").primary().clicked()
                {
                    if let Ok(arguments) = serde_json::from_str(&self.arguments) {
                        out.call(ext(Op::Invoke {
                            server: self.server.clone(),
                            tool: tool.name.clone(),
                            arguments,
                            session: s.id.clone(),
                        }))
                    } else {
                        out.error = Some("请检查 JSON 参数".into())
                    }
                }
            });
        }
        for a in view.approvals.iter().filter(|a| a.kind == "mcp") {
            ui.key(&a.id, |ui| {
                panel(ui, |ui| {
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        state(ui, &a.state);
                        ui.text(&a.details).w_fill().line_clamp(2);
                        if a.state == "pending" && ui.button("查看审批").outline().clicked() {
                            out.session = Some(a.session.clone())
                        }
                        if matches!(a.state.as_str(), "completed" | "failed")
                            && ui.button("读取结果").outline().clicked()
                        {
                            out.call(ext(Op::Result {
                                approval: a.id.clone(),
                            }))
                        }
                    });
                })
            });
        }
        if !self.result.is_empty() {
            panel(ui, |ui| {
                ui.text(&self.result).w_fill().selectable();
            });
        }
    }
}
