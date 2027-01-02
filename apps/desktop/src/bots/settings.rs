use super::*;
use aster_protocol::{BotAction, BotDetail, Call, ExtensionAction as Op, ScheduleSpec};

pub(crate) const SECTIONS: [&str; 14] = [
    "身份",
    "智能体",
    "技能和 MCP",
    "项目和电脑",
    "SSH 服务器",
    "工作区",
    "渠道",
    "Webhook",
    "定时任务",
    "别的 Bot",
    "通知",
    "限额",
    "主电脑",
    "暂停与删除",
];

pub(crate) fn parse_limits(
    max_concurrent: &str,
    max_daily: &str,
    time_limit: &str,
) -> Result<(u32, u32, u32), String> {
    let parse = |label: &str, value: &str| {
        value
            .trim()
            .parse::<u32>()
            .map_err(|_| format!("{label} 请填写数字"))
    };
    let concurrent = parse("同时在做上限", max_concurrent)?;
    let daily = parse("每日任务上限", max_daily)?;
    let limit = parse("会话时限", time_limit)?;
    if !(1..=64).contains(&concurrent) {
        return Err("同时在做上限须在 1..=64 之间".into());
    }
    if !(1..=100_000).contains(&daily) {
        return Err("每日任务上限须在 1..=100000 之间".into());
    }
    if limit != 0 && !(30..=86_400).contains(&limit) {
        return Err("会话时限须为 0（不限）或 30..=86400 秒".into());
    }
    Ok((concurrent, daily, limit))
}

fn toggle_name(list: &mut Vec<String>, name: &str, enabled: bool) {
    if enabled {
        if !list.iter().any(|item| item == name) {
            list.push(name.to_string());
        }
    } else {
        list.retain(|item| item != name);
    }
}

impl Desktop {
    pub(crate) fn bots_settings_page(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        detail: &BotDetail,
    ) {
        let bot = detail.bot.clone();
        let section = self.bots.server.settings_section.min(13);
        ui.row().fill().gap(12.).children(|ui| {
            ui.column().w(210.).fill().gap(6.).children(|ui| {
                if ui.button("返回 Bot").outline().w_fill().clicked() {
                    self.bots.server.page = 0;
                }
                ui.scroll().w_fill().fill().gap(4.).children(|ui| {
                    for (index, label) in SECTIONS.iter().enumerate() {
                        let active = self.bots.server.settings_section as usize == index;
                        let button = ui.button(*label).w_fill().small();
                        let button = if active {
                            button.primary()
                        } else {
                            button.outline()
                        };
                        if button.clicked() {
                            self.bots.server.settings_section = index as u8;
                            self.bots.server.settings_message.clear();
                        }
                    }
                });
            });
            ui.scroll().fill().w_fill().children(|ui| {
                ui.text(SECTIONS[section as usize])
                    .font_semibold()
                    .text_size(18.);
                if !self.bots.server.settings_message.is_empty() {
                    ui.text(&self.bots.server.settings_message)
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                match section {
                    0 => self.settings_identity(ui, calls, &bot),
                    1 => self.settings_agent(ui, calls, &bot),
                    2 => self.settings_skills_mcp(ui, calls, &bot),
                    3 => self.settings_projects(ui, calls, &bot),
                    4 => self.settings_ssh(ui, calls, &bot),
                    5 => self.settings_workspace(ui, calls, &bot),
                    6 => self.settings_channels(ui, calls),
                    7 => self.settings_webhook(ui, calls, &bot),
                    8 => self.settings_routines(ui, calls, &bot),
                    9 => self.settings_peers(ui, calls, &bot),
                    10 => self.settings_notify(ui, calls, &bot),
                    11 => self.settings_limits(ui, calls, &bot),
                    12 => self.settings_host(ui, calls, &bot),
                    _ => self.settings_delete(ui, calls, &bot, detail),
                }
            });
        });
        // Lazy-load section data once per bot.
        if section == 2 {
            if self.skill_picker_options.is_empty() && !self.bots.server.catalog_requested {
                self.bots.server.catalog_requested = true;
                calls.push(Call::Extension {
                    action: Op::Catalog,
                });
            }
            if self.mcp_picker_options.is_empty() && !self.bots.server.services_requested {
                self.bots.server.services_requested = true;
                calls.push(Call::Extension {
                    action: Op::Services,
                });
            }
        } else if section == 4 {
            if self.bots.server.audit_requested_for.as_deref() != Some(bot.id.as_str()) {
                self.bots.server.audit_requested_for = Some(bot.id.clone());
                calls.push(Call::Bot {
                    action: BotAction::AuditLog { id: bot.id.clone() },
                });
            }
        } else if section == 8
            && self.bots.server.routines_requested_for.as_deref() != Some(bot.id.as_str())
        {
            self.bots.server.routines_requested_for = Some(bot.id.clone());
            calls.push(Call::Extension {
                action: Op::Routines,
            });
        }
    }

    fn settings_identity(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text("名称").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.identity_name)
            .w_fill()
            .placeholder("Bot 名称");
        ui.text("头像").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.identity_avatar)
            .w_fill()
            .placeholder("头像地址或标识（可选）");
        ui.text("职责 ROLE.md").text_sm().font_medium();
        ui.textarea(&mut self.bots.server.identity_role)
            .multiline(12)
            .w_fill()
            .placeholder("角色职责、工作边界与交付格式");
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            let disabled = self.bots.server.identity_name.trim().is_empty();
            if ui.button("保存").primary().disabled(disabled).clicked() {
                let avatar = self.bots.server.identity_avatar.trim();
                calls.push(Call::Bot {
                    action: BotAction::Update {
                        id: bot.id.clone(),
                        name: self.bots.server.identity_name.trim().to_string(),
                        role_md: self.bots.server.identity_role.clone(),
                        avatar: if avatar.is_empty() {
                            None
                        } else {
                            Some(avatar.to_string())
                        },
                    },
                });
            }
            let paused = bot.status != "active";
            if ui
                .button(if paused { "恢复" } else { "暂停" })
                .outline()
                .clicked()
            {
                calls.push(Call::Bot {
                    action: BotAction::SetStatus {
                        id: bot.id.clone(),
                        paused: !paused,
                    },
                });
            }
        });
    }

    fn settings_agent(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text("Agent").text_sm().font_medium();
        let agents: Vec<(String, String)> = self
            .view
            .agents
            .iter()
            .map(|agent| (agent.clone(), agent.clone()))
            .collect();
        if agents.is_empty() {
            ui.text_input(&mut self.bots.server.agent_name)
                .w_fill()
                .placeholder("Agent 名称");
        } else {
            let mut selected = self.bots.server.agent_name.clone();
            if !agents.iter().any(|(value, _)| value == &selected) {
                selected = agents[0].0.clone();
            }
            let _ =
                crate::navigation::popup_select!(ui, ui.select(&mut selected, &agents).w_fill());
            self.bots.server.agent_name = selected;
        }
        ui.text("模型").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.agent_model)
            .w_fill()
            .placeholder("留空沿用 Agent 默认模型");
        ui.text("推理强度").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.agent_effort)
            .w_fill()
            .placeholder("例如 low / medium / high，留空沿用默认");
        if ui.button("保存").primary().clicked() {
            let model = self.bots.server.agent_model.trim();
            let effort = self.bots.server.agent_effort.trim();
            calls.push(Call::Bot {
                action: BotAction::SetAgent {
                    id: bot.id.clone(),
                    agent: self.bots.server.agent_name.trim().to_string(),
                    model: if model.is_empty() {
                        None
                    } else {
                        Some(model.to_string())
                    },
                    reasoning_effort: if effort.is_empty() {
                        None
                    } else {
                        Some(effort.to_string())
                    },
                },
            });
        }
    }

    fn settings_skills_mcp(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text("技能").font_semibold();
        let skills = self.skill_picker_options.clone();
        if skills.is_empty() {
            ui.text("暂无已安装技能，可先刷新技能列表，或手动输入技能名添加。")
                .text_sm()
                .muted();
            if ui.button("刷新技能").outline().small().clicked() {
                calls.push(Call::Extension {
                    action: Op::Catalog,
                });
            }
        } else {
            for (name, description) in skills {
                let mut checked = self
                    .bots
                    .server
                    .settings_draft
                    .skill_names
                    .iter()
                    .any(|item| item == &name);
                if ui
                    .checkbox(&mut checked, format!("{name} · {description}"))
                    .changed()
                {
                    toggle_name(
                        &mut self.bots.server.settings_draft.skill_names,
                        &name,
                        checked,
                    );
                }
            }
        }
        ui.row().w_fill().gap(6.).items_center().children(|ui| {
            ui.text_input(&mut self.bots.server.skill_manual)
                .w_fill()
                .placeholder("手动输入技能名");
            if ui.button("添加").small().outline().clicked() {
                let name = self.bots.server.skill_manual.trim().to_string();
                if !name.is_empty() {
                    toggle_name(
                        &mut self.bots.server.settings_draft.skill_names,
                        &name,
                        true,
                    );
                    self.bots.server.skill_manual.clear();
                }
            }
        });
        ui.text("MCP 服务").font_semibold();
        let services = self.mcp_picker_options.clone();
        if services.is_empty() {
            ui.text("暂无 MCP 服务。").text_sm().muted();
            if ui.button("刷新 MCP").outline().small().clicked() {
                calls.push(Call::Extension {
                    action: Op::Services,
                });
            }
        } else {
            for name in services {
                let mut checked = self
                    .bots
                    .server
                    .settings_draft
                    .mcp_servers
                    .iter()
                    .any(|item| item == &name);
                if ui.checkbox(&mut checked, &name).changed() {
                    toggle_name(
                        &mut self.bots.server.settings_draft.mcp_servers,
                        &name,
                        checked,
                    );
                }
            }
        }
        if ui.button("保存").primary().clicked() {
            calls.push(Call::Bot {
                action: BotAction::SaveSettings {
                    id: bot.id.clone(),
                    settings: self.bots.server.settings_draft.clone(),
                },
            });
        }
    }

    fn settings_projects(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text(format!("当前工作区：{}", bot.workspace))
            .text_sm()
            .muted()
            .w_fill();
        ui.text("已授权项目").font_semibold();
        let projects = self.view.projects.clone();
        if projects.is_empty() {
            ui.text("当前没有可用项目。").text_sm().muted();
        } else {
            for project in projects {
                let mut checked = self
                    .bots
                    .server
                    .settings_draft
                    .authorized_projects
                    .iter()
                    .any(|item| item == &project.id);
                if ui
                    .checkbox(&mut checked, format!("{} · {}", project.title, project.id))
                    .changed()
                {
                    toggle_name(
                        &mut self.bots.server.settings_draft.authorized_projects,
                        &project.id,
                        checked,
                    );
                }
            }
        }
        ui.text("已授权项目可在 Bot 主页「新开会话位置」中被选择，作为项目工作会话的工作目录；主对话仍使用 Bot 自己的工作区。新增授权会校验目录可用且当前 Agent 支持该项目。")
            .text_sm()
            .muted()
            .w_fill();
        if ui.button("保存").primary().clicked() {
            calls.push(Call::Bot {
                action: BotAction::SaveSettings {
                    id: bot.id.clone(),
                    settings: self.bots.server.settings_draft.clone(),
                },
            });
        }
    }

    fn settings_ssh(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text("SSH 主机").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.settings_draft.ssh_host)
            .w_fill()
            .placeholder("例如 192.168.1.10");
        ui.text("SSH 用户").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.settings_draft.ssh_user)
            .w_fill()
            .placeholder("留空使用当前用户名");
        ui.text("SSH 端口").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.ssh_port_input)
            .w_fill()
            .placeholder("22");
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            if ui.button("保存").primary().clicked() {
                match self.bots.server.ssh_port_input.trim().parse::<u16>() {
                    Ok(port) if (1..=65_535).contains(&port) => {
                        self.bots.server.settings_draft.ssh_port = port;
                        calls.push(Call::Bot {
                            action: BotAction::SaveSettings {
                                id: bot.id.clone(),
                                settings: self.bots.server.settings_draft.clone(),
                            },
                        });
                    }
                    _ => {
                        self.bots.server.settings_message =
                            "SSH 端口无效，请输入 1 到 65535。".into();
                    }
                }
            }
            if ui.button("测试连接").outline().clicked() {
                self.bots.server.ssh_result.clear();
                self.bots.server.pending_ssh = true;
                calls.push(Call::Bot {
                    action: BotAction::TestSsh { id: bot.id.clone() },
                });
            }
        });
        if !self.bots.server.ssh_result.is_empty() {
            ui.text(&self.bots.server.ssh_result)
                .text_sm()
                .w_fill()
                .selectable();
        }
        ui.row().w_fill().items_center().gap(8.).children(|ui| {
            ui.text("审计日志").font_semibold();
            if ui.button("刷新").small().outline().clicked() {
                calls.push(Call::Bot {
                    action: BotAction::AuditLog { id: bot.id.clone() },
                });
            }
        });
        let audit = self.bots.server.audit.clone();
        if audit.is_empty() {
            ui.text("暂无审计记录。").text_sm().muted();
        } else {
            for item in audit {
                ui.text(format!(
                    "{} · {} · {}",
                    item.action,
                    item.target,
                    super::workbench::format_time(item.created)
                ))
                .text_sm()
                .w_fill()
                .muted();
            }
        }
    }

    fn settings_workspace(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        let dialog_key = (
            "bot-settings-workspace-folder",
            self.pane,
            self.address.clone(),
            bot.id.clone(),
        );
        let local_picker = self.local_picker();
        let host_name = self.host_name().to_string();
        let custom = self.bots.server.settings_draft.workspace_path.is_some();
        let mut path_input = self
            .bots
            .server
            .settings_draft
            .workspace_path
            .clone()
            .unwrap_or_default();
        let mut mode_choice: Option<bool> = None;
        let mut browse_workspace = false;
        let mut open_remote_workspace = false;
        let mut path_changed = false;

        ui.column().w_fill().gap(8.).children(|ui| {
            ui.text("它的工作区").font_semibold().text_size(14.);
            let t = ui.theme();
            ui.column()
                .w_fill()
                .bg(t.surface)
                .border(1, t.border)
                .rounded(12.)
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .px(16.)
                        .py(12.)
                        .gap(12.)
                        .items_center()
                        .children(|ui| {
                            ui.icon(I::Folder).size(16.).text_color(t.muted_foreground);
                            ui.column().w_fill().gap(3.).children(|ui| {
                                ui.text("主对话与 Bot 自身会话的工作目录")
                                    .font_medium()
                                    .w_fill();
                                let subtitle = if custom {
                                    let path = path_input.trim();
                                    if path.is_empty() {
                                        format!("使用指定文件夹，位于 {host_name}")
                                    } else {
                                        path.to_string()
                                    }
                                } else {
                                    format!("自动建在 {host_name} 的 Bot 专属目录，不用额外授权")
                                };
                                ui.text(subtitle)
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .line_clamp(1);
                            });
                            let trigger = ui
                                .button(if custom { "自定义" } else { "自动" })
                                .small()
                                .ghost()
                                .icon_end(I::ChevronDown)
                                .aria_label("工作区方式")
                                .response();
                            ui.popover(&trigger)
                                .side(cpui::Side::Bottom)
                                .align(cpui::Align::End)
                                .w(160.)
                                .children(|ui| {
                                    crate::navigation::PopupScope::open(ui);
                                    if ui.menu_item("自动").clicked() {
                                        mode_choice = Some(false);
                                    }
                                    if ui.menu_item("自定义").clicked() {
                                        mode_choice = Some(true);
                                    }
                                });
                        });
                    if custom {
                        ui.column()
                            .w_fill()
                            .px(16.)
                            .pb(12.)
                            .pt(12.)
                            .gap(8.)
                            .border_t(1, t.border)
                            .children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .gap(8.)
                                    .items_center()
                                    .children(|ui| {
                                        let response = ui
                                            .text_input(&mut path_input)
                                            .w_fill()
                                            .placeholder("Bot 所在电脑上的绝对路径")
                                            .max_length(4096)
                                            .reject_multiline_paste()
                                            .aria_label("自定义工作区路径")
                                            .response();
                                        if response.changed() {
                                            path_changed = true;
                                        }
                                        if ui
                                            .button("选择文件夹")
                                            .small()
                                            .outline()
                                            .icon(I::FolderOpen)
                                            .clicked()
                                        {
                                            if local_picker {
                                                browse_workspace = true;
                                            } else {
                                                open_remote_workspace = true;
                                            }
                                        }
                                    });
                                ui.text("路径位于 Bot 所在电脑，可输入绝对路径或点「选择文件夹」远程浏览；目录内会写入 ROLE.md。保存后已有 Bot 会话在新目录开启新的底层 Agent 上下文，不搬移原文件，删除 Bot 也不删除自定义目录。")
                                    .text_size(12.)
                                    .muted()
                                    .w_fill();
                            });
                    }
                });
        });

        if let Some(custom) = mode_choice {
            self.bots.server.settings_draft.workspace_path =
                if custom { Some(path_input) } else { None };
            self.bots.server.settings_message.clear();
        } else if path_changed {
            self.bots.server.settings_draft.workspace_path = Some(path_input);
            self.bots.server.settings_message.clear();
        }
        if browse_workspace {
            ui.show_file_dialog(
                dialog_key.clone(),
                cpui::FileDialog::open_folder().title("选择 Bot 工作区目录"),
            );
        }
        if open_remote_workspace {
            let initial = self
                .bots
                .server
                .settings_draft
                .workspace_path
                .clone()
                .unwrap_or_default();
            self.open_bot_workspace_picker(Some(bot.id.clone()), &initial);
            ui.open_dialog(("bot-workspace-picker", self.pane));
        }
        let picked = ui
            .file_dialog_result(dialog_key)
            .and_then(|paths| paths.first())
            .map(|path| path.to_str().map(str::to_string));
        if let Some(value) = picked {
            if let Some(value) = value {
                self.bots.server.settings_draft.workspace_path = Some(value);
                self.bots.server.settings_message.clear();
            } else {
                self.bots.server.settings_message = "请选择名称为 UTF-8 的目录。".into();
            }
        }

        ui.text(format!("当前生效路径：{}", bot.workspace))
            .text_sm()
            .muted()
            .w_fill()
            .selectable();
        ui.checkbox(
            &mut self.bots.server.settings_draft.show_in_projects,
            "默认在项目列表展示工作会话",
        );
        ui.row().w_fill().items_center().gap(8.).children(|ui| {
            ui.text(format!("工作区文件数：{}", self.bots.server.files.len()))
                .text_sm()
                .muted()
                .w_fill();
            if ui.button("刷新文件").small().outline().clicked() {
                calls.push(Call::Bot {
                    action: BotAction::Files { id: bot.id.clone() },
                });
            }
        });
        if ui.button("保存").primary().clicked() {
            let workspace_issue = self
                .bots
                .server
                .settings_draft
                .workspace_path
                .as_deref()
                .and_then(super::workbench::custom_workspace_input_issue);
            if let Some(issue) = workspace_issue {
                self.bots.server.settings_message = issue;
            } else if let Err(error) = self.bots.server.settings_draft.validate() {
                self.bots.server.settings_message = error;
            } else {
                calls.push(Call::Bot {
                    action: BotAction::SaveSettings {
                        id: bot.id.clone(),
                        settings: self.bots.server.settings_draft.clone(),
                    },
                });
            }
        }
    }

    fn settings_channels(&mut self, ui: &mut Ui<'_>, _calls: &mut Vec<Call>) {
        design::panel(ui, |ui| {
            ui.text("内置会话").font_semibold();
            ui.text("通过 Bot 主页的主对话与任务会话直接与 Bot 交互，沿用服务端队列、权限与审批。")
                .text_sm()
                .muted()
                .w_fill();
        });
        design::panel(ui, |ui| {
            ui.text("HTTP Webhook").font_semibold();
            ui.text(
                "外部系统可用 Bearer 密钥调用 /v1/bot-hook 触发任务；每个 Bot 独立限流与幂等。",
            )
            .text_sm()
            .muted()
            .w_fill();
        });
        design::panel(ui, |ui| {
            ui.text("外部 IM 渠道").font_semibold();
            for name in ["飞书", "Slack", "企业微信"] {
                ui.row().w_fill().items_center().gap(8.).children(|ui| {
                    ui.text(name).w_fill();
                    ui.text("需对应渠道插件，当前未安装").text_sm().muted();
                });
            }
            if ui.button("去看插件").outline().small().clicked() {
                self.open_studio(crate::studio::Destination::Extensions);
            }
        });
    }

    fn settings_webhook(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        let enabled = self
            .bots
            .server
            .detail
            .as_ref()
            .is_some_and(|detail| detail.webhook_enabled);
        ui.text(format!(
            "Webhook 状态：{}",
            if enabled { "已启用" } else { "未启用" }
        ))
        .font_medium();
        if self.bots.server.settings_draft.local_only {
            let warning = ui.theme().warning;
            ui.text("该 Bot 已开启仅本机可触发，外部 Webhook 会被拒绝。")
                .text_sm()
                .text_color(warning);
        }
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            if ui
                .button(if enabled {
                    "停用 Webhook"
                } else {
                    "启用 Webhook"
                })
                .primary()
                .clicked()
            {
                calls.push(Call::Bot {
                    action: BotAction::Webhook {
                        id: bot.id.clone(),
                        enabled: !enabled,
                        rotate: false,
                    },
                });
            }
            if ui.button("轮换密钥").outline().clicked() {
                calls.push(Call::Bot {
                    action: BotAction::Webhook {
                        id: bot.id.clone(),
                        enabled: true,
                        rotate: true,
                    },
                });
            }
        });
        if !self.bots.server.webhook_message.is_empty() {
            ui.text(&self.bots.server.webhook_message)
                .text_sm()
                .muted()
                .w_fill();
        }
        if let Some(key) = self.bots.server.webhook_key.clone() {
            let full = format!("Bearer {key}");
            ui.text("端点：/v1/bot-hook").text_sm().muted();
            ui.text("请立即复制并妥善保存：").text_sm();
            let mut display = full.clone();
            ui.row().w_fill().gap(6.).items_center().children(|ui| {
                ui.text_input(&mut display).w_fill().disabled(true);
                if ui.button("复制").small().outline().clicked() {
                    ui.copy_text(&full);
                }
            });
        }
    }

    fn settings_routines(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        let routines: Vec<_> = self
            .bots
            .server
            .routines
            .iter()
            .filter(|routine| routine.bot.as_deref() == Some(bot.id.as_str()))
            .cloned()
            .collect();
        if routines.is_empty() {
            ui.text("还没有绑定此 Bot 的定时任务。").text_sm().muted();
        } else {
            for routine in routines {
                design::panel(ui, |ui| {
                    ui.row().w_fill().items_center().gap(8.).children(|ui| {
                        ui.text(&routine.name).font_medium().w_fill();
                        ui.text(if routine.enabled {
                            "已启用"
                        } else {
                            "已停用"
                        })
                        .text_sm()
                        .muted();
                    });
                    ui.text(truncate(&routine.prompt, 160))
                        .text_sm()
                        .w_fill()
                        .muted();
                    ui.row().w_fill().gap(6.).items_center().children(|ui| {
                        if ui.button("立即运行").small().outline().clicked() {
                            calls.push(Call::Extension {
                                action: Op::Trigger {
                                    id: routine.id.clone(),
                                    request_id: Uuid::new_v4().to_string(),
                                },
                            });
                        }
                        if ui.button("打开").small().ghost().clicked() {
                            self.open_studio(crate::studio::Destination::Automations);
                        }
                    });
                });
            }
        }
        design::panel(ui, |ui| {
            ui.text("为 Bot 新建定时任务").font_semibold();
            ui.text("任务名称").text_sm().font_medium();
            ui.text_input(&mut self.bots.server.routine_name)
                .w_fill()
                .placeholder("例如 每日进展汇总");
            ui.text("间隔秒数（至少 60）").text_sm().font_medium();
            ui.text_input(&mut self.bots.server.routine_seconds)
                .w_fill()
                .placeholder("3600");
            ui.text("执行指令").text_sm().font_medium();
            ui.textarea(&mut self.bots.server.routine_prompt)
                .multiline(4)
                .w_fill()
                .placeholder("定时任务需要 Bot 完成什么？");
            if !self.bots.server.routine_message.is_empty() {
                let danger = ui.theme().danger;
                ui.text(&self.bots.server.routine_message)
                    .text_sm()
                    .text_color(danger);
            }
            if ui.button("创建定时任务").primary().clicked() {
                let name = self.bots.server.routine_name.trim().to_string();
                let prompt = self.bots.server.routine_prompt.trim().to_string();
                let seconds = self.bots.server.routine_seconds.trim().parse::<u32>().ok();
                if name.is_empty() || prompt.is_empty() {
                    self.bots.server.routine_message = "请填写任务名称和执行指令。".into();
                } else if seconds.is_none() {
                    self.bots.server.routine_message = "间隔秒数请填写数字。".into();
                } else if seconds.unwrap_or(0) < 60 {
                    self.bots.server.routine_message = "间隔秒数至少为 60。".into();
                } else {
                    let session = self
                        .bots
                        .server
                        .sessions
                        .iter()
                        .find(|item| item.kind == "main")
                        .or_else(|| self.bots.server.sessions.first())
                        .map(|item| item.session.clone())
                        .or_else(|| self.view.active.as_ref().map(|session| session.id.clone()))
                        .unwrap_or_default();
                    calls.push(Call::Extension {
                        action: Op::SaveRoutine {
                            id: None,
                            name,
                            session,
                            prompt,
                            schedule: ScheduleSpec::Interval {
                                seconds: seconds.unwrap_or(3600),
                            },
                            bot: Some(bot.id.clone()),
                        },
                    });
                    self.bots.server.routine_name.clear();
                    self.bots.server.routine_prompt.clear();
                    self.bots.server.routine_message.clear();
                }
            }
        });
    }

    fn settings_peers(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.checkbox(
            &mut self.bots.server.settings_draft.private_bot,
            "设为私密 Bot（仅本机控制面可访问）",
        );
        ui.text("私密 Bot 会拒绝来自其它设备的访问请求。")
            .text_sm()
            .muted()
            .w_fill();
        ui.checkbox(
            &mut self.bots.server.settings_draft.allow_peer_delegation,
            "允许别的 Bot 交活过来",
        );
        if ui.button("保存").primary().clicked() {
            calls.push(Call::Bot {
                action: BotAction::SaveSettings {
                    id: bot.id.clone(),
                    settings: self.bots.server.settings_draft.clone(),
                },
            });
        }
    }

    fn settings_notify(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.checkbox(
            &mut self.bots.server.settings_draft.notify_waiting,
            "等你时",
        );
        ui.checkbox(&mut self.bots.server.settings_draft.notify_done, "做完时");
        ui.checkbox(
            &mut self.bots.server.settings_draft.notify_failed,
            "没做成时",
        );
        if ui.button("保存").primary().clicked() {
            calls.push(Call::Bot {
                action: BotAction::SaveSettings {
                    id: bot.id.clone(),
                    settings: self.bots.server.settings_draft.clone(),
                },
            });
        }
    }

    fn settings_limits(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text("同时在做上限").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.max_concurrent_input)
            .w_fill()
            .placeholder("1..=64");
        ui.text("一天最多").text_sm().font_medium();
        ui.text_input(&mut self.bots.server.max_daily_input)
            .w_fill()
            .placeholder("1..=100000");
        ui.text("触发来的会话时限（秒，0 为不限）")
            .text_sm()
            .font_medium();
        ui.text_input(&mut self.bots.server.time_limit_input)
            .w_fill()
            .placeholder("0 或 30..=86400");
        let parsed = parse_limits(
            &self.bots.server.max_concurrent_input,
            &self.bots.server.max_daily_input,
            &self.bots.server.time_limit_input,
        );
        if let Err(error) = &parsed {
            let danger = ui.theme().danger;
            ui.text(error).text_sm().text_color(danger).w_fill();
        }
        if ui
            .button("保存")
            .primary()
            .disabled(parsed.is_err())
            .clicked()
            && let Ok((concurrent, daily, limit)) = parsed
        {
            self.bots.server.settings_draft.max_concurrent = concurrent;
            self.bots.server.settings_draft.max_daily = daily;
            self.bots.server.settings_draft.session_time_limit_secs = limit;
            self.bots.server.limits_error.clear();
            calls.push(Call::Bot {
                action: BotAction::SaveSettings {
                    id: bot.id.clone(),
                    settings: self.bots.server.settings_draft.clone(),
                },
            });
        }
    }

    fn settings_host(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
    ) {
        ui.text(format!(
            "当前绑定主机：{}",
            if self
                .bots
                .server
                .settings_draft
                .primary_host
                .trim()
                .is_empty()
            {
                "未绑定"
            } else {
                self.bots.server.settings_draft.primary_host.as_str()
            }
        ))
        .font_medium();
        ui.text(format!("当前连接地址：{}", self.address))
            .text_sm()
            .muted()
            .w_fill();
        ui.text(format!(
            "当前机器主机名：{}",
            super::workbench::current_hostname()
        ))
        .text_sm()
        .muted()
        .w_fill();
        ui.checkbox(
            &mut self.bots.server.settings_draft.local_only,
            "仅本机可触发",
        );
        ui.text("开启后，非本机控制面无法访问该 Bot，外部 Webhook 也会被拒绝。")
            .text_sm()
            .muted()
            .w_fill();
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            if ui.button("重置为当前主机").outline().clicked() {
                self.bots.server.settings_draft.primary_host = super::workbench::current_hostname();
            }
            if ui.button("保存").primary().clicked() {
                calls.push(Call::Bot {
                    action: BotAction::SaveSettings {
                        id: bot.id.clone(),
                        settings: self.bots.server.settings_draft.clone(),
                    },
                });
            }
        });
    }

    fn settings_delete(
        &mut self,
        ui: &mut Ui<'_>,
        calls: &mut Vec<Call>,
        bot: &aster_protocol::BotSummary,
        detail: &BotDetail,
    ) {
        let paused = detail.bot.status != "active";
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            if ui
                .button(if paused { "恢复" } else { "暂停" })
                .outline()
                .clicked()
            {
                calls.push(Call::Bot {
                    action: BotAction::SetStatus {
                        id: bot.id.clone(),
                        paused: !paused,
                    },
                });
            }
            ui.text(if paused {
                "当前已暂停"
            } else {
                "当前运行中"
            })
            .text_sm()
            .muted();
        });
        ui.checkbox(
            &mut self.bots.server.export_before_delete,
            "先导出对话、记忆和工作区（.zip）",
        );
        if self.bots.server.export_before_delete {
            ui.text("本地保存路径").text_sm().font_medium();
            ui.text_input(&mut self.bots.server.save_path)
                .w_fill()
                .placeholder("/tmp/bot.zip");
        }
        ui.row().w_fill().gap(8.).items_center().children(|ui| {
            if self.bots.server.export_before_delete {
                if ui
                    .button("导出并删除")
                    .primary()
                    .disabled(self.bots.server.pending_export_delete.is_some())
                    .clicked()
                {
                    let path = self.bots.server.save_path.trim().to_string();
                    if path.is_empty() {
                        self.bots.server.delete_error = "请填写本地保存路径。".into();
                    } else {
                        self.bots.server.delete_error.clear();
                        self.bots.server.pending_export_delete =
                            Some((bot.id.clone(), std::path::PathBuf::from(path)));
                        calls.push(Call::Bot {
                            action: BotAction::Export { id: bot.id.clone() },
                        });
                    }
                }
            } else {
                if ui.button("删除").primary().clicked() {
                    if self.bots.server.delete_confirm {
                        self.bots.server.delete_confirm = false;
                        self.bots.server.delete_error.clear();
                        self.bots.server.pending_delete = true;
                        calls.push(Call::Bot {
                            action: BotAction::Delete { id: bot.id.clone() },
                        });
                    } else {
                        self.bots.server.delete_confirm = true;
                    }
                }
                if self.bots.server.delete_confirm {
                    if ui.button("确认删除").outline().clicked() {
                        self.bots.server.delete_confirm = false;
                        self.bots.server.delete_error.clear();
                        self.bots.server.pending_delete = true;
                        calls.push(Call::Bot {
                            action: BotAction::Delete { id: bot.id.clone() },
                        });
                    }
                    if ui.button("取消").ghost().clicked() {
                        self.bots.server.delete_confirm = false;
                    }
                }
            }
            if self.bots.server.pending_export_delete.is_some() {
                ui.text("正在导出…").text_sm().muted();
            }
        });
        if self.bots.server.export_before_delete {
            ui.text("导出会先校验 sha256 并成功落盘，之后才会删除 Bot。")
                .text_sm()
                .muted()
                .w_fill();
        }
        if !self.bots.server.delete_error.is_empty() {
            let danger = ui.theme().danger;
            ui.text(&self.bots.server.delete_error)
                .text_sm()
                .text_color(danger)
                .w_fill();
        }
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        format!("{}…", value.chars().take(max).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_parse_and_validate_bounds() {
        assert_eq!(parse_limits("2", "50", "600").unwrap(), (2, 50, 600));
        assert_eq!(parse_limits("1", "1", "0").unwrap(), (1, 1, 0));
        assert!(parse_limits("0", "50", "600").is_err());
        assert!(parse_limits("65", "50", "600").is_err());
        assert!(parse_limits("2", "0", "600").is_err());
        assert!(parse_limits("2", "50", "29").is_err());
        assert!(parse_limits("x", "50", "600").is_err());
        assert!(parse_limits("2", "50", "30").is_ok());
    }

    #[test]
    fn section_labels_are_exact_and_ordered() {
        assert_eq!(
            SECTIONS,
            [
                "身份",
                "智能体",
                "技能和 MCP",
                "项目和电脑",
                "SSH 服务器",
                "工作区",
                "渠道",
                "Webhook",
                "定时任务",
                "别的 Bot",
                "通知",
                "限额",
                "主电脑",
                "暂停与删除"
            ]
        );
    }
}
