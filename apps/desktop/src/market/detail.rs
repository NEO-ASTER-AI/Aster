use super::pages::{
    build_workflow_template, export_bytes, icon_tile, open_bot_draft, plugin_key,
    prefill_mcp_entry, soft_primary, theme_window,
};
use super::*;
use crate::design::panel;

fn node_text(step: &aster_protocol::Step) -> String {
    use aster_protocol::Step;
    match step {
        Step::Agent { agent, prompt } | Step::BoundAgent { agent, prompt, .. } => {
            format!("{agent} · {prompt}")
        }
        Step::Parallel { branches } => {
            let agents = branches
                .iter()
                .map(|branch| branch.agent.as_str())
                .collect::<Vec<_>>()
                .join("、");
            format!("{} 个并行分支（{agents}）", branches.len())
        }
        Step::Repeat { rounds, until, .. } => format!(
            "最多 {rounds} 轮{}",
            until
                .as_deref()
                .map(|until| format!(" · 达成条件：{until}"))
                .unwrap_or_default()
        ),
        Step::Approval { message, .. } => message.clone(),
        Step::Question { question } => question.clone(),
        Step::Condition {
            contains,
            otherwise,
        } => {
            format!("包含「{contains}」时走分支，否则前往 {otherwise}")
        }
        Step::Artifact { title, .. } => format!("保存产物：{title}"),
    }
}

fn nodes_panel(ui: &mut Ui<'_>, workflow: &Workflow) {
    let theme = ui.theme();

    ui.text("流程步骤").text_size(16).font_semibold().w_fill();
    ui.text(model::workflow_summary(workflow))
        .text_sm()
        .muted()
        .w_fill();
    for (index, node) in workflow.nodes.iter().enumerate() {
        panel(ui, |ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                badge(ui, &format!("{}", index + 1), theme.accent);
                ui.text(model::workflow_step_label(&node.step))
                    .font_semibold();
                ui.spacer();
                ui.text(&node.key).mono().text_sm().muted();
            });
            ui.text(node_text(&node.step))
                .text_sm()
                .muted()
                .w_fill()
                .line_clamp(4);
        });
    }
}

pub(super) fn render_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    key: &str,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    ui.row().w_fill().items_center().gap(10).children(|ui| {
        if ui.button("← 返回").small().ghost().clicked() {
            market.selected = None;
        }
        if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
            if ui.button(entry.kind.label()).small().ghost().clicked() {
                market.switch_tab(entry.kind.tab());
            }
        } else if ui.button("返回发现").small().ghost().clicked() {
            market.switch_tab(MarketTab::Discover);
        }
    });
    let Some(entry) = entries.iter().find(|entry| entry.key == key).cloned() else {
        design::empty(
            ui,
            I::Alert,
            "这个条目已经不在当前列表里",
            "返回市场刷新目录后再试。",
        );
        return;
    };

    let t = theme;
    ui.column()
        .w_fill()
        .p(20)
        .rounded(16)
        .bg(design::chip_bg(t.is_dark()))
        .gap(12)
        .children(|ui| {
            ui.row().w_fill().gap(14).items_start().children(|ui| {
                icon_tile(ui, entry.icon, t.surface, t.foreground, 54.);
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(&entry.title).text_size(23).font_semibold().w_fill();
                    ui.text(&entry.description)
                        .text_size(13.5)
                        .muted()
                        .w_fill()
                        .line_height(20);
                    ui.flow().w_fill().gap(6).items_center().children(|ui| {
                        badge(
                            ui,
                            &entry.status,
                            if entry.installed { t.success } else { t.accent },
                        );
                        badge(ui, &entry.badge, t.muted_foreground);
                        badge(ui, &entry.source, t.muted_foreground);
                    });
                });
            });
        });

    match entry.kind {
        MarketKind::Skills => skill_detail(ui, market, data, &entry, out),
        MarketKind::Mcp => mcp_detail(ui, market, data, &entry, out),
        MarketKind::Workflows => workflow_detail(ui, market, data, &entry, out),
        MarketKind::Templates => template_detail(ui, market, data, &entry, out),
        MarketKind::Plugins => plugin_detail(ui, market, data, &entry, out),
        MarketKind::Appearance => appearance_detail(ui, market, data, &entry, out),
    }
}

fn skill_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let Some(pkg) = data
        .skills
        .iter()
        .find(|pkg| pkg.skill.name == entry.item_id)
    else {
        return;
    };
    let current = pkg.installed == Some(pkg.skill.version);
    let conflict = pkg.installed.is_some() && !pkg.installed_matches_catalog;
    panel(ui, |ui| {
        ui.text(format!("版本 v{} · {}", pkg.skill.version, pkg.category))
            .text_sm()
            .muted()
            .w_fill();
        if conflict {
            ui.text("已安装版本与当前目录摘要或版本不一致。为保护运行内容，升级前请先核对来源。")
                .text_sm()
                .text_color(theme.danger)
                .w_fill();
        }
        ui.text(&pkg.digest).mono().text_sm().selectable().w_fill();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if data.role == Role::Admin {
                if pkg.installed.is_some() && ui.button("卸载").small().outline().clicked() {
                    market.remove_skill = Some(pkg.skill.name.clone());
                }
                if !current
                    && !conflict
                    && soft_primary(
                        ui,
                        if pkg.installed.is_some() {
                            "升级"
                        } else {
                            "安装"
                        },
                        !market.busy,
                    )
                {
                    out.busy_call(
                        market,
                        ext_call(Op::Install {
                            name: pkg.skill.name.clone(),
                            digest: pkg.digest.clone(),
                        }),
                    );
                }
            } else {
                ui.text("安装与卸载需要 Server 管理员权限")
                    .text_sm()
                    .muted();
            }
            if ui
                .button("导出 SKILL.md")
                .small()
                .outline()
                .icon(I::Download)
                .clicked()
            {
                let bytes = crate::studio::extensions::skill_file::render(&pkg.skill);
                export_bytes(
                    ui,
                    market,
                    "market-export-skill",
                    format!("{}.SKILL.md", pkg.skill.name),
                    bytes,
                );
            }
        });
    });

    if market.remove_skill.as_deref() == Some(pkg.skill.name.as_str()) {
        panel(ui, |ui| {
            ui.text(format!("确认卸载「{}」？", pkg.skill.name))
                .font_semibold()
                .w_fill();
            ui.text("已发出的任务记录保留，后续会话将不再直接选用此技能。")
                .text_sm()
                .muted()
                .w_fill();
            ui.row().gap(8).children(|ui| {
                if ui.button("取消").small().ghost().clicked() {
                    market.remove_skill = None;
                }
                if ui
                    .button("确认卸载")
                    .small()
                    .danger()
                    .disabled(market.busy)
                    .clicked()
                {
                    market.remove_skill = None;
                    out.busy_call(
                        market,
                        ext_call(Op::Uninstall {
                            name: pkg.skill.name.clone(),
                        }),
                    );
                }
            });
        });
    }

    if pkg.installed.is_some() && data.role.can_run() {
        panel(ui, |ui| {
            ui.text("在会话中运行").font_semibold().w_fill();
            if data.sessions.is_empty() {
                ui.text("当前没有可运行的未归档会话。").text_sm().muted();
            } else {
                if !data
                    .sessions
                    .iter()
                    .any(|(id, _)| id == &market.selected_session)
                {
                    market.selected_session = data.active_session.clone().unwrap_or_default();
                }
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut market.selected_session, &data.sessions)
                        .w_fill()
                );
                ui.textarea(&mut market.skill_input)
                    .multiline(3)
                    .w_fill()
                    .placeholder("传给技能的输入（对应 {{input}}）")
                    .aria_label("技能输入");
                let session = market.selected_session.clone();
                if soft_primary(ui, "运行技能并打开会话", !session.is_empty()) {
                    let input = market.skill_input.clone();
                    let skill_name = pkg.skill.name.clone();
                    out.call(ext_call(Op::UseSkill {
                        name: skill_name.clone(),
                        session: session.clone(),
                        input,
                        request_id: Uuid::new_v4().to_string(),
                    }));
                    market.note(format!("已向会话提交技能「{skill_name}」。"), false);
                    out.select_session = Some(session);
                }
            }
        });
    }

    panel(ui, |ui| {
        ui.text("完整指令").font_semibold().w_fill();
        ui.text(&pkg.skill.instructions)
            .text_sm()
            .selectable()
            .w_fill()
            .line_height(20);
    });
}

fn mcp_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    if let Some(name) = entry.key.strip_prefix("mcp:") {
        if let Some(service) = data.mcp.iter().find(|service| service.name == name) {
            panel(ui, |ui| {
                for (key, value) in [
                    ("地址 / 来源", service.origin.as_str()),
                    ("传输方式", service.transport.as_str()),
                    ("协议", service.protocol.as_str()),
                    (
                        "认证状态",
                        if service.authenticated {
                            "已认证"
                        } else {
                            "未使用 OAuth Token"
                        },
                    ),
                ] {
                    ui.row().w_fill().gap(12).children(|ui| {
                        ui.text(key).text_sm().muted().w(76.);
                        ui.text(value).text_sm().mono().w_fill().selectable();
                    });
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    if ui
                        .button("管理工具与调用")
                        .small()
                        .primary()
                        .icon(I::Settings)
                        .clicked()
                    {
                        out.open_studio_mcp = Some(name.to_owned());
                    }
                    if data.role == Role::Admin && ui.button("移除服务").small().outline().clicked()
                    {
                        market.remove_mcp = Some(name.to_owned());
                    }
                });
            });

            if market.remove_mcp.as_deref() == Some(name) {
                panel(ui, |ui| {
                    ui.text(format!("移除 MCP 服务「{name}」？"))
                        .font_semibold()
                        .w_fill();
                    ui.text("移除后，已授权给它的智能体将无法再调用它的工具。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().gap(8).children(|ui| {
                        if ui.button("取消").small().ghost().clicked() {
                            market.remove_mcp = None;
                        }
                        if ui
                            .button("确认移除")
                            .small()
                            .danger()
                            .disabled(market.busy)
                            .clicked()
                        {
                            market.remove_mcp = None;
                            out.busy_call(
                                market,
                                ext_call(Op::RemoveServer {
                                    name: name.to_owned(),
                                }),
                            );
                        }
                    });
                });
            }

            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text("工具列表").text_size(16).font_semibold();
                ui.spacer();
                if ui
                    .button("重新读取工具")
                    .small()
                    .outline()
                    .icon(I::Refresh)
                    .clicked()
                {
                    market.tools_loading = true;
                    out.call(ext_call(Op::Tools {
                        server: name.to_owned(),
                    }));
                }
            });
            if market.tools_loading {
                ui.text("正在读取工具…").text_sm().muted();
            }
            if market.tools_server == name && !market.tools.is_empty() {
                for tool in &market.tools {
                    ui.column()
                        .w_fill()
                        .p(12)
                        .rounded(10)
                        .border(1, theme.border)
                        .bg(theme.surface)
                        .gap(4)
                        .children(|ui| {
                            ui.text(&tool.name).mono().font_medium().w_fill();
                            ui.text(&tool.description)
                                .text_sm()
                                .muted()
                                .w_fill()
                                .line_clamp(3);
                            let schema = serde_json::to_string(&tool.schema).unwrap_or_default();
                            ui.text(schema.chars().take(220).collect::<String>())
                                .mono()
                                .text_size(11)
                                .muted()
                                .w_fill()
                                .line_clamp(2);
                        });
                }
            } else if !market.tools_loading {
                ui.text("工具列表暂不可用，可点「重新读取工具」重试。")
                    .text_sm()
                    .muted()
                    .w_fill();
            }
        }
        return;
    }

    let endpoint;
    let auth_hint;
    let envs;
    let website;
    if let Some(preset) = model::mcp_presets()
        .iter()
        .find(|preset| entry.key == format!("preset:{}", preset.id))
    {
        endpoint = preset.endpoint.to_owned();
        auth_hint = preset.auth_hint.to_owned();
        envs = Vec::new();
        website = String::new();
    } else if let Some(item) = market
        .registry_items
        .iter()
        .find(|item| entry.key == format!("registry:{}", item.name))
        .cloned()
    {
        endpoint = item.endpoint.clone();
        auth_hint = if item.is_http {
            "来自 MCP Registry 的远程 HTTP 服务；如服务要求登录，可在连接后进行 OAuth 授权或配置 Token。".into()
        } else {
            "来自 MCP Registry 的 npm 命令包。添加前请核对包名、版本和必填环境变量；命令在 Server 机器上运行。".into()
        };
        envs = item.env.clone();
        website = item.website.clone();
    } else {
        return;
    };

    panel(ui, |ui| {
        label(
            ui,
            if endpoint.starts_with("http") {
                "HTTP 地址"
            } else {
                "启动命令"
            },
        );
        ui.row()
            .w_fill()
            .p(10)
            .rounded(8)
            .bg(theme.muted)
            .children(|ui| {
                ui.text(&endpoint).mono().selectable().w_fill();
            });
        ui.text(auth_hint)
            .text_sm()
            .muted()
            .w_fill()
            .line_height(18);
        if !envs.is_empty() {
            ui.text("包声明的环境变量（带 * 为必填）")
                .text_sm()
                .font_medium()
                .w_fill();
            for env in &envs {
                ui.text(format!(
                    "{}{}  {}",
                    if env.required { "* " } else { "· " },
                    env.name,
                    env.description
                ))
                .text_sm()
                .muted()
                .w_fill()
                .line_clamp(2);
            }
        }
        if !website.is_empty() {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text("项目主页").text_sm().muted();
                ui.text(&website).text_sm().mono().w_fill().truncate();
                if ui.button("复制主页").small().ghost().clicked() {
                    ui.copy_text(&website);
                }
            });
        }
        ui.row().w_fill().gap(8).children(|ui| {
            if soft_primary(ui, "配置并连接", data.role == Role::Admin && !data.offline) {
                prefill_mcp_entry(market, data, entry);
                market.open_add_dialog = true;
            }
            if endpoint.starts_with("http") && data.role == Role::Admin {
                let service_name = entry
                    .title
                    .to_lowercase()
                    .chars()
                    .map(|ch| {
                        if ch.is_ascii_alphanumeric() || ch == '-' {
                            ch
                        } else {
                            '-'
                        }
                    })
                    .collect::<String>()
                    .trim_matches('-')
                    .chars()
                    .take(48)
                    .collect::<String>();
                if ui.button("OAuth 授权连接").small().outline().clicked() {
                    market.oauth.name = if service_name.is_empty() {
                        "mcp-oauth".into()
                    } else {
                        service_name
                    };
                    market.oauth.url = endpoint.clone();
                    market.oauth.auth_url.clear();
                    market.oauth.callback.clear();
                    market.oauth.error.clear();
                    market.oauth.completed = false;
                    market.oauth.status = "正在发现授权服务器并注册客户端…".into();
                    out.call(ext_call(Op::StartMcpOAuth {
                        name: market.oauth.name.clone(),
                        url: endpoint.clone(),
                    }));
                    ui.open_dialog("market-oauth");
                }
            }
        });
        if data.role != Role::Admin {
            ui.text("添加 MCP 服务需要 Server 管理员权限。")
                .text_sm()
                .muted();
        }
    });
}

fn workflow_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    if let Some(index) = entry
        .key
        .strip_prefix("wf-template:")
        .and_then(|value| value.parse::<usize>().ok())
    {
        let workflow = build_workflow_template(data, index);
        panel(ui, |ui| {
            ui.text("Aster 内置可编辑模板。添加后会生成独立工作流副本，不会覆盖已有流程。")
                .text_sm()
                .muted()
                .w_fill();
            let enabled = data.role.can_review() && !data.agents.is_empty() && !market.busy;
            if soft_primary(ui, "添加到我的工作流", enabled) {
                out.busy_call(
                    market,
                    flow_call(Flow::Save {
                        workflow: workflow.clone(),
                    }),
                );
            }
            if data.agents.is_empty() {
                ui.text("当前 Server 没有可用于编排的 Agent，暂时不能创建工作流副本。")
                    .text_sm()
                    .text_color(theme.warning)
                    .w_fill();
            }
        });
        nodes_panel(ui, &workflow);
        return;
    }

    let Some(workflow) = data
        .workflows
        .iter()
        .find(|workflow| workflow.id == entry.item_id)
        .cloned()
    else {
        return;
    };
    panel(ui, |ui| {
        ui.row().w_fill().gap(8).children(|ui| {
            if ui
                .button("在工作台编辑")
                .small()
                .outline()
                .icon(I::Diagram)
                .clicked()
            {
                out.open_studio_workflow = Some(workflow.id.clone());
            }
            if ui.button("导出 YAML").small().outline().clicked() {
                match aster_workflow::yaml::workflow_to_yaml(&workflow) {
                    Ok(text) => export_bytes(
                        ui,
                        market,
                        "market-export-workflow",
                        "workflow.yaml".into(),
                        text.into_bytes(),
                    ),
                    Err(error) => market.note(error, true),
                }
            }
        });
        if data.role.can_run() {
            ui.text("立即运行").text_sm().font_medium().w_fill();
            if data.sessions.is_empty() {
                ui.text("没有可用于运行工作流的会话。").text_sm().muted();
            } else {
                if !data
                    .sessions
                    .iter()
                    .any(|(id, _)| id == &market.selected_session)
                {
                    market.selected_session = data.active_session.clone().unwrap_or_default();
                }
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut market.selected_session, &data.sessions)
                        .w_fill()
                );
                ui.textarea(&mut market.skill_input)
                    .multiline(2)
                    .w_fill()
                    .placeholder("本轮工作流输入")
                    .aria_label("工作流输入");
                if soft_primary(
                    ui,
                    "运行工作流并打开会话",
                    !market.selected_session.is_empty(),
                ) {
                    let session = market.selected_session.clone();
                    out.call(flow_call(Flow::Start {
                        id: workflow.id.clone(),
                        session: session.clone(),
                        input: market.skill_input.clone(),
                        request_id: Uuid::new_v4().to_string(),
                    }));
                    out.select_session = Some(session);
                }
            }
        }
    });
    nodes_panel(ui, &workflow);
}

fn template_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    if let Some(slug) = entry.key.strip_prefix("bot-template:") {
        let Some(template) = model::bot_templates()
            .iter()
            .find(|template| template.slug == slug)
        else {
            return;
        };
        panel(ui, |ui| {
            ui.text("创建后会打开独立的 Bot 工作区；模板内容作为初始角色说明，之后可在 Bot 设置中修改。")
                .text_sm().muted().w_fill();
            ui.row().w_fill().gap(8).children(|ui| {
                if soft_primary(ui, "使用此模板创建 Bot", data.role == Role::Admin) {
                    open_bot_draft(market, template.slug, data);
                }
                if ui
                    .button("导出 ROLE.md")
                    .small()
                    .outline()
                    .icon(I::Download)
                    .clicked()
                {
                    export_bytes(
                        ui,
                        market,
                        "market-export-role",
                        "ROLE.md".into(),
                        template.role_md.as_bytes().to_vec(),
                    );
                }
            });
            if data.role != Role::Admin {
                ui.text("创建 Bot 需要 Server 管理员权限。")
                    .text_sm()
                    .muted();
            }
        });

        ui.text("推荐配置与依赖")
            .text_size(16)
            .font_semibold()
            .w_fill();
        ui.flow().w_fill().gap(6).children(|ui| {
            if template.skills.is_empty() {
                badge(ui, "无额外技能依赖", theme.muted_foreground);
            }
            for skill in template.skills {
                let ready = data
                    .skills
                    .iter()
                    .any(|pkg| pkg.skill.name == *skill && pkg.installed.is_some());
                badge(
                    ui,
                    &format!("技能 {skill}{}", if ready { " · 已装" } else { " · 推荐" }),
                    if ready { theme.success } else { theme.accent },
                );
            }
            for mcp in template.mcp {
                badge(ui, &format!("MCP {mcp}"), theme.accent);
            }
        });
        ui.text("建议在工作完成后按你自己的项目与文件夹授权 Bot，模板不会自动扩大权限。")
            .text_sm()
            .muted()
            .w_fill();

        ui.text("开场示例").text_size(16).font_semibold().w_fill();
        for starter in template.starters {
            ui.row()
                .w_fill()
                .p(10)
                .rounded(10)
                .border(1, theme.border)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text(*starter).text_sm().w_fill();
                    if ui.button("复制").small().ghost().clicked() {
                        ui.copy_text(starter);
                    }
                });
        }

        panel(ui, |ui| {
            ui.text("角色说明（ROLE.md）").font_semibold().w_fill();
            ui.text(template.role_md)
                .text_sm()
                .selectable()
                .w_fill()
                .line_height(20);
        });
        return;
    }

    let Some(role) = model::role_templates()
        .iter()
        .find(|role| format!("role-template:{}", role.slug) == entry.key)
    else {
        return;
    };
    let existing = data.skills.iter().find(|pkg| pkg.skill.name == role.slug);
    let reserved = existing.is_some_and(|pkg| pkg.source != PackageSource::Installed);
    let version = existing.map_or(1, |pkg| pkg.skill.version.saturating_add(1));
    let skill = model::role_as_skill(role, version);
    panel(ui, |ui| {
        ui.text(
            "在 Aster 中，可复用角色以技能形式保存到 Server；也可直接把角色说明放进当前会话草稿。",
        )
        .text_sm()
        .muted()
        .w_fill();
        ui.row().w_fill().gap(8).children(|ui| {
            let can_save = data.role == Role::Admin && !reserved && !market.busy;
            if soft_primary(
                ui,
                if existing.is_some() {
                    "更新角色技能"
                } else {
                    "保存为角色技能"
                },
                can_save,
            ) {
                let digest = model::skill_digest(&skill);
                out.busy_call(
                    market,
                    ext_call(Op::ImportLocalSkill {
                        skill: skill.clone(),
                        digest,
                    }),
                );
            }
            if data.active_session.is_some()
                && data.role.can_run()
                && ui.button("放入当前会话草稿").small().outline().clicked()
            {
                out.draft_text = Some(skill.instructions.clone());
            }
            if ui.button("复制角色说明").small().outline().clicked() {
                ui.copy_text(role.instructions);
            }
        });
        if reserved {
            ui.text("同名技能已由内置或 Server 目录占用，请改用其他名称保存。")
                .text_sm()
                .text_color(theme.warning)
                .w_fill();
        } else if existing.is_some() {
            ui.text(format!("将以新版本 v{version} 更新已保存的角色技能。"))
                .text_sm()
                .muted();
        }
    });
    panel(ui, |ui| {
        ui.text("角色指令").font_semibold().w_fill();
        ui.text(&skill.instructions)
            .text_sm()
            .selectable()
            .w_fill()
            .line_height(20);
    });
}

fn plugin_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    if entry.key == "plugin-example" {
        panel(ui, |ui| {
            ui.text(
                "官方示例是一个最小 WASM 文本过滤器：给选定文本的每一行加上 Markdown 引用符号。",
            )
            .text_sm()
            .muted()
            .w_fill();
            ui.text("安装前会显示包摘要、SHA-256 和沙箱权限说明，不会静默执行。")
                .text_sm()
                .muted()
                .w_fill();
            if ui.button("检查并安装示例").small().primary().clicked() {
                market.selected = None;
                market.tab = MarketTab::Plugins;
                out.plugin = Some(MarketPluginAction::ReviewExample);
            }
        });
        return;
    }
    let Some(item) = data
        .plugins
        .iter()
        .find(|item| plugin_key(&item.id) == entry.key)
        .cloned()
    else {
        return;
    };
    panel(ui, |ui| {
        ui.text(format!("版本 v{} · {} B", item.version, item.size))
            .text_sm()
            .muted()
            .w_fill();
        ui.text(&item.digest).mono().text_sm().selectable().w_fill();
        ui.text("沙箱边界：无网络、无文件、无系统命令、无会话读取；内存上限 8 MiB。")
            .text_sm()
            .text_color(theme.success)
            .w_fill();
        if market.plugin_remove.as_deref() == Some(item.id.as_str()) {
            ui.text(format!("确认从本机卸载 {}？", item.name))
                .font_semibold();
            ui.text("卸载只移除本机插件包，已经加入会话草稿的文本不受影响。")
                .text_sm()
                .muted();
            ui.row().gap(8).children(|ui| {
                if ui.button("取消").small().ghost().clicked() {
                    market.plugin_remove = None;
                }
                if ui
                    .button("确认卸载插件")
                    .small()
                    .danger()
                    .disabled(data.plugin_busy)
                    .clicked()
                {
                    out.plugin = Some(MarketPluginAction::Remove(item.clone()));
                }
            });
        } else if ui.button("卸载插件").small().outline().clicked() {
            market.plugin_remove = Some(item.id.clone());
        }
    });

    panel(ui, |ui| {
        label(ui, "输入要处理的文本");
        if ui
            .textarea(&mut market.plugin_input)
            .multiline(4)
            .w_fill()
            .placeholder("输入插件要转换的文本")
            .aria_label("插件输入")
            .changed()
        {
            out.plugin = Some(MarketPluginAction::ClearOutput);
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(format!(
                "{} / {} B",
                market.plugin_input.len(),
                aster_plugin::MAX_INPUT
            ))
            .text_sm()
            .muted();
            if soft_primary(
                ui,
                "运行插件",
                !data.plugin_busy
                    && !market.plugin_input.is_empty()
                    && market.plugin_input.len() <= aster_plugin::MAX_INPUT,
            ) {
                out.plugin = Some(MarketPluginAction::Run(
                    item.clone(),
                    market.plugin_input.clone(),
                ));
            }
        });
        if let Some(output) = data.plugin_output {
            label(ui, "运行结果");
            ui.row()
                .w_fill()
                .p(10)
                .rounded(8)
                .bg(theme.muted)
                .children(|ui| {
                    ui.text(output).mono().selectable().w_fill().line_clamp(16);
                });
            ui.row().w_fill().gap(8).children(|ui| {
                if ui.button("复制结果").small().outline().clicked() {
                    ui.copy_text(output);
                }
                if data.role.can_run()
                    && data.active_session.is_some()
                    && !output.trim().is_empty()
                    && output.len() <= aster_plugin::MAX_INPUT
                    && soft_primary(ui, "加入当前会话草稿", true)
                {
                    out.draft_text = Some(output.to_owned());
                }
            });
        }
    });
}

fn appearance_detail(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let choice = match entry.item_id.as_str() {
        "light" => cpui::Appearance::Light,
        "dark" => cpui::Appearance::Dark,
        _ => cpui::Appearance::System,
    };
    panel(ui, |ui| {
        if entry.item_id == "system" {
            ui.row().w_fill().justify_center().gap(12).children(|ui| {
                theme_window(ui, false, 220., 130.);
                theme_window(ui, true, 220., 130.);
            });
        } else {
            ui.row().w_fill().justify_center().children(|ui| {
                theme_window(ui, entry.item_id == "dark", 320., 185.);
            });
        }
        ui.row().w_fill().justify_center().gap(8).children(|ui| {
            if entry.installed {
                badge(ui, "当前使用中", theme.success);
            } else if soft_primary(ui, "应用此外观", true) {
                out.appearance = Some(choice);
            }
        });
    });
    panel(ui, |ui| {
        ui.text("界面缩放").font_semibold().w_fill();
        ui.text("调整后立即生效，并保存在这台电脑。")
            .text_sm()
            .muted();
        let options = [
            (0, "自动适应主窗口"),
            (85, "85%"),
            (100, "100%"),
            (115, "115%"),
            (125, "125%"),
            (150, "150%"),
            (175, "175%"),
            (200, "200%"),
        ];
        let mut zoom = data.zoom;
        if crate::navigation::popup_select!(ui, ui.select(&mut zoom, &options).w(220)).changed() {
            out.zoom = Some(zoom);
        }
    });
    let _ = market;
}
