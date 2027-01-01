//! Kettu-style categorized settings content and reusable settings row/group helpers.

use super::shortcuts::{self, Action};
use super::*;
use crate::design;
use std::collections::BTreeMap;

pub(super) const TABS: [(&str, &str, I); 6] = [
    ("general", "通用", I::Settings),
    ("appearance", "外观", I::Palette),
    ("conversation", "对话", I::MessageSquare),
    ("shortcuts", "快捷键", I::Keyboard),
    ("agents", "智能体与模型", I::Sparkle),
    ("hosts", "主机与设备", I::Server),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Jump {
    Agents,
    Harness,
    Providers,
    Remote,
}

pub(super) const JUMPS: [(Jump, &str, I); 4] = [
    (Jump::Agents, "智能体", I::Cpu),
    (Jump::Harness, "Harness", I::Layers),
    (Jump::Providers, "模型服务商", I::Plug),
    (Jump::Remote, "远程桌面", I::Monitor),
];

pub(crate) fn tab_label(tab: &str) -> &'static str {
    match tab {
        "appearance" => "外观",
        "conversation" => "对话",
        "shortcuts" => "快捷键",
        "agents" => "智能体与模型",
        "hosts" => "主机与设备",
        _ => "通用",
    }
}

fn tab_header(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
    ui.column().w_fill().gap(4.).children(|ui| {
        ui.text(title).text_size(22.).font_medium();
        ui.text(subtitle)
            .muted()
            .text_sm()
            .w_fill()
            .line_height(18.);
    });
}

fn group(ui: &mut Ui<'_>, title: &str, render: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column().w_fill().gap(8.).children(|ui| {
        ui.text(title).text_size(14.).font_medium();
        ui.column()
            .w_fill()
            .bg(t.surface)
            .border(1., t.border)
            .rounded(12.)
            .px(16.)
            .py(4.)
            .children(render);
    });
}

fn row(
    ui: &mut Ui<'_>,
    first: &mut bool,
    title: &str,
    description: &str,
    render: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    if !*first {
        ui.row().w_fill().h(1.).bg(t.border).children(|_| {});
    }
    *first = false;
    ui.row()
        .w_fill()
        .min_h(60.)
        .py(10.)
        .gap(12.)
        .items_center()
        .children(|ui| {
            ui.column().w_fill().gap(2.).children(|ui| {
                ui.text(title).text_size(13.).font_medium().truncate();
                if !description.is_empty() {
                    ui.text(description)
                        .text_size(12.)
                        .muted()
                        .w_fill()
                        .line_height(17.)
                        .line_clamp(2);
                }
            });
            render(ui);
        });
}

fn segmented<V: PartialEq + Copy>(ui: &mut Ui<'_>, current: V, options: &[(V, &str)]) -> Option<V> {
    let mut chosen = None;
    ui.row().gap(6.).items_center().children(|ui| {
        for &(value, label) in options {
            let selected = value == current;
            let button = ui.button(label).small();
            let clicked = if selected {
                button.primary()
            } else {
                button.outline()
            }
            .clicked();
            if clicked && !selected {
                chosen = Some(value);
            }
        }
    });
    chosen
}

fn overrides(app: &Desktop) -> BTreeMap<String, String> {
    app.changes
        .as_ref()
        .map(|saver| saver.last.shortcut_overrides.clone())
        .unwrap_or_default()
}

fn set_overrides(app: &mut Desktop, next: BTreeMap<String, String>) {
    if let Some(saver) = &mut app.changes {
        let mut prefs = saver.last.clone();
        prefs.shortcut_overrides = next;
        saver.update(prefs);
    }
}

pub(super) fn general_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "通用", "当前主机、设备授权与应用版本。");
    if let Some(saver) = &mut app.changes {
        group(ui, "启动", |ui| {
            row(
                ui,
                &mut true,
                "打开工作台时",
                "在本机启动或直连主机时生效。",
                |ui| {
                    if let Some(start_blank) = segmented(
                        ui,
                        saver.last.start_blank,
                        &[(false, "继续上次会话"), (true, "进入新会话")],
                    ) {
                        saver.update(Preferences {
                            start_blank,
                            ..saver.last.clone()
                        });
                    }
                },
            );
        });
    }
    let host = app.host_name().to_owned();
    let address = app.address.clone();
    let detail = if address.is_empty() || address == host {
        host
    } else {
        format!("{host} · {address}")
    };
    let mut first = true;
    group(ui, "主机", |ui| {
        row(ui, &mut first, "当前主机", &detail, |ui| {
            if ui
                .button("管理主机")
                .icon(I::Server)
                .outline()
                .small()
                .clicked()
            {
                app.open(Page::Hosts);
            }
        });
    });
    let mut first = true;
    group(ui, "设备", |ui| {
        row(
            ui,
            &mut first,
            "设备与授权",
            "管理已配对设备、登录授权与访问权限。",
            |ui| {
                if ui
                    .button("打开")
                    .icon(I::Smartphone)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open(Page::Devices);
                }
            },
        );
    });
    let version = format!(
        "Aster Desktop {} · Server {}",
        env!("CARGO_PKG_VERSION"),
        app.view.version
    );
    let mut first = true;
    group(ui, "关于", |ui| {
        row(ui, &mut first, "版本", &version, |_| {});
    });
}

pub(super) fn appearance_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "外观", "主题、侧栏宽度与界面缩放。仅在此设备保存。");
    use cpui::Appearance;
    let appearance = if app.follow_system {
        Appearance::System
    } else if app.dark {
        Appearance::Dark
    } else {
        Appearance::Light
    };
    let mut first = true;
    group(ui, "主题", |ui| {
        row(
            ui,
            &mut first,
            "颜色模式",
            "切换浅色或深色界面。",
            |ui| {
                if let Some(choice) = segmented(
                    ui,
                    appearance,
                    &[
                        (Appearance::System, "跟随系统"),
                        (Appearance::Light, "浅色"),
                        (Appearance::Dark, "深色"),
                    ],
                ) {
                    app.apply_appearance(ui, choice);
                }
            },
        );
    });
    let mut first = true;
    group(ui, "侧栏", |ui| {
        row(
            ui,
            &mut first,
            "侧栏宽度",
            "选择自适应或固定侧栏宽度。",
            |ui| {
                let mut choice = if !app.fixed_sidebar {
                    0
                } else if (app.width - 240.).abs() < 1. {
                    1
                } else if (app.width - 300.).abs() < 1. {
                    3
                } else {
                    2
                };
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut choice,
                        &[
                            (0, "自适应 272"),
                            (1, "紧凑 240"),
                            (2, "标准 272"),
                            (3, "宽松 300"),
                        ],
                    )
                    .w(172.)
                )
                .changed()
                {
                    match choice {
                        0 => {
                            app.fixed_sidebar = false;
                            app.width = 272.;
                        }
                        1 => {
                            app.fixed_sidebar = true;
                            app.width = 240.;
                        }
                        2 => {
                            app.fixed_sidebar = true;
                            app.width = 272.;
                        }
                        3 => {
                            app.fixed_sidebar = true;
                            app.width = 300.;
                        }
                        _ => {}
                    }
                }
            },
        );
        row(
            ui,
            &mut first,
            "侧栏布局",
            "恢复默认的侧栏宽度与展开状态。",
            |ui| {
                if ui.button("恢复默认侧栏布局").small().outline().clicked() {
                    app.width = 272.;
                    app.fixed_sidebar = false;
                    app.collapsed = false;
                }
            },
        );
    });
    let mut first = true;
    group(ui, "缩放", |ui| {
        row(
            ui,
            &mut first,
            "界面缩放",
            "自动适应主窗口，或使用固定缩放比例。",
            |ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut app.zoom,
                        &[
                            (0, "自动适应主窗口"),
                            (85, "85%"),
                            (100, "100%"),
                            (115, "115%"),
                            (125, "125%"),
                            (150, "150%"),
                            (175, "175%"),
                            (200, "200%"),
                        ],
                    )
                    .w(172.)
                );
            },
        );
    });
}

pub(super) fn conversation_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "对话", "消息发送与输入行为。");
    let send_on_enter = app
        .changes
        .as_ref()
        .is_some_and(|saver| saver.last.send_on_enter);
    let mut first = true;
    group(ui, "发送", |ui| {
        row(
            ui,
            &mut first,
            "发送键",
            "输入法候选期间的 Enter 不会误发送。",
            |ui| {
                if let Some(choice) = segmented(
                    ui,
                    send_on_enter,
                    &[(false, "Ctrl+Enter 发送"), (true, "Enter 发送")],
                ) && let Some(saver) = &mut app.changes
                {
                    let mut prefs = saver.last.clone();
                    prefs.send_on_enter = choice;
                    saver.update(prefs);
                }
            },
        );
    });
}

fn shortcut_column(
    app: &mut Desktop,
    ui: &mut Ui<'_>,
    actions: &[Action],
    overrides: &BTreeMap<String, String>,
) {
    let mut first = true;
    let border = ui.theme().border;
    ui.column().w_fill().gap(0.).children(|ui| {
        for &action in actions {
            if !first {
                ui.row().w_fill().h(1.).bg(border).children(|_| {});
            }
            first = false;
            let custom = shortcuts::is_customized(overrides, action);
            let recording = app.shortcut_recording.as_deref() == Some(action.key());
            ui.row()
                .w_fill()
                .min_h(46.)
                .px(12.)
                .py(6.)
                .gap(8.)
                .items_center()
                .children(|ui| {
                    ui.row().w_fill().gap(6.).items_center().children(|ui| {
                        ui.text(action.label())
                            .text_size(13.)
                            .font_medium()
                            .w_fill()
                            .truncate();
                        if custom {
                            ui.text("已修改")
                                .text_size(11.)
                                .text_color(design::blue_ink(app.dark));
                        }
                        if recording {
                            ui.text("录制中…").text_size(11.).muted();
                        }
                    });
                    if custom
                        && ui
                            .button("重置")
                            .small()
                            .ghost()
                            .tooltip("恢复默认快捷键")
                            .clicked()
                    {
                        let next = shortcuts::with_override(
                            overrides,
                            action,
                            shortcuts::default_shortcut(action),
                        );
                        set_overrides(app, next);
                        app.shortcut_recording = None;
                        app.shortcut_feedback = format!("已恢复「{}」的默认快捷键", action.label());
                    }
                    let key_label = shortcuts::display(overrides, action);
                    if ui
                        .button(key_label)
                        .outline()
                        .small()
                        .tooltip(format!("点击录制「{}」的新快捷键", action.label()))
                        .clicked()
                    {
                        app.shortcut_recording = Some(action.key().to_owned());
                        app.shortcut_feedback.clear();
                    }
                });
        }
    });
}

pub(super) fn shortcuts_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    let overrides = overrides(app);
    ui.row().w_fill().items_start().gap(12.).children(|ui| {
        ui.column().w_fill().gap(4.).children(|ui| {
            ui.text("快捷键").text_size(22.).font_medium();
            ui.text("自定义常用操作的快捷键。").muted().text_sm();
        });
        if ui
            .button("全部恢复默认")
            .small()
            .outline()
            .disabled(overrides.is_empty())
            .clicked()
        {
            set_overrides(app, BTreeMap::new());
            app.shortcut_recording = None;
            app.shortcut_feedback = "已恢复全部默认快捷键".into();
        }
    });
    ui.text("点击右侧键位录制新快捷键，按 Esc 取消；普通输入字符需搭配 Ctrl/Alt 防止误触。")
        .muted()
        .text_sm()
        .w_fill()
        .line_height(18.);
    if app.shortcut_recording.is_none() && !app.shortcut_feedback.is_empty() {
        ui.text(&app.shortcut_feedback)
            .text_sm()
            .text_color(design::blue_ink(app.dark));
    }
    let wide = ui.available_width() >= 520.;
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1., t.border)
        .rounded(12.)
        .p(4.)
        .children(|ui| {
            let actions = Action::all();
            if wide {
                let (left, right) = actions.split_at(8);
                ui.row().w_fill().gap(0.).items_start().children(|ui| {
                    shortcut_column(app, ui, left, &overrides);
                    ui.row().w(1.).min_h(280.).bg(t.border).children(|_| {});
                    shortcut_column(app, ui, right, &overrides);
                });
            } else {
                shortcut_column(app, ui, &actions, &overrides);
            }
        });
}

pub(super) fn agents_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "智能体与模型", "Harness、模型服务商与权限审批。");
    let can_provider = app.provider_access().is_some();
    let mut first = true;
    group(ui, "智能体", |ui| {
        row(
            ui,
            &mut first,
            "智能体管理",
            "查看已注册的智能体实例、调度状态与默认模型。",
            |ui| {
                if ui
                    .button("管理智能体")
                    .icon(I::Cpu)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open_fleet_view(crate::agents::FleetView::Agents);
                }
            },
        );
        row(
            ui,
            &mut first,
            "Harness 目录",
            "查看底层程序的版本、安装提示与关联智能体。",
            |ui| {
                if ui
                    .button("打开 Harness")
                    .icon(I::Layers)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open_fleet_view(crate::agents::FleetView::Harness);
                }
            },
        );
        row(
            ui,
            &mut first,
            "本机 Agent",
            "添加一个本机程序作为 Agent：已发现的 Harness 或自定义的 ACP / 文本 CLI。",
            |ui| {
                let button = ui
                    .button("添加本机 Agent")
                    .icon(I::Terminal)
                    .outline()
                    .small()
                    .disabled(!can_provider);
                let clicked = button
                    .tooltip(if can_provider {
                        "添加本机 Agent"
                    } else {
                        "需要在本机以管理员身份连接后才能添加本机 Agent"
                    })
                    .clicked();
                if clicked {
                    app.open_local_agents_from_settings(ui);
                }
            },
        );
        row(
            ui,
            &mut first,
            "模型服务商",
            "模型服务地址与可用模型。添加后它的模型会出现在使用它的 Agent 的模型菜单里。",
            |ui| {
                let button = ui
                    .button("配置模型服务商")
                    .icon(I::Plug)
                    .outline()
                    .small()
                    .disabled(!can_provider);
                let clicked = button
                    .tooltip(if can_provider {
                        "配置模型服务商"
                    } else {
                        "需要在本机以管理员身份连接后才能配置模型服务商"
                    })
                    .clicked();
                if clicked {
                    app.open_providers_from_settings(ui);
                }
            },
        );
    });
    let mut first = true;
    group(ui, "权限", |ui| {
        row(
            ui,
            &mut first,
            "权限审批",
            "审批策略与工具调用权限由主机统一管理。",
            |ui| {
                if ui
                    .button("管理主机")
                    .icon(I::Server)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open(Page::Hosts);
                }
            },
        );
    });
}

pub(super) fn hosts_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "主机与设备", "当前连接的主机、远程桌面与配对设备。");
    let online = !app.offline;
    let address = app.address.clone();
    let host = app.host_name().to_owned();
    let detail = format!("{host} · {address}");
    let mut first = true;
    group(ui, "当前主机", |ui| {
        row(ui, &mut first, "当前地址", &detail, |ui| {
            let t = ui.theme();
            ui.text(if online { "已连接" } else { "未连接" })
                .text_sm()
                .font_medium()
                .text_color(if online { t.success } else { t.warning });
        });
    });
    let mut first = true;
    group(ui, "操作", |ui| {
        row(
            ui,
            &mut first,
            "切换或添加主机",
            "连接到其他 Aster 主机，或添加新的主机地址。",
            |ui| {
                if ui
                    .button("管理主机")
                    .icon(I::Server)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open(Page::Hosts);
                }
            },
        );
        row(
            ui,
            &mut first,
            "远程桌面",
            "打开远程主机的桌面会话。",
            |ui| {
                if ui
                    .button("打开远程桌面")
                    .icon(I::Monitor)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open(Page::Remote);
                }
            },
        );
        row(
            ui,
            &mut first,
            "设备与授权",
            "查看已配对设备、登录授权与审计记录。",
            |ui| {
                if ui
                    .button("打开设备与授权")
                    .icon(I::Smartphone)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.open(Page::Devices);
                }
            },
        );
    });
}

pub(crate) struct SearchEntry {
    pub tab: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
    pub keywords: &'static str,
}

pub(crate) const SEARCH_ENTRIES: &[SearchEntry] = &[
    SearchEntry {
        tab: "general",
        name: "打开工作台时",
        detail: "启动后恢复上次会话或进入新会话。",
        keywords: "启动 首页 继续上次会话 恢复 进入新会话 startup restore",
    },
    SearchEntry {
        tab: "general",
        name: "当前主机",
        detail: "查看当前连接的主机名与地址。",
        keywords: "主机 当前主机 host server 连接 管理主机 hosts 地址",
    },
    SearchEntry {
        tab: "general",
        name: "设备与授权",
        detail: "管理已配对设备、登录授权与访问权限。",
        keywords: "设备 授权 配对 登录 审计 devices auth 权限",
    },
    SearchEntry {
        tab: "general",
        name: "版本",
        detail: "查看 Aster Desktop 与 Server 版本信息。",
        keywords: "版本 version about 关于 Aster Desktop Server 更新",
    },
    SearchEntry {
        tab: "appearance",
        name: "配色方案",
        detail: "选择浅色或深色界面。",
        keywords: "配色方案 配色 颜色 主题 浅色 深色 外观 theme dark light color scheme",
    },
    SearchEntry {
        tab: "appearance",
        name: "颜色模式",
        detail: "切换浅色或深色界面。",
        keywords: "颜色 模式 浅色 深色 跟随系统 system color mode theme dark light 外观",
    },
    SearchEntry {
        tab: "appearance",
        name: "侧栏宽度",
        detail: "选择自适应或固定侧栏宽度。",
        keywords: "侧栏 宽度 布局 自动 紧凑 标准 宽松 sidebar width layout 自适应 272 240 300",
    },
    SearchEntry {
        tab: "appearance",
        name: "侧栏布局",
        detail: "恢复默认侧栏宽度与展开状态。",
        keywords: "侧栏 布局 恢复 默认 reset sidebar layout collapsed 展开",
    },
    SearchEntry {
        tab: "appearance",
        name: "界面缩放",
        detail: "自动适应主窗口，或使用固定缩放比例。",
        keywords: "界面 缩放 自动 自动适应主窗口 zoom scale 85% 100% 115% 125% 150% 175% 200%",
    },
    SearchEntry {
        tab: "conversation",
        name: "发送键",
        detail: "输入法候选期间的 Enter 不会误发送。",
        keywords: "发送 发送键 回车 enter 输入法 send conversation 对话 Ctrl+Enter Enter 发送",
    },
    SearchEntry {
        tab: "agents",
        name: "智能体管理",
        detail: "查看已注册的智能体实例、调度状态与默认模型。",
        keywords: "Agent 智能体 实例 管理 agents 默认模型 智能体与模型",
    },
    SearchEntry {
        tab: "agents",
        name: "Harness 目录",
        detail: "查看底层程序的版本、安装提示与关联智能体。",
        keywords: "Harness 程序 目录 安装提示 agents 智能体与模型",
    },
    SearchEntry {
        tab: "agents",
        name: "模型服务商",
        detail: "配置本机模型服务、API 地址与可用模型。",
        keywords: "模型 服务商 提供者 provider model API 配置 智能体",
    },
    SearchEntry {
        tab: "agents",
        name: "权限审批",
        detail: "审批策略与工具调用权限由主机统一管理。",
        keywords: "权限 审批 approval permission 主机 工具调用 智能体",
    },
    SearchEntry {
        tab: "hosts",
        name: "当前地址",
        detail: "查看当前地址与连接状态。",
        keywords: "当前 地址 连接 状态 主机 host address status",
    },
    SearchEntry {
        tab: "hosts",
        name: "切换或添加主机",
        detail: "连接到其他 Aster 主机，或添加新的主机地址。",
        keywords: "切换 添加 主机 host 连接 地址",
    },
    SearchEntry {
        tab: "hosts",
        name: "远程桌面",
        detail: "打开远程主机的桌面会话。",
        keywords: "远程 桌面 remote desktop 主机",
    },
    SearchEntry {
        tab: "hosts",
        name: "设备与授权",
        detail: "查看已配对设备、登录授权与审计记录。",
        keywords: "设备 授权 配对 登录 审计 devices auth 权限",
    },
];

struct SearchHit {
    tab: &'static str,
    category: &'static str,
    name: String,
    detail: String,
    key: Option<String>,
}

fn matches_query(haystack: &str, query: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|term| haystack.contains(&term.to_lowercase()))
}

pub(super) fn search_results(app: &mut Desktop, ui: &mut Ui<'_>, query: &str) {
    let overrides = overrides(app);
    let mut hits = Vec::new();
    for entry in SEARCH_ENTRIES {
        let haystack = format!(
            "{} {} {} {}",
            tab_label(entry.tab),
            entry.name,
            entry.detail,
            entry.keywords
        );
        if matches_query(&haystack, query) {
            hits.push(SearchHit {
                tab: entry.tab,
                category: tab_label(entry.tab),
                name: entry.name.to_owned(),
                detail: entry.detail.to_owned(),
                key: None,
            });
        }
    }
    for action in Action::all() {
        let key = shortcuts::display(&overrides, action);
        let haystack = format!(
            "{} {} {} {} {} {}",
            tab_label("shortcuts"),
            action.label(),
            action.description(),
            action.keywords(),
            key,
            "快捷键 shortcut keys keybinding 录制"
        );
        if matches_query(&haystack, query) {
            hits.push(SearchHit {
                tab: "shortcuts",
                category: tab_label("shortcuts"),
                name: action.label().to_owned(),
                detail: action.description().to_owned(),
                key: Some(key),
            });
        }
    }
    if hits.is_empty() {
        design::empty(
            ui,
            I::Search,
            "没有匹配的设置",
            "请尝试其他关键词，或清除搜索。",
        );
        if ui.button("清除搜索").outline().clicked() {
            app.settings_query.clear();
        }
        return;
    }
    let mut chosen: Option<&'static str> = None;
    let t = ui.theme();
    ui.column().w_fill().gap(8.).children(|ui| {
        for hit in &hits {
            let (_, response) = ui
                .row()
                .w_fill()
                .px(12.)
                .py(10.)
                .gap(10.)
                .items_center()
                .rounded(10.)
                .hover(|style| style.bg(t.muted))
                .children_with_response(|ui| {
                    ui.column().w_fill().gap(3.).children(|ui| {
                        ui.row().gap(6.).items_center().children(|ui| {
                            design::badge(ui, hit.category, design::blue(app.dark));
                            ui.text(&hit.name).text_size(13.).font_medium().truncate();
                        });
                        ui.text(&hit.detail).text_size(12.).muted().line_clamp(2);
                    });
                    if let Some(key) = &hit.key {
                        ui.text(key).mono().text_sm().muted();
                    }
                });
            if response.clicked() {
                chosen = Some(hit.tab);
            }
        }
    });
    if let Some(tab) = chosen {
        app.settings_tab = tab.to_owned();
        app.settings_query.clear();
        app.shortcut_feedback.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role, Setup};

    fn settings_app() -> Desktop {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, _) = mpsc::channel(12);
        app.actions = actions;
        let (_updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "0.2.1".into();
        app.page = Page::Settings;
        app.changes = Some(Saver::detached(Preferences::default()));
        app
    }

    #[test]
    fn settings_shows_kettu_tabs_and_general_rows() {
        let window = Harness::with(Setup::new().size(1240, 820), settings_app());
        for tab in [
            "通用",
            "外观",
            "对话",
            "快捷键",
            "智能体与模型",
            "主机与设备",
        ] {
            assert!(window.find(Role::Link, tab).is_some(), "missing tab {tab}");
        }
        assert!(window.find(Role::Label, "当前主机").is_some());
        assert!(window.find(Role::Button, "管理主机").is_some());
        assert!(window.find(Role::Label, "设备与授权").is_some());
        let version = format!("Aster Desktop {} · Server 0.2.1", env!("CARGO_PKG_VERSION"));
        assert!(window.find(Role::Label, &version).is_some());
    }

    #[test]
    fn settings_appearance_updates_theme_and_sidebar() {
        let mut app = settings_app();
        app.width = 300.;
        app.fixed_sidebar = true;
        app.collapsed = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Link, "外观");
        window.frame();
        assert_eq!(window.app.settings_tab, "appearance");
        assert!(window.find(Role::Label, "颜色模式").is_some());
        window.click(Role::Button, "跟随系统");
        window.frame();
        assert!(window.app.follow_system);
        window.click(Role::Button, "深色");
        window.frame();
        assert!(window.app.dark);
        assert!(!window.app.follow_system);
        window.click(Role::Button, "浅色");
        window.frame();
        assert!(!window.app.dark);
        window.click(Role::Button, "恢复默认侧栏布局");
        window.frame();
        assert!(!window.app.fixed_sidebar);
        assert!(!window.app.collapsed);
        assert!((260.0..=400.0).contains(&window.app.width));
    }

    #[test]
    fn settings_conversation_send_key_persists() {
        let mut app = settings_app();
        app.settings_tab = "conversation".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Label, "发送键").is_some());
        window.click(Role::Button, "Enter 发送");
        window.frame();
        assert!(window.app.changes.as_ref().unwrap().last.send_on_enter);
        window.click(Role::Button, "Ctrl+Enter 发送");
        window.frame();
        assert!(!window.app.changes.as_ref().unwrap().last.send_on_enter);
    }

    #[test]
    fn settings_shortcuts_record_validate_and_reset() {
        let mut app = settings_app();
        app.settings_tab = "shortcuts".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        let default_label = Shortcut::command('n').to_string();
        assert!(window.find(Role::Button, &default_label).is_some());
        assert!(window.find(Role::Label, "新建会话").is_some());

        window.click(Role::Button, &default_label);
        window.frame();
        assert_eq!(
            window.app.shortcut_recording.as_deref(),
            Some("new-session")
        );
        assert!(
            window
                .find(Role::Label, "正在录制「新建会话」：请按新快捷键，Esc 取消")
                .is_some()
        );

        window.shortcut(Shortcut::new('x'));
        assert_eq!(
            window.app.shortcut_recording.as_deref(),
            Some("new-session")
        );
        assert!(window.app.shortcut_feedback.contains("普通输入字符"));

        window.shortcut(Shortcut::command('c'));
        assert_eq!(
            window.app.shortcut_recording.as_deref(),
            Some("new-session")
        );
        assert!(window.app.shortcut_feedback.contains("复制"));

        let custom = Shortcut::command('n').alt();
        window.shortcut(custom);
        assert_eq!(window.app.shortcut_recording, None);
        assert_eq!(window.app.shortcut_feedback, "已更新「新建会话」的快捷键");
        let overrides = &window.app.changes.as_ref().unwrap().last.shortcut_overrides;
        assert_eq!(
            overrides.get("new-session").map(String::as_str),
            shortcuts::encode(custom).as_deref()
        );
        window.frame();
        assert!(window.find(Role::Button, &custom.to_string()).is_some());
        assert!(window.find(Role::Label, "已修改").is_some());

        window.click(Role::Button, "重置");
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .shortcut_overrides
                .is_empty()
        );
        assert!(window.find(Role::Button, &default_label).is_some());
    }

    #[test]
    fn settings_shortcuts_escape_cancels_recording() {
        let mut app = settings_app();
        app.settings_tab = "shortcuts".into();
        app.shortcut_recording = Some("new-session".into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::new(cpui::Key::Escape));
        assert_eq!(window.app.shortcut_recording, None);
        assert_eq!(window.app.shortcut_feedback, "已取消录制");
    }

    #[test]
    fn settings_shortcuts_reset_all_clears_overrides() {
        let mut app = settings_app();
        app.settings_tab = "shortcuts".into();
        let mut prefs = Preferences::default();
        prefs.shortcut_overrides.insert(
            "new-session".into(),
            shortcuts::encode(Shortcut::command('n').alt()).unwrap(),
        );
        app.changes = Some(Saver::detached(prefs));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "全部恢复默认");
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .shortcut_overrides
                .is_empty()
        );
    }

    #[test]
    fn settings_search_finds_and_jumps_to_setting() {
        let mut window = Harness::with(Setup::new().size(1240, 820), settings_app());
        window.shortcut(Shortcut::command('f'));
        assert!(window.app.page == Page::Settings);
        let focused = window.focused().expect("settings search should have focus");
        assert_eq!(focused.id, window.only(Role::TextInput).id);
        window.type_text("配色");
        assert_eq!(window.app.settings_query, "配色");
        assert!(window.find(Role::Label, "配色方案").is_some());
        assert!(window.find(Role::Label, "侧栏宽度").is_none());
        window.click(Role::Label, "配色方案");
        window.frame();
        assert_eq!(window.app.settings_tab, "appearance");
        assert!(window.app.settings_query.is_empty());
        assert!(window.find(Role::Label, "颜色模式").is_some());
    }

    #[test]
    fn settings_search_empty_state_clears_query() {
        let mut window = Harness::with(Setup::new().size(1240, 820), settings_app());
        window.shortcut(Shortcut::command('f'));
        window.type_text("不存在的设置动作");
        assert!(window.find(Role::Label, "没有匹配的设置").is_some());
        window.click(Role::Button, "清除搜索");
        window.frame();
        assert!(window.app.settings_query.is_empty());
        assert!(window.find(Role::Label, "当前主机").is_some());
    }

    #[test]
    fn settings_close_button_leaves_settings() {
        let mut window = Harness::with(Setup::new().size(1240, 820), settings_app());
        window.click(Role::Button, "关闭设置");
        window.frame();
        assert!(window.app.page == Page::Overview);
    }

    #[test]
    fn settings_shortcuts_fit_narrow_window() {
        let mut app = settings_app();
        app.settings_tab = "shortcuts".into();
        let window = Harness::with(Setup::new().size(560, 480), app);
        assert!(window.find(Role::Link, "快捷键").is_some());
        let close = window.get(Role::Button, "关闭设置").rect();
        assert!(
            close.x >= 0.
                && close.y >= 0.
                && close.x + close.w <= 560.
                && close.y + close.h <= 480.
        );
        let row = window.get(Role::Label, "新建会话").rect();
        assert!(row.x >= 0. && row.y >= 0. && row.x + row.w <= 560. && row.y + row.h <= 480.);
    }

    fn settings_modal_app(page: Page) -> Desktop {
        let mut app = settings_app();
        app.page = page;
        app.settings_open = false;
        app.view.project_registration = true;
        app.view.agents = vec!["cli".into()];
        app
    }

    #[test]
    fn settings_modal_keeps_page_blocks_sidebar_and_global_shortcuts() {
        let app = settings_modal_app(Page::Overview);
        let mut window = Harness::with(Setup::new().size(1440, 900), app);
        window.frame();
        window.shortcut(Shortcut::command(','));
        window.frame();
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Overview);
        let dialog = window.find(Role::Dialog, "设置").expect("settings dialog");
        let rect = dialog.rect();
        assert!(
            (rect.w - 1060.).abs() < 1.,
            "expected ~1060 wide dialog, got {rect:?}"
        );
        assert!(rect.x >= 0. && rect.y >= 0.);
        assert!(rect.x + rect.w <= 1440. && rect.y + rect.h <= 900.);
        assert!((rect.x - (1440. - rect.w) / 2.).abs() < 1.);

        let nav_input = window
            .all(Role::TextInput)
            .into_iter()
            .find(|input| input.rect().x < rect.x + 250.)
            .expect("settings nav search input");
        let nav_w = nav_input.rect().x + nav_input.rect().w - rect.x;
        assert!(
            (200.0..=240.0).contains(&nav_w),
            "nav width target ~236, got {nav_w}"
        );

        let outer_buttons: Vec<_> = window
            .all(Role::Button)
            .into_iter()
            .filter(|b| {
                let r = b.rect();
                r.x + r.w <= rect.x - 4. && r.y > rect.y && r.y + r.h < rect.y + rect.h
            })
            .collect();
        assert!(
            !outer_buttons.is_empty(),
            "expected sidebar buttons outside modal"
        );
        let target = outer_buttons[0].center();
        window.click_at(target);
        window.frame();
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Overview);
        assert!(window.find(Role::Dialog, "设置").is_some());

        window.shortcut(Shortcut::command('b'));
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Overview);
        window.shortcut(Shortcut::command('o'));
        assert!(window.find(Role::Button, "打开项目").is_none());
        assert!(window.app.settings_open);
        window.shortcut(Shortcut::command('n'));
        assert!(window.app.page == Page::Overview);
        assert!(window.app.draft.is_empty());
        assert!(window.find(Role::Dialog, "新建会话").is_none());
        assert!(window.find(Role::Dialog, "设置").is_some());
        window.shortcut(Shortcut::command('k'));
        assert!(window.find(Role::Dialog, "命令面板").is_none());
        assert!(window.app.settings_open);

        window.shortcut(Shortcut::command('f'));
        window.type_text("配色");
        assert_eq!(window.app.settings_query, "配色");
        assert!(window.app.page == Page::Overview);
        assert!(window.app.settings_open);
    }

    #[test]
    fn settings_modal_escape_layers_recording_and_returns_focus() {
        let app = settings_modal_app(Page::Thread);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        let composer = window.only(Role::MultilineTextInput);
        window.click_at(composer.center());
        window.frame();
        assert_eq!(window.focused().map(|node| node.id), Some(composer.id));

        window.shortcut(Shortcut::command(','));
        window.frame();
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Thread);
        let dialog = window.get(Role::Dialog, "设置").rect();
        let focused = window
            .focused()
            .expect("focus moves into dialog on open")
            .rect();
        assert!(
            focused.x >= dialog.x
                && focused.x + focused.w <= dialog.x + dialog.w
                && focused.y >= dialog.y
                && focused.y + focused.h <= dialog.y + dialog.h
        );

        window.click(Role::Link, "快捷键");
        window.frame();
        window.click(Role::Button, &Shortcut::command('n').to_string());
        window.frame();
        assert!(window.app.shortcut_recording.is_some());

        window.key(cpui::Key::Escape);
        assert_eq!(window.app.shortcut_recording, None);
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Thread);
        assert!(window.find(Role::Dialog, "设置").is_some());

        window.key(cpui::Key::Escape);
        assert!(!window.app.settings_open);
        assert!(window.app.page == Page::Thread);
        assert!(window.find(Role::Dialog, "设置").is_none());
        window.frame();
        window.frame();
        assert_eq!(window.focused().map(|node| node.id), Some(composer.id));
    }

    #[test]
    fn settings_modal_tab_focus_cannot_escape() {
        let app = settings_modal_app(Page::Inbox);
        let mut window = Harness::with(Setup::new().size(1440, 900), app);
        window.frame();
        window.shortcut(Shortcut::command(','));
        window.frame();
        let dialog = window.get(Role::Dialog, "设置").rect();
        for step in 0..80 {
            if step < 60 {
                window.key(cpui::Key::Tab);
            } else {
                window.shortcut(Shortcut::new(cpui::Key::Tab).shift());
            }
            let focused = window.focused().expect("dialog keeps keyboard focus");
            let r = focused.rect();
            let (cx, cy) = (r.x + r.w / 2., r.y + r.h / 2.);
            assert!(
                cx >= dialog.x - 1.
                    && cx <= dialog.x + dialog.w + 1.
                    && cy >= dialog.y - 1.
                    && cy <= dialog.y + dialog.h + 1.,
                "focus escaped dialog at step {step}: {r:?} outside {dialog:?} ({:?})",
                focused.name()
            );
        }
        assert!(window.app.settings_open);
        assert!(window.app.page == Page::Inbox);
    }

    #[test]
    fn settings_modal_narrow_window_bounds_and_jumps() {
        for (w, h) in [(640.0, 560.0), (560.0, 480.0)] {
            let app = settings_modal_app(Page::Overview);
            let mut window = Harness::with(Setup::new().size(w, h), app);
            window.frame();
            window.shortcut(Shortcut::command(','));
            window.frame();
            let dialog = window.get(Role::Dialog, "设置").rect();
            assert!(
                dialog.x >= 0.
                    && dialog.y >= 0.
                    && dialog.x + dialog.w <= w
                    && dialog.y + dialog.h <= h,
                "dialog outside narrow window: {dialog:?}"
            );
            assert!(dialog.w < w);
            let close = window.get(Role::Button, "关闭设置").rect();
            assert!(
                close.x >= 0. && close.y >= 0. && close.x + close.w <= w && close.y + close.h <= h
            );
            let tab = window.get(Role::Link, "通用").rect();
            assert!(tab.x >= dialog.x && tab.x + tab.w <= dialog.x + dialog.w);
            assert!(tab.y >= 0. && tab.y + tab.h <= h);
        }

        let mut window = Harness::with(
            Setup::new().size(1280, 860),
            settings_modal_app(Page::Thread),
        );
        window.frame();
        window.shortcut(Shortcut::command(','));
        window.frame();
        window.click(Role::Link, "远程桌面");
        window.frame();
        assert!(window.app.page == Page::Remote);
        assert!(!window.app.settings_open);
        assert!(window.find(Role::Dialog, "设置").is_none());
    }
}
