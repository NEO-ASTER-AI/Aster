use super::*;

pub(super) fn mcp_key(name: &str) -> String {
    format!("mcp:{name}")
}

pub(super) fn skill_key(name: &str) -> String {
    format!("skill:{name}")
}

pub(super) fn workflow_key(id: &str) -> String {
    format!("workflow:{id}")
}

pub(super) fn plugin_key(id: &str) -> String {
    format!("plugin:{id}")
}

pub(super) fn soft_primary(ui: &mut Ui<'_>, text: &str, enabled: bool) -> bool {
    let theme = ui.theme();

    let theme = design::soft_primary_theme(theme, enabled, theme.is_dark());
    ui.with_theme(theme, |ui| {
        ui.button(text)
            .small()
            .primary()
            .disabled(!enabled)
            .clicked()
    })
}

pub(super) fn choice_chip(ui: &mut Ui<'_>, text: &str, active: bool) -> bool {
    let theme = ui.theme();

    let t = theme;
    let mut style = t;
    style.radius = 999.;
    style.radius_sm = 999.;
    style.radius_lg = 999.;
    style.control_height_sm = 26.;
    style.accent = design::chip_bg(t.is_dark());
    style.accent_foreground = t.foreground;
    style.accent_hover = t.surface.mix(t.foreground, 0.11);
    style.accent_active = t.surface.mix(t.foreground, 0.15);
    style.muted = t.surface.mix(t.foreground, 0.06);
    ui.with_theme(style, |ui| {
        if active {
            ui.button(text).small().primary().clicked()
        } else {
            ui.button(text).small().ghost().clicked()
        }
    })
}

pub(super) fn icon_tile(ui: &mut Ui<'_>, icon: I, bg: cpui::Color, fg: cpui::Color, size: f32) {
    ui.row()
        .size(size, size)
        .rounded(size * 0.26)
        .bg(bg)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.icon(icon).size(size * 0.5).text_color(fg);
        });
}

fn kind_palette(kind: MarketKind) -> (cpui::Color, cpui::Color) {
    match kind {
        MarketKind::Mcp => (cpui::Color::hex(0x242438), cpui::Color::hex(0xffffff)),
        MarketKind::Skills => (cpui::Color::hex(0x0e7490), cpui::Color::hex(0xffffff)),
        MarketKind::Workflows => (cpui::Color::hex(0x0f766e), cpui::Color::hex(0xffffff)),
        MarketKind::Templates => (cpui::Color::hex(0xf3ece3), cpui::Color::hex(0x9a4b1f)),
        MarketKind::Plugins => (cpui::Color::hex(0x2563eb), cpui::Color::hex(0xffffff)),
        MarketKind::Appearance => (cpui::Color::hex(0x7c3aed), cpui::Color::hex(0xffffff)),
    }
}

pub(super) fn theme_window(ui: &mut Ui<'_>, dark: bool, width: f32, height: f32) {
    let bg = cpui::Color::hex(if dark { 0x1f2025 } else { 0xffffff });
    let side = cpui::Color::hex(if dark { 0x15161a } else { 0xf4f4f6 });
    let ink = cpui::Color::hex(if dark { 0x3a3c45 } else { 0xe5e7eb });
    let border = cpui::Color::hex(if dark { 0x383a43 } else { 0xe4e4e8 });
    ui.row()
        .w(width)
        .h(height)
        .rounded(8)
        .bg(bg)
        .border(1, border)
        .overflow_hidden()
        .children(|ui| {
            ui.column()
                .w(width * 0.24)
                .h_fill()
                .bg(side)
                .p(6)
                .gap(4)
                .children(|ui| {
                    ui.row().h(5).w_fill().rounded(3).bg(ink).children(|_| {});
                    ui.row()
                        .h(4)
                        .w(28)
                        .rounded(2)
                        .bg(ink.alpha(0.6))
                        .children(|_| {});
                    ui.row()
                        .h(4)
                        .w(34)
                        .rounded(2)
                        .bg(ink.alpha(0.4))
                        .children(|_| {});
                });
            ui.column().w_fill().h_fill().p(8).gap(5).children(|ui| {
                ui.row().h(5).w(40).rounded(3).bg(ink).children(|_| {});
                ui.column()
                    .w_fill()
                    .p(6)
                    .rounded(5)
                    .bg(ink.alpha(0.35))
                    .gap(3)
                    .children(|ui| {
                        ui.row().h(3).w_fill().bg(ink).children(|_| {});
                        ui.row().h(3).w(44).bg(ink).children(|_| {});
                    });
                ui.row()
                    .h(5)
                    .w(26)
                    .rounded(3)
                    .bg(cpui::Color::hex(0x3b82f6).alpha(0.65))
                    .children(|_| {});
            });
        });
}

pub(super) fn build_entries(market: &MarketState, data: &MarketData<'_>) -> Vec<MarketEntry> {
    let mut entries = Vec::new();
    for service in data.mcp {
        let preset = model::mcp_presets().iter().find(|preset| {
            preset.name == service.name
                || service.origin == preset.endpoint
                || service.name.to_lowercase().contains(preset.id)
        });
        let (icon, description) = preset.map_or_else(
            || {
                (
                    I::Plug,
                    format!(
                        "Server 上的 MCP 服务：{}（{}）",
                        service.origin, service.transport
                    ),
                )
            },
            |preset| (preset.icon, preset.description.to_owned()),
        );
        entries.push(MarketEntry {
            key: mcp_key(&service.name),
            kind: MarketKind::Mcp,
            item_id: service.name.clone(),
            title: preset.map_or(service.name.clone(), |preset| preset.title.to_owned()),
            description,
            meta: format!("{} · {}", service.transport, service.protocol),
            source: "Server 已配置".into(),
            badge: if service.authenticated {
                "已认证".into()
            } else {
                service.transport.clone()
            },
            status: "已配置".into(),
            icon,
            installed: true,
            built_in: false,
            rank: 2,
            tags: vec![
                "已配置".into(),
                if service.transport.to_lowercase().contains("stdio") {
                    "stdio".into()
                } else {
                    "http".into()
                },
            ],
        });
    }
    for preset in model::mcp_presets() {
        if data.mcp.iter().any(|service| {
            service.name == preset.name
                || service.origin == preset.endpoint
                || service.name.to_lowercase().contains(preset.id)
        }) {
            continue;
        }
        entries.push(MarketEntry {
            key: format!("preset:{}", preset.id),
            kind: MarketKind::Mcp,
            item_id: preset.id.to_owned(),
            title: preset.title.to_owned(),
            description: preset.description.to_owned(),
            meta: if preset.endpoint.starts_with("http") {
                "远程 HTTP"
            } else {
                "本地命令"
            }
            .into(),
            source: "精选 MCP".into(),
            badge: "官方目录推荐".into(),
            status: "可连接".into(),
            icon: preset.icon,
            installed: false,
            built_in: true,
            rank: 3,
            tags: vec![
                "推荐".into(),
                if preset.endpoint.starts_with("http") {
                    "http"
                } else {
                    "stdio"
                }
                .into(),
            ],
        });
    }
    for item in &market.registry_items {
        entries.push(MarketEntry {
            key: format!("registry:{}", item.name),
            kind: MarketKind::Mcp,
            item_id: item.name.clone(),
            title: item.title.clone(),
            description: item.description.clone(),
            meta: if item.is_http {
                "远程 HTTP"
            } else {
                "npm · stdio"
            }
            .into(),
            source: "MCP Registry".into(),
            badge: if item.version.is_empty() {
                "Registry".into()
            } else {
                format!("v{}", item.version.trim_start_matches('v'))
            },
            status: "Registry".into(),
            icon: I::Plug,
            installed: false,
            built_in: false,
            rank: 0,
            tags: vec![
                "registry".into(),
                if item.is_http { "http" } else { "stdio" }.into(),
            ],
        });
    }

    for pkg in data.skills {
        let skill = &pkg.skill;
        let conflict = pkg.installed.is_some() && !pkg.installed_matches_catalog;
        let current = pkg.installed == Some(skill.version);
        let status = if conflict {
            "版本冲突"
        } else if current {
            "已安装"
        } else if pkg.installed.is_some() {
            "可升级"
        } else {
            "可安装"
        };
        let source = match pkg.source {
            PackageSource::BuiltIn => "Aster 内置",
            PackageSource::Server => "Server 目录",
            PackageSource::Installed => "本机导入",
            PackageSource::Remote => "公共市场目录",
        };
        entries.push(MarketEntry {
            key: skill_key(&skill.name),
            kind: MarketKind::Skills,
            item_id: skill.name.clone(),
            title: skill.name.clone(),
            description: skill.description.clone(),
            meta: pkg.category.clone(),
            source: source.into(),
            badge: if let Some(installed) = pkg.installed {
                if current {
                    format!("v{installed}")
                } else {
                    format!("v{installed} → v{}", skill.version)
                }
            } else {
                format!("v{}", skill.version)
            },
            status: status.into(),
            icon: I::Sparkle,
            installed: pkg.installed.is_some(),
            built_in: pkg.source == PackageSource::BuiltIn,
            rank: skill.version,
            tags: if pkg.category.is_empty() {
                vec![source.to_owned()]
            } else {
                vec![pkg.category.clone(), source.to_owned()]
            },
        });
    }

    for workflow in data.workflows {
        let has_approval = workflow
            .nodes
            .iter()
            .any(|node| matches!(node.step, aster_protocol::Step::Approval { .. }));
        entries.push(MarketEntry {
            key: workflow_key(&workflow.id),
            kind: MarketKind::Workflows,
            item_id: workflow.id.clone(),
            title: workflow.name.clone(),
            description: model::workflow_summary(workflow),
            meta: format!("{} 个节点 · r{}", workflow.nodes.len(), workflow.revision),
            source: "我的工作流".into(),
            badge: format!("r{}", workflow.revision),
            status: "已保存".into(),
            icon: I::Diagram,
            installed: true,
            built_in: false,
            rank: workflow.revision,
            tags: if has_approval {
                vec!["已保存".into(), "含审批".into()]
            } else {
                vec!["已保存".into()]
            },
        });
    }
    let agent = if data.active_agent.is_empty() {
        "local"
    } else {
        data.active_agent.as_str()
    };
    for (index, workflow) in crate::studio::Studio::workflow_templates(agent, data.agents)
        .iter()
        .enumerate()
    {
        entries.push(MarketEntry {
            key: format!("wf-template:{index}"),
            kind: MarketKind::Workflows,
            item_id: index.to_string(),
            title: workflow.name.clone(),
            description: model::WORKFLOW_TEMPLATE_LINES
                .get(index)
                .copied()
                .unwrap_or("可编辑的 Aster 工作流模板。")
                .to_owned(),
            meta: model::workflow_summary(workflow),
            source: "Aster 内置模板".into(),
            badge: "模板".into(),
            status: "可添加".into(),
            icon: I::GitBranch,
            installed: data.workflows.iter().any(|item| {
                item.name == workflow.name || item.name.starts_with(&format!("{}（", workflow.name))
            }),
            built_in: true,
            rank: 1,
            tags: vec!["工作流模板".into()],
        });
    }

    for template in model::bot_templates() {
        entries.push(MarketEntry {
            key: format!("bot-template:{}", template.slug),
            kind: MarketKind::Templates,
            item_id: template.slug.to_owned(),
            title: template.name.to_owned(),
            description: template.description.to_owned(),
            meta: format!(
                "推荐技能 {} 项 · 开场示例 {} 条",
                template.skills.len(),
                template.starters.len()
            ),
            source: "Bot 模板".into(),
            badge: "Bot".into(),
            status: "可直接使用".into(),
            icon: template.icon,
            installed: false,
            built_in: true,
            rank: 2,
            tags: vec!["Bot 模板".into()],
        });
    }
    for role in model::role_templates() {
        let installed = data
            .skills
            .iter()
            .any(|pkg| pkg.skill.name == role.slug && pkg.installed.is_some());
        entries.push(MarketEntry {
            key: format!("role-template:{}", role.slug),
            kind: MarketKind::Templates,
            item_id: role.slug.to_owned(),
            title: role.name.to_owned(),
            description: role.description.to_owned(),
            meta: "保存为技能后可在任意会话运行".into(),
            source: "角色模板".into(),
            badge: "角色".into(),
            status: if installed { "已保存" } else { "可用" }.into(),
            icon: role.icon,
            installed,
            built_in: true,
            rank: 1,
            tags: vec!["角色模板".into()],
        });
    }

    for entry in data.plugins {
        entries.push(MarketEntry {
            key: plugin_key(&entry.id),
            kind: MarketKind::Plugins,
            item_id: entry.id.clone(),
            title: entry.name.clone(),
            description: entry.description.clone(),
            meta: format!("{} B · 离线 WASM 沙箱", entry.size),
            source: "本机已安装".into(),
            badge: format!("v{}", entry.version),
            status: "已安装".into(),
            icon: I::Package,
            installed: true,
            built_in: false,
            rank: entry.version,
            tags: vec!["已安装".into()],
        });
    }
    let example = aster_plugin::Package::example();
    if !data
        .plugins
        .iter()
        .any(|entry| entry.id == example.entry().id)
    {
        entries.push(MarketEntry {
            key: "plugin-example".into(),
            kind: MarketKind::Plugins,
            item_id: example.entry().id.clone(),
            title: example.entry().name.clone(),
            description: example.entry().description.clone(),
            meta: "Aster 官方示例 · 仅文本输入输出".into(),
            source: "内置示例".into(),
            badge: "WASM".into(),
            status: "可安装".into(),
            icon: I::Code,
            installed: false,
            built_in: true,
            rank: 1,
            tags: vec!["可安装".into()],
        });
    }

    for (mode, label, line, dark) in [
        (
            "light",
            "浅色外观",
            "明亮干净的浅色工作台，适合日间与文档场景。",
            false,
        ),
        (
            "dark",
            "深色外观",
            "低亮度深色界面，适合夜间与长时间编码。",
            true,
        ),
        (
            "system",
            "跟随系统",
            "跟随操作系统的浅色或深色偏好自动切换。",
            false,
        ),
    ] {
        let active = match mode {
            "light" => !data.follow_system && !data.dark,
            "dark" => !data.follow_system && data.dark,
            _ => data.follow_system,
        };
        entries.push(MarketEntry {
            key: format!("theme:{mode}"),
            kind: MarketKind::Appearance,
            item_id: mode.to_owned(),
            title: label.to_owned(),
            description: line.to_owned(),
            meta: "仅保存在此设备".into(),
            source: "本机外观".into(),
            badge: if dark { "深色" } else { "浅色" }.into(),
            status: if active { "使用中" } else { "可切换" }.into(),
            icon: if dark { I::Cloud } else { I::Palette },
            installed: active,
            built_in: true,
            rank: 1,
            tags: vec![mode.to_owned()],
        });
    }
    entries
}

pub(super) fn render_market(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let entries = build_entries(market, data);
    if let Some(key) = market.selected.as_ref()
        && let Some(name) = key.strip_prefix("mcp:")
        && !market.requested_tools.contains(name)
    {
        market.requested_tools.insert(name.to_owned());
        market.tools_loading = true;
        market.tools_server = name.to_owned();
        out.call(ext_call(Op::Tools {
            server: name.to_owned(),
        }));
    }

    let t = theme;
    ui.column().fill().bg(t.surface).gap(0).children(|ui| {
        if !data.inline_search && (market.search_open || !market.query.is_empty()) {
            ui.row()
                .w_fill()
                .px(20)
                .py(7)
                .gap(8)
                .items_center()
                .border(1, t.border)
                .children(|ui| {
                    let response = ui
                        .text_input(&mut market.query)
                        .icon(I::Search)
                        .clearable()
                        .w_fill()
                        .placeholder("搜索技能、MCP、工作流、模板、插件…")
                        .aria_label("搜索市场")
                        .response();
                    if market.focus_search {
                        ui.focus(&response);
                        market.focus_search = false;
                    }
                    if response.changed() {
                        market.selected = None;
                    }
                    if ui.button("关闭").small().ghost().clicked() {
                        market.query.clear();
                        market.search_open = false;
                    }
                });
        }
        if !market.message.is_empty() {
            let color = if market.message_error {
                t.danger
            } else {
                t.success
            };
            ui.row()
                .w_fill()
                .px(20)
                .py(6)
                .gap(8)
                .items_center()
                .bg(t.surface.mix(color, 0.08))
                .children(|ui| {
                    ui.icon(if market.message_error {
                        I::Alert
                    } else {
                        I::Check
                    })
                    .size(15)
                    .text_color(color);
                    ui.text(&market.message)
                        .text_sm()
                        .text_color(color)
                        .w_fill()
                        .line_clamp(2);
                    if icon(ui, "关闭市场提示", I::Close) {
                        market.message.clear();
                    }
                });
        }

        ui.scroll().fill().w_fill().px(20).py(22).children(|ui| {
            let width = (ui.available_width() - 24.).clamp(1., 920.);
            ui.row().w_fill().justify_center().children(|ui| {
                ui.column().w(width).gap(20).py(4).children(|ui| {
                    if !market.query.trim().is_empty() {
                        render_search(ui, market, data, &entries, out);
                    } else if let Some(key) = market.selected.clone() {
                        detail::render_detail(ui, market, data, &entries, &key, out);
                    } else {
                        match market.tab {
                            MarketTab::Discover => render_discover(ui, market, data, &entries, out),
                            MarketTab::Mcp
                            | MarketTab::Skills
                            | MarketTab::Workflows
                            | MarketTab::Templates
                            | MarketTab::Plugins
                            | MarketTab::Appearance => render_kind(
                                ui,
                                market,
                                data,
                                &entries,
                                market.tab.kind().unwrap(),
                                out,
                            ),
                            MarketTab::Installed => render_installed(ui, market, &entries),
                            MarketTab::Publish => render_publish(ui, market, data, out),
                        }
                    }
                });
            });
        });
        dialogs::render_dialogs(ui, market, data, out);
    });
}

fn page_heading(ui: &mut Ui<'_>, title: &str, line: &str, count: Option<usize>) {
    ui.column().w_fill().gap(5).children(|ui| {
        ui.row().w_fill().items_center().gap(9).children(|ui| {
            ui.text(title).text_size(24).font_semibold();
            if let Some(count) = count {
                ui.text(format!("{count}")).text_sm().muted();
            }
            ui.spacer();
        });
        ui.text(line).text_size(13).muted().w_fill().line_height(19);
    });
}

fn catalog_banner(ui: &mut Ui<'_>, market: &mut MarketState, out: &mut MarketIntents) {
    let theme = ui.theme();

    let Some(info) = market.catalog_info.clone() else {
        return;
    };
    if !info.enabled {
        panel(ui, |ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.icon(I::ShieldCheck).size(20).text_color(theme.muted_foreground);
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text("本地模式下，公共目录是关着的").font_semibold();
                    ui.text("开启后仅从配置的目录地址拉取公开技能清单，不会发送你和项目的任何信息。内置技能、模板与本地服务仍可直接使用。")
                        .muted()
                        .text_sm()
                        .w_fill()
                        .line_height(18);
                });
                if ui.button("目录设置").small().outline().clicked() {
                    market.open_catalog_dialog = true;
                }
            });
        });
    } else if let Some(error) = &info.error {
        let t = theme;
        ui.column()
            .w_fill()
            .p(14)
            .rounded(12)
            .gap(6)
            .bg(t.warning.alpha(0.10))
            .border(1, t.warning.alpha(0.35))
            .children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.icon(I::Alert).size(16).text_color(t.warning);
                    ui.text("连不上市场").font_semibold().text_color(t.warning);
                    ui.spacer();
                    if ui
                        .button("重试")
                        .small()
                        .outline()
                        .disabled(market.busy)
                        .clicked()
                    {
                        out.busy_call(market, ext_call(Op::SyncRemoteCatalog));
                    }
                });
                ui.text("装好的东西照常能用。").text_sm().w_fill();
                ui.text(error).muted().text_sm().w_fill().line_clamp(2);
            });
    } else {
        ui.row()
            .w_fill()
            .items_center()
            .gap(8)
            .px(2)
            .children(|ui| {
                ui.icon(I::Globe)
                    .size(14)
                    .text_color(design::blue(theme.is_dark()));
                ui.text(format!("公共目录已连接 · 缓存 {} 个远端技能", info.count))
                    .text_sm()
                    .muted();
                ui.spacer();
                if ui.button("目录设置").small().ghost().clicked() {
                    market.open_catalog_dialog = true;
                }
            });
    }
}

fn art_icon_button(
    ui: &mut Ui<'_>,
    label: &str,
    icon_name: I,
    bg: cpui::Color,
    fg: cpui::Color,
) -> bool {
    let theme = ui.theme();

    let mut theme = theme;
    theme.radius = 11.;
    theme.radius_sm = 11.;
    theme.radius_lg = 11.;
    theme.control_height_sm = 44.;
    theme.accent = bg;
    theme.accent_hover = bg.mix(cpui::Color::hex(0xffffff), 0.10);
    theme.accent_active = bg.mix(cpui::Color::hex(0x000000), 0.08);
    theme.accent_foreground = fg;
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(icon_name)
            .small()
            .primary()
            .icon_only()
            .w(44)
            .tooltip(label)
            .aria_label(format!("预览 {label}"))
            .clicked()
    })
}

fn kind_card(ui: &mut Ui<'_>, kind: MarketKind, entries: &[MarketEntry], market: &mut MarketState) {
    let theme = ui.theme();

    let dark = theme.is_dark();
    let plate = cpui::Color::hex(if dark { 0x1d1d21 } else { 0xf6f6f7 });
    let plate_hover = cpui::Color::hex(if dark { 0x25252b } else { 0xf0f0f3 });
    let card_height = if ui.window_size().0 < 900. {
        184.
    } else {
        192.
    };
    let mut open_key = None;
    let mut open_kind = false;
    let (_, card) = ui
        .column()
        .w_fill()
        .h(card_height)
        .p(18)
        .rounded(16)
        .bg(plate)
        .justify_between()
        .hover(|style| style.bg(plate_hover))
        .children_with_response(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.row().w_fill().gap(3).items_center().children(|ui| {
                    ui.text(kind.label()).text_size(16).font_semibold();
                    ui.icon(I::ChevronRight)
                        .size(14)
                        .text_color(theme.muted_foreground);
                });
                ui.text(kind.line())
                    .text_sm()
                    .muted()
                    .w_fill()
                    .line_height(19)
                    .line_clamp(2);
            });
            match kind {
                MarketKind::Mcp
                | MarketKind::Skills
                | MarketKind::Plugins
                | MarketKind::Templates => {
                    let candidates: Vec<(String, I, cpui::Color, cpui::Color, Option<String>)> =
                        match kind {
                            MarketKind::Mcp => model::mcp_presets()
                                .iter()
                                .take(4)
                                .enumerate()
                                .map(|(i, preset)| {
                                    let palette = [
                                        (cpui::Color::hex(0x17171c), cpui::Color::hex(0xffffff)),
                                        (cpui::Color::hex(0xffffff), cpui::Color::hex(0x26262b)),
                                        (cpui::Color::hex(0xeaf1ff), cpui::Color::hex(0x2563eb)),
                                        (cpui::Color::hex(0xecfdf3), cpui::Color::hex(0x15803d)),
                                    ][i];
                                    (
                                        preset.title.to_owned(),
                                        preset.icon,
                                        palette.0,
                                        palette.1,
                                        Some(format!("preset:{}", preset.id)),
                                    )
                                })
                                .collect(),
                            MarketKind::Skills => entries
                                .iter()
                                .filter(|entry| entry.kind == MarketKind::Skills)
                                .take(4)
                                .enumerate()
                                .map(|(i, entry)| {
                                    let palette = [
                                        (cpui::Color::hex(0x0ea5e9), cpui::Color::hex(0xffffff)),
                                        (cpui::Color::hex(0xdc2626), cpui::Color::hex(0xffffff)),
                                        (cpui::Color::hex(0x16a34a), cpui::Color::hex(0xffffff)),
                                        (cpui::Color::hex(0x059669), cpui::Color::hex(0xffffff)),
                                    ][i];
                                    (
                                        entry.title.clone(),
                                        [I::ShieldCheck, I::FileText, I::Checklist, I::Package][i],
                                        palette.0,
                                        palette.1,
                                        Some(entry.key.clone()),
                                    )
                                })
                                .collect(),
                            MarketKind::Plugins => {
                                let mut items: Vec<_> = entries
                                    .iter()
                                    .filter(|entry| entry.kind == MarketKind::Plugins)
                                    .take(4)
                                    .enumerate()
                                    .map(|(i, entry)| {
                                        let palette = [
                                            (
                                                cpui::Color::hex(0x0ea5e9),
                                                cpui::Color::hex(0xffffff),
                                            ),
                                            (
                                                cpui::Color::hex(0x2563eb),
                                                cpui::Color::hex(0xffffff),
                                            ),
                                            (
                                                cpui::Color::hex(0xea580c),
                                                cpui::Color::hex(0xffffff),
                                            ),
                                            (
                                                cpui::Color::hex(0x26262c),
                                                cpui::Color::hex(0xfbbf24),
                                            ),
                                        ][i];
                                        (
                                            entry.title.clone(),
                                            [I::Globe, I::Plug, I::Code, I::Terminal][i],
                                            palette.0,
                                            palette.1,
                                            Some(entry.key.clone()),
                                        )
                                    })
                                    .collect();
                                while items.len() < 4 {
                                    let fallbacks = [
                                        (
                                            "浏览离线插件",
                                            I::Package,
                                            cpui::Color::hex(0x0ea5e9),
                                            cpui::Color::hex(0xffffff),
                                        ),
                                        (
                                            "导入插件包",
                                            I::Upload,
                                            cpui::Color::hex(0x3b82f6),
                                            cpui::Color::hex(0xffffff),
                                        ),
                                        (
                                            "本地文本过滤",
                                            I::Code,
                                            cpui::Color::hex(0xf97316),
                                            cpui::Color::hex(0xffffff),
                                        ),
                                        (
                                            "WASM 沙箱",
                                            I::ShieldCheck,
                                            cpui::Color::hex(0x26262c),
                                            cpui::Color::hex(0xfbbf24),
                                        ),
                                    ];
                                    let fallback = fallbacks[items.len()];
                                    items.push((
                                        fallback.0.into(),
                                        fallback.1,
                                        fallback.2,
                                        fallback.3,
                                        None,
                                    ));
                                }
                                items
                            }
                            _ => model::bot_templates()
                                .iter()
                                .take(4)
                                .map(|template| {
                                    let bg = cpui::Color::hex(template.accent).alpha(0.15);
                                    (
                                        template.name.to_owned(),
                                        template.icon,
                                        bg,
                                        cpui::Color::hex(template.accent),
                                        Some(format!("bot-template:{}", template.slug)),
                                    )
                                })
                                .collect(),
                        };
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        for (label, icon_name, bg, fg, key) in candidates {
                            if art_icon_button(ui, &label, icon_name, bg, fg) {
                                if let Some(key) = key {
                                    open_key = Some(key);
                                } else {
                                    open_kind = true;
                                }
                            }
                        }
                    });
                }
                MarketKind::Workflows => {
                    ui.column().w_fill().gap(6).children(|ui| {
                        let labels = ["重构计划", "钉住行为", "重构", "审查"];
                        ui.row().w_fill().items_center().gap(4).children(|ui| {
                            for (index, _) in labels.iter().enumerate() {
                                let bg =
                                    cpui::Color::hex(if index == 0 { 0x10b981 } else { 0xd1fae5 });
                                let fg =
                                    cpui::Color::hex(if index == 0 { 0xffffff } else { 0x047857 });
                                ui.row()
                                    .size(24, 24)
                                    .rounded(12)
                                    .bg(bg)
                                    .items_center()
                                    .justify_center()
                                    .children(|ui| {
                                        if index == 0 {
                                            ui.icon(I::User).size(12).text_color(fg);
                                        } else {
                                            ui.text(format!("{}", index + 1))
                                                .text_size(11)
                                                .text_color(fg);
                                        }
                                    });
                                if index + 1 < labels.len() {
                                    ui.row()
                                        .w(18)
                                        .h(2)
                                        .bg(cpui::Color::hex(0xa7f3d0))
                                        .children(|_| {});
                                }
                            }
                        });
                        ui.row().w_fill().gap(10).children(|ui| {
                            for label in labels {
                                ui.text(label).text_size(11).muted();
                            }
                        });
                    });
                }
                MarketKind::Appearance => {
                    ui.row().w_fill().h(54).items_end().children(|ui| {
                        ui.row()
                            .w(92)
                            .h(48)
                            .rounded(8)
                            .bg(cpui::Color::hex(0xf3f4f6))
                            .p(3)
                            .children(|ui| {
                                theme_window(ui, false, 84., 42.);
                            });
                        ui.row()
                            .w(96)
                            .h(52)
                            .ml(-18)
                            .rounded(8)
                            .bg(cpui::Color::hex(0x3f3f46))
                            .p(3)
                            .children(|ui| {
                                theme_window(ui, true, 88., 46.);
                            });
                    });
                }
            }
        });
    if card.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if let Some(key) = open_key {
        market.open_detail(key);
    } else if open_kind || card.clicked() {
        market.switch_tab(kind.tab());
    }
}

fn render_discover(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    out: &mut MarketIntents,
) {
    catalog_banner(ui, market, out);
    let columns = if ui.available_width() >= 780. {
        3
    } else if ui.available_width() >= 520. {
        2
    } else {
        1
    };
    ui.grid_cols(columns).w_fill().gap(12).children(|ui| {
        for kind in MarketKind::ALL {
            kind_card(ui, kind, entries, market);
        }
    });

    for (title, recent) in [("热门", false), ("最近更新", true)] {
        ui.column().w_fill().gap(12).pt(8).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text(title).text_size(17).font_semibold();
                ui.spacer();
                if title == "热门" && data.offline {
                    ui.text("离线可用").text_sm().muted();
                }
            });
            let mut chosen = Vec::new();
            if recent {
                let mut candidates: Vec<MarketEntry> = entries
                    .iter()
                    .filter(|entry| entry.kind != MarketKind::Appearance)
                    .cloned()
                    .collect();
                candidates.sort_by(|a, b| {
                    b.rank
                        .cmp(&a.rank)
                        .then_with(|| b.installed.cmp(&a.installed))
                });
                chosen.extend(candidates.into_iter().take(6));
            } else {
                let mut used = std::collections::BTreeSet::new();
                for round in 0..3 {
                    for kind in MarketKind::ALL {
                        if kind == MarketKind::Appearance && round > 0 {
                            continue;
                        }
                        if let Some(entry) =
                            entries.iter().filter(|entry| entry.kind == kind).nth(round)
                            && used.insert(entry.key.clone())
                        {
                            chosen.push(entry.clone());
                        }
                    }
                }
                chosen.truncate(6);
            }
            card_grid(ui, market, data, &chosen, out);
        });
    }
}

pub(super) fn card_grid(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    out: &mut MarketIntents,
) {
    let columns = if ui.available_width() >= 620. { 2 } else { 1 };
    ui.grid_cols(columns).w_fill().gap(12).children(|ui| {
        for entry in entries {
            ui.key(&entry.key, |ui| entry_card(ui, market, data, entry, out));
        }
    });
}

fn entry_card(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let t = theme;
    let (kind_bg, kind_fg) = kind_palette(entry.kind);
    let key = entry.key.clone();
    let (_, card) = ui
        .column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(12)
        .p(14)
        .gap(9)
        .hover(|style| style.border(1, t.border_strong))
        .children_with_response(|ui| {
            ui.row().w_fill().gap(11).items_start().children(|ui| {
                let ink = if entry.kind == MarketKind::Templates {
                    kind_fg
                } else {
                    kind_bg
                };
                icon_tile(ui, entry.icon, kind_bg.alpha(0.12), ink, 40.);
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.text(&entry.title)
                            .font_medium()
                            .text_size(14)
                            .w_fill()
                            .line_clamp(1);
                        if entry.installed {
                            badge(ui, "已具备", t.success);
                        }
                    });
                    ui.text(if entry.meta.is_empty() {
                        &entry.source
                    } else {
                        &entry.meta
                    })
                    .text_sm()
                    .muted()
                    .truncate();
                });
                quick_action(ui, market, data, entry, out);
            });
            ui.text(&entry.description)
                .text_sm()
                .muted()
                .w_fill()
                .line_clamp(2)
                .line_height(18);
            ui.flow().w_fill().gap(6).items_center().children(|ui| {
                let status_color = if entry.installed { t.success } else { t.accent };
                badge(ui, &entry.status, status_color);
                badge(ui, &entry.badge, t.muted_foreground);
                ui.text(&entry.source).text_size(11).muted();
            });
        });
    if card.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if card.clicked() {
        market.open_detail(key);
    }
}

fn quick_action(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
    out: &mut MarketIntents,
) {
    match entry.kind {
        MarketKind::Skills => {
            if let Some(pkg) = data
                .skills
                .iter()
                .find(|pkg| pkg.skill.name == entry.item_id)
            {
                let current = pkg.installed == Some(pkg.skill.version);
                if current || (pkg.installed.is_some() && !pkg.installed_matches_catalog) {
                    if ui.button("详情").small().outline().clicked() {
                        market.open_detail(entry.key.clone());
                    }
                } else if data.role == Role::Admin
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
                } else if ui.button("看看").small().outline().clicked() {
                    market.open_detail(entry.key.clone());
                }
            }
        }
        MarketKind::Mcp => {
            if entry.key.starts_with("mcp:") {
                if ui.button("管理").small().outline().clicked() {
                    out.open_studio_mcp = Some(entry.item_id.clone());
                }
            } else if ui.button("连接").small().primary().clicked() {
                prefill_mcp_entry(market, data, entry);
                market.open_add_dialog = true;
            }
        }
        MarketKind::Workflows => {
            if let Some(index) = entry
                .item_id
                .parse::<usize>()
                .ok()
                .filter(|_| entry.key.starts_with("wf-template:"))
            {
                let enabled = data.role.can_review() && !data.agents.is_empty() && !market.busy;
                if soft_primary(ui, "添加", enabled) {
                    let workflow = build_workflow_template(data, index);
                    out.busy_call(market, flow_call(Flow::Save { workflow }));
                }
            } else if ui.button("打开").small().outline().clicked() {
                out.open_studio_workflow = Some(entry.item_id.clone());
            }
        }
        MarketKind::Templates => {
            if let Some(slug) = entry.key.strip_prefix("bot-template:") {
                if ui.button("使用").small().primary().clicked() {
                    open_bot_draft(market, slug, data);
                }
            } else if ui.button("看看").small().outline().clicked() {
                market.open_detail(entry.key.clone());
            }
        }
        MarketKind::Plugins => {
            if ui
                .button(if entry.installed { "使用" } else { "安装" })
                .small()
                .outline()
                .clicked()
            {
                if entry.installed {
                    market.open_detail(entry.key.clone());
                } else {
                    out.plugin = Some(MarketPluginAction::ReviewExample);
                }
            }
        }
        MarketKind::Appearance => {
            if ui
                .button(if entry.installed {
                    "使用中"
                } else {
                    "应用"
                })
                .small()
                .outline()
                .disabled(entry.installed)
                .clicked()
            {
                out.appearance = Some(match entry.item_id.as_str() {
                    "light" => cpui::Appearance::Light,
                    "dark" => cpui::Appearance::Dark,
                    _ => cpui::Appearance::System,
                });
            }
        }
    }
}

pub(super) fn prefill_mcp_entry(
    market: &mut MarketState,
    data: &MarketData<'_>,
    entry: &MarketEntry,
) {
    if let Some(preset) = model::mcp_presets()
        .iter()
        .find(|preset| entry.key == format!("preset:{}", preset.id))
    {
        market.prefill_mcp(preset.name, preset.endpoint, preset.auth_hint, &[]);
    } else if let Some(item) = market
        .registry_items
        .iter()
        .find(|item| entry.key == format!("registry:{}", item.name))
        .cloned()
    {
        let env: Vec<(String, bool)> = item
            .env
            .iter()
            .map(|env| (env.name.clone(), env.required))
            .collect();
        market.prefill_mcp(
            &name_from_registry(&item.name),
            &item.endpoint,
            "配置来自公开 MCP Registry，请核对来源与参数后连接。",
            &env,
        );
    } else if let Some(service) = data
        .mcp
        .iter()
        .find(|service| entry.key == mcp_key(&service.name))
    {
        market.prefill_mcp(
            &service.name,
            &service.origin,
            "编辑后将以同名服务更新配置（静态配置服务由 Server 拒绝覆盖）。",
            &[],
        );
    }
}

fn name_from_registry(name: &str) -> String {
    let raw: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    raw.trim_matches('-').chars().take(60).collect()
}

pub(super) fn build_workflow_template(data: &MarketData<'_>, index: usize) -> Workflow {
    let agent = if data.active_agent.is_empty() {
        "local"
    } else {
        data.active_agent.as_str()
    };
    let templates = crate::studio::Studio::workflow_templates(agent, data.agents);
    let mut workflow = templates.get(index).cloned().unwrap_or_else(|| {
        templates.into_iter().next().unwrap_or(Workflow {
            id: Uuid::new_v4().to_string(),
            name: "导入工作流".into(),
            revision: 0,
            nodes: Vec::new(),
        })
    });
    workflow.id = Uuid::new_v4().to_string();
    workflow.revision = 0;
    workflow.name =
        model::unique_name(&workflow.name, data.workflows.iter().map(|item| &item.name));
    workflow
}

pub(super) fn open_bot_draft(market: &mut MarketState, slug: &str, data: &MarketData<'_>) {
    let Some(template) = model::bot_templates()
        .iter()
        .find(|template| template.slug == slug)
    else {
        return;
    };
    let agent = if !data.active_agent.is_empty() {
        data.active_agent.clone()
    } else {
        data.agents.first().cloned().unwrap_or_default()
    };
    let handle = model::unique_name(template.handle, std::iter::empty::<&str>());
    market.bot_draft = Some(BotDraft {
        slug: template.slug.to_owned(),
        name: template.name.to_owned(),
        handle,
        role_md: template.role_md.to_owned(),
        agent,
        model: String::new(),
        avatar: template.avatar.to_owned(),
    });
    market.bot_error.clear();
    market.open_bot_dialog = true;
}

fn kind_filters(kind: MarketKind) -> Vec<(&'static str, &'static str)> {
    match kind {
        MarketKind::Mcp => vec![
            ("", "全部"),
            ("已配置", "已配置"),
            ("http", "远程 HTTP"),
            ("stdio", "本地命令"),
            ("registry", "MCP Registry"),
        ],
        MarketKind::Workflows => vec![
            ("", "全部"),
            ("已保存", "我的工作流"),
            ("工作流模板", "内置模板"),
            ("含审批", "含人工确认"),
        ],
        MarketKind::Templates => vec![
            ("", "全部"),
            ("Bot 模板", "Bot 模板"),
            ("角色模板", "角色模板"),
            ("installed", "已保存角色"),
        ],
        MarketKind::Plugins => vec![("", "全部"), ("已安装", "已安装"), ("可安装", "可安装")],
        MarketKind::Appearance => vec![
            ("", "全部"),
            ("light", "浅色"),
            ("dark", "深色"),
            ("system", "跟随系统"),
        ],
        MarketKind::Skills => vec![("", "全部")],
    }
}

fn filter_kind_entries(
    kind: MarketKind,
    filter: &str,
    entries: &[MarketEntry],
) -> Vec<MarketEntry> {
    entries
        .iter()
        .filter(|entry| {
            entry.kind == kind
                && if filter.is_empty() {
                    true
                } else if filter == "installed" {
                    entry.installed
                } else {
                    entry.tags.iter().any(|tag| tag == filter)
                }
        })
        .cloned()
        .collect()
}

fn render_kind(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    kind: MarketKind,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let kind_entries: Vec<MarketEntry> = entries
        .iter()
        .filter(|entry| entry.kind == kind)
        .cloned()
        .collect();
    ui.row().w_fill().items_end().gap(10).children(|ui| {
        ui.column().w_fill().children(|ui| {
            page_heading(ui, kind.label(), kind.line(), Some(kind_entries.len()));
        });
        if kind == MarketKind::Skills
            && data.role == Role::Admin
            && ui
                .button("导入技能")
                .small()
                .outline()
                .icon(I::Upload)
                .clicked()
        {
            market.skill_source = 0;
            market.prepare_add(AddMode::Skill);
        }
        if kind == MarketKind::Mcp
            && data.role == Role::Admin
            && ui
                .button("添加服务")
                .small()
                .outline()
                .icon(I::Plus)
                .clicked()
        {
            market.prepare_add(AddMode::Mcp);
        }
        if kind == MarketKind::Workflows
            && ui
                .button("管理工作流")
                .small()
                .outline()
                .icon(I::Diagram)
                .clicked()
        {
            out.open_studio_workflows = true;
        }
        if kind == MarketKind::Mcp
            && ui
                .button("高级管理")
                .small()
                .outline()
                .icon(I::Settings)
                .clicked()
        {
            out.open_studio_mcp = Some(String::new());
        }
        if icon(ui, "刷新当前分类", I::Refresh) {
            match kind {
                MarketKind::Skills => out.call(ext_call(Op::Catalog)),
                MarketKind::Mcp => out.call(ext_call(Op::Services)),
                MarketKind::Workflows => out.call(flow_call(Flow::List)),
                _ => {}
            }
        }
    });

    if kind == MarketKind::Skills {
        let mut categories = vec![(String::new(), "全部".to_owned())];
        let mut seen = std::collections::BTreeSet::new();
        for entry in &kind_entries {
            if !entry.meta.is_empty() && seen.insert(entry.meta.clone()) {
                categories.push((entry.meta.clone(), entry.meta.clone()));
            }
        }
        if categories.len() > 1 {
            ui.flow().w_fill().gap(6).items_center().children(|ui| {
                for (value, label_text) in categories {
                    if choice_chip(ui, &label_text, market.filter == value) {
                        market.filter = value;
                    }
                }
            });
        }
    } else {
        let filters = kind_filters(kind);
        if kind != MarketKind::Appearance || kind_entries.len() > 3 {
            ui.flow().w_fill().gap(6).items_center().children(|ui| {
                for (value, label_text) in filters {
                    if choice_chip(ui, label_text, market.filter == value) {
                        market.filter = value.to_owned();
                    }
                }
            });
        }
    }

    ui.row().w_fill().items_center().gap(8).children(|ui| {
        let shown = filter_kind_entries(kind, &market.filter, entries);
        ui.text(format!("显示 {} / {}", shown.len(), kind_entries.len()))
            .text_sm()
            .muted();
        ui.spacer();
        let options = MarketSort::ALL;
        let _ = crate::navigation::popup_select!(ui, ui.select(&mut market.sort, &options).w(138));
    });

    if kind == MarketKind::Plugins {
        if !data.plugin_problem.is_empty() {
            ui.text(data.plugin_problem)
                .text_sm()
                .text_color(theme.danger)
                .w_fill()
                .line_clamp(4);
        }
        render_plugin_review(ui, market, data, out);
        if data.plugin_busy {
            ui.text("正在本机沙箱中处理插件…").text_sm().muted();
        }
        ui.row().w_fill().gap(8).children(|ui| {
            if ui
                .button("导入插件包")
                .small()
                .outline()
                .icon(I::Upload)
                .clicked()
            {
                ui.show_file_dialog(
                    PLUGIN_FILE_DIALOG,
                    cpui::FileDialog::open_file().title("选择 Aster 插件包"),
                );
            }
            if ui.button("导出示例插件包").small().ghost().clicked() {
                let bytes = aster_plugin::Package::example().encode();
                market.pending_exports.insert("market-export-skill", bytes);
                ui.show_file_dialog(
                    "market-export-skill",
                    cpui::FileDialog::save_file().file_name("markdown-quote.aster-plugin.json"),
                );
            }
        });
    }

    let mut shown = filter_kind_entries(kind, &market.filter, entries);
    model::sort_entries(&mut shown, market.sort);
    if kind == MarketKind::Mcp {
        render_mcp_sections(ui, market, data, &shown, out);
    } else if shown.is_empty() {
        render_empty_kind(ui, kind, market);
    } else {
        card_grid(ui, market, data, &shown, out);
    }

    if kind == MarketKind::Mcp {
        ui.column()
            .w_fill()
            .p(14)
            .rounded(12)
            .bg(design::chip_bg(theme.is_dark()))
            .gap(8)
            .children(|ui| {
                ui.text("没找到？搜索 MCP Registry 里的全部服务器。")
                    .font_medium();
                ui.text(
                    "搜索词会发送到公开 registry.modelcontextprotocol.io，仅用于查询服务器目录。",
                )
                .text_sm()
                .muted()
                .w_fill();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text_input(&mut market.registry_last_query)
                        .w_fill()
                        .placeholder("输入 Registry 搜索词，例如 filesystem")
                        .aria_label("MCP Registry 搜索词");
                    let query = market.registry_last_query.trim().to_owned();
                    if soft_primary(
                        ui,
                        "搜索 Registry",
                        !query.is_empty() && !market.registry_loading,
                    ) {
                        out.fetch_registry = Some(query);
                    }
                    if market.registry_loading {
                        ui.text("正在搜索…").text_sm().muted();
                    }
                });
                if !market.registry_error.is_empty() {
                    ui.text(&market.registry_error)
                        .text_sm()
                        .text_color(theme.danger)
                        .w_fill();
                }
            });
    }
}

fn render_mcp_sections(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    out: &mut MarketIntents,
) {
    if !market.registry_items.is_empty() && market.filter.is_empty() {
        let registry_keys: std::collections::BTreeSet<&str> = market
            .registry_items
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        let (local, registry): (Vec<_>, Vec<_>) = entries.iter().cloned().partition(|entry| {
            !(entry.source == "MCP Registry" && registry_keys.contains(entry.item_id.as_str()))
        });
        if !local.is_empty() {
            ui.text("精选与已配置").text_size(16).font_semibold();
            card_grid(ui, market, data, &local, out);
        }
        if !registry.is_empty() {
            ui.text(format!("MCP Registry · {}", market.registry_last_query))
                .text_size(16)
                .font_semibold();
            card_grid(ui, market, data, &registry, out);
        }
    } else if entries.is_empty() {
        render_empty_kind(ui, MarketKind::Mcp, market);
    } else {
        card_grid(ui, market, data, entries, out);
    }
}

fn render_empty_kind(ui: &mut Ui<'_>, kind: MarketKind, market: &mut MarketState) {
    design::empty(
        ui,
        kind.icon(),
        "这个分类暂时没有匹配项",
        "换个筛选条件，或者从外部添加新条目。",
    );
    if kind != MarketKind::Appearance {
        ui.row().w_fill().justify_center().children(|ui| {
            if ui
                .button("添加新内容")
                .small()
                .outline()
                .icon(I::Plus)
                .clicked()
            {
                market.prepare_add(match kind {
                    MarketKind::Mcp => AddMode::Mcp,
                    MarketKind::Workflows => AddMode::Workflow,
                    _ => AddMode::Skill,
                });
            }
        });
    }
}

fn render_plugin_review(
    ui: &mut Ui<'_>,
    _market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let Some(package) = data.plugin_review else {
        return;
    };
    let item = package.entry();
    let prior = data.plugins.iter().find(|entry| entry.id == item.id);
    let newer = prior.is_none_or(|old| item.version > old.version);
    panel(ui, |ui| {
        ui.text("检查插件包").text_size(15).font_semibold().w_fill();
        ui.text(&item.name).font_medium().w_fill();
        ui.text(&item.description).muted().text_sm().w_fill();
        ui.text(format!(
            "{}  ·  v{}  ·  {} B",
            item.id, item.version, item.size
        ))
        .mono()
        .text_sm()
        .w_fill();
        ui.text(format!("SHA-256  {}", item.digest))
            .mono()
            .text_sm()
            .selectable()
            .w_fill();
        ui.text("权限边界：仅接收你输入的文本并输出文本。插件无权访问网络、文件、命令或会话，内存上限 8 MiB。")
            .text_sm()
            .w_fill();
        if let Some(old) = prior {
            ui.text(format!(
                "当前已安装 v{}；{}",
                old.version,
                if newer {
                    "将升级到更高版本。"
                } else {
                    "包版本不高于已装版本，不能覆盖安装。"
                }
            ))
            .text_sm()
            .text_color(theme.warning)
            .w_fill();
        }
        ui.row().w_fill().justify_end().gap(8).children(|ui| {
            if ui.button("取消检查").small().ghost().clicked() {
                out.plugin = Some(MarketPluginAction::CancelReview);
            }
            if soft_primary(ui, "确认安装到本机", newer && !data.plugin_busy) {
                out.plugin = Some(MarketPluginAction::ConfirmReview);
            }
        });
    });
}

fn render_search(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    entries: &[MarketEntry],
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let query = market.query.trim().to_owned();
    let matched: Vec<MarketEntry> = entries
        .iter()
        .filter(|entry| model::entry_matches(entry, &query))
        .cloned()
        .collect();
    page_heading(
        ui,
        &format!("「{query}」"),
        "跨 MCP、技能、工作流、模板、插件和外观搜索。",
        Some(matched.len()),
    );
    ui.flow().w_fill().gap(6).children(|ui| {
        if choice_chip(
            ui,
            &format!("全部 {}", matched.len()),
            market.filter.is_empty(),
        ) {
            market.filter.clear();
        }
        for kind in MarketKind::ALL {
            let count = matched.iter().filter(|entry| entry.kind == kind).count();
            if choice_chip(
                ui,
                &format!("{} {count}", kind.label()),
                market.filter == kind.label(),
            ) {
                market.filter = kind.label().to_owned();
            }
        }
    });
    let shown: Vec<MarketEntry> = matched
        .into_iter()
        .filter(|entry| market.filter.is_empty() || entry.kind.label() == market.filter)
        .collect();
    if shown.is_empty() {
        design::empty(
            ui,
            I::Search,
            &format!("没有找到「{query}」"),
            "换个短一点的词，或者从外面加进来。",
        );
        ui.row().w_fill().justify_center().gap(8).children(|ui| {
            if ui.button("从 GitHub 添加技能").small().outline().clicked() {
                market.skill_source = 1;
                market.prepare_add(AddMode::Skill);
            }
            if ui.button("添加 MCP 服务器").small().outline().clicked() {
                market.prepare_add(AddMode::Mcp);
            }
        });
    } else {
        card_grid(ui, market, data, &shown, out);
    }
    ui.row()
        .w_fill()
        .items_center()
        .gap(10)
        .p(12)
        .rounded(10)
        .bg(design::chip_bg(theme.is_dark()))
        .children(|ui| {
            ui.text("没找到？去 MCP Registry 找全部服务器。")
                .text_sm()
                .w_fill();
            let search_term = market.query.trim().to_owned();
            if soft_primary(
                ui,
                "搜索 Registry",
                !market.registry_loading && !search_term.is_empty(),
            ) {
                market.registry_last_query = search_term.clone();
                out.fetch_registry = Some(search_term);
            }
        });
    if !market.registry_error.is_empty() {
        ui.text(&market.registry_error)
            .text_sm()
            .text_color(theme.danger)
            .w_fill();
    }
}

fn compact_entry_row(ui: &mut Ui<'_>, market: &mut MarketState, entry: &MarketEntry) {
    let theme = ui.theme();

    let t = theme;
    let key = entry.key.clone();
    let (_, row) = ui
        .row()
        .w_fill()
        .p(10)
        .rounded(10)
        .border(1, t.border)
        .bg(t.surface)
        .gap(10)
        .items_center()
        .children_with_response(|ui| {
            icon_tile(
                ui,
                entry.icon,
                design::chip_bg(t.is_dark()),
                t.foreground,
                32.,
            );
            ui.column().w_fill().gap(2).children(|ui| {
                ui.text(&entry.title).font_medium().line_clamp(1);
                ui.text(&entry.description).text_sm().muted().line_clamp(1);
            });
            badge(ui, &entry.status, t.muted_foreground);
            ui.icon(I::ChevronRight)
                .size(14)
                .text_color(t.muted_foreground);
        });
    if row.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if row.clicked() {
        market.open_detail(key);
    }
}

fn render_installed(ui: &mut Ui<'_>, market: &mut MarketState, entries: &[MarketEntry]) {
    let theme = ui.theme();

    page_heading(
        ui,
        "已安装",
        "集中管理这台电脑和当前 Server 上已经具备的能力。",
        None,
    );
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        let tabs: Vec<(InstalledTab, &str)> = InstalledTab::ALL
            .iter()
            .map(|(tab, label)| (*tab, *label))
            .collect();
        if ui.tabs(&mut market.installed_tab, &tabs).changed() {
            market.installed_query.clear();
        }
        ui.spacer();
        ui.text_input(&mut market.installed_query)
            .icon(I::Search)
            .clearable()
            .w(210)
            .placeholder("筛选已安装项")
            .aria_label("筛选已安装项");
    });

    let is_installed = |entry: &MarketEntry| match entry.kind {
        MarketKind::Mcp => entry.installed,
        MarketKind::Skills => entry.installed,
        MarketKind::Workflows => entry.source == "我的工作流",
        MarketKind::Templates => entry.kind == MarketKind::Templates && entry.installed,
        MarketKind::Plugins => entry.installed,
        MarketKind::Appearance => entry.installed,
    };
    let installed: Vec<MarketEntry> = entries
        .iter()
        .filter(|entry| is_installed(entry) && model::entry_matches(entry, &market.installed_query))
        .cloned()
        .collect();

    if market.installed_tab == InstalledTab::Overview {
        for kind in MarketKind::ALL {
            let group: Vec<MarketEntry> = installed
                .iter()
                .filter(|entry| entry.kind == kind)
                .cloned()
                .collect();
            ui.column().w_fill().gap(8).pt(6).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    {
                        let muted = theme.muted_foreground;
                        ui.icon(kind.icon()).size(16).text_color(muted);
                    }
                    ui.text(kind.label()).font_semibold().text_size(15);
                    ui.text(format!("{}", group.len())).text_sm().muted();
                    ui.spacer();
                    if ui.button("查看分类").small().ghost().clicked() {
                        let tab = match kind {
                            MarketKind::Mcp => InstalledTab::Mcp,
                            MarketKind::Skills => InstalledTab::Skills,
                            MarketKind::Workflows => InstalledTab::Workflows,
                            MarketKind::Templates => InstalledTab::Templates,
                            MarketKind::Plugins => InstalledTab::Plugins,
                            MarketKind::Appearance => InstalledTab::Appearance,
                        };
                        market.installed_tab = tab;
                    }
                });
                if group.is_empty() {
                    ui.text(match kind {
                        MarketKind::Mcp => "还没有配置 MCP 服务。",
                        MarketKind::Skills => "还没有安装技能；内置技能安装后会出现在这里。",
                        MarketKind::Workflows => "还没有保存自己的工作流。",
                        MarketKind::Templates => {
                            "内置 Bot 模板随时可用；角色模板保存为技能后会显示在这里。"
                        }
                        MarketKind::Plugins => "本机还没有安装 WASM 插件。",
                        MarketKind::Appearance => "当前使用系统外观。",
                    })
                    .text_sm()
                    .muted();
                } else {
                    for entry in group.iter().take(4) {
                        compact_entry_row(ui, market, entry);
                    }
                    if group.len() > 4
                        && ui
                            .button(format!("查看其余 {} 项", group.len() - 4))
                            .small()
                            .ghost()
                            .clicked()
                    {
                        market.installed_tab = match kind {
                            MarketKind::Mcp => InstalledTab::Mcp,
                            MarketKind::Skills => InstalledTab::Skills,
                            MarketKind::Workflows => InstalledTab::Workflows,
                            MarketKind::Templates => InstalledTab::Templates,
                            MarketKind::Plugins => InstalledTab::Plugins,
                            MarketKind::Appearance => InstalledTab::Appearance,
                        };
                    }
                }
            });
        }
    } else if installed.is_empty() {
        design::empty(
            ui,
            I::Package,
            "没有匹配的已安装项",
            "清空筛选条件或去其他分类获取内容。",
        );
    } else {
        ui.column().w_fill().gap(8).children(|ui| {
            for entry in &installed {
                compact_entry_row(ui, market, entry);
            }
        });
    }
}

fn format_utc(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let seconds = epoch.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        year + i64::from(month <= 2),
        month,
        day,
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

fn render_publish(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    data: &MarketData<'_>,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    page_heading(
        ui,
        "发布",
        "把本地作品导出为标准文件，或生成可托管的公共技能目录。",
        None,
    );
    ui.column()
        .w_fill()
        .p(14)
        .rounded(12)
        .bg(design::blue_soft(theme.is_dark()))
        .gap(5)
        .children(|ui| {
            ui.text("Aster 当前使用开放目录发布链路").font_semibold().w_fill();
            ui.text("Kettu 的账号社区、审核队列和商业化发布后台尚未接入 Aster Server。这里不会伪造云端提交：导出的文件可直接分发，catalog.json 可放到任意 HTTPS 静态托管后由 Server 拉取。")
                .text_sm()
                .w_fill()
                .line_height(18);
        });

    let all_skills: Vec<Skill> = data.skills.iter().map(|pkg| pkg.skill.clone()).collect();
    if !all_skills
        .iter()
        .any(|skill| skill.name == market.publish_skill)
        && let Some(first) = all_skills.first()
    {
        market.publish_skill = first.name.clone();
    }
    panel(ui, |ui| {
        ui.text("导出技能与公共目录")
            .text_size(16)
            .font_semibold()
            .w_fill();
        ui.text("SKILL.md 适合单个分享；catalog.json 遵循 Server 公共目录格式，包含每个技能的 SHA-256 摘要。")
            .text_sm().muted().w_fill();
        if all_skills.is_empty() {
            ui.text("当前没有可导出的技能。").text_sm().muted();
        } else {
            let options: Vec<(String, String)> = all_skills
                .iter()
                .map(|skill| (skill.name.clone(), skill.name.clone()))
                .collect();
            let _ = crate::navigation::popup_select!(
                ui,
                ui.select(&mut market.publish_skill, &options).w_fill()
            );
            let selected = all_skills
                .iter()
                .find(|skill| skill.name == market.publish_skill)
                .or_else(|| all_skills.first())
                .cloned();
            if let Some(skill) = selected {
                ui.flow().w_fill().gap(8).children(|ui| {
                    if ui
                        .button("导出 SKILL.md")
                        .small()
                        .outline()
                        .icon(I::Download)
                        .clicked()
                    {
                        let bytes = crate::studio::extensions::skill_file::render(&skill);
                        market.pending_exports.insert("market-export-skill", bytes);
                        ui.show_file_dialog(
                            "market-export-skill",
                            cpui::FileDialog::save_file()
                                .file_name(format!("{}.SKILL.md", skill.name)),
                        );
                    }
                    if ui
                        .button("导出单个技能目录 JSON")
                        .small()
                        .outline()
                        .clicked()
                    {
                        export_catalog(ui, market, std::slice::from_ref(&skill));
                    }
                    if ui
                        .button("导出全部技能目录 JSON")
                        .small()
                        .primary()
                        .clicked()
                    {
                        export_catalog(ui, market, &all_skills);
                    }
                });
            }
        }
    });

    panel(ui, |ui| {
        ui.text("导出工作流定义")
            .text_size(16)
            .font_semibold()
            .w_fill();
        ui.text("工作流可以导出为可读 YAML 或 JSON，再由他人通过「添加 → 导入工作流」导入。")
            .text_sm()
            .muted()
            .w_fill();
        if data.workflows.is_empty() {
            ui.text("还没有已保存的工作流可导出。").text_sm().muted();
        } else {
            if !data
                .workflows
                .iter()
                .any(|workflow| workflow.id == market.publish_workflow)
            {
                market.publish_workflow = data.workflows[0].id.clone();
            }
            let options: Vec<(String, String)> = data
                .workflows
                .iter()
                .map(|workflow| (workflow.id.clone(), workflow.name.clone()))
                .collect();
            let _ = crate::navigation::popup_select!(
                ui,
                ui.select(&mut market.publish_workflow, &options).w_fill()
            );
            if let Some(workflow) = data
                .workflows
                .iter()
                .find(|workflow| workflow.id == market.publish_workflow)
                .cloned()
            {
                ui.row().w_fill().gap(8).children(|ui| {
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
                    if ui.button("导出 JSON").small().outline().clicked()
                        && let Ok(text) = serde_json::to_string_pretty(&workflow)
                    {
                        export_bytes(
                            ui,
                            market,
                            "market-export-workflow",
                            "workflow.json".into(),
                            text.into_bytes(),
                        );
                    }
                });
            }
        }
    });

    panel(ui, |ui| {
        ui.text("导出角色说明 ROLE.md")
            .text_size(16)
            .font_semibold()
            .w_fill();
        ui.text("角色模板的说明可以单独保存为 Markdown 文件，作为 Bot 角色设定或团队规范复用。")
            .text_sm()
            .muted()
            .w_fill();
        let options: Vec<(String, String)> = model::bot_templates()
            .iter()
            .map(|item| (format!("bot:{}", item.slug), format!("Bot · {}", item.name)))
            .chain(model::role_templates().iter().map(|item| {
                (
                    format!("role:{}", item.slug),
                    format!("角色 · {}", item.name),
                )
            }))
            .collect();
        if market.publish_template.is_empty() {
            market.publish_template = options[0].0.clone();
        } else if !market.publish_template.starts_with("bot:")
            && !market.publish_template.starts_with("role:")
        {
            market.publish_template = format!("role:{}", market.publish_template);
        }
        let _ = crate::navigation::popup_select!(
            ui,
            ui.select(&mut market.publish_template, &options).w_fill()
        );
        if ui
            .button("导出 ROLE.md")
            .small()
            .outline()
            .icon(I::Download)
            .clicked()
        {
            let body = if let Some(slug) = market.publish_template.strip_prefix("bot:") {
                model::bot_templates()
                    .iter()
                    .find(|item| item.slug == slug)
                    .map(|item| item.role_md.to_owned())
            } else {
                model::role_templates()
                    .iter()
                    .find(|item| format!("role:{}", item.slug) == market.publish_template)
                    .map(|item| format!("# {}\n\n{}", item.name, item.instructions))
            };
            if let Some(body) = body {
                export_bytes(
                    ui,
                    market,
                    "market-export-role",
                    "ROLE.md".into(),
                    body.into_bytes(),
                );
            }
        }
    });

    render_catalog_panel_inner(ui, market, data.role == Role::Admin, out);
}

pub(super) fn render_catalog_panel_inner(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    admin: bool,
    out: &mut MarketIntents,
) {
    let theme = ui.theme();

    let enabled = market
        .catalog_info
        .as_ref()
        .is_some_and(|info| info.enabled);
    let info = market.catalog_info.clone();
    panel(ui, |ui| {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.icon(I::Globe)
                .size(17)
                .text_color(theme.muted_foreground);
            ui.text("公共目录来源").font_semibold();
            ui.spacer();
            if market.busy {
                ui.text("正在同步…").text_sm().muted();
            }
        });
        ui.text("配置 Server 从哪里拉取公开技能目录。关闭后已安装技能和本地内置模板照常可用。")
            .text_sm()
            .muted()
            .w_fill();
        label(ui, "目录地址");
        ui.text_input(&mut market.catalog_url_draft)
            .w_fill()
            .aria_label("公共市场目录地址")
            .placeholder("https://example.com/catalog.json");
        let url = market.catalog_url_draft.trim().to_owned();
        let url_ok = url.starts_with("http://") || url.starts_with("https://");
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if enabled {
                if admin && soft_primary(ui, "立即同步", !market.busy) {
                    out.busy_call(market, ext_call(Op::SyncRemoteCatalog));
                }
                if admin
                    && ui
                        .button("关闭目录")
                        .small()
                        .outline()
                        .disabled(market.busy)
                        .clicked()
                {
                    out.busy_call(
                        market,
                        ext_call(Op::SetRemoteCatalog {
                            url: if url.is_empty() {
                                None
                            } else {
                                Some(url.clone())
                            },
                            enabled: false,
                        }),
                    );
                }
            } else if admin && soft_primary(ui, "开启并同步", !market.busy && url_ok) {
                out.busy_call(
                    market,
                    ext_call(Op::SetRemoteCatalog {
                        url: Some(url.clone()),
                        enabled: true,
                    }),
                );
            }
            if !admin {
                ui.text("仅管理员可修改公共市场目录").muted().text_sm();
            }
        });
        if let Some(info) = &info {
            if let Some(last) = info.last_sync {
                ui.text(format!("上次同步：{}", format_utc(last)))
                    .text_sm()
                    .muted()
                    .w_fill();
            }
            if let Some(error) = &info.error {
                ui.text(error)
                    .text_sm()
                    .text_color(theme.warning)
                    .w_fill()
                    .line_clamp(3);
            }
        }
    });
}

fn export_catalog(ui: &mut Ui<'_>, market: &mut MarketState, skills: &[Skill]) {
    match model::catalog_json(skills) {
        Ok(bytes) => export_bytes(
            ui,
            market,
            "market-export-catalog",
            "catalog.json".into(),
            bytes,
        ),
        Err(error) => market.note(error, true),
    }
}

pub(super) fn export_bytes(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    key: &'static str,
    filename: String,
    bytes: Vec<u8>,
) {
    market.pending_exports.insert(key, bytes);
    ui.show_file_dialog(key, cpui::FileDialog::save_file().file_name(filename));
}

pub(super) fn render_catalog_dialog(
    ui: &mut Ui<'_>,
    market: &mut MarketState,
    admin: bool,
    out: &mut MarketIntents,
) {
    ui.dialog("market-catalog-settings")
        .title("公共市场目录设置")
        .children(|ui| {
            crate::navigation::PopupScope::open(ui);
            render_catalog_panel_inner(ui, market, admin, out);
            ui.row().w_fill().justify_end().children(|ui| {
                if ui.button("关闭设置").small().ghost().clicked() {
                    ui.close_dialog("market-catalog-settings");
                }
            });
        });
}
