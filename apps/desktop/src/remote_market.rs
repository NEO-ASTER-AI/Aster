//! Configurable public remote skill catalog: page, status and cached packages.
use super::*;
use crate::design::{page, panel};
use aster_protocol::{ExtensionAction as Op, Package, PackageSource, RemoteCatalogInfo};

#[derive(Default)]
pub(crate) struct RemoteMarketState {
    pub(crate) info: Option<RemoteCatalogInfo>,
    pub(crate) packages: Vec<Package>,
    pub(crate) draft_url: String,
    pub(crate) requested: bool,
    pub(crate) busy: bool,
    pub(crate) message: String,
}

fn source_label(source: PackageSource) -> &'static str {
    match source {
        PackageSource::BuiltIn => "内置",
        PackageSource::Server => "Server 目录",
        PackageSource::Installed => "本机导入",
        PackageSource::Remote => "公共市场目录",
    }
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

fn format_utc(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let seconds = epoch.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

impl Desktop {
    pub(crate) fn remote_market_page(&mut self, ui: &mut Ui<'_>) {
        let mut calls: Vec<Call> = Vec::new();
        let mut back = false;
        if !self.remote_market.requested {
            self.remote_market.requested = true;
            calls.push(Call::Extension {
                action: Op::RemoteCatalogStatus,
            });
            calls.push(Call::Extension {
                action: Op::Catalog,
            });
        }
        let admin = self.view.role == Role::Admin;
        let state = &mut self.remote_market;
        page(ui, |ui| {
            let t = ui.theme();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui.button("← 返回").ghost().small().clicked() {
                    back = true;
                }
                ui.text("公共市场").font_semibold().text_size(18);
                ui.spacer();
                if state.busy {
                    ui.text("正在同步…").muted().text_sm();
                }
            });
            ui.text("公共目录仅用于获取公开技能清单；开启后只从配置的目录地址拉取公开技能，不会发送你和项目的任何信息。")
                .muted()
                .text_sm()
                .w_fill()
                .line_height(18);

            let enabled = state.info.as_ref().is_some_and(|info| info.enabled);
            if !enabled {
                panel(ui, |ui| {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.icon(I::ShieldCheck)
                            .size(17)
                            .text_color(t.muted_foreground);
                        ui.text("本地模式下，公共目录是关着的").font_semibold();
                    });
                    ui.text(
                        "开启后仅从配置的目录地址拉取公开技能清单，不会发送你和项目的任何信息。",
                    )
                    .muted()
                    .text_sm()
                    .w_fill()
                    .line_height(18);
                    label(ui, "目录地址");
                    ui.text_input(&mut state.draft_url)
                        .w_fill()
                        .aria_label("公共市场目录地址")
                        .placeholder("https://example.com/catalog.json");
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.spacer();
                        if !admin {
                            ui.text("仅管理员可修改公共市场目录").muted().text_sm();
                        } else if ui
                            .button("开启并同步")
                            .primary()
                            .disabled(state.busy)
                            .clicked()
                        {
                            let url = state.draft_url.trim().to_owned();
                            if !(url.starts_with("http://") || url.starts_with("https://")) {
                                state.message =
                                    "请输入以 http:// 或 https:// 开头的目录地址".into();
                            } else {
                                state.busy = true;
                                state.message.clear();
                                calls.push(Call::Extension {
                                    action: Op::SetRemoteCatalog {
                                        url: Some(url),
                                        enabled: true,
                                    },
                                });
                                calls.push(Call::Extension {
                                    action: Op::Catalog,
                                });
                            }
                        }
                    });
                });
            } else if let Some(info) = state.info.clone() {
                panel(ui, |ui| {
                    label(ui, "当前目录");
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(info.url.clone().unwrap_or_default())
                            .mono()
                            .text_sm()
                            .w_fill()
                            .truncate();
                        if admin
                            && ui
                                .button("立即同步")
                                .outline()
                                .small()
                                .disabled(state.busy)
                                .clicked()
                        {
                            state.busy = true;
                            calls.push(Call::Extension {
                                action: Op::SyncRemoteCatalog,
                            });
                            calls.push(Call::Extension {
                                action: Op::Catalog,
                            });
                        }
                        if admin
                            && ui
                                .button("关闭目录")
                                .ghost()
                                .small()
                                .disabled(state.busy)
                                .clicked()
                        {
                            state.busy = true;
                            calls.push(Call::Extension {
                                action: Op::SetRemoteCatalog {
                                    url: info.url.clone(),
                                    enabled: false,
                                },
                            });
                        }
                    });
                    if let Some(last) = info.last_sync {
                        ui.text(format!(
                            "上次同步：{}（UTC）· 已缓存 {} 个远端技能",
                            format_utc(last),
                            info.count
                        ))
                        .muted()
                        .text_sm()
                        .w_fill();
                    } else if info.count > 0 {
                        ui.text(format!("已缓存 {} 个远端技能", info.count))
                            .muted()
                            .text_sm()
                            .w_fill();
                    }
                });
                if let Some(error) = &info.error {
                    ui.column()
                        .w_fill()
                        .p(12)
                        .rounded(10)
                        .gap(6)
                        .bg(t.warning.alpha(0.12))
                        .border(1, t.warning.alpha(0.35))
                        .children(|ui| {
                            ui.row().gap(8).items_center().children(|ui| {
                                ui.icon(I::Alert).size(16).text_color(t.warning);
                                ui.text("连不上市场").font_semibold().text_color(t.warning);
                                ui.spacer();
                                if admin
                                    && ui
                                        .button("重试")
                                        .small()
                                        .outline()
                                        .disabled(state.busy)
                                        .clicked()
                                {
                                    state.busy = true;
                                    calls.push(Call::Extension {
                                        action: Op::SyncRemoteCatalog,
                                    });
                                    calls.push(Call::Extension {
                                        action: Op::Catalog,
                                    });
                                }
                            });
                            ui.text("装好的东西照常能用。").text_sm().w_fill();
                            ui.text(error.clone())
                                .muted()
                                .text_sm()
                                .w_fill()
                                .line_clamp(3);
                        });
                }
            }
            if !state.message.is_empty() {
                let failed = state.info.as_ref().is_some_and(|info| info.error.is_some());
                ui.text(state.message.clone())
                    .text_color(if failed { t.danger } else { t.muted_foreground })
                    .text_sm()
                    .w_fill();
            }

            label(ui, "技能清单");
            if state.packages.is_empty() {
                ui.text("暂无技能；开启目录并同步后会显示公开技能。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            let mut packages = state.packages.clone();
            packages.sort_by_key(|p| {
                if p.source == PackageSource::Remote {
                    0
                } else {
                    1
                }
            });
            for pkg in &packages {
                ui.key(&pkg.skill.name, |ui| {
                    panel(ui, |ui| {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text(&pkg.skill.name).font_semibold();
                            badge(ui, &format!("v{}", pkg.skill.version), t.accent);
                            badge(ui, source_label(pkg.source), t.muted_foreground);
                            if !pkg.category.is_empty() {
                                badge(ui, &pkg.category, t.muted_foreground);
                            }
                            ui.spacer();
                            if let Some(installed) = pkg.installed {
                                ui.text(format!("已安装 v{installed}")).muted().text_sm();
                                if admin && ui.button("卸载").small().outline().clicked() {
                                    state.busy = true;
                                    calls.push(Call::Extension {
                                        action: Op::Uninstall {
                                            name: pkg.skill.name.clone(),
                                        },
                                    });
                                    calls.push(Call::Extension {
                                        action: Op::Catalog,
                                    });
                                }
                            } else if admin && ui.button("安装").small().primary().clicked() {
                                state.busy = true;
                                calls.push(Call::Extension {
                                    action: Op::Install {
                                        name: pkg.skill.name.clone(),
                                        digest: pkg.digest.clone(),
                                    },
                                });
                                calls.push(Call::Extension {
                                    action: Op::Catalog,
                                });
                            }
                        });
                        if !pkg.skill.description.is_empty() {
                            ui.text(&pkg.skill.description)
                                .muted()
                                .text_sm()
                                .w_fill()
                                .line_height(18);
                        }
                        ui.text(format!("来源：{}", source_label(pkg.source)))
                            .muted()
                            .text_sm();
                    });
                });
            }
        });
        for call in calls {
            self.run(call);
        }
        if back {
            self.open(Page::Overview);
        }
    }

    pub(crate) fn remote_market_receive(&mut self, reply: &Reply) {
        match reply {
            Reply::RemoteCatalogState(info) => {
                self.remote_market.info = Some(info.clone());
                if let Some(url) = &info.url {
                    self.remote_market.draft_url = url.clone();
                }
                self.remote_market.busy = false;
                self.remote_market.message = match &info.error {
                    Some(error) => format!("同步失败：{error}"),
                    None => String::new(),
                };
            }
            Reply::Catalog(packages) => {
                self.remote_market.packages = packages.clone();
                self.remote_market.busy = false;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Skill;

    #[test]
    fn format_utc_matches_known_epochs() {
        assert_eq!(format_utc(0), "1970-01-01 00:00");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14 22:13");
    }

    #[test]
    fn receive_updates_catalog_state_and_packages() {
        let mut app = Desktop::new(
            aster_host::Host::new("http://127.0.0.1:8787", String::new()).unwrap(),
            "http://127.0.0.1:8787".into(),
        );
        app.host = None;
        app.view.role = Role::Admin;
        app.remote_market.busy = true;
        app.remote_market_receive(&Reply::RemoteCatalogState(RemoteCatalogInfo {
            url: Some("https://example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(1_700_000_000),
            error: Some("connection refused".into()),
            count: 2,
        }));
        assert!(!app.remote_market.busy);
        assert_eq!(
            app.remote_market.draft_url,
            "https://example.test/catalog.json"
        );
        assert!(app.remote_market.message.contains("connection refused"));
        let info = app.remote_market.info.as_ref().unwrap();
        assert!(info.enabled);
        assert_eq!(info.count, 2);

        app.remote_market_receive(&Reply::Catalog(vec![Package {
            skill: Skill {
                name: "remote-review".into(),
                version: 1,
                description: "review".into(),
                instructions: "check".into(),
            },
            installed: None,
            digest: "abc".into(),
            source: PackageSource::Remote,
            category: "公共市场".into(),
            installed_matches_catalog: true,
        }]));
        assert_eq!(app.remote_market.packages.len(), 1);
        assert_eq!(app.remote_market.packages[0].skill.name, "remote-review");

        app.remote_market_receive(&Reply::RemoteCatalogState(RemoteCatalogInfo {
            url: Some("https://example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(1_700_000_000),
            error: None,
            count: 1,
        }));
        assert!(app.remote_market.message.is_empty());
    }

    fn market_app(role: Role) -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(
            aster_host::Host::new(url, String::new()).unwrap(),
            url.into(),
        );
        app.host = None;
        app.view.role = role;
        app.page = Page::Market;
        let (tx, rx) = mpsc::channel(8);
        app.actions = tx;
        (app, rx)
    }

    #[test]
    fn market_page_renders_privacy_card_when_disabled() {
        use cpui_test::{Harness, Setup};
        let (app, mut actions) = market_app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1100, 800), app);
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "本地模式下，公共目录是关着的")
                .is_some()
        );
        assert!(window.find(cpui_test::Role::Button, "开启并同步").is_some());
        let mut requests = Vec::new();
        while let Ok(Action::Run(call)) = actions.try_recv() {
            requests.push(call);
        }
        assert!(requests.iter().any(|call| matches!(
            call,
            Call::Extension {
                action: Op::RemoteCatalogStatus
            }
        )));
        assert!(requests.iter().any(|call| matches!(
            call,
            Call::Extension {
                action: Op::Catalog
            }
        )));
    }

    #[test]
    fn market_page_shows_offline_warning_and_keeps_cached_packages() {
        use cpui_test::{Harness, Setup};
        let (mut app, _actions) = market_app(Role::Admin);
        app.remote_market.requested = true;
        app.remote_market.info = Some(RemoteCatalogInfo {
            url: Some("https://example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(1_700_000_000),
            error: Some("catalog request failed (503)".into()),
            count: 1,
        });
        app.remote_market.packages = vec![Package {
            skill: Skill {
                name: "remote-review".into(),
                version: 3,
                description: "review".into(),
                instructions: "check".into(),
            },
            installed: None,
            digest: "abc".into(),
            source: PackageSource::Remote,
            category: "公共市场".into(),
            installed_matches_catalog: true,
        }];
        let mut window = Harness::with(Setup::new().size(1100, 900), app);
        window.frame();
        assert!(window.find(cpui_test::Role::Label, "连不上市场").is_some());
        assert!(
            window
                .find(cpui_test::Role::Label, "装好的东西照常能用。")
                .is_some()
        );
        assert!(window.find(cpui_test::Role::Button, "重试").is_some());
        assert!(window.find(cpui_test::Role::Button, "安装").is_some());
        assert!(
            window
                .find(cpui_test::Role::Label, "remote-review")
                .is_some()
        );
    }
}
