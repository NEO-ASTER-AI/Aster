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
        let query = self.settings_query.trim().to_lowercase();
        let matches =
            |description: &str| query.is_empty() || description.to_lowercase().contains(&query);
        let show_color = matches("配色方案 外观 主题 切换深色 切换浅色");
        let show_width = matches("侧栏宽度 外观 布局 自动");
        let show_zoom = matches("界面缩放 外观 布局 自动适应主窗口");
        let shortcuts = [
            ("命令面板", "K", "打开命令面板"),
            ("新建会话", "N", "使用当前项目新建会话"),
            ("新建无项目会话", "Shift+N", "新建无项目会话"),
            ("打开项目目录", "O", "登记并打开项目目录"),
            ("上一个未归档会话", "Shift+[", "在当前项目筛选内切换会话"),
            ("下一个未归档会话", "Shift+]", "在当前项目筛选内切换会话"),
            ("设置搜索", "F", "在偏好设置页搜索设置"),
            ("消息搜索", "F", "打开全局消息搜索"),
            ("收起或展开侧栏", "B", "切换侧栏"),
            ("发送消息", "Enter", "发送当前会话消息"),
            ("偏好设置", ",", "打开偏好设置"),
        ];
        let shortcut_group = matches("快捷键");
        let show_stash = shortcut_group || matches("暂存当前输入 草稿 Alt Shift S");
        let show_shortcuts = show_stash
            || shortcuts.iter().any(|(action, key, description)| {
                matches(&format!("{action} {key} {description}"))
            });
        let version = format!(
            "Aster Desktop  {}    /    Server  {}",
            env!("CARGO_PKG_VERSION"),
            self.view.version
        );
        let show_version = matches(&format!("版本 主机 {version}"));
        let show_hosts = matches("管理主机 主机 连接设置");
        let show_devices = matches("配对设备 设备与授权");
        let no_results = !query.is_empty()
            && !show_color
            && !show_width
            && !show_zoom
            && !show_shortcuts
            && !show_version
            && !show_hosts
            && !show_devices;
        page(ui, |ui| {
            heading(ui, "偏好设置", "外观和布局仅在此设备保存。");
            let input = ui
                .text_input(&mut self.settings_query)
                .icon(I::Search)
                .clearable()
                .w_fill()
                .placeholder("搜索设置")
                .response();
            if mem::take(&mut self.settings_search_focus) {
                ui.focus(&input);
            }
            if show_color || show_width || show_zoom {
                panel(ui, |ui| {
                    if show_color {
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
                    }
                    if show_width {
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
                    }
                    if show_zoom {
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
                    }
                });
            }
            if show_shortcuts {
                panel(ui, |ui| {
                    label(ui, "快捷键");
                    for (action, key, description) in shortcuts {
                        if !shortcut_group && !matches(&format!("{action} {key} {description}")) {
                            continue;
                        }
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
                    if show_stash {
                        ui.row().w_fill().gap(6).children(|ui| {
                            ui.text("暂存当前输入").w_fill();
                            ui.text("Alt+Shift+S").mono().muted();
                        });
                    }
                });
            }
            if show_version || show_hosts || show_devices {
                panel(ui, |ui| {
                    if show_version {
                        ui.text(&version).text_sm().muted();
                    }
                    if show_hosts || show_devices {
                        ui.row().gap(8).children(|ui| {
                            if show_hosts
                                && ui.button("管理主机").icon(I::Server).outline().clicked()
                            {
                                self.open(Page::Hosts);
                            }
                            if show_devices
                                && ui
                                    .button("配对设备")
                                    .icon(I::Smartphone)
                                    .outline()
                                    .clicked()
                            {
                                self.open(Page::Devices);
                            }
                        });
                    }
                });
            }
            if no_results {
                empty(
                    ui,
                    I::Search,
                    "暂无匹配设置",
                    "请尝试其他动作或说明，也可以清除搜索。",
                );
                if ui.button("清除搜索").outline().clicked() {
                    self.settings_query.clear();
                }
            }
        });
    }
}
