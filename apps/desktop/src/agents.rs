//! Server-owned agent inventory and Harness catalog. The confirmation dialogue
//! retains the exact revision and active IDs that the operator saw before
//! pressing Stop.
use super::*;
use crate::design::{heading, page, panel};
use aster_protocol::{AgentAction as Op, AgentState, HarnessInfo};
use cpui::Color;

const PI_LIMITATION_TAG: &str = "JSON/RPC 待接入";
const PI_LIMITATION: &str = "当前仅支持禁用工具的基础文本。";
const INSTALL_POLICY: &str = "当前版本仅展示安装方式，不会执行包管理器，也不会自动安装或更新 Harness。安装与更新将在下一阶段提供。";

#[derive(Default)]
pub struct Fleet {
    pub(crate) query: String,
    selection: Option<Selection>,
    install: Option<HarnessInfo>,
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

fn protocol_label(protocol: &str) -> &str {
    match protocol {
        "acp" => "ACP",
        "text" => "基础文本",
        "openai-chat" => "Chat Completions",
        other => other,
    }
}

fn protocol_glyph(ui: &mut Ui<'_>, protocol: &str) -> (I, Color) {
    let t = ui.theme();
    match protocol {
        "acp" => (I::Modules, t.success),
        "codex" | "codex-app-server" => (I::Code, t.accent),
        "claude" => (I::Sparkle, t.warning),
        _ => (I::Terminal, t.secondary_foreground),
    }
}

fn harness_for<'a>(harnesses: &'a [HarnessInfo], name: &str) -> Option<&'a HarnessInfo> {
    harnesses.iter().find(|harness| harness.id == name)
}

fn agent_harness<'a>(agent: &AgentInfo, harnesses: &'a [HarnessInfo]) -> Option<&'a HarnessInfo> {
    agent
        .discovered
        .then(|| harness_for(harnesses, &agent.name))
        .flatten()
}

fn agent_label<'a>(agent: &'a AgentInfo, harness: Option<&'a HarnessInfo>) -> &'a str {
    harness.map_or(agent.name.as_str(), |harness| harness.label.as_str())
}

fn version_text(info: &HarnessInfo) -> &str {
    if !info.version.trim().is_empty() {
        info.version.as_str()
    } else if info.installed {
        "未返回版本"
    } else {
        "未检测"
    }
}

fn path_text(info: &HarnessInfo) -> &str {
    if !info.path.trim().is_empty() {
        info.path.as_str()
    } else if info.installed {
        "未返回路径"
    } else {
        "未检测"
    }
}

fn agent_matches(agent: &AgentInfo, label: &str, query: &str) -> bool {
    query.is_empty()
        || [
            agent.name.as_str(),
            agent.model.as_str(),
            agent.provider.as_str(),
            agent.protocol.as_str(),
            protocol_label(&agent.protocol),
            label,
        ]
        .into_iter()
        .any(|value| value.to_lowercase().contains(query))
}

fn harness_matches(info: &HarnessInfo, query: &str) -> bool {
    query.is_empty()
        || [
            info.id.as_str(),
            info.label.as_str(),
            info.command.as_str(),
            info.protocol.as_str(),
            protocol_label(&info.protocol),
            info.provider.as_str(),
            info.version.as_str(),
            info.path.as_str(),
            info.install_hint.as_str(),
            if info.installed {
                "已安装"
            } else {
                "未安装"
            },
        ]
        .into_iter()
        .any(|value| value.to_lowercase().contains(query))
}

fn meta_row(ui: &mut Ui<'_>, name: &str, value: &str, lines: u32) {
    ui.row().w_fill().gap(8).items_start().children(|ui| {
        ui.text(name).text_size(11).font_semibold().muted().w(38.);
        ui.text(value).text_sm().w_fill().line_clamp(lines);
    });
}

fn identity(ui: &mut Ui<'_>, agent: &AgentInfo, label: &str, harness: Option<&HarnessInfo>) {
    let t = ui.theme();
    let (glyph, tint) = protocol_glyph(ui, &agent.protocol);
    let pi = agent.discovered && agent.name == "pi";
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        ui.row()
            .p(10)
            .rounded(12)
            .bg(t.surface.mix(tint, 0.10))
            .children(|ui| {
                ui.icon(glyph).size(20).text_color(tint);
            });
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(label)
                .text_size(17)
                .font_semibold()
                .w_fill()
                .truncate();
            let mut details = Vec::new();
            if agent.name != label {
                details.push(agent.name.as_str());
            }
            details.push(protocol_label(&agent.protocol));
            if pi {
                details.push(PI_LIMITATION_TAG);
            }
            details.push(if agent.discovered {
                "自动发现"
            } else {
                "配置文件"
            });
            ui.text(details.join(" · "))
                .text_sm()
                .muted()
                .w_fill()
                .truncate();
        });
        if let Some(s) = &agent.runtime {
            status(ui, s);
        }
    });
    let model = [agent.provider.as_str(), agent.model.as_str()]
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
    if let Some(harness) = harness {
        meta_row(ui, "版本", version_text(harness), 1);
        meta_row(ui, "路径", path_text(harness), 2);
    }
}

fn harness_card(ui: &mut Ui<'_>, info: &HarnessInfo) -> bool {
    let t = ui.theme();
    let (glyph, tint) = protocol_glyph(ui, &info.protocol);
    let mut open = false;
    panel(ui, |ui| {
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            ui.row()
                .p(9)
                .rounded(11)
                .bg(t.surface.mix(tint, 0.10))
                .children(|ui| {
                    ui.icon(glyph).size(18).text_color(tint);
                });
            ui.column().w_fill().gap(2).children(|ui| {
                ui.text(&info.label)
                    .font_semibold()
                    .text_size(15)
                    .w_fill()
                    .truncate();
                let provider = if info.provider.trim().is_empty() {
                    "未标注提供方"
                } else {
                    info.provider.as_str()
                };
                ui.text(provider).text_sm().muted().w_fill().truncate();
            });
        });
        meta_row(ui, "协议", protocol_label(&info.protocol), 1);
        meta_row(ui, "版本", version_text(info), 1);
        meta_row(ui, "路径", path_text(info), 2);
        if info.id == "pi" {
            ui.text(PI_LIMITATION_TAG)
                .text_sm()
                .font_medium()
                .text_color(t.warning)
                .w_fill();
            ui.text(PI_LIMITATION).text_sm().muted().w_fill();
        }
        if !info.install_hint.trim().is_empty() {
            ui.text(&info.install_hint)
                .text_sm()
                .muted()
                .w_fill()
                .line_clamp(3);
        }
        if ui
            .button("安装方式")
            .icon(I::Info)
            .outline()
            .w_fill()
            .clicked()
        {
            open = true;
        }
    });
    open
}

fn empty_state(
    ui: &mut Ui<'_>,
    symbol: I,
    title: &str,
    description: &str,
    actions: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(8)
        .p(18)
        .items_center()
        .children(|ui| {
            ui.row()
                .bg(t.secondary)
                .border(1, t.border)
                .rounded(10)
                .p(10)
                .children(|ui| {
                    ui.icon(symbol).size(20).text_color(t.muted_foreground);
                });
            ui.column()
                .w_fill()
                .max_w(520.)
                .gap(5)
                .items_center()
                .children(|ui| {
                    ui.text(title).text_size(15).font_semibold();
                    ui.text(description)
                        .muted()
                        .text_sm()
                        .w_fill()
                        .line_clamp(4)
                        .text_align(cpui::Align::Center);
                });
            ui.flow()
                .w_fill()
                .gap(8)
                .justify_center()
                .items_center()
                .children(actions);
        });
}

impl Desktop {
    pub fn agents(&mut self, ui: &mut Ui<'_>) {
        let dialog = ("manage-agent", self.pane);
        let install_dialog = ("harness-install", self.pane);
        let admin = self.view.role.can_shell() && !self.offline;
        let mut command = None;
        let mut new_session = None;
        let mut open_hosts = false;
        let local_host = !self.offline
            && self.local_agents.is_some()
            && self.managed_address.as_deref() == Some(self.address.as_str());
        let local = self.provider_access().cloned();
        let mut configure = None;
        let mut install: Option<HarnessInfo> = None;
        let mut rescan = false;
        let mut clear_query = false;
        page(ui, |ui| {
            let list = &self.view.agent_details;
            let harnesses = &self.view.harnesses;
            let paused = list
                .iter()
                .filter(|a| a.runtime.as_ref().is_some_and(|s| !s.enabled))
                .count();
            let subtitle = if self.offline {
                "连接已断开，显示上次同步的数据。重新连接后再重新扫描 Harness 目录；安装与更新将在下一阶段提供。"
                    .to_owned()
            } else if local_host {
                format!(
                    "管理已接入的 Agent 与本机 Harness 目录，{} 个暂停调度。重新扫描只更新发现结果；安装与更新将在下一阶段提供。",
                    paused
                )
            } else if list.iter().all(|a| a.runtime.is_some()) {
                format!(
                    "管理已接入的 Agent 并查看 Harness 目录，{} 个暂停调度。远程连接下重新扫描仅刷新服务器状态；安装与更新将在下一阶段提供。",
                    paused
                )
            } else {
                "管理已接入的 Agent 并查看 Harness 目录。重新扫描仅刷新服务器状态；安装与更新将在下一阶段提供。"
                    .to_owned()
            };
            let wide = ui.available_width() > 640.;
            if wide {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.column()
                        .w_fill()
                        .children(|ui| heading(ui, "Harness", &subtitle));
                    ui.text_input(&mut self.fleet.query)
                        .icon(I::Search)
                        .placeholder("搜索 Agent、Harness、协议或路径")
                        .clearable()
                        .w(224);
                    if local.is_some() && ui.button("添加 Agent").icon(I::Plus).primary().clicked()
                    {
                        configure = Some(None);
                    }
                    if ui
                        .button("重新扫描")
                        .icon(I::Refresh)
                        .outline()
                        .tooltip(if local_host {
                            "扫描本机 Harness 目录并刷新状态"
                        } else {
                            "仅刷新服务器状态"
                        })
                        .clicked()
                    {
                        rescan = true;
                    }
                });
            } else {
                heading(ui, "Harness", &subtitle);
                ui.text_input(&mut self.fleet.query)
                    .icon(I::Search)
                    .placeholder("搜索 Agent、Harness、协议或路径")
                    .clearable()
                    .w_fill();
                ui.flow().w_fill().gap(8).items_center().children(|ui| {
                    if local.is_some() && ui.button("添加 Agent").icon(I::Plus).primary().clicked()
                    {
                        configure = Some(None);
                    }
                    if ui
                        .button("重新扫描")
                        .icon(I::Refresh)
                        .outline()
                        .tooltip(if local_host {
                            "扫描本机 Harness 目录并刷新目录"
                        } else {
                            "仅刷新服务器状态"
                        })
                        .clicked()
                    {
                        rescan = true;
                    }
                });
            }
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
            let visible_agents = list
                .iter()
                .filter(|a| {
                    let label = agent_label(a, agent_harness(a, harnesses));
                    agent_matches(a, label, &q)
                })
                .count();
            let visible_harnesses = harnesses.iter().filter(|h| harness_matches(h, &q)).count();
            let filtered_empty = !q.is_empty() && visible_agents == 0 && visible_harnesses == 0;
            if filtered_empty {
                empty_state(
                    ui,
                    I::Search,
                    "没有匹配的结果",
                    "没有匹配的已接入 Agent 或 Harness。清除搜索词后可查看 Harness 目录中的安装提示，或重新扫描。",
                    |ui| {
                        if ui.button("清除搜索").outline().clicked() {
                            clear_query = true;
                        }
                        if ui
                            .button("立即重新扫描")
                            .icon(I::Refresh)
                            .primary()
                            .clicked()
                        {
                            rescan = true;
                        }
                    },
                );
                return;
            }

            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("已接入 Agent").font_semibold().text_size(18);
                if !list.is_empty() {
                    ui.text(format!("{} 个", list.len())).text_sm().muted();
                }
            });
            if list.is_empty() {
                if self.offline {
                    empty_state(
                        ui,
                        I::Alert,
                        "连接已断开",
                        "显示上次同步的数据。重新连接后再重新扫描 Harness 目录；安装与更新将在下一阶段提供，可在重新连接后查看各 Harness 的安装提示。",
                        |ui| {
                            if ui
                                .button("立即重新扫描")
                                .icon(I::Refresh)
                                .outline()
                                .clicked()
                            {
                                rescan = true;
                            }
                            if ui.button("连接设置").outline().clicked() {
                                open_hosts = true;
                            }
                        },
                    );
                } else {
                    let description = if local_host {
                        "这台电脑还没有可调度的 Agent。点击“立即重新扫描”查找已安装的 Harness，或按下方 Harness 目录的安装提示安装后再扫描。"
                    } else {
                        "此服务器还没有可调度的 Agent。远程连接下“立即重新扫描”仅刷新服务器状态；请在服务器上安装 Harness 后重新扫描。"
                    };
                    empty_state(ui, I::Cpu, "尚未接入 Agent", description, |ui| {
                        if ui
                            .button("立即重新扫描")
                            .icon(I::Refresh)
                            .primary()
                            .clicked()
                        {
                            rescan = true;
                        }
                    });
                }
            } else if visible_agents == 0 {
                ui.text("没有匹配的已接入 Agent。")
                    .text_sm()
                    .muted()
                    .w_fill();
            } else {
                ui.grid(276).gap(14).children(|ui| {
                    for a in list {
                        let harness = agent_harness(a, harnesses);
                        let label = agent_label(a, harness);
                        if !agent_matches(a, label, &q) {
                            continue;
                        }
                        panel(ui, |ui| {
                            identity(ui, a, label, harness);
                            if let Some(state) = &a.runtime {
                                usage(ui, state);
                            }
                            ui.flow().w_fill().gap(6).items_center().children(|ui| {
                                if self.view.role.can_run()
                                    && self.view.agents.contains(&a.name)
                                    && ui
                                        .button("新建会话")
                                        .icon(I::Plus)
                                        .outline()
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
                                        && icon(ui, "编辑本机 Agent", I::Edit)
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
            }

            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("Harness 目录").font_semibold().text_size(18);
                if !harnesses.is_empty() {
                    ui.text(format!("{} 个", harnesses.len())).text_sm().muted();
                }
            });
            if harnesses.is_empty() {
                ui.text(if self.offline {
                    "连接后可查看 Harness 目录与安装提示。"
                } else {
                    "当前服务器未返回 Harness 目录信息。可重新扫描或检查 Server 版本。"
                })
                .text_sm()
                .muted()
                .w_fill();
            } else if visible_harnesses == 0 {
                ui.text("没有匹配的 Harness。").text_sm().muted().w_fill();
            } else {
                for (installed, title) in [(true, "已安装"), (false, "未安装")] {
                    let items = harnesses
                        .iter()
                        .filter(|info| info.installed == installed && harness_matches(info, &q))
                        .collect::<Vec<_>>();
                    if !q.is_empty() && items.is_empty() {
                        continue;
                    }
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(title).font_semibold().text_size(16);
                        ui.text(format!("{} 个", items.len())).text_sm().muted();
                    });
                    if items.is_empty() {
                        ui.text(if installed {
                            "尚未检测到已安装的 Harness。"
                        } else {
                            "所有 Harness 均已安装。"
                        })
                        .text_sm()
                        .muted()
                        .w_fill();
                    } else {
                        ui.grid(276).gap(14).children(|ui| {
                            for info in items {
                                if harness_card(ui, info) {
                                    install = Some(info.clone());
                                }
                            }
                        });
                    }
                }
            }
        });
        if let Some(item) = configure {
            self.provider_settings(ui, item.as_deref());
        }
        if let Some(agent) = new_session {
            self.open_new_session(ui, Some(&agent));
        }
        if clear_query {
            self.fleet.query.clear();
        }
        if open_hosts {
            self.open(Page::Hosts);
        }
        if let Some(info) = install {
            self.fleet.install = Some(info);
            ui.open_dialog(install_dialog);
        }
        if rescan {
            self.dispatch(if local_host {
                Action::Rescan
            } else {
                Action::Refresh
            });
        }
        self.harness_install_dialog(ui, install_dialog);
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

    fn harness_install_dialog(&mut self, ui: &mut Ui<'_>, key: (&str, u8)) {
        if !ui.is_dialog_open(key) {
            self.fleet.install = None;
            return;
        }
        let Some(info) = self.fleet.install.clone() else {
            ui.close_dialog(key);
            return;
        };
        let t = ui.theme();
        let mut close = false;
        ui.dialog(key).title("安装方式").children(|ui| {
            ui.text(&info.label)
                .font_semibold()
                .text_size(16)
                .w_fill()
                .truncate();
            ui.text(format!(
                "命令 {}  ·  协议 {}",
                info.command,
                protocol_label(&info.protocol)
            ))
            .text_sm()
            .muted()
            .w_fill()
            .line_clamp(2);
            if info.id == "pi" {
                ui.text(PI_LIMITATION_TAG)
                    .text_sm()
                    .font_medium()
                    .text_color(t.warning)
                    .w_fill();
                ui.text(PI_LIMITATION).text_sm().muted().w_fill();
            }
            label(ui, "安装提示");
            let hint = if info.install_hint.trim().is_empty() {
                "请参考对应 Harness 的官方文档安装命令行程序，并确保其位于 PATH 中。"
            } else {
                info.install_hint.as_str()
            };
            ui.text(hint).w_fill().line_clamp(6);
            ui.column()
                .w_fill()
                .p(10)
                .rounded(10)
                .bg(t.surface.mix(t.warning, 0.08))
                .children(|ui| {
                    ui.text(INSTALL_POLICY).text_sm().w_fill();
                });
            ui.text(if info.installed {
                "已安装时可按同一方式升级；完成系统安装或更新后返回此页重新扫描。"
            } else {
                "在系统中完成安装后，返回此页点击“重新扫描”。"
            })
            .text_sm()
            .muted()
            .w_fill();
            ui.row().w_fill().justify_end().children(|ui| {
                if ui.button("关闭").primary().clicked() {
                    close = true;
                }
            });
        });
        if ui.dialog_dismissed(key) {
            close = true;
        }
        if close {
            self.fleet.install = None;
            ui.close_dialog(key);
        }
    }
}
