use super::*;
use crate::design::{empty, heading, page, panel};

impl Desktop {
    pub fn search_messages(&mut self) {
        let query = self.query.trim();
        if !query.is_empty() {
            self.run(Call::Search {
                query: query.to_owned(),
                archived: true,
                session: None,
                project: (!self.project.is_empty()).then(|| self.project.clone()),
            });
        }
    }

    pub fn search(&mut self, ui: &mut Ui<'_>) {
        let mut selected = None;
        ui.column().fill().p(22).gap(14).children(|ui| {
            if !self.view.projects.is_empty()
                && (self.collapsed || self.pane != 0 || ui.window_size().0 < 875.)
            {
                self.project_picker(ui);
            }
            ui.row().w_fill().gap(8).children(|ui| {
                let entry = ui
                    .text_input(&mut self.query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .autofocus()
                    .placeholder("搜索会话标题、消息和回复")
                    .response();
                if entry.changed() {
                    self.hits = None;
                }
                if ui.button("搜索").primary().clicked() || entry.submitted() {
                    self.search_messages();
                }
            });
            let hits = self.hits.as_deref().unwrap_or_default();
            if hits.is_empty() {
                empty(
                    ui,
                    I::Search,
                    if self.hits.is_some() {
                        "暂无匹配结果"
                    } else {
                        "搜索会话和消息"
                    },
                    "可使用多个关键词，搜索范围包含已归档的会话。",
                );
            }
            ui.list(hits.len())
                .estimated_row_height(126)
                .fill()
                .show(|ui, i| {
                    let hit = &hits[i];
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(&hit.session.title)
                                .font_semibold()
                                .truncate()
                                .w_fill();
                            if icon(ui, "打开搜索结果", I::ArrowUpRight) {
                                selected = Some((hit.session.id.clone(), hit.task.clone()));
                            }
                        });
                        let source = match hit.source.as_str() {
                            "prompt" => "提问",
                            "output" => "回复",
                            "steering" => "补充指令",
                            _ => "会话标题",
                        };
                        let project = hit
                            .session
                            .project
                            .as_deref()
                            .map(|id| self.view.project(id).map_or(id, |p| p.title.as_str()));
                        label(
                            ui,
                            &project.map_or_else(
                                || source.to_owned(),
                                |title| format!("{title} · {source}"),
                            ),
                        );
                        ui.text(&hit.snippet)
                            .w_fill()
                            .line_clamp(3)
                            .muted()
                            .selectable();
                    });
                });
        });
        if let Some((id, task)) = selected {
            self.select(id.clone());
            self.reveal_turn = task.map(|task| (id, task));
        }
    }
    pub fn archive(&mut self, ui: &mut Ui<'_>) {
        let mut action = None;
        let mut selected = None;
        page(ui, |ui| {
            if !self.view.projects.is_empty()
                && (self.collapsed || self.pane != 0 || ui.window_size().0 < 875.)
            {
                self.project_picker(ui);
            }
            heading(ui, "已归档", "归档的会话可随时恢复，也可移入回收站。");
            let archived = self
                .view
                .sessions
                .iter()
                .filter(|s| s.archived && projects::includes(&self.project, s));
            if archived.clone().next().is_none() {
                ui.text("暂无归档会话").muted();
            }
            for s in archived {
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
            let trash = self
                .archive
                .iter()
                .filter(|s| projects::includes(&self.project, s));
            if trash.clone().next().is_none() {
                ui.text("回收站为空").muted();
            }
            for s in trash {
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
                    if ui.slider(&mut self.width, 224.0..=400.0).w(130).changed() {
                        self.fixed_sidebar = true;
                    }
                    if ui
                        .button("自动")
                        .small()
                        .outline()
                        .disabled(!self.fixed_sidebar)
                        .clicked()
                    {
                        self.fixed_sidebar = false;
                    }
                });
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.icon(I::Monitor).size(17);
                    ui.text("界面缩放").w_fill();
                    ui.select(
                        &mut self.zoom,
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
                    .w(172);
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
                    if ui.button("管理主机").icon(I::Server).outline().clicked() {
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
