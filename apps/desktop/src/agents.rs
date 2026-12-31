//! Server-owned agent inventory. The confirmation dialogue retains the exact
//! revision and active IDs that the operator saw before pressing Stop.
use super::*;
use crate::design::{heading, page, panel};
use aster_protocol::{AgentAction as Op, AgentState};
use cpui::Color;

#[derive(Default)]
pub struct Fleet {
    query: String,
    selection: Option<Selection>,
}

struct Selection {
    name: String,
    snapshot: AgentState,
    limit: Option<u16>,
    confirm: Option<Op>,
}

impl Selection {
    fn new(name: &str, state: &AgentState) -> Self {
        Self {
            name: name.to_owned(),
            snapshot: state.clone(),
            limit: state.concurrency,
            confirm: None,
        }
    }
    fn changed(&self, state: &AgentState) -> bool {
        self.snapshot.revision != state.revision || self.snapshot.active != state.active
    }
    fn call(&self, action: Op) -> Call {
        Call::ControlAgent {
            agent: self.name.clone(),
            revision: self.snapshot.revision,
            action,
        }
    }
    fn editor(&mut self, ui: &mut Ui<'_>, latest: &AgentState) -> Option<Call> {
        let t = ui.theme();
        let mut result = None;
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            ui.icon(I::Cpu).size(18).text_color(t.accent);
            ui.text(&self.name)
                .font_semibold()
                .text_size(17)
                .truncate()
                .w_fill();
            status(ui, latest);
        });
        if self.changed(latest) {
            ui.text("服务器上的设置或运行任务已变化。请重新核对后操作。")
                .w_fill()
                .text_color(t.warning);
            if ui
                .button("读取当前状态")
                .icon(I::Refresh)
                .outline()
                .w_fill()
                .clicked()
            {
                *self = Self::new(&self.name, latest);
            }
            return None;
        }
        ui.text(format!(
            "执行中 {}    ·    排队 {}    ·    待审批 {}",
            latest.active.len(),
            latest.queued,
            latest.approvals
        ))
        .muted()
        .text_sm();
        if let Some(op) = self.confirm.clone() {
            let restart = matches!(&op, Op::Restart { .. });
            ui.column()
                .w_fill()
                .p(14)
                .gap(8)
                .rounded(12)
                .bg(t.surface.mix(t.danger, 0.07))
                .children(|ui| {
                    ui.text(if restart {
                        "确认重启此 Agent？"
                    } else {
                        "确认停止此 Agent？"
                    })
                    .font_semibold()
                    .text_color(t.danger);
                    if latest.active.is_empty() {
                        ui.text("当前没有运行中的任务。").w_fill();
                    } else {
                        ui.text(format!(
                            "将中断 {} 个运行任务，已产生的文件改动会保留。",
                            latest.active.len()
                        ))
                        .w_fill();
                    }
                    ui.text(if restart {
                        "下次执行将重新载入会话历史，放弃外部程序的续接状态。排队任务继续执行。"
                    } else {
                        "排队任务会保留，恢复调度后继续。"
                    })
                    .w_fill();
                    if !latest.active.is_empty() {
                        ui.text("被中断的任务不会自动重跑。").text_sm().muted();
                    }
                });
            ui.row().w_fill().gap(10).justify_end().children(|ui| {
                if ui.button("返回").ghost().clicked() {
                    self.confirm = None;
                }
                if ui
                    .button(if restart {
                        "确认重启"
                    } else {
                        "确认停止"
                    })
                    .danger()
                    .clicked()
                {
                    result = Some(self.call(op));
                }
            });
            return result;
        }
        label(ui, "同时执行的任务数");
        let mut options = vec![(None, format!("跟随服务器（{}）", latest.workers))];
        options.extend((1..=latest.workers).map(|n| (Some(n), format!("{n} 个任务"))));
        if let Some(limit) = self.limit
            && limit > latest.workers
        {
            options.push((
                Some(limit),
                format!("{limit} 个任务（当前上限 {}）", latest.workers),
            ));
        }
        ui.row().w_fill().gap(8).children(|ui| {
            ui.select(&mut self.limit, &options).w_fill();
            if ui
                .button("应用")
                .primary()
                .disabled(self.limit == latest.concurrency)
                .clicked()
            {
                result = Some(self.call(Op::Limit {
                    concurrency: self.limit,
                }));
            }
        });
        ui.text("多个 Agent 共用服务器的执行名额。下调上限会等待现有任务结束。")
            .text_sm()
            .muted()
            .w_fill();
        ui.row().w_fill().h(1).bg(t.border).children(|_| {});
        label(ui, "进程管理");
        ui.text("停止或重启会影响此服务器上使用该 Agent 的所有会话。")
            .text_sm()
            .muted()
            .w_fill();
        ui.row().w_fill().gap(10).children(|ui| {
            if ui
                .button("停止")
                .icon(I::Stop)
                .outline()
                .w_fill()
                .disabled(!latest.enabled && latest.active.is_empty())
                .clicked()
            {
                self.confirm = Some(Op::Stop {
                    active: self.snapshot.active.clone(),
                });
            }
            if ui
                .button("重启")
                .icon(I::RotateCcw)
                .outline()
                .w_fill()
                .clicked()
            {
                self.confirm = Some(Op::Restart {
                    active: self.snapshot.active.clone(),
                });
            }
        });
        result
    }
}

fn status(ui: &mut Ui<'_>, s: &AgentState) {
    let t = ui.theme();
    let (name, color) = if s.cancelling > 0 {
        ("停止中", t.warning)
    } else if !s.enabled && !s.active.is_empty() {
        ("等待收尾", t.warning)
    } else if !s.enabled {
        ("已暂停", t.warning)
    } else if s.approvals > 0 {
        ("待审批", t.warning)
    } else if !s.active.is_empty() {
        ("执行中", t.success)
    } else if s.queued > 0 {
        ("排队中", t.accent)
    } else {
        ("就绪", t.success)
    };
    badge(ui, name, color);
}

fn metric(ui: &mut Ui<'_>, title: &str, count: String, color: Color) {
    ui.column().w_fill().gap(3).children(|ui| {
        label(ui, title);
        ui.text(count)
            .text_color(color)
            .font_semibold()
            .text_size(18)
            .truncate();
    });
}

fn usage(ui: &mut Ui<'_>, s: &AgentState) {
    let t = ui.theme();
    let color = if !s.enabled { t.warning } else { t.accent };
    ui.row().w_fill().gap(10).children(|ui| {
        metric(
            ui,
            "并发",
            format!("{} / {}", s.active.len(), s.effective_limit()),
            color,
        );
        metric(ui, "排队", s.queued.to_string(), t.foreground);
        metric(ui, "会话", s.sessions.to_string(), t.foreground);
    });
    let count = usize::from(s.effective_limit()).max(1);
    let parts = count.min(12);
    ui.row().w_fill().gap(3).children(|ui| {
        for n in 0..parts {
            let used = n * count < s.active.len() * parts;
            ui.row()
                .w_fill()
                .h(4)
                .rounded(2)
                .bg(if used { color } else { t.muted })
                .children(|_| {});
        }
    });
}

fn identity(ui: &mut Ui<'_>, a: &AgentInfo) {
    let t = ui.theme();
    let (glyph, tint) = match a.protocol.as_str() {
        "acp" => (I::Modules, t.success),
        "codex" => (I::Code, t.accent),
        "claude" => (I::Sparkle, t.warning),
        _ => (I::Terminal, t.secondary_foreground),
    };
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        ui.row()
            .p(10)
            .rounded(12)
            .bg(t.surface.mix(tint, 0.10))
            .children(|ui| {
                ui.icon(glyph).size(20).text_color(tint);
            });
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(&a.name)
                .text_size(17)
                .font_semibold()
                .w_fill()
                .truncate();
            ui.text(format!(
                "{}  ·  {}",
                a.protocol.to_uppercase(),
                if a.discovered {
                    "自动发现"
                } else {
                    "配置文件"
                }
            ))
            .text_sm()
            .muted()
            .w_fill()
            .truncate();
        });
        if let Some(s) = &a.runtime {
            status(ui, s);
        }
    });
    let model = [a.provider.as_str(), a.model.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  /  ");
    ui.text(if model.is_empty() {
        "使用程序默认配置"
    } else {
        &model
    })
    .muted()
    .text_sm()
    .w_fill()
    .truncate();
}

impl Desktop {
    pub fn agents(&mut self, ui: &mut Ui<'_>) {
        let dialog = ("manage-agent", self.pane);
        let admin = self.view.role.can_shell() && !self.offline;
        let mut command = None;
        let mut new_session = None;
        let local = self.provider_access().cloned();
        let mut configure = None;
        page(ui, |ui| {
            let list = &self.view.agent_details;
            let paused = list
                .iter()
                .filter(|a| a.runtime.as_ref().is_some_and(|s| !s.enabled))
                .count();
            let subtitle = if self.offline {
                "连接已断开，显示上次同步的状态。".into()
            } else if list.iter().all(|a| a.runtime.is_some()) {
                format!(
                    "服务器已注册 {} 个 Agent，{} 个暂停调度。",
                    list.len(),
                    paused
                )
            } else {
                "此服务器提供的命令行程序与 ACP 驱动。".into()
            };
            let wide = ui.available_width() > 610.;
            if !wide {
                heading(ui, "Agent 管理", &subtitle);
            }
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                if wide {
                    ui.column()
                        .w_fill()
                        .children(|ui| heading(ui, "Agent 管理", &subtitle));
                }
                let filter = ui
                    .text_input(&mut self.fleet.query)
                    .icon(I::Search)
                    .placeholder("筛选名称、协议或模型")
                    .clearable();
                if wide {
                    filter.w(224);
                } else {
                    filter.w_fill();
                }
                if local.is_some() && ui.button("添加 Agent").icon(I::Plus).primary().clicked() {
                    configure = Some(None);
                }
                if icon(ui, "刷新状态", I::Refresh) {
                    command = Some(Action::Refresh);
                }
            });
            if let Some(local) = &local
                && local.skipped > 0
            {
                let t = ui.theme();
                ui.text(format!(
                    "有 {} 个本机配置未能载入，请检查程序、密钥文件和模型地址。",
                    local.skipped
                ))
                .text_sm()
                .w_fill()
                .text_color(t.warning);
            }
            let q = self.fleet.query.trim().to_lowercase();
            let mut visible = 0;
            ui.grid(276).gap(14).children(|ui| {
                for a in list {
                    if !q.is_empty()
                        && ![&a.name, &a.model, &a.provider, &a.protocol]
                            .iter()
                            .any(|s| s.to_lowercase().contains(&q))
                    {
                        continue;
                    }
                    visible += 1;
                    panel(ui, |ui| {
                        identity(ui, a);
                        if let Some(state) = &a.runtime {
                            usage(ui, state);
                        }
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            if self.view.role.can_run()
                                && self.view.agents.contains(&a.name)
                                && ui
                                    .button("新建会话")
                                    .icon(I::Plus)
                                    .outline()
                                    .w_fill()
                                    .disabled(self.offline)
                                    .clicked()
                            {
                                new_session = Some(a.name.clone());
                            }
                            if admin && let Some(s) = &a.runtime {
                                let (caption, glyph, hint, op) = if s.enabled {
                                    (
                                        "暂停",
                                        I::Pause,
                                        "允许当前任务结束，暂停领取新任务",
                                        Op::Drain,
                                    )
                                } else {
                                    ("恢复", I::Play, "恢复排队任务的调度", Op::Resume)
                                };
                                if ui
                                    .button(caption)
                                    .icon(glyph)
                                    .ghost()
                                    .tooltip(hint)
                                    .clicked()
                                {
                                    command = Some(Action::Run(Call::ControlAgent {
                                        agent: a.name.clone(),
                                        revision: s.revision,
                                        action: op,
                                    }));
                                }
                                if local.as_ref().is_some_and(|local| local.contains(&a.name))
                                    && icon(ui, "本机配置", I::More)
                                {
                                    configure = Some(Some(a.name.clone()));
                                }
                                if icon(ui, "并发与进程管理", I::Settings) {
                                    self.fleet.selection = Some(Selection::new(&a.name, s));
                                    ui.open_dialog(dialog);
                                }
                            }
                        });
                    });
                }
            });
            if visible == 0 {
                ui.text(if list.is_empty() {
                    "连接后会显示服务器的 Agent 列表。"
                } else {
                    "没有匹配的 Agent。"
                })
                .muted();
            }
        });
        if let Some(item) = configure {
            self.provider_settings(ui, item.as_deref());
        }
        if let Some(agent) = new_session {
            self.open_new_session(ui, Some(&agent));
        }
        ui.dialog(dialog).title("调度与进程").children(|ui| {
            if admin
                && let Some(selection) = &mut self.fleet.selection
                && let Some(latest) = self
                    .view
                    .agent_details
                    .iter()
                    .find(|a| a.name == selection.name)
                    .and_then(|a| a.runtime.as_ref())
            {
                if let Some(call) = selection.editor(ui, latest) {
                    command = Some(Action::Run(call));
                    ui.close_dialog(dialog);
                }
            } else {
                ui.text("当前连接无法管理此 Agent。请重新连接并核对设备权限。")
                    .w_fill();
            }
        });
        if let Some(cmd) = command {
            self.dispatch(cmd);
        }
    }
}
