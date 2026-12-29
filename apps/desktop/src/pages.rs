use super::*;
use crate::design::{empty, heading, page, panel, state};

impl Desktop {
    pub fn overview(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let active: Vec<_> = self
            .view
            .cards
            .iter()
            .filter(|c| !c.session.archived)
            .collect();
        let running = active.iter().filter(|c| c.state == "running").count();
        let queued: i64 = active.iter().map(|c| c.queued).sum();
        let pending: i64 = active.iter().map(|c| c.pending).sum();
        let mut selected = None;
        page(ui, |ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text("工作概览").text_size(25).font_bold();
                    ui.text(format!(
                        "{} 个 Agent  ·  {} 个活跃会话",
                        self.view.agents.len(),
                        active.len()
                    ))
                    .muted();
                });
                if self.view.role.can_run()
                    && ui.button("新建会话").primary().icon(I::Plus).clicked()
                {
                    ui.open_dialog(("new", self.focused));
                }
            });
            ui.grid_cols(3).gap(12).children(|ui| {
                for (title, count, symbol, tone) in [
                    ("执行中", running as i64, I::Play, t.success),
                    ("排队中", queued, I::Clock, t.accent),
                    ("待审批", pending, I::Shield, t.warning),
                ] {
                    panel(ui, |ui| {
                        ui.row().gap(7).children(|ui| {
                            ui.icon(symbol).size(17).text_color(tone);
                            label(ui, title);
                        });
                        ui.text(count).font_bold().text_size(27);
                    });
                }
            });
            ui.text("会话看板").font_semibold().text_size(18);
            if active.is_empty() {
                ui.text("新会话将在这里显示。").muted();
            }
            ui.grid(278).gap(14).children(|ui| {
                for card in &active {
                    ui.key(&card.session.id, |ui| {
                        panel(ui, |ui| {
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.icon(if card.parent.is_some() {
                                    I::GitFork
                                } else {
                                    I::MessageSquare
                                })
                                .size(17)
                                .text_color(t.accent);
                                ui.text(&card.session.title)
                                    .font_semibold()
                                    .truncate()
                                    .w_fill();
                                if card.pending > 0 {
                                    badge(ui, "待审批", t.warning);
                                } else {
                                    state(ui, &card.state);
                                }
                            });
                            ui.text(if card.preview.is_empty() {
                                "尚未发送任务"
                            } else {
                                &card.preview
                            })
                            .text_sm()
                            .line_clamp(2)
                            .muted()
                            .w_fill();
                            ui.row().w_fill().gap(6).children(|ui| {
                                ui.text(format!("{}  ·  {} 轮", card.session.agent, card.turns))
                                    .text_size(12)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                                if ui
                                    .button("打开")
                                    .small()
                                    .ghost()
                                    .icon_end(I::ArrowUpRight)
                                    .clicked()
                                {
                                    selected = Some(card.session.id.clone());
                                }
                            });
                        })
                    });
                }
            });
        });
        if let Some(id) = selected {
            self.select(id);
        }
    }
    pub fn inbox(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let mut selected = None;
        ui.column().fill().p(22).gap(16).children(|ui| {
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text("最近通知").font_bold().text_size(22).w_fill();
                if let Some(first) = self.view.notices.first()
                    && ui.button("全部标为已读").small().icon(I::Check).clicked()
                {
                    self.run(Call::MarkRead { through: first.seq });
                }
            });
            if self.view.notices.is_empty() {
                empty(
                    ui,
                    I::Bell,
                    "还没有通知",
                    "任务完成、失败和审批请求会出现在这里。",
                );
                return;
            }
            ui.list(self.view.notices.len())
                .row_height(70)
                .fill()
                .show(|ui, i| {
                    let n = &self.view.notices[i];
                    let (title, symbol, color) = match n.kind.as_str() {
                        "PermissionRequested" => ("请求审批", I::Shield, t.warning),
                        "TaskCompleted" => ("任务完成", I::Check, t.success),
                        "FileWriteCompleted" => ("文件已更新", I::File, t.success),
                        "TaskInterrupted" => ("任务中断", I::Stop, t.warning),
                        _ => ("执行失败", I::Alert, t.danger),
                    };
                    ui.row()
                        .w_fill()
                        .p(10)
                        .gap(12)
                        .bg(if n.seen {
                            t.surface
                        } else {
                            t.surface.mix(t.accent, 0.06)
                        })
                        .rounded(9)
                        .children(|ui| {
                            ui.icon(symbol).size(18).text_color(color);
                            ui.column().gap(3).w_fill().children(|ui| {
                                ui.text(&n.title).truncate().w_fill().font_medium();
                                ui.text(format!("{title}  ·  #{}", n.seq))
                                    .text_size(12)
                                    .muted();
                            });
                            if !n.seen {
                                badge(ui, "未读", t.accent);
                            }
                            if icon(ui, "打开对应会话", I::ArrowRight) {
                                selected = Some(n.session.clone());
                            }
                        });
                });
        });
        if let Some(id) = selected {
            self.select(id);
        }
    }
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
    pub fn usage(&mut self, ui: &mut Ui<'_>) {
        let totals = self.usage.iter().fold([0i64; 3], |mut v, row| {
            v[0] += row.input;
            v[1] += row.output;
            v[2] += row.cached;
            v
        });
        page(ui, |ui| {
            heading(
                ui,
                "模型用量",
                "仅汇总 Agent 实际上报的数据。缓存读取包含在输入中。",
            );
            if self.usage.is_empty() {
                ui.text("还没有收到模型用量。").muted();
                return;
            }
            ui.grid(158).gap(14).children(|ui| {
                for (title, value) in ["输入 Token", "输出 Token", "缓存读取"]
                    .into_iter()
                    .zip(totals)
                {
                    panel(ui, |ui| {
                        label(ui, title);
                        ui.text(value).text_size(23).font_bold();
                    });
                }
            });
            for row in &self.usage {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(9).children(|ui| {
                        ui.icon(I::Cpu).size(18);
                        ui.text(&row.agent).font_semibold();
                        ui.text(&row.model).muted().truncate().w_fill();
                        label(ui, &row.provider);
                    });
                    ui.text(format!(
                        "{} 轮    输入 {}    输出 {}    缓存 {}",
                        row.turns, row.input, row.output, row.cached
                    ))
                    .w_fill();
                    ui.text(row.cost_usd.map_or_else(
                        || "未报告费用".into(),
                        |cost| format!("报告费用  USD {cost:.4}"),
                    ))
                    .text_sm()
                    .muted();
                });
            }
        });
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
