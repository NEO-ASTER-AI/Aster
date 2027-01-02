use super::*;
use crate::experience::BrowserEngine;

fn block_row(
    ui: &mut Ui<'_>,
    first: &mut bool,
    title: &str,
    description: &str,
    render: impl FnOnce(&mut Ui<'_>),
) {
    row(ui, first, title, description, |_| {});
    ui.column().w_fill().pb(10.).children(render);
}

fn choice_row(
    ui: &mut Ui<'_>,
    first: &mut bool,
    title: &str,
    description: &str,
    render: impl FnOnce(&mut Ui<'_>),
) {
    if ui.available_width() >= 490. {
        row(ui, first, title, description, render);
        return;
    }
    row(ui, first, title, description, |_| {});
    ui.column().w_fill().pb(10.).children(render);
}

pub(in crate::pages) fn browser_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    use crate::experience::LinkTarget;
    let engine = app.browser.engine;
    let subtitle = match engine {
        BrowserEngine::Isolated => "会话浏览器使用本机的临时 Chromium、Chrome 或 Edge 配置。",
        BrowserEngine::External => "会话浏览器连接桌面浏览器，只接管你显式选择的标签页。",
    };
    tab_header(ui, "浏览器", subtitle);
    let mut options = app.experience();
    let mut requested_engine = None;
    let mut open_takeover = false;
    let mut open_signin = false;
    let mut remove_site = None;
    ui.column().w_fill().gap(36.).children(|ui| {
        group(ui, "浏览器引擎", |ui| {
            let mut first = true;
            choice_row(
                ui,
                &mut first,
                "默认浏览器",
                match engine {
                    BrowserEngine::Isolated => {
                        "Aster 独立会话浏览器，Cookie 与登录状态与日常浏览器隔离。"
                    }
                    BrowserEngine::External => {
                        "连接桌面 Chromium 浏览器并接管所选标签，Cookie 与日常浏览器一致。"
                    }
                },
                |ui| {
                    if ui.available_width() < 230. {
                        let _ = crate::navigation::popup_select!(
                            ui,
                            ui.select(
                                &mut options.browser_engine,
                                &[
                                    (BrowserEngine::Isolated, "独立浏览器"),
                                    (BrowserEngine::External, "外部标签"),
                                ],
                            )
                            .w_fill()
                        );
                        if options.browser_engine != engine {
                            requested_engine = Some(options.browser_engine);
                        }
                        return;
                    }
                    let mut selected = engine;
                    let changed = ui
                        .segmented(&mut selected)
                        .aria_label("默认浏览器")
                        .children(|group| {
                            group.item(BrowserEngine::Isolated, "独立浏览器");
                            group.item(BrowserEngine::External, "外部标签");
                        });
                    if changed {
                        requested_engine = Some(selected);
                    }
                },
            );
            if engine == BrowserEngine::External {
                block_row(
                    ui,
                    &mut first,
                    "桌面浏览器连接",
                    "自动检测 Chrome 144+ 的 chrome://inspect 远程调试，或填写已用 --remote-debugging-port 启动的浏览器端口。",
                    |ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text_input(&mut app.browser.debugger)
                                .placeholder("自动检测，或 127.0.0.1:9222")
                                .w_fill()
                                .response();
                            if ui.button("选择标签…").small().outline().clicked() {
                                open_takeover = true;
                            }
                        });
                    },
                );
            }
        });
        group(ui, "浏览器安全与控制", |ui| {
            let mut first = true;
            row(
                ui,
                &mut first,
                "与日常浏览器隔离",
                if engine == BrowserEngine::Isolated {
                    "Aster 只使用独立的临时配置，无法读取其他浏览器的标签、网址或登录状态。"
                } else {
                    "外部标签模式正在使用桌面浏览器；重新开启隔离会断开连接并回到独立临时配置。"
                },
                |ui| {
                    let mut isolated = engine == BrowserEngine::Isolated;
                    if ui
                        .switch(&mut isolated, "")
                        .aria_label("与日常浏览器隔离")
                        .response()
                        .changed()
                    {
                        requested_engine = Some(if isolated {
                            BrowserEngine::Isolated
                        } else {
                            BrowserEngine::External
                        });
                    }
                },
            );
            if engine == BrowserEngine::External {
                row(
                    ui,
                    &mut first,
                    "仅接管你选择的标签",
                    "默认不向会话列出未接管的外部标签；释放标签、关闭预览或断开连接都不会关闭原网页。",
                    |ui| {
                        ui.text("始终开启").text_size(12.).muted();
                    },
                );
            }
            row(
                ui,
                &mut first,
                "整页打开",
                "从会话打开浏览器时，使用整个工作区。",
                |ui| {
                    ui.switch(&mut options.full_browser, "")
                        .aria_label("整页打开")
                        .response();
                },
            );
            row(
                ui,
                &mut first,
                "降低刷新频率",
                "将预览刷新间隔从 375 毫秒延长至 1 秒，减少资源占用。",
                |ui| {
                    ui.switch(&mut options.slow_browser, "")
                        .aria_label("降低刷新频率")
                        .response();
                },
            );
            choice_row(
                ui,
                &mut first,
                "空闲后自动暂停预览",
                "暂停刷新并保留标签，操作网页时恢复。",
                |ui| {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(
                            &mut options.browser_idle_seconds,
                            &[
                                (30, "30 秒后"),
                                (60, "60 秒后"),
                                (300, "5 分钟后"),
                                (0, "从不")
                            ],
                        )
                        .w(210.)
                    );
                },
            );
        });
        group(ui, "登录状态", |ui| {
            let mut first = true;
            let external = engine == BrowserEngine::External;
            row(
                ui,
                &mut first,
                "从其他浏览器带来登录",
                if external {
                    "外部标签模式直接使用日常浏览器的登录状态；切回独立浏览器后可导入 Cookie。"
                } else {
                    "复制你选网站的 Cookie 到独立会话浏览器。密码和 passkey 留在原处，关闭会话浏览器后失效。"
                },
                |ui| {
                    if ui
                        .button("带来登录…")
                        .outline()
                        .disabled(external || app.browser.cookie_busy())
                        .clicked()
                    {
                        open_signin = true;
                    }
                },
            );
            for item in app.browser.brought.clone() {
                row(
                    ui,
                    &mut first,
                    &item.site,
                    &format!("来自 {} · {}", item.browser, item.profile),
                    |ui| {
                        if ui
                            .button("移除")
                            .small()
                            .outline()
                            .aria_label(format!("移除 {} 的登录状态", item.site))
                            .disabled(app.browser.cookie_busy())
                            .clicked()
                        {
                            remove_site = Some(item.site.clone());
                        }
                    },
                );
            }
            if !app.browser.cookie_message.is_empty() {
                let message = app.browser.cookie_message.clone();
                row(ui, &mut first, "登录导入状态", &message, |ui| {
                    if ui.button("查看会话浏览器").small().ghost().clicked() {
                        app.browser.side = false;
                        app.open(Page::Browser);
                    }
                });
            }
            row(
                ui,
                &mut first,
                "在会话浏览器中登录",
                "打开网站后手动登录。使用独立临时配置时，关闭浏览器或清除数据后登录状态会丢失。",
                |ui| {
                    if ui.button("打开浏览器").outline().clicked() {
                        app.browser.side = false;
                        app.open(Page::Browser);
                    }
                },
            );
        });
        group(ui, "智能体给出的链接", |ui| {
            let mut first = true;
            let detail = if cfg!(target_os = "macos") {
                "按住 ⌘ 点击切换打开方式。本地地址始终用会话浏览器。"
            } else {
                "按住 Ctrl 点击切换打开方式。本地地址始终用会话浏览器。"
            };
            choice_row(ui, &mut first, "链接打开方式", detail, |ui| {
                if ui.available_width() < 270. {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(
                            &mut options.link_target,
                            &[
                                (LinkTarget::System, "系统浏览器"),
                                (LinkTarget::Session, "会话浏览器"),
                                (LinkTarget::Ask, "每次询问")
                            ],
                        )
                        .w_fill()
                    );
                    return;
                }
                ui.segmented(&mut options.link_target)
                    .aria_label("链接打开方式")
                    .children(|group| {
                        group.item(LinkTarget::System, "系统浏览器");
                        group.item(LinkTarget::Session, "会话浏览器");
                        group.item(LinkTarget::Ask, "每次询问");
                    });
            });
            if options.link_target != LinkTarget::Ask {
                row(
                    ui,
                    &mut first,
                    "首次打开站点前先询问",
                    "显示完整地址，并让你选择在哪里打开。",
                    |ui| {
                        ui.switch(&mut options.confirm_links, "")
                            .aria_label("首次打开站点前先询问")
                            .response();
                    },
                );
            }
        });
        group(ui, "站点数据", |ui| {
            row(
                ui,
                &mut true,
                "清除浏览数据",
                if engine == BrowserEngine::Isolated {
                    "关闭会话浏览器并清除本次临时登录状态、Cookie、导入的登录和缓存。其他浏览器不受影响。"
                } else {
                    "断开外部调试连接并释放已接管的标签；不会关闭原网页或清除日常浏览器的数据。"
                },
                |ui| {
                    if ui.button("清除…").outline().clicked() {
                        app.browser.confirm_clear = true;
                    }
                },
            );
        });
    });
    if let Some(next) = requested_engine {
        app.set_browser_engine(next);
        options.browser_engine = next;
    }
    if open_takeover {
        app.browser.request_takeover(ui);
    }
    if open_signin {
        app.browser.request_signin(ui);
    }
    if let Some(site) = remove_site {
        app.browser.remove_brought(ui, &site);
    }
    if let Some(saver) = &mut app.changes
        && options != saver.last.experience
    {
        saver.update(Preferences {
            experience: options,
            ..saver.last.clone()
        });
    }
    let key = ("clear-browser-data", app.pane);
    if app.browser.confirm_clear {
        ui.open_dialog(key);
        let description = if engine == BrowserEngine::Isolated {
            "将关闭临时浏览器并删除本次浏览产生的临时配置与数据（包括已带来的登录）。"
        } else {
            "将断开桌面浏览器连接并释放已接管的标签。原网页和日常浏览器的 Cookie 不会被关闭或清除。"
        };
        let confirmed = ui
            .alert_dialog(key, "清除浏览数据？")
            .description(description)
            .cancel("取消")
            .confirm("确认清除")
            .danger()
            .confirmed();
        if confirmed {
            app.browser.confirm_clear = false;
            app.clear_browser_data();
        } else if ui.dialog_dismissed(key) {
            app.browser.confirm_clear = false;
        }
    }
}
