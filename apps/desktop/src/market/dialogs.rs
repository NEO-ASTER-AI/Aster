use super::pages::soft_primary;
use super::*;
use crate::design::panel;

pub(super) fn render_dialogs(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    render_add_dialog(ui, market, data, out);
    render_bot_dialog(ui, market, data, out);
    render_oauth_dialog(ui, market, out);
    pages::render_catalog_dialog(ui, market, data.role == Role::Admin, out);
}

fn render_add_dialog(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    ui.dialog("market-add").title("添加").children(|ui| {
        crate::navigation::PopupScope::open(ui);
        let modes = [
            (AddMode::Mcp, "MCP 服务器"),
            (AddMode::Skill, "技能"),
            (AddMode::Workflow, "工作流"),
        ];
        ui.tabs(&mut market.add_mode, &modes);
        ui.text("从外面加进来，先核对来源和权限，再添加到当前 Server。")
            .text_sm()
            .muted()
            .w_fill();
        if market.message_error && !market.message.is_empty() {
            {
                let danger = theme.danger;
                ui.text(&market.message)
                    .text_sm()
                    .text_color(danger)
                    .w_fill()
                    .line_clamp(4);
            }
        }
        match market.add_mode {
            AddMode::Mcp => add_mcp_form(ui, market, data, out),
            AddMode::Skill => add_skill_form(ui, market, data, out),
            AddMode::Workflow => add_workflow_form(ui, market, data, out),
        }
        if ui.dialog_dismissed("market-add") {
            clear_secret_drafts(market);
        }
    });
}

fn add_mcp_form(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    if !market.mcp_preset_note.is_empty() {
        ui.row()
            .w_fill()
            .p(8)
            .rounded(8)
            .bg(theme.muted)
            .children(|ui| {
                ui.text(&market.mcp_preset_note)
                    .text_sm()
                    .muted()
                    .w_fill()
                    .line_clamp(4);
            });
    }
    label(ui, "名字");
    ui.text_input(&mut market.mcp_name)
        .w_fill()
        .aria_label("MCP 服务名称")
        .placeholder("例如 github");
    label(ui, "地址或命令");
    ui.text_input(&mut market.mcp_endpoint)
        .w_fill()
        .aria_label("MCP 地址或命令")
        .placeholder("https://example.com/mcp 或 npx -y package");
    label(ui, "Bearer 密钥（可选，仅 HTTP）");
    ui.text_input(&mut market.mcp_secret)
        .w_fill()
        .password()
        .aria_label("MCP Bearer 密钥")
        .placeholder("仅写入 Server 的私有凭据文件");
    ui.text("密钥不会回传。本地命令服务不使用此处密钥，请改用高级设置里的环境变量。")
        .text_sm()
        .muted()
        .w_fill();

    if ui
        .button(if market.mcp_show_advanced {
            "收起高级设置"
        } else {
            "高级设置（Header / 环境变量）"
        })
        .small()
        .ghost()
        .clicked()
    {
        market.mcp_show_advanced = !market.mcp_show_advanced;
    }
    if market.mcp_show_advanced {
        if !market.mcp_env_hint.is_empty() {
            ui.text(format!(
                "Registry 标注的必填环境变量：{}（请逐项填写）",
                market.mcp_env_hint
            ))
            .text_sm()
            .text_color(theme.warning)
            .w_fill();
        }
        label(ui, "HTTP 自定义 Header（每行 Name: Value）");
        ui.textarea(&mut market.mcp_headers)
            .multiline(2)
            .w_fill()
            .aria_label("MCP 自定义请求头");
        label(ui, "stdio 环境变量（每行 KEY=VALUE）");
        ui.textarea(&mut market.mcp_env)
            .multiline(3)
            .w_fill()
            .aria_label("MCP 环境变量");
    }

    let add_check =
        crate::studio::mcp::parse_add(&market.mcp_name, &market.mcp_endpoint, &market.mcp_secret);
    let advanced_check = crate::studio::mcp::parse_advanced_both(
        &market.mcp_endpoint,
        !market.mcp_secret.is_empty(),
        &market.mcp_headers,
        &market.mcp_env,
    );
    if let Err(message) = &add_check {
        ui.text(*message)
            .text_sm()
            .text_color(theme.danger)
            .w_fill();
    }
    if let Err(message) = &advanced_check {
        ui.text(message).text_sm().text_color(theme.danger).w_fill();
    }
    if data.role != Role::Admin {
        ui.text("添加 MCP 服务需要 Server 管理员权限。")
            .text_sm()
            .text_color(theme.warning);
    }

    ui.row().w_fill().items_center().gap(8).children(|ui| {
        let http_url = match &add_check {
            Ok((_, McpEndpointInput::Http { url }, _)) => Some(url.clone()),
            _ => None,
        };
        if let Some(url) = http_url
            && ui
                .button("OAuth 授权")
                .small()
                .outline()
                .disabled(data.role != Role::Admin)
                .clicked()
        {
            let name = add_check
                .as_ref()
                .ok()
                .map(|item| item.0.clone())
                .unwrap_or_default();
            market.oauth = OAuthDraft {
                name: name.clone(),
                url: url.clone(),
                status: "正在发现授权服务器并注册客户端…".into(),
                ..OAuthDraft::default()
            };
            ui.close_dialog("market-add");
            clear_secret_drafts(market);
            ui.open_dialog("market-oauth");
            out.call(ext_call(Op::StartMcpOAuth { name, url }));
        }
        ui.spacer();
        if ui.button("取消").small().ghost().clicked() {
            ui.close_dialog("market-add");
            clear_secret_drafts(market);
        }
        let ready = data.role == Role::Admin
            && add_check.is_ok()
            && advanced_check.is_ok()
            && !market.busy
            && !data.offline;
        if soft_primary(
            ui,
            if market.busy {
                "正在添加…"
            } else {
                "添加服务"
            },
            ready,
        ) && let Ok((name, endpoint, secret)) = add_check.clone()
            && let Ok((extra_headers, extra_env)) = advanced_check.clone()
        {
            let action = if extra_headers.is_empty() && extra_env.is_empty() {
                Op::AddServer {
                    name,
                    endpoint,
                    secret,
                }
            } else {
                Op::AddServerAdvanced {
                    name,
                    endpoint,
                    secret,
                    extra_headers,
                    extra_env,
                }
            };
            out.busy_call(market, ext_call(action));
        }
    });
}

fn add_skill_form(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    ui.tabs(
        &mut market.skill_source,
        &[(0u8, "本地 SKILL.md"), (1u8, "从 GitHub 添加")],
    );
    if market.skill_source == 0 {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            if ui
                .button("选择 SKILL.md")
                .small()
                .outline()
                .icon(I::Upload)
                .clicked()
            {
                ui.show_file_dialog(
                    "market-skill-import",
                    cpui::FileDialog::open_file().title("选择 SKILL.md"),
                );
            }
            ui.text("文件不超过 64 KiB，正文不超过 32 KiB。")
                .text_sm()
                .muted();
        });
    } else {
        label(ui, "GitHub 文件地址");
        ui.text_input(&mut market.github_url)
            .w_fill()
            .aria_label("GitHub SKILL.md 地址")
            .placeholder("https://github.com/owner/repo/blob/main/SKILL.md");
        ui.text("支持 github.com/.../blob/<分支>/.../SKILL.md 或 raw.githubusercontent.com 直链；仅从该文件下载内容。")
            .text_sm().muted().w_fill();
        if soft_primary(
            ui,
            if market.github_loading {
                "正在读取…"
            } else {
                "读取 SKILL.md"
            },
            !market.github_loading,
        ) {
            out.fetch_github = Some(market.github_url.clone());
        }
    }

    if let Some(skill) = market.import_skill.clone() {
        let reserved = data
            .skills
            .iter()
            .any(|pkg| pkg.skill.name == skill.name && pkg.source != PackageSource::Installed);
        let installed = data
            .skills
            .iter()
            .find(|pkg| pkg.skill.name == skill.name)
            .and_then(|pkg| pkg.installed);
        let version_ok = installed.is_none_or(|version| skill.version > version);
        panel(ui, |ui| {
            ui.text(format!("安装预览 · {}", market.import_source))
                .text_sm()
                .muted()
                .w_fill();
            ui.text(format!("{}  ·  v{}", skill.name, skill.version))
                .font_semibold()
                .w_fill();
            ui.text(&skill.description).text_sm().muted().w_fill();
            ui.scroll()
                .w_fill()
                .h(120)
                .p(8)
                .rounded(8)
                .bg(theme.muted)
                .children(|ui| {
                    ui.text(&skill.instructions).text_sm().selectable().w_fill();
                });
            ui.text(model::skill_digest(&skill))
                .mono()
                .text_size(11)
                .muted()
                .w_fill();
            if reserved {
                ui.text("同名技能已被内置或 Server 目录占用，请换一个名称。")
                    .text_sm()
                    .text_color(theme.danger)
                    .w_fill();
            } else if !version_ok {
                ui.text(format!(
                    "本地版本须高于已安装的 v{}。",
                    installed.unwrap_or_default()
                ))
                .text_sm()
                .text_color(theme.warning)
                .w_fill();
            } else if data.role != Role::Admin {
                ui.text("安装技能到 Server 需要管理员权限。")
                    .text_sm()
                    .muted();
            }
            ui.row().w_fill().justify_end().gap(8).children(|ui| {
                if ui.button("清除预览").small().ghost().clicked() {
                    market.import_skill = None;
                    market.import_pending = None;
                }
                let digest = model::skill_digest(&skill);
                let pending = market
                    .import_pending
                    .as_ref()
                    .is_some_and(|(name, expected)| name == &skill.name && expected == &digest);
                if soft_primary(
                    ui,
                    if pending {
                        "正在安装…"
                    } else {
                        "确认安装到 Server"
                    },
                    data.role == Role::Admin && !reserved && version_ok && !market.busy,
                ) {
                    market.import_pending = Some((skill.name.clone(), digest.clone()));
                    out.busy_call(
                        market,
                        ext_call(Op::ImportLocalSkill {
                            skill: skill.clone(),
                            digest,
                        }),
                    );
                }
            });
        });
    }
}

fn add_workflow_form(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    ui.text(
        "粘贴工作流 JSON 或 Aster YAML 定义。导入时会创建独立副本并重新生成 ID，不覆盖已有流程。",
    )
    .text_sm()
    .muted()
    .w_fill();
    ui.textarea(&mut market.workflow_source)
        .multiline(9)
        .w_fill()
        .placeholder("name: 示例工作流\nnodes:\n  ...")
        .aria_label("工作流 JSON 或 YAML");
    ui.row().w_fill().gap(8).children(|ui| {
        if ui.button("检查工作流定义").small().outline().clicked() {
            let raw = market.workflow_source.trim();
            let parsed: Result<Workflow, String> = if raw.starts_with('{') {
                serde_json::from_str(raw).map_err(|error| format!("JSON 格式无效：{error}"))
            } else {
                aster_workflow::yaml::workflow_from_yaml(raw)
                    .map_err(|error| format!("YAML 格式无效：{error}"))
            };
            match parsed {
                Ok(mut workflow) => {
                    workflow.id = Uuid::new_v4().to_string();
                    workflow.revision = 0;
                    workflow.name = model::unique_name(
                        &workflow.name,
                        data.workflows.iter().map(|item| &item.name),
                    );
                    match aster_workflow::validate(&workflow, data.agents) {
                        Ok(()) => {
                            market.workflow_preview = Some(workflow);
                            market.workflow_error.clear();
                        }
                        Err(error) => {
                            market.workflow_preview = None;
                            market.workflow_error = format!("定义未通过校验：{error:#}");
                        }
                    }
                }
                Err(error) => {
                    market.workflow_preview = None;
                    market.workflow_error = error;
                }
            }
        }
        if ui.button("粘贴剪贴板内容").small().ghost().clicked()
            && let Some(text) = ui.clipboard_text().filter(|text| text.len() <= 1024 * 1024)
        {
            market.workflow_source = text;
        }
    });
    if !market.workflow_error.is_empty() {
        ui.text(&market.workflow_error)
            .text_sm()
            .text_color(theme.danger)
            .w_fill()
            .line_clamp(5);
    }
    if let Some(workflow) = market.workflow_preview.clone() {
        panel(ui, |ui| {
            ui.text(format!("待添加：{}", workflow.name))
                .font_semibold()
                .w_fill();
            ui.text(model::workflow_summary(&workflow))
                .text_sm()
                .muted()
                .w_fill();
            ui.text(format!("{} 个节点 · 校验通过", workflow.nodes.len()))
                .text_sm()
                .text_color(theme.success);
            ui.row().w_fill().justify_end().children(|ui| {
                if soft_primary(
                    ui,
                    "添加到我的工作流",
                    data.role.can_review() && !market.busy,
                ) {
                    out.busy_call(
                        market,
                        flow_call(Flow::Save {
                            workflow: workflow.clone(),
                        }),
                    );
                }
            });
        });
    }
}

fn render_bot_dialog(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let Some(mut draft) = market.bot_draft.clone() else {
        return;
    };
    ui.dialog("market-bot-template").title("使用模板创建 Bot").children(|ui| {
        crate::navigation::PopupScope::open(ui);
        ui.text(format!("模板：{}", draft.slug)).text_sm().muted().w_fill();
        label(ui, "Bot 名称");
        ui.text_input(&mut draft.name).w_fill().aria_label("模板 Bot 名称");
        label(ui, "Handle");
        ui.text_input(&mut draft.handle).w_fill().aria_label("模板 Bot Handle").placeholder("小写字母、数字、连字符");
        label(ui, "默认 Agent");
        if data.agents.is_empty() {
            ui.text("当前 Server 没有可用 Agent，暂时不能创建 Bot。").text_sm().text_color(theme.warning).w_fill();
        } else {
            let options: Vec<(String, String)> = data.agents.iter().map(|agent| (agent.clone(), agent.clone())).collect();
            let _ = crate::navigation::popup_select!(ui, ui.select(&mut draft.agent, &options).w_fill());
        }
        label(ui, "模型（可选，留空跟随 Agent 默认）");
        ui.text_input(&mut draft.model).w_fill().aria_label("模板 Bot 模型");
        label(ui, "头像");
        ui.row().w_fill().gap(5).items_center().children(|ui| {
            for avatar in ["🦉", "🦊", "🐼", "🐨", "🐧", "🦁"] {
                if ui.button(avatar).small().ghost().clicked() {
                    draft.avatar = avatar.to_owned();
                }
            }
        });
        label(ui, "角色说明（ROLE.md）");
        ui.textarea(&mut draft.role_md).multiline(8).w_fill().aria_label("模板 Bot 角色说明");

        let handle = aster_protocol::normalize_bot_handle(&draft.handle);
        let issue = if data.role != Role::Admin {
            Some("创建 Bot 需要 Server 管理员权限。")
        } else if draft.name.trim().is_empty() || draft.name.chars().count() > 80 {
            Some("请填写不超过 80 字的 Bot 名称。")
        } else if !aster_protocol::bot_handle_valid(&handle) {
            Some("Handle 须以字母或数字开头，只含小写字母、数字、短横线或下划线（最多 32 字节）。")
        } else if draft.role_md.trim().is_empty() || draft.role_md.len() > 65_536 {
            Some("角色说明不能为空且不能超过 64 KiB。")
        } else if draft.agent.trim().is_empty() {
            Some("请选择默认 Agent。")
        } else {
            None
        };
        if let Some(issue) = issue {
            ui.text(issue).text_sm().text_color(theme.warning).w_fill();
        }
        if !market.bot_error.is_empty() {
            ui.text(&market.bot_error).text_sm().text_color(theme.danger).w_fill().line_clamp(5);
        }
        let pending = market.pending_bot.is_some();
        ui.row().w_fill().justify_end().gap(8).children(|ui| {
            if ui.button("取消").small().ghost().disabled(pending).clicked() {
                market.bot_draft = None;
                ui.close_dialog("market-bot-template");
            }
            let enabled = issue.is_none() && !pending && !data.offline;
            if soft_primary(ui, if pending { "正在创建…" } else { "创建 Bot" }, enabled) {
                let summary = aster_protocol::bot_role_summary(&draft.role_md);
                let options = BotCreateOptions {
                    handle: Some(handle),
                    description: (!summary.is_empty()).then_some(summary),
                    authorized_projects: Vec::new(),
                    ..BotCreateOptions::default()
                };
                let template = model::bot_templates().iter().find(|template| template.slug == draft.slug);
                let skills = template.map_or_else(Vec::new, |item| item.skills.iter().map(|s| s.to_string()).collect());
                let mcp = template.map_or_else(Vec::new, |item| item.mcp.iter().map(|s| s.to_string()).collect());
                let name = draft.name.trim().to_owned();
                let role_md = draft.role_md.trim().to_owned();
                market.pending_bot = Some(PendingBot {
                    name: name.clone(),
                    role_md: role_md.clone(),
                    skills,
                    mcp,
                });
                market.bot_error.clear();
                let action = BotAction::Create {
                    name,
                    role_md,
                    agent: draft.agent.trim().to_owned(),
                    model: if draft.model.trim().is_empty() { None } else { Some(draft.model.trim().to_owned()) },
                    avatar: if draft.avatar.trim().is_empty() { None } else { Some(draft.avatar.clone()) },
                    options: Some(options),
                };
                out.busy_call(market, Call::Bot { action });
            }
        });
    });
    if market.bot_draft.is_some() {
        market.bot_draft = Some(draft);
    }
}

fn render_oauth_dialog(ui: &mut Ui<'_>, market: &mut MarketState, out: &mut MarketIntents) {
    let theme = ui.theme();

    ui.dialog("market-oauth").title("MCP OAuth 授权").children(|ui| {
        crate::navigation::PopupScope::open(ui);
        ui.text("通过 OAuth 2.1（PKCE S256 + 动态客户端注册）获取访问令牌；令牌只写入 Server 的 0600 私有文件。")
            .text_sm().muted().w_fill();
        label(ui, "服务名");
        ui.text(&market.oauth.name).mono().w_fill();
        label(ui, "HTTP 地址");
        ui.text(&market.oauth.url).mono().text_sm().w_fill();
        if !market.oauth.auth_url.is_empty() {
            label(ui, "授权链接");
            ui.scroll().w_fill().h(64).p(8).rounded(8).bg(theme.muted).children(|ui| {
                ui.text(&market.oauth.auth_url).text_sm().mono().w_fill().selectable();
            });
            ui.row().w_fill().gap(8).children(|ui| {
                if ui.button("复制授权链接").small().outline().clicked() {
                    ui.copy_text(&market.oauth.auth_url);
                }
                if ui.button("打开浏览器").small().outline().clicked() {
                    match open_external_url(&market.oauth.auth_url) {
                        Ok(()) => market.oauth.status = "已尝试打开系统浏览器。".into(),
                        Err(error) => market.oauth.error = format!("无法自动打开浏览器：{error}"),
                    }
                }
            });
        }
        label(ui, "回调地址");
        ui.text_input(&mut market.oauth.callback)
            .w_fill()
            .aria_label("OAuth 回调地址")
            .placeholder("http://127.0.0.1:.../callback?code=...&state=...");
        if !market.oauth.status.is_empty() {
            ui.text(&market.oauth.status).text_sm().muted().w_fill();
        }
        if !market.oauth.error.is_empty() {
            ui.text(&market.oauth.error).text_sm().text_color(theme.danger).w_fill();
        }
        if market.oauth.completed {
            ui.text("授权已完成，服务已保存。").text_sm().text_color(theme.success);
        }
        ui.row().w_fill().justify_end().gap(8).children(|ui| {
            if ui.button("完成").small().ghost().clicked() {
                ui.close_dialog("market-oauth");
            }
            if ui.button("查询状态").small().outline().clicked() {
                out.call(ext_call(Op::McpOAuthStatus { name: market.oauth.name.clone() }));
            }
            if soft_primary(ui, "完成授权", !market.oauth.callback.trim().is_empty() && !market.oauth.name.is_empty()) {
                out.busy_call(
                    market,
                    ext_call(Op::CompleteMcpOAuth {
                        name: market.oauth.name.clone(),
                        url: market.oauth.url.clone(),
                        callback_url: market.oauth.callback.trim().to_owned(),
                    }),
                );
            }
        });
    });
}
