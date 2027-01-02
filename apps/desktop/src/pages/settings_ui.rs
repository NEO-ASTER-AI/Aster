//! Kettu-style categorized settings content and reusable settings row/group helpers.

use super::shortcuts::{self, Action};
use super::*;
use crate::design;
use std::collections::BTreeMap;

pub(super) const TABS: [(&str, &str, I); 9] = [
    ("general", "通用", I::Settings),
    ("appearance", "外观", I::Palette),
    ("layout", "布局", I::PanelRightCollapsed),
    ("notifications", "通知", I::Bell),
    ("browser", "浏览器", I::Globe),
    ("conversation", "对话", I::MessageSquare),
    ("shortcuts", "快捷键", I::Keyboard),
    ("agents", "智能体与模型", I::Sparkle),
    ("hosts", "电脑", I::Monitor),
];

pub(super) const HOST_TABS: [(&str, &str, I); 5] = [
    ("fleet", "智能体", I::Cpu),
    ("harness", "Harness", I::Layers),
    ("providers", "模型服务商", I::Plug),
    ("devtools", "开发工具", I::Terminal),
    ("remote", "远程桌面", I::Monitor),
];

mod dev_tools;
mod scope;
pub(crate) use dev_tools::DevToolsState;
pub(in crate::pages) use dev_tools::devtools_tab;
pub(crate) use scope::Scope;

pub(crate) fn tab_label(tab: &str) -> &'static str {
    if let Some((_, label, _)) = HOST_TABS.iter().find(|(key, _, _)| *key == tab) {
        return label;
    }
    match tab {
        "appearance" => "外观",
        "layout" => "布局",
        "notifications" => "通知",
        "browser" => "浏览器",
        "conversation" => "对话",
        "shortcuts" => "快捷键",
        "agents" => "智能体与模型",
        "hosts" => "电脑",
        _ => "通用",
    }
}

/// All settings lists share a content origin so switching sections keeps the
/// heading and controls aligned. The remote desktop canvas uses the full pane.
pub(crate) fn settings_list(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    ui.scroll().fill().children(|ui| {
        ui.column()
            .w_fill()
            .p(20.)
            .pt(4.)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().max_w(576.).gap(18.).children(render);
            });
    });
}

pub(crate) fn tab_header(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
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
    tab_header(ui, "通用", "启动偏好、设备授权与应用版本。");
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
    let status = app
        .desktop_status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    if let Some(saver) = &mut app.changes {
        group(ui, "桌面集成", |ui| {
            let mut tray_icon = saver.last.tray_icon;
            let tray_desc = if tray_icon {
                status.tray_error.clone().unwrap_or_else(|| {
                    "图标已显示时，点击图标或菜单可回到主窗口、新建会话或退出。".into()
                })
            } else {
                "在菜单栏或通知区域显示 Aster 图标和快捷菜单。".to_owned()
            };
            let mut first = true;
            row(
                ui,
                &mut first,
                crate::desktop_integration::TRAY_ICON_LABEL,
                &tray_desc,
                |ui| {
                    ui.switch(&mut tray_icon, "")
                        .aria_label(crate::desktop_integration::TRAY_ICON_LABEL)
                        .response();
                },
            );
            if tray_icon != saver.last.tray_icon {
                saver.update(Preferences {
                    tray_icon,
                    ..saver.last.clone()
                });
            }
            let mut behavior = saver.last.close_behavior;
            let hide_label = if cfg!(target_os = "windows") {
                "隐藏到通知区域"
            } else {
                "隐藏到系统托盘"
            };
            let close_desc = if behavior == crate::desktop_integration::CloseBehavior::Hide
                && !status.tray_active
            {
                "未显示托盘图标或处于 Wayland 会话时，“隐藏”会自动改为最小化，避免窗口无法找回。"
            } else {
                "保持后台运行时会话继续执行；从托盘菜单选“退出 Aster”可完全退出。"
            };
            row(ui, &mut first, "关闭窗口时", close_desc, |ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut behavior,
                        &[
                            (
                                crate::desktop_integration::CloseBehavior::Quit,
                                "退出 Aster",
                            ),
                            (crate::desktop_integration::CloseBehavior::Hide, hide_label),
                            (
                                crate::desktop_integration::CloseBehavior::Minimize,
                                "最小化到任务栏",
                            ),
                        ],
                    )
                    .w(190.)
                );
            });
            if behavior != saver.last.close_behavior {
                saver.update(Preferences {
                    close_behavior: behavior,
                    ..saver.last.clone()
                });
            }
        });
    }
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
    tab_header(ui, "外观", "主题与界面缩放。仅在此设备保存。");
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

mod sidebar;

pub(super) fn layout_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    let mut options = app.experience();
    sidebar::render(ui, &mut options);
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
            "侧边栏样式",
            "经典使用文字页面导航；活动栏使用图标列导航，悬停可查看名称。",
            |ui| {
                if let Some(compact) = segmented(
                    ui,
                    options.compact_sidebar,
                    &[(false, "经典"), (true, "活动栏")],
                ) {
                    options.compact_sidebar = compact;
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
    group(ui, "重置", |ui| {
        row(
            ui,
            &mut first,
            "布局设置",
            "将侧栏宽度、导航样式、页面显隐与会话列表选项恢复为默认值。",
            |ui| {
                if ui.button("恢复布局默认").small().outline().clicked() {
                    app.width = 272.;
                    app.fixed_sidebar = false;
                    app.collapsed = false;
                    options.flat_sidebar = false;
                    options.hover_sidebar = true;
                    options.collapse_last_tab = false;
                    options.page_order = experience::Experience::default().page_order;
                    options.show_remote = true;
                    options.compact_sidebar = false;
                    options.show_activity_time = true;
                    options.auto_follow_session = true;
                    options.show_overview = true;
                    options.show_documents = true;
                    options.show_automations = true;
                    options.show_extensions = true;
                    options.show_usage = true;
                }
            },
        );
    });
    if let Some(saver) = &mut app.changes
        && options != saver.last.experience
    {
        saver.update(Preferences {
            experience: options,
            ..saver.last.clone()
        });
    }
}

pub(super) fn notifications_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(
        ui,
        "通知",
        "窗口在前台时显示应用内提醒，在后台时发送系统通知；点击系统通知可回到对应会话。关闭提醒后，动态仍会进入收件箱。",
    );
    app.system_notifications.ensure(ui.waker());
    let mut options = app.experience();
    let mut first = true;
    group(ui, "提醒预览", |ui| {
        row(
            ui,
            &mut first,
            "测试提醒",
            "发送一条真实的应用内测试提醒，用于确认样式与停留时间；不会写入收件箱。",
            |ui| {
                if ui.button("发送测试提醒").small().outline().clicked() {
                    let toast = ui
                        .toast("这是一条应用内测试提醒")
                        .description("仅在本应用内显示，不会写入收件箱。")
                        .key("aster-test-reminder")
                        .action("查看收件箱", crate::experience::NotificationAction::Inbox);
                    if let Some(duration) = options.toast_duration() {
                        toast.duration(duration);
                    } else {
                        toast.persistent();
                    }
                }
            },
        );
        let status = app.system_notifications.status_text();
        let undetermined =
            app.system_notifications.permission() == Some(cpui_notify::Permission::Undetermined);
        row(ui, &mut first, "系统通知", &status, |ui| {
            ui.row().gap(8.).children(|ui| {
                if undetermined && ui.button("请求通知权限").small().outline().clicked() {
                    app.system_notifications.request_permission();
                }
                if ui.button("发送系统测试通知").small().outline().clicked() {
                    app.send_test_system_notification(ui);
                }
            });
        });
    });
    let mut first = true;
    group(ui, "提醒类型", |ui| {
        row(
            ui,
            &mut first,
            "需要授权或回答",
            "收到审批请求、问题或工作流提问时提醒。",
            |ui| {
                ui.switch(&mut options.requests, "")
                    .aria_label("需要授权或回答")
                    .response();
            },
        );
        row(
            ui,
            &mut first,
            "错误与中断",
            "任务、文件写入或工作流失败、中断时提醒。",
            |ui| {
                ui.switch(&mut options.problems, "")
                    .aria_label("错误与中断")
                    .response();
            },
        );
        row(
            ui,
            &mut first,
            "本轮对话完成",
            "本轮对话结束，或工作流完成时提醒。",
            |ui| {
                ui.switch(&mut options.completed, "")
                    .aria_label("本轮对话完成")
                    .response();
            },
        );
        row(
            ui,
            &mut first,
            "产物评论",
            "Aster 产物收到批注时提醒。",
            |ui| {
                ui.switch(&mut options.comments, "")
                    .aria_label("产物评论")
                    .response();
            },
        );
    });
    let mut first = true;
    group(ui, "提醒方式", |ui| {
        row(
            ui,
            &mut first,
            "应用内提示停留时间",
            "控制前台窗口内提醒和测试提醒的显示时长；不影响系统通知，手动关闭会保留到点击关闭。",
            |ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut options.toast_seconds,
                        &[
                            (6, "6 秒（默认）"),
                            (15, "15 秒"),
                            (30, "30 秒"),
                            (0, "手动关闭"),
                        ],
                    )
                    .w(172.)
                );
            },
        );
        row(
            ui,
            &mut first,
            "播放提示音",
            "发送系统通知时播放系统提示音；默认静音。",
            |ui| {
                ui.switch(&mut options.sound, "")
                    .aria_label("播放提示音")
                    .response();
            },
        );
    });
    if let Some(saver) = &mut app.changes
        && options != saver.last.experience
    {
        saver.update(Preferences {
            experience: options,
            ..saver.last.clone()
        });
    }
}
mod browser;
pub(super) use browser::browser_tab;

pub(super) fn conversation_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(ui, "对话", "消息显示、发送与审批交互。");
    let mut options = app.experience();
    let mut first = true;
    group(ui, "消息显示", |ui| {
        row(
            ui,
            &mut first,
            "会话宽度",
            "标准宽度上限 672；宽版上限 1040，适合查看代码和宽表。",
            |ui| {
                if let Some(wide) =
                    segmented(ui, options.wide_chat, &[(false, "标准"), (true, "宽版")])
                {
                    options.wide_chat = wide;
                    options.chat_width = 0;
                }
            },
        );
    });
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
                    &[(false, send_modifier_label()), (true, "Enter 发送")],
                ) && let Some(saver) = &mut app.changes
                {
                    let mut prefs = saver.last.clone();
                    prefs.send_on_enter = choice;
                    saver.update(prefs);
                }
            },
        );
    });
    let mut first = true;
    group(ui, "审批交互", |ui| {
        row(
            ui,
            &mut first,
            "自动展开审批",
            "收到新审批时展开审批面板。此选项不会自动批准。",
            |ui| {
                ui.switch(&mut options.auto_review, "")
                    .aria_label("自动展开审批")
                    .response();
            },
        );
    });
    if let Some(saver) = &mut app.changes
        && options != saver.last.experience
    {
        saver.update(Preferences {
            experience: options,
            ..saver.last.clone()
        });
    }
}

fn send_modifier_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘ Enter 发送"
    } else {
        "Ctrl+Enter 发送"
    }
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

fn global_shortcut_card(app: &mut Desktop, ui: &mut Ui<'_>) {
    use crate::desktop_integration::{GLOBAL_RECORDING_KEY, is_wayland_session};
    let status = app
        .desktop_status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let prefs = app
        .changes
        .as_ref()
        .map(|s| s.last.clone())
        .unwrap_or_default();
    let recording = app.shortcut_recording.as_deref() == Some(GLOBAL_RECORDING_KEY);
    let key_label = if recording {
        "录制中…".to_owned()
    } else {
        shortcuts::decode(&prefs.global_shortcut)
            .map_or_else(|| "未设置".to_owned(), |s| s.to_string())
    };
    let hint = status.global.hint(is_wayland_session());
    group(ui, "全局快捷键", |ui| {
        row(ui, &mut true, "显示或隐藏 Aster", &hint, |ui| {
            ui.row().gap(6.).items_center().children(|ui| {
                if status.global != crate::desktop_integration::GlobalShortcutStatus::Disabled {
                    ui.text(status.global.label()).text_sm().muted();
                }
                if status.global.can_retry()
                    && ui.button("重试").small().outline().clicked()
                    && let Ok(mut shared) = app.desktop_status.lock()
                {
                    shared.request_retry();
                }
                if !prefs.global_shortcut.is_empty()
                    && !recording
                    && ui.button("清除").small().ghost().clicked()
                    && let Some(saver) = &mut app.changes
                {
                    saver.update(Preferences {
                        global_shortcut: String::new(),
                        ..saver.last.clone()
                    });
                    app.shortcut_feedback = "已关闭全局快捷键".into();
                }
                if ui
                    .button(&key_label)
                    .outline()
                    .small()
                    .aria_label("全局唤起快捷键")
                    .clicked()
                {
                    app.shortcut_recording = Some(GLOBAL_RECORDING_KEY.into());
                    app.shortcut_feedback.clear();
                }
            });
        });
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
    global_shortcut_card(app, ui);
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
                    app.settings_tab = "fleet".into();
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
                    app.settings_tab = "harness".into();
                }
            },
        );
        row(
            ui,
            &mut first,
            "模型服务商",
            "模型服务地址与可用模型。添加后它的模型会出现在使用它的 Agent 的模型菜单里。",
            |ui| {
                if ui
                    .button("配置模型服务商")
                    .icon(I::Plug)
                    .outline()
                    .small()
                    .clicked()
                {
                    app.settings_tab = "providers".into();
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
            |_| {},
        );
    });
}

pub(super) fn hosts_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    tab_header(
        ui,
        "电脑",
        "管理这台电脑和其他运行 Aster 的电脑。切换电脑后，侧栏会显示对应的会话。",
    );
    if app.computer_settings(ui) {
        return;
    }
    let mut first = true;
    group(ui, "远程访问", |ui| {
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
                    app.settings_tab = "remote".into();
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
        tab: "devtools",
        name: "Git",
        detail: "查看目标电脑上的 Git 版本与安装状态。",
        keywords: "git 版本 分支 提交 devtools 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "GitHub CLI 登录授权",
        detail: "查看 gh 登录状态，直接在设置页进行 gh 登录或 Token 授权。",
        keywords: "gh github cli 登录 授权 login token 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "在后台抓取",
        detail: "每 5 分钟一次，让领先和落后的提交数保持最新。",
        keywords: "git fetch 抓取 后台 同步 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "新建项目会话默认工作区",
        detail: "设置新会话使用本地目录还是新工作树。",
        keywords: "工作树 worktree 默认 工作区 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "工作树存放位置",
        detail: "设置新工作树所在目录。",
        keywords: "工作树 worktree 目录 存放 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "Shell",
        detail: "选择会话终端使用的 Shell 程序。",
        keywords: "shell 终端 bash zsh pwsh 开发工具",
    },
    SearchEntry {
        tab: "devtools",
        name: "使用 Ctrl+C / Ctrl+V 复制和粘贴",
        detail: "终端内选中复制、中断与直接粘贴快捷键。",
        keywords: "ctrl+c ctrl+v 复制 粘贴 中断 终端",
    },
    SearchEntry {
        tab: "layout",
        name: "平铺或按电脑",
        detail: "选择 Bot 与项目的分组方式。",
        keywords: "布局 侧边栏 分组 主机 flat host",
    },
    SearchEntry {
        tab: "layout",
        name: "悬停显示侧边栏",
        detail: "侧边栏收起时，鼠标悬停在按钮上即浮出显示。",
        keywords: "布局 侧栏 hover sidebar",
    },
    SearchEntry {
        tab: "layout",
        name: "关闭最后一个标签页时收起侧边栏",
        detail: "关掉最后一个标签页后直接收起侧边面板。",
        keywords: "布局 侧栏 tabs collapse",
    },
    SearchEntry {
        tab: "layout",
        name: "侧栏宽度",
        detail: "选择自适应或固定侧栏宽度。",
        keywords: "布局 侧栏 宽度 自动 紧凑 标准 宽松 sidebar width layout 自适应 272 240 300",
    },
    SearchEntry {
        tab: "layout",
        name: "侧边栏样式",
        detail: "经典使用文字页面导航；活动栏使用图标列导航。",
        keywords: "布局 侧栏 样式 经典 活动栏 图标 导航 compact sidebar activity bar rail",
    },
    SearchEntry {
        tab: "layout",
        name: "侧栏布局",
        detail: "恢复默认侧栏宽度与展开状态。",
        keywords: "布局 侧栏 布局 恢复 默认 reset sidebar layout collapsed 展开",
    },
    SearchEntry {
        tab: "layout",
        name: "侧边栏里的页面",
        detail: "拖动调整页面顺序，选择要显示的页面。",
        keywords: "布局 侧栏 页面 排序 拖动 远程桌面 显隐 显示 隐藏 总览 产物 定时任务 市场 用量 overview documents automations extensions usage hidden show hide",
    },
    SearchEntry {
        tab: "layout",
        name: "自动跟随当前会话",
        detail: "切换活动会话时将侧栏定位到对应会话项。",
        keywords: "布局 侧栏 自动跟随 当前会话 滚动 follow session scroll",
    },
    SearchEntry {
        tab: "layout",
        name: "在会话行显示最近活动时间",
        detail: "在会话行右侧显示相对活动时间。",
        keywords: "布局 会话 活动时间 相对时间 age activity time",
    },
    SearchEntry {
        tab: "layout",
        name: "恢复布局默认",
        detail: "将侧栏宽度、导航样式、页面显隐与会话列表选项恢复为默认值。",
        keywords: "布局 恢复 默认 重置 reset defaults",
    },
    SearchEntry {
        tab: "notifications",
        name: "发送测试提醒",
        detail: "发送一条真实的应用内测试提醒，不会写入收件箱。",
        keywords: "通知 提醒 预览 测试 toast preview test",
    },
    SearchEntry {
        tab: "notifications",
        name: "需要授权或回答",
        detail: "收到审批请求、问题或工作流提问时提醒。",
        keywords: "通知 permission ask review 收件箱 授权 回答",
    },
    SearchEntry {
        tab: "notifications",
        name: "错误与中断",
        detail: "任务、文件写入或工作流失败、中断时提醒。",
        keywords: "通知 error failed 错误 中断",
    },
    SearchEntry {
        tab: "notifications",
        name: "本轮对话完成",
        detail: "本轮对话结束，或工作流完成时提醒。",
        keywords: "通知 finish success completed turn 完成",
    },
    SearchEntry {
        tab: "notifications",
        name: "产物评论",
        detail: "Aster 产物收到批注时提醒。",
        keywords: "通知 comment 评论 批注 产物",
    },
    SearchEntry {
        tab: "general",
        name: crate::desktop_integration::TRAY_ICON_LABEL,
        detail: "在菜单栏或通知区域显示 Aster 图标和快捷菜单。",
        keywords: "托盘 菜单栏 通知区域 状态栏 tray icon menu bar",
    },
    SearchEntry {
        tab: "general",
        name: "关闭窗口时",
        detail: "关闭主窗口时退出、隐藏到托盘或最小化到任务栏。",
        keywords: "关闭 退出 隐藏 最小化 后台 托盘 close quit hide minimize background",
    },
    SearchEntry {
        tab: "shortcuts",
        name: "显示或隐藏 Aster",
        detail: "设置全局唤起快捷键，在任意应用下唤出或收起主窗口。",
        keywords: "全局快捷键 唤起 热键 显示 隐藏 global shortcut hotkey summon",
    },
    SearchEntry {
        tab: "notifications",
        name: "系统通知",
        detail: "查看系统通知状态、请求权限或发送系统测试通知。",
        keywords: "系统通知 横幅 通知中心 系统 测试 权限 system notification banner",
    },
    SearchEntry {
        tab: "notifications",
        name: "播放提示音",
        detail: "发送系统通知时播放系统提示音。",
        keywords: "提示音 声音 静音 sound audio",
    },
    SearchEntry {
        tab: "notifications",
        name: "应用内提示停留时间",
        detail: "控制应用内提醒和测试提醒的显示时长。",
        keywords: "通知 应用内 提示 停留 时间 toast duration 6 15 30 手动关闭 persistent",
    },
    SearchEntry {
        tab: "browser",
        name: "首次打开站点前先询问",
        detail: "首次打开站点时显示完整地址。",
        keywords: "浏览器 链接 确认 询问",
    },
    SearchEntry {
        tab: "browser",
        name: "链接打开方式",
        detail: "选择系统浏览器、会话浏览器或每次询问。",
        keywords: "智能体给出的链接 浏览器 link",
    },
    SearchEntry {
        tab: "browser",
        name: "默认浏览器",
        detail: "选择独立会话浏览器或接管外部浏览器标签。",
        keywords: "浏览器 引擎 外部标签 接管 独立 隔离 chrome cdp 远程调试",
    },
    SearchEntry {
        tab: "browser",
        name: "桌面浏览器连接",
        detail: "通过 Chrome 远程调试连接并选择要接管的外部标签。",
        keywords: "外部标签 接管 远程调试 chrome inspect cdp 端口 9222",
    },
    SearchEntry {
        tab: "browser",
        name: "从其他浏览器带来登录",
        detail: "按网站导入其他浏览器的 Cookie，密码和 passkey 留在原处。",
        keywords: "登录 导入 cookie firefox chrome edge 钥匙串 会话 sign in",
    },
    SearchEntry {
        tab: "browser",
        name: "在会话浏览器中登录",
        detail: "使用独立临时配置，登录状态与日常浏览器隔离。",
        keywords: "浏览器 登录状态 隔离 login",
    },
    SearchEntry {
        tab: "browser",
        name: "空闲后自动暂停预览",
        detail: "停止自动刷新，保留标签和登录状态。",
        keywords: "浏览器 安全 控制 空闲 暂停 idle",
    },
    SearchEntry {
        tab: "browser",
        name: "整页打开",
        detail: "从会话打开浏览器时，使用整个工作区。",
        keywords: "浏览器 browser full page 侧边 预览 布局 Aster",
    },
    SearchEntry {
        tab: "browser",
        name: "降低刷新频率",
        detail: "Aster 预览的自动刷新间隔从 375 毫秒调整至 1 秒。",
        keywords: "浏览器 browser refresh 性能 节能 预览 Aster",
    },
    SearchEntry {
        tab: "browser",
        name: "清除浏览数据",
        detail: "关闭临时浏览器并删除本次预览产生的临时配置与数据。",
        keywords: "浏览器 站点数据 清除 浏览数据 临时 配置 clear data site",
    },
    SearchEntry {
        tab: "general",
        name: "打开工作台时",
        detail: "启动后恢复上次会话或进入新会话。",
        keywords: "启动 首页 继续上次会话 恢复 进入新会话 startup restore",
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
        name: "界面缩放",
        detail: "自动适应主窗口，或使用固定缩放比例。",
        keywords: "界面 缩放 自动 自动适应主窗口 zoom scale 85% 100% 115% 125% 150% 175% 200%",
    },
    SearchEntry {
        tab: "conversation",
        name: "会话宽度",
        detail: "标准宽度上限 672；宽版上限 1040。",
        keywords: "对话 会话 宽度 消息 标准 宽版 wide chat 672 1040 宽屏",
    },
    SearchEntry {
        tab: "conversation",
        name: "发送键",
        detail: "输入法候选期间的 Enter 不会误发送。",
        keywords: "发送 发送键 回车 enter 输入法 send conversation 对话 Ctrl+Enter Enter 发送 ⌘",
    },
    SearchEntry {
        tab: "conversation",
        name: "自动展开审批",
        detail: "收到新审批时展开审批面板。此选项不会自动批准。",
        keywords: "对话 审批 review 自动打开 展开 不会自动批准",
    },
    SearchEntry {
        tab: "fleet",
        name: "智能体管理",
        detail: "查看已注册的智能体实例、调度状态与默认模型。",
        keywords: "Agent 智能体 实例 管理 agents 默认模型 智能体与模型",
    },
    SearchEntry {
        tab: "harness",
        name: "Harness 目录",
        detail: "查看底层程序的版本、安装提示与关联智能体。",
        keywords: "Harness 程序 目录 安装提示 agents 智能体与模型",
    },
    SearchEntry {
        tab: "providers",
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
        name: "添加或切换电脑",
        detail: "查看已保存的电脑，连接其他运行 Aster 的电脑。",
        keywords: "电脑 添加电脑 切换 主机 管理主机 host hosts servers connect 连接 地址 状态 ssh 令牌 配对",
    },
    SearchEntry {
        tab: "remote",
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

    fn settings_app_with_rx() -> (Desktop, mpsc::Receiver<crate::background::Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, rx) = mpsc::channel(12);
        app.actions = actions;
        let (_updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "0.2.1".into();
        app.page = Page::Settings;
        app.changes = Some(Saver::detached(Preferences::default()));
        (app, rx)
    }

    fn settings_app() -> Desktop {
        settings_app_with_rx().0
    }

    #[test]
    fn settings_shows_kettu_tabs_and_general_rows() {
        let window = Harness::with(Setup::new().size(1240, 820), settings_app());
        for tab in [
            "通用",
            "外观",
            "布局",
            "通知",
            "浏览器",
            "对话",
            "快捷键",
            "智能体与模型",
            "电脑",
        ] {
            assert!(window.find(Role::Link, tab).is_some(), "missing tab {tab}");
        }
        assert!(window.find(Role::Label, "当前主机").is_none());
        assert!(window.find(Role::Button, "管理主机").is_none());
        assert!(window.find(Role::Label, "设备与授权").is_some());
        let version = format!("Aster Desktop {} · Server 0.2.1", env!("CARGO_PKG_VERSION"));
        assert!(window.find(Role::Label, &version).is_some());
    }

    #[test]
    fn settings_agents_tab_omits_local_agent_entry() {
        let mut app = settings_app();
        app.settings_tab = "agents".into();
        let window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Label, "本机 Agent").is_none());
        assert!(window.find(Role::Button, "添加本机 Agent").is_none());
        assert!(window.find(Role::Button, "管理智能体").is_some());
        assert!(window.find(Role::Button, "打开 Harness").is_some());
        assert!(window.find(Role::Button, "配置模型服务商").is_some());
    }

    #[test]
    fn settings_appearance_theme_and_layout_controls_sidebar_width() {
        let mut app = settings_app();
        app.width = 300.;
        app.fixed_sidebar = true;
        app.collapsed = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Link, "外观");
        window.frame();
        assert_eq!(window.app.settings_tab, "appearance");
        assert!(window.find(Role::Label, "颜色模式").is_some());
        assert!(window.find(Role::Label, "侧栏宽度").is_none());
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

        window.click(Role::Link, "布局");
        window.frame();
        assert_eq!(window.app.settings_tab, "layout");
        assert!(window.find(Role::Label, "侧栏宽度").is_some());
        window.scroll_at((800., 420.), 0., 640.);
        window.settle();
        window.click(Role::Button, "恢复默认侧栏布局");
        window.frame();
        assert!(!window.app.fixed_sidebar);
        assert!(!window.app.collapsed);
        assert!((260.0..=400.0).contains(&window.app.width));
    }

    #[test]
    fn workbench_options_update_and_round_trip_without_affecting_old_configs() {
        let mut window = Harness::with(Setup::new().size(1240, 820), settings_app());
        window.click(Role::Link, "布局");
        window.frame();
        window.click(Role::Switch, "自动跟随当前会话");
        window.frame();
        window.scroll_at((800., 420.), 0., 640.);
        window.settle();
        window.click(Role::Button, "活动栏");
        window.frame();
        window.click(Role::Link, "对话");
        window.frame();
        window.click(Role::Button, "宽版");
        window.frame();
        window.click(Role::Link, "通知");
        window.frame();
        window.click(Role::Switch, "本轮对话完成");
        window.frame();
        window.click(Role::Link, "浏览器");
        window.frame();
        window.click(Role::Switch, "整页打开");
        window.frame();
        window.click(Role::Switch, "降低刷新频率");
        window.frame();
        let prefs = &window.app.changes.as_ref().unwrap().last;
        let saved: Preferences = toml::from_str(&toml::to_string(prefs).unwrap()).unwrap();
        assert!(
            saved.experience.compact_sidebar
                && saved.experience.wide_chat
                && saved.experience.full_browser
        );
        assert!(!saved.experience.completed);
        assert!(!saved.experience.auto_follow_session);
        assert_eq!(saved.experience.refresh_ms(), 1000);
        let legacy: Preferences = toml::from_str("dark=true").unwrap();
        assert!(
            legacy.dark
                && legacy.experience.auto_review
                && legacy.experience.completed
                && legacy.experience.show_activity_time
                && legacy.experience.auto_follow_session
                && legacy.experience.toast_seconds == 6
        );
        assert_eq!(legacy.experience.refresh_ms(), 375);
    }

    #[test]
    fn settings_layout_cards_and_order() {
        let mut app = settings_app();
        app.settings_tab = "layout".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.settle();
        let flat = window.get(Role::Button, "平铺").rect();
        let grouped = window.get(Role::Button, "按电脑").rect();
        assert!(flat.x + flat.w <= grouped.x && flat.y == grouped.y);
        assert!(!window.app.experience().flat_sidebar);
        window.click(Role::Button, "平铺");
        window.frame();
        assert!(window.app.experience().flat_sidebar);
        let from = window.get(Role::Label, "总览").center();
        let to = window.get(Role::Label, "定时任务").center();
        window.drag_at(from, to);
        window.settle();
        window.scroll_at((800., 420.), 0., 240.);
        window.settle();

        let serialized = toml::to_string(&window.app.changes.as_ref().unwrap().last).unwrap();
        let saved: Preferences = toml::from_str(&serialized).unwrap();
        assert_eq!(saved.experience.page_order, [1, 2, 0, 3, 4, 5]);
        assert!(saved.experience.flat_sidebar);
        window.click(Role::Switch, "总览");
        assert!(!window.app.experience().show_overview);
        window.click(Role::Button, "恢复默认");
        assert!(window.app.experience().flat_sidebar && window.app.experience().show_overview);
        assert_eq!(window.app.experience().page_order, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn settings_layout_stacks_cards_in_narrow_windows() {
        let mut app = settings_app();
        app.settings_tab = "layout".into();
        app.dark = true;
        let mut window = Harness::with(Setup::new().size(560, 700).theme(design::theme(true)), app);
        window.settle();
        let first = window.get(Role::Button, "平铺").rect();
        let second = window.get(Role::Button, "按电脑").rect();
        assert!(first.y + first.h <= second.y);
        assert!(second.x + second.w <= 544.);
        window.click(Role::Button, "平铺");
        assert!(window.app.experience().flat_sidebar);
    }

    #[test]
    fn settings_layout_pages_and_restore_defaults_persist() {
        let mut app = settings_app();
        app.settings_tab = "layout".into();
        app.width = 300.;
        app.fixed_sidebar = true;
        app.collapsed = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Label, "侧边栏里的页面").is_some());
        window.click(Role::Switch, "自动跟随当前会话");
        window.frame();
        window.click(Role::Switch, "在会话行显示最近活动时间");
        window.click(Role::Switch, "悬停显示侧边栏");
        window.click(Role::Switch, "关闭最后一个标签页时收起侧边栏");
        window.scroll_at((800., 420.), 0., 350.);
        window.settle();
        for page in ["总览", "产物", "定时任务", "市场", "用量", "远程桌面"] {
            window.click(Role::Switch, page);
            window.frame();
        }
        window.scroll_at((800., 420.), 0., 340.);
        window.settle();
        window.click(Role::Button, "活动栏");
        window.frame();
        let saved = window.app.changes.as_ref().unwrap().last.experience;
        assert!(saved.compact_sidebar);
        assert!(!saved.auto_follow_session);
        assert!(!saved.show_activity_time);
        assert!(!saved.show_overview);
        assert!(!saved.show_documents);
        assert!(!saved.show_automations);
        assert!(!saved.show_extensions);
        assert!(!saved.show_usage);
        assert!(!saved.show_remote && !saved.hover_sidebar && saved.collapse_last_tab);

        window.click(Role::Button, "恢复布局默认");
        window.frame();
        let saved = window.app.changes.as_ref().unwrap().last.experience;
        assert!(!saved.compact_sidebar);
        assert!(saved.auto_follow_session);
        assert!(saved.show_activity_time);
        assert!(saved.show_overview);
        assert!(saved.show_documents);
        assert!(saved.show_automations);
        assert!(saved.show_extensions);
        assert!(saved.show_usage);
        assert!(saved.show_remote && saved.hover_sidebar && !saved.collapse_last_tab);
        assert!(!window.app.fixed_sidebar);
        assert!(!window.app.collapsed);
        assert_eq!(window.app.width, 272.);
    }

    #[test]
    fn settings_conversation_width_and_auto_review() {
        let mut app = settings_app();
        app.settings_tab = "conversation".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Label, "会话宽度").is_some());
        assert!(
            window
                .find(
                    Role::Label,
                    "标准宽度上限 672；宽版上限 1040，适合查看代码和宽表。"
                )
                .is_some()
        );
        window.app.set_chat_width(800.);
        window.frame();
        window.click(Role::Button, "宽版");
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .wide_chat
        );
        assert_eq!(window.app.experience().chat_width, 0);
        window.click(Role::Button, "标准");
        window.frame();
        assert!(
            !window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .wide_chat
        );
        assert!(window.find(Role::Label, "自动展开审批").is_some());
        window.click(Role::Switch, "自动展开审批");
        window.frame();
        assert!(
            !window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .auto_review
        );

        window.click(Role::Link, "通知");
        window.frame();
        assert!(window.find(Role::Label, "自动展开审批").is_none());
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
        window.click(Role::Button, send_modifier_label());
        window.frame();
        assert!(!window.app.changes.as_ref().unwrap().last.send_on_enter);
    }

    #[test]
    fn settings_notifications_labels_test_toast_and_duration() {
        let mut app = settings_app();
        app.settings_tab = "notifications".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Label, "系统通知").is_some());
        assert!(window.find(Role::Button, "发送系统测试通知").is_some());
        assert!(window.all(Role::Label).into_iter().all(|label| {
            label
                .name()
                .is_none_or(|name| !name.contains("不发送系统通知"))
        }));
        assert!(window.find(Role::Switch, "播放提示音").is_some());
        for label in ["需要授权或回答", "错误与中断", "本轮对话完成", "产物评论"]
        {
            assert!(window.find(Role::Label, label).is_some(), "{label}");
            assert!(window.find(Role::Switch, label).is_some(), "{label}");
        }
        assert!(window.find(Role::Label, "自动展开审批").is_none());
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .completed
        );

        window.click(Role::Button, "发送测试提醒");
        window.frame();
        window.frame();
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_some()
        );
        assert!(window.find(Role::Button, "查看收件箱").is_some());
        assert!(window.app.view.notices.is_empty());
        window.advance(std::time::Duration::from_secs(7));
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_none()
        );

        window.click_at(window.only(Role::ComboBox).center());
        window.frame();
        window.click(Role::ListBoxOption, "15 秒");
        window.frame();
        assert_eq!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .toast_seconds,
            15
        );
        window.click(Role::Button, "发送测试提醒");
        window.frame();
        window.frame();
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_some()
        );
        window.advance(std::time::Duration::from_secs(7));
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_some(),
            "15 second toast should still be visible after 7 seconds"
        );
        window.advance(std::time::Duration::from_secs(10));
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_none()
        );

        window
            .app
            .changes
            .as_mut()
            .unwrap()
            .last
            .experience
            .toast_seconds = 0;
        window.frame();
        window.click(Role::Button, "发送测试提醒");
        window.frame();
        window.frame();
        window.advance(std::time::Duration::from_secs(120));
        assert!(
            window
                .find(Role::Status, "这是一条应用内测试提醒")
                .is_some(),
            "manual close toast should remain until dismissed"
        );
    }

    #[test]
    fn settings_system_notification_test_permission_and_sound() {
        use crate::experience::FakeNotify;
        let mut app = settings_app();
        app.settings_tab = "notifications".into();
        app.system_notifications.fake = Some(FakeNotify::default());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.click(Role::Button, "发送系统测试通知");
        window.frame();
        window.frame();
        {
            let fake = window.app.system_notifications.fake.as_ref().unwrap();
            let entry = fake.sent.get("aster-test").expect("test OS banner sent");
            assert_eq!(entry.0, "Aster");
            assert!(entry.2, "test banner shows even while window is focused");
            assert!(entry.3);
        }
        assert!(window.find(Role::Status, "系统测试通知已发送").is_some());

        window.click(Role::Switch, "播放提示音");
        window.frame();
        assert!(window.app.changes.as_ref().unwrap().last.experience.sound);

        window
            .app
            .system_notifications
            .fake
            .as_mut()
            .unwrap()
            .permission = Some(cpui_notify::Permission::Undetermined);
        window.frame();
        window.click(Role::Button, "请求通知权限");
        window.frame();
        assert!(
            window
                .app
                .system_notifications
                .fake
                .as_ref()
                .unwrap()
                .requested
        );

        window
            .app
            .system_notifications
            .fake
            .as_mut()
            .unwrap()
            .permission = Some(cpui_notify::Permission::Denied);
        window.frame();
        assert!(window.all(Role::Label).into_iter().any(|label| {
            label
                .name()
                .is_some_and(|name| name.contains("系统通知已被系统关闭"))
        }));
    }

    #[test]
    fn settings_test_toast_action_opens_inbox() {
        let mut app = settings_app();
        app.settings_tab = "notifications".into();
        app.page = Page::Settings;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(Role::Button, "发送测试提醒");
        window.frame();
        window.frame();
        window.click(Role::Button, "查看收件箱");
        window.frame();
        window.frame();
        assert_eq!(window.app.page, Page::Inbox);
        assert!(!window.app.settings_open);
    }

    #[test]
    fn settings_browser_link_choices_and_login() {
        use crate::experience::LinkTarget;
        let mut app = settings_app();
        app.settings_tab = "browser".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.settle();
        window.click_at(window.only(Role::ComboBox).center());
        window.frame();
        window.click(Role::ListBoxOption, "5 分钟后");
        window.settle();
        assert_eq!(window.app.experience().browser_idle_seconds, 300);
        window.scroll_at((800., 420.), 0., 640.);
        window.settle();
        window.click(Role::RadioButton, "每次询问");
        window.settle();
        assert_eq!(window.app.experience().link_target, LinkTarget::Ask);
        assert!(window.find(Role::Switch, "首次打开站点前先询问").is_none());
        window.click(Role::RadioButton, "会话浏览器");
        window.settle();
        window.click(Role::Switch, "首次打开站点前先询问");
        let saved = toml::to_string(&window.app.changes.as_ref().unwrap().last).unwrap();
        let prefs: Preferences = toml::from_str(&saved).unwrap();
        assert_eq!(prefs.experience.link_target, LinkTarget::Session);
        assert!(!prefs.experience.confirm_links);
        window.click(Role::Button, "打开浏览器");
        window.frame();
        assert_eq!(window.app.page, Page::Browser);
        assert!(!window.app.settings_open);
    }

    #[test]
    fn settings_browser_stacks_link_choices_on_narrow_windows() {
        let mut app = settings_app();
        app.settings_tab = "browser".into();
        let mut window = Harness::with(Setup::new().size(690, 680), app);
        window.settle();
        window.scroll_at((480., 420.), 0., 640.);
        window.settle();
        let title = window.get(Role::Label, "链接打开方式").rect();
        let option = window.get(Role::RadioButton, "每次询问").rect();
        assert!(option.y >= title.y + title.h && option.x + option.w < 690.);
        window.click(Role::RadioButton, "每次询问");
        assert_eq!(
            window.app.experience().link_target,
            crate::experience::LinkTarget::Ask
        );
    }

    #[test]
    fn settings_browser_preview_and_clear_data_confirmation() {
        let (mut app, mut rx) = settings_app_with_rx();
        app.settings_tab = "browser".into();
        app.browser.side = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.all(Role::Label).into_iter().any(|label| {
            label
                .name()
                .is_some_and(|name| name.contains("临时 Chromium"))
        }));
        assert!(window.find(Role::Label, "浏览器安全与控制").is_some());
        window.click(Role::Switch, "整页打开");
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .experience
                .full_browser
        );

        window.scroll_at((800., 420.), 0., 640.);
        window.frame();
        window.click(Role::Button, "清除…");
        window.frame();
        assert!(window.find(Role::Dialog, "清除浏览数据？").is_some());
        window.click(Role::Button, "取消");
        window.frame();
        assert!(window.find(Role::Dialog, "清除浏览数据？").is_none());
        assert!(!window.app.browser.confirm_clear);
        assert!(window.app.browser.side);
        assert_eq!(window.app.page, Page::Settings);
        assert!(rx.try_recv().is_err());

        window.click(Role::Button, "清除…");
        window.frame();
        assert!(window.find(Role::Dialog, "清除浏览数据？").is_some());
        window.click(Role::Button, "确认清除");
        window.frame();
        assert!(window.find(Role::Dialog, "清除浏览数据？").is_none());
        assert!(!window.app.browser.confirm_clear);
        assert!(!window.app.browser.side);
        assert_eq!(window.app.page, Page::Settings);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn settings_clear_browser_data_from_browser_page_returns_to_thread() {
        let (mut app, mut rx) = settings_app_with_rx();
        app.settings_tab = "browser".into();
        app.page = Page::Browser;
        app.settings_open = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.scroll_at((800., 420.), 0., 640.);
        window.frame();
        window.click(Role::Button, "清除…");
        window.frame();
        window.click(Role::Button, "确认清除");
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert!(!window.app.settings_open);
        assert!(window.find(Role::Dialog, "清除浏览数据？").is_none());
        assert!(rx.try_recv().is_err());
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
    fn settings_general_tray_and_close_behavior_persist() {
        use crate::desktop_integration::{CloseBehavior, TRAY_ICON_LABEL};
        let mut app = settings_app();
        app.settings_tab = "general".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(Role::Switch, TRAY_ICON_LABEL).is_some());
        window.click(Role::Switch, TRAY_ICON_LABEL);
        window.frame();
        assert!(!window.app.changes.as_ref().unwrap().last.tray_icon);

        window.click_at(window.only(Role::ComboBox).center());
        window.frame();
        window.click(Role::ListBoxOption, "最小化到任务栏");
        window.frame();
        assert_eq!(
            window.app.changes.as_ref().unwrap().last.close_behavior,
            CloseBehavior::Minimize
        );
    }

    #[test]
    fn settings_global_shortcut_records_clears_and_reports_conflict() {
        use crate::desktop_integration::GLOBAL_RECORDING_KEY;
        let mut app = settings_app();
        app.settings_tab = "shortcuts".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.click(Role::Button, "全局唤起快捷键");
        window.frame();
        assert_eq!(
            window.app.shortcut_recording.as_deref(),
            Some(GLOBAL_RECORDING_KEY)
        );

        // Plain character without non-shift modifier is rejected.
        let plain = Shortcut::new('x');
        window.shortcut(plain);
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .global_shortcut
                .is_empty()
        );
        assert!(!window.app.shortcut_feedback.is_empty());

        let chosen = Shortcut::parse("mod-shift-space").unwrap();
        window.shortcut(chosen);
        window.frame();
        assert_eq!(window.app.shortcut_recording, None);
        assert_eq!(window.app.shortcut_feedback, "已更新全局快捷键");
        assert_eq!(
            window.app.changes.as_ref().unwrap().last.global_shortcut,
            shortcuts::encode(chosen).unwrap()
        );

        window.click(Role::Button, "清除");
        window.frame();
        assert!(
            window
                .app
                .changes
                .as_ref()
                .unwrap()
                .last
                .global_shortcut
                .is_empty()
        );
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
    fn settings_search_entries_jump_to_moved_controls() {
        let mut window = Harness::with(Setup::new().size(1240, 820), settings_app());
        for (query, label, tab) in [
            ("侧栏宽度", "侧栏宽度", "layout"),
            ("自动展开审批", "自动展开审批", "conversation"),
            ("应用内提示停留时间", "应用内提示停留时间", "notifications"),
            ("清除浏览数据", "清除浏览数据", "browser"),
            ("管理主机", "添加或切换电脑", "hosts"),
        ] {
            window.shortcut(Shortcut::command('f'));
            window.type_text(query);
            window.frame();
            assert!(window.find(Role::Label, label).is_some(), "{query}");
            window.click(Role::Label, label);
            window.frame();
            assert_eq!(window.app.settings_tab, tab, "{query}");
            assert!(window.app.settings_query.is_empty());
        }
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
        assert!(window.find(Role::Label, "当前主机").is_none());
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
    fn settings_host_tabs_keep_the_content_origin_and_workspace() {
        let (mut app, _actions) = settings_app_with_rx();
        app.page = Page::Overview;
        app.open_computers();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        let origin = window.get(Role::Label, "电脑").rect();
        for name in ["智能体", "Harness", "模型服务商", "电脑"] {
            window.click(Role::Link, name);
            window.frame();
            let heading = window.get(Role::Label, name).rect();
            assert!(
                (heading.x - origin.x).abs() < 1.,
                "{name} shifted horizontally"
            );
            assert!(
                (heading.y - origin.y).abs() < 1.,
                "{name} shifted vertically"
            );
            assert!(window.app.settings_open);
            assert_eq!(window.app.page, Page::Overview);
        }
    }

    #[test]
    fn settings_picker_keeps_workspace_and_tab_and_dismisses_in_layers() {
        let mut app = settings_modal_app(Page::Overview);
        app.managed_address = Some(app.address.clone());
        app.account.remember(&app.address, &app.current);
        let remote = "http://127.0.0.1:18787";
        app.account
            .remember(remote, &Host::new(remote, String::new()).unwrap());
        app.account.saved.last_mut().unwrap().name = "测试电脑".into();
        app.account.saved.push(crate::preferences::SavedServer {
            address: "https://offline.invalid".into(),
            name: "离线电脑".into(),
            ..Default::default()
        });
        let address = app.address.clone();
        app.open_computers();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(Role::Button, "设置对象");
        window.frame();
        assert!(
            window
                .get(Role::MenuItemCheckBox, "离线电脑")
                .node
                .is_disabled()
        );
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.app.settings_open);
        assert!(window.find(Role::MenuItemCheckBox, "测试电脑").is_none());
        window.click(Role::Button, "设置对象");
        window.frame();
        window.click(Role::MenuItemCheckBox, "测试电脑");
        window.frame();
        assert_eq!(window.app.settings_tab, "hosts");
        assert_eq!(window.app.address, address);
        let target = window.app.settings_scope.other.as_mut().unwrap();
        assert_eq!(target.address, remote);
        // Supply a remote snapshot without starting a network worker.
        target.host = None;
        target.view.version = "0.2.1".into();
        target.view.role = aster_protocol::Role::Viewer;
        let (actions, mut remote_actions) = mpsc::channel(4);
        target.actions = actions;
        assert!(window.find(Role::MenuItemCheckBox, "测试电脑").is_none());
        window.click(Role::Link, "智能体");
        window.frame();
        assert!(matches!(
            remote_actions.try_recv(),
            Ok(crate::background::Action::Refresh)
        ));
        assert_eq!(window.app.settings_tab, "fleet");
        window.click(Role::Button, "设置对象");
        window.frame();
        window.click(Role::MenuItemCheckBox, "本机");
        window.frame();
        assert!(window.app.settings_scope.other.is_none());
        assert_eq!(window.app.settings_tab, "fleet");
        assert_eq!(window.app.address, address);
        assert_eq!(window.app.page, Page::Overview);
        assert!(window.app.settings_open);
    }

    #[test]
    fn settings_modal_narrow_window_bounds_and_remote_tab() {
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
        let dialog = window.get(Role::Dialog, "设置").rect();
        let jump = window
            .all(Role::Link)
            .into_iter()
            .find(|link| link.name() == Some("远程桌面") && link.rect().x >= dialog.x)
            .unwrap();
        window.click_at(jump.center());
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert_eq!(window.app.settings_tab, "remote");
        assert!(window.app.settings_open);
        assert!(window.find(Role::Dialog, "设置").is_some());
        window.click(Role::Button, "切换电脑");
        window.frame();
        assert_eq!(window.app.settings_tab, "hosts");
        assert!(window.app.settings_open);
    }
}
