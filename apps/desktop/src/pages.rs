use super::*;
use crate::design::{empty, heading, page, panel};

impl Desktop {
    pub fn agents(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        page(ui, |ui| {
            heading(ui, "Agent 目录", "此服务器已注册的命令行程序与 ACP 驱动。");
            ui.grid(270).gap(14).children(|ui| {
                for (index, a) in self.view.agent_details.iter().enumerate() {
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(10).children(|ui| {
                            ui.row().p(9).rounded(10).bg(t.secondary).children(|ui| {
                                ui.icon(I::Cpu).size(21).text_color(t.secondary_foreground);
                            });
                            ui.text(&a.name)
                                .font_semibold()
                                .text_size(17)
                                .w_fill()
                                .truncate();
                            badge(ui, &a.protocol.to_uppercase(), t.accent);
                        });
                        ui.text(if a.discovered {
                            "自动发现"
                        } else {
                            "服务端配置"
                        })
                        .muted()
                        .text_sm();
                        if !a.model.is_empty() {
                            ui.text(&a.model).selectable();
                        }
                        if !a.provider.is_empty() {
                            ui.text(&a.provider).muted();
                        }
                        if self.view.role.can_run()
                            && ui
                                .button("使用此 Agent")
                                .icon(I::Plus)
                                .outline()
                                .w_fill()
                                .clicked()
                        {
                            self.agent = index;
                            ui.open_dialog(("new", self.focused));
                        }
                    });
                }
            });
            if self.view.agent_details.is_empty() {
                ui.text("连接后会从服务器读取 Agent 信息。").muted();
            }
        });
    }
    pub fn search(&mut self, ui: &mut Ui<'_>) {
        let mut selected = None;
        ui.column().fill().p(22).gap(14).children(|ui| {
            ui.row().w_fill().gap(8).children(|ui| {
                let submit = ui
                    .text_input(&mut self.query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .autofocus()
                    .placeholder("搜索会话标题、消息和回复")
                    .submitted();
                if (ui.button("搜索").primary().clicked() || submit)
                    && !self.query.trim().is_empty()
                {
                    self.run(Call::Search {
                        query: self.query.clone(),
                        archived: true,
                        session: None,
                    });
                }
            });
            if self.hits.is_empty() {
                empty(
                    ui,
                    I::Search,
                    "暂无匹配结果",
                    "可使用多个关键词，搜索范围包含已归档的会话。",
                );
            }
            ui.list(self.hits.len())
                .estimated_row_height(112)
                .fill()
                .show(|ui, i| {
                    let hit = &self.hits[i];
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(&hit.session.title)
                                .font_semibold()
                                .truncate()
                                .w_fill();
                            if icon(ui, "打开搜索结果", I::ArrowUpRight) {
                                selected = Some(hit.session.id.clone());
                            }
                        });
                        ui.text(&hit.snippet)
                            .w_fill()
                            .line_clamp(3)
                            .muted()
                            .selectable();
                    });
                });
        });
        if let Some(id) = selected {
            self.select(id);
        }
    }
    pub fn archive(&mut self, ui: &mut Ui<'_>) {
        let mut action = None;
        let mut selected = None;
        page(ui, |ui| {
            heading(ui, "已归档", "归档的会话可随时恢复，也可移入回收站。");
            if !self.view.sessions.iter().any(|s| s.archived) {
                ui.text("暂无归档会话").muted();
            }
            for s in self.view.sessions.iter().filter(|s| s.archived) {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(&s.title).w_fill().truncate().font_medium();
                        if icon(ui, "查看归档", I::Eye) {
                            selected = Some(s.id.clone());
                        }
                        if self.view.role.can_run() {
                            if icon(ui, "恢复归档", I::RotateCcw) {
                                action = Some(Call::Archive {
                                    session: s.id.clone(),
                                    archived: false,
                                });
                            }
                            if icon(ui, "移入回收站", I::Trash) {
                                action = Some(Call::Delete {
                                    session: s.id.clone(),
                                });
                            }
                        }
                    })
                });
            }
            ui.text("回收站").font_semibold().text_size(18);
            if self.archive.is_empty() {
                ui.text("回收站为空").muted();
            }
            for s in &self.archive {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(&s.title).truncate().w_fill();
                    if self.view.role.can_run()
                        && ui.button("还原").small().icon(I::Rollback).clicked()
                    {
                        action = Some(Call::Restore {
                            session: s.id.clone(),
                        });
                    }
                });
            }
        });
        if let Some(action) = action {
            self.run(action);
        }
        if let Some(id) = selected {
            self.select(id);
        }
    }
    pub fn settings(&mut self, ui: &mut Ui<'_>) {
        page(ui, |ui| {
            heading(ui, "偏好设置", "外观和布局仅在此设备保存。");
            panel(ui, |ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.icon(I::Palette).size(17);
                    ui.text("配色方案").w_fill();
                    if ui
                        .button(if self.dark {
                            "切换浅色"
                        } else {
                            "切换深色"
                        })
                        .icon(if self.dark { I::Sun } else { I::Moon })
                        .outline()
                        .clicked()
                    {
                        self.toggle_theme(ui);
                    }
                });
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.icon(I::Sidebar).size(17);
                    ui.text("侧栏宽度").w_fill();
                    ui.slider(&mut self.width, 224.0..=400.0).w(160);
                });
            });
            panel(ui, |ui| {
                label(ui, "快捷键");
                for (action, key) in [
                    ("命令面板", "K"),
                    ("新建会话", "N"),
                    ("消息搜索", "F"),
                    ("收起或展开侧栏", "B"),
                    ("发送消息", "Enter"),
                    ("偏好设置", ","),
                ] {
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text(action).w_fill();
                        ui.text(format!(
                            "{} + {key}",
                            if cfg!(target_os = "macos") {
                                "⌘"
                            } else {
                                "Ctrl"
                            }
                        ))
                        .mono()
                        .muted();
                    });
                }
            });
            panel(ui, |ui| {
                ui.text(format!(
                    "Aster Desktop  {}    /    Server  {}",
                    env!("CARGO_PKG_VERSION"),
                    self.view.version
                ))
                .text_sm()
                .muted();
                ui.row().gap(8).children(|ui| {
                    if ui.button("管理服务器").icon(I::Server).outline().clicked() {
                        self.open(Page::Hosts);
                    }
                    if ui
                        .button("配对设备")
                        .icon(I::Smartphone)
                        .outline()
                        .clicked()
                    {
                        self.open(Page::Devices);
                    }
                });
            });
        });
    }
}
