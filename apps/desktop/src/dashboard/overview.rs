use super::*;

#[derive(Default)]
pub struct Board {
    filter: Scope,
    pub(super) inbox: activity::Inbox,
    agent: String,
    query: String,
    page: usize,
    confirm: Option<Confirmation>,
}

#[derive(Clone)]
enum Confirmation {
    Stop {
        session: String,
        task: String,
        title: String,
    },
    Archive {
        session: String,
        title: String,
    },
}

fn clearly_idle(card: &Card) -> bool {
    card.queued == 0
        && card.pending == 0
        && card.questions == 0
        && card.active_workflows == 0
        && matches!(
            card.state.as_str(),
            "idle" | "completed" | "failed" | "cancelled" | "interrupted"
        )
}

fn stop_matches_snapshot(view: &View, session: &str, task: &str) -> bool {
    view.cards.iter().any(|card| {
        !card.session.archived
            && card.session.id == session
            && card.state == "running"
            && card.current_task.as_deref() == Some(task)
    })
}

fn archive_matches_snapshot(view: &View, session: &str) -> bool {
    view.cards
        .iter()
        .any(|card| !card.session.archived && card.session.id == session && clearly_idle(card))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Scope {
    #[default]
    All,
    Pinned,
    Busy,
    Waiting,
    Failed,
}
const SCOPES: [(Scope, &str); 5] = [
    (Scope::All, "全部"),
    (Scope::Pinned, "已置顶"),
    (Scope::Busy, "进行中"),
    (Scope::Waiting, "待处理"),
    (Scope::Failed, "异常"),
];

impl Scope {
    fn matches(self, card: &Card) -> bool {
        match self {
            Scope::All => true,
            Scope::Pinned => card.pinned,
            Scope::Busy => {
                matches!(card.state.as_str(), "running" | "cancelling") || card.queued > 0
            }
            Scope::Waiting => card.pending + card.questions > 0,
            Scope::Failed => matches!(card.state.as_str(), "failed" | "interrupted"),
        }
    }
}

impl Board {
    pub fn project_changed(&mut self) {
        self.agent.clear();
        self.page = 0;
    }

    fn matches(&self, card: &Card, terms: &str, project: &str) -> bool {
        !card.session.archived
            && projects::includes(project, &card.session)
            && self.filter.matches(card)
            && (self.agent.is_empty() || self.agent == card.session.agent)
            && (terms.is_empty()
                || card.session.title.to_lowercase().contains(terms)
                || card.preview.to_lowercase().contains(terms))
    }
    fn controls(&mut self, ui: &mut Ui<'_>, agents: &[String]) {
        let mut names = vec![("".to_owned(), "所有 Agent")];
        names.extend(agents.iter().map(|s| (s.clone(), s.as_str())));
        if !names.iter().any(|(k, _)| k == &self.agent) {
            self.agent.clear();
        }
        let width = ui.available_width();
        let mut changed = false;
        if width < 700. {
            if width < 365. {
                changed |= ui.select(&mut self.filter, &SCOPES).w_fill().changed();
            } else {
                changed |= ui.tabs(&mut self.filter, &SCOPES).changed();
            }
        }
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            if width >= 700. {
                changed |= ui.tabs(&mut self.filter, &SCOPES).changed();
                ui.spacer();
            }
            changed |= ui
                .select(&mut self.agent, &names)
                .w(if width < 440. { 115. } else { 138. })
                .changed();
            let entry = ui
                .text_input(&mut self.query)
                .placeholder("筛选标题或任务")
                .icon(I::Search)
                .clearable();
            changed |= if width >= 700. {
                entry.w(174)
            } else {
                entry.w_fill()
            }
            .changed();
        });
        if changed {
            self.page = 0;
        }
    }
}

fn summary(ui: &mut Ui<'_>, view: &View, project: &str, online: bool, local: bool) {
    let t = ui.theme();
    let narrow = ui.available_width() < 566.;
    let mut active = 0;
    let mut running = 0;
    let mut queued = 0;
    let mut waiting = 0;
    for c in view
        .cards
        .iter()
        .filter(|c| !c.session.archived && projects::includes(project, &c.session))
    {
        active += 1;
        running += i64::from(c.state == "running");
        queued += c.queued;
        waiting += c.pending + c.questions;
    }
    let status_color = if online { t.success } else { t.warning };
    let scope = if project.is_empty() {
        "所有项目"
    } else {
        view.project(project)
            .map_or("当前项目", |p| p.title.as_str())
    };
    ui.column()
        .w_fill()
        .px(if narrow { 12 } else { 16 })
        .py(12)
        .gap(10)
        .rounded(10)
        .bg(t.surface)
        .border(1, t.border)
        .children(|ui| {
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.icon(if local { I::Laptop } else { I::Server })
                    .size(15)
                    .text_color(status_color);
                ui.text(if !online {
                    "尚未连接"
                } else if local {
                    "本机在线"
                } else {
                    "远程在线"
                })
                .text_color(status_color)
                .font_semibold()
                .text_size(13);
                ui.text(format!(
                    "· {} · {} 个 Agent · {active} 个会话",
                    scope,
                    view.project_agents(project).len()
                ))
                .muted()
                .text_size(12)
                .truncate()
                .w_fill();
            });
            ui.row().h(1).w_fill().bg(t.border).children(|_| {});
            ui.grid_cols(3).gap(10).w_fill().children(|ui| {
                for (name, value, symbol, tint) in [
                    ("执行中", running, I::Play, t.accent),
                    ("排队中", queued, I::Clock, t.muted_foreground),
                    ("待处理", waiting, I::Shield, t.warning),
                ] {
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(if online {
                            value.to_string()
                        } else {
                            "—".into()
                        })
                        .font_bold()
                        .text_size(20)
                        .text_color(t.foreground);
                        ui.row().items_center().gap(5).children(|ui| {
                            ui.icon(symbol).size(13).text_color(tint);
                            ui.text(name).text_color(t.muted_foreground).text_size(12);
                        });
                    });
                }
            });
        });
}

fn card(ui: &mut Ui<'_>, item: &Card, editable: bool, manage: bool, out: &mut Intent) {
    let t = ui.theme();
    let attention = item.pending > 0 || item.questions > 0;
    let tone = if attention { t.warning } else { t.accent };
    let title = &item.session.title;
    let pin = if item.pinned {
        ("取消置顶", I::PinOff)
    } else {
        ("置顶会话", I::Pin)
    };
    let border = if attention {
        t.border.mix(tone, 0.5)
    } else if item.pinned {
        t.border.mix(tone, 0.4)
    } else {
        t.border
    };
    ui.column()
        .w_fill()
        .gap(12)
        .p(16)
        .rounded(15)
        .border(1, border)
        .bg(t.surface)
        .shadow_sm()
        .hover(|s| s.border(1, tone.alpha(0.7)))
        .children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.icon(if item.pinned {
                    I::Pin
                } else if item.parent.is_some() {
                    I::GitFork
                } else {
                    I::MessageSquare
                })
                .size(17)
                .text_color(tone);
                ui.text(title)
                    .font_semibold()
                    .text_size(15)
                    .truncate()
                    .w_fill()
                    .tooltip(title);
                if item.pending > 0 {
                    badge(ui, &format!("{} 待审批", item.pending), tone);
                } else if item.questions > 0 {
                    state(ui, "question");
                } else if item.paused && item.queued > 0 {
                    badge(ui, "队列暂停", t.warning);
                } else {
                    state(ui, &item.state);
                }
            });
            ui.column().h(39).w_fill().children(|ui| {
                ui.text(if item.preview.is_empty() {
                    "尚未发送任务"
                } else {
                    &item.preview
                })
                .text_sm()
                .line_clamp(2)
                .muted()
                .w_fill();
            });
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let info = if item.queued > 0 {
                    format!("排队 {}", item.queued)
                } else if item.artifacts > 0 {
                    format!("{} 个产物", item.artifacts)
                } else {
                    format!("{} 轮", item.turns)
                };
                ui.icon(I::Cpu).size(13).text_color(t.muted_foreground);
                ui.text(format!("{}  ·  {info}", item.session.agent))
                    .muted()
                    .text_size(12)
                    .w_fill()
                    .truncate();
                ui.text(age(item.updated)).text_size(12).muted();
            });
            ui.row().h(1).w_fill().bg(t.border).children(|_| {});
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                if manage && icon(ui, pin.0, pin.1) {
                    *out = Intent::SetPin(item.session.id.clone(), !item.pinned);
                }
                if manage
                    && item.state == "running"
                    && let Some(task) = &item.current_task
                    && icon(ui, "停止任务", I::Stop)
                {
                    *out = Intent::ConfirmStop {
                        session: item.session.id.clone(),
                        task: task.clone(),
                        title: item.session.title.clone(),
                    };
                }
                if manage && icon(ui, "归档会话", I::Archive) {
                    *out = Intent::ConfirmArchive {
                        session: item.session.id.clone(),
                        title: item.session.title.clone(),
                    };
                }
                ui.spacer();
                if let Some(run) = &item.question_run
                    && ui.button("查看提问").outline().small().clicked()
                {
                    *out = Intent::Inspect(run.clone());
                }
                let open = ui
                    .button(if item.pending > 0 {
                        "查看审批"
                    } else if item.questions > 0 && item.question_run.is_none() && editable {
                        "回答问题"
                    } else {
                        "打开会话"
                    })
                    .icon_end(I::ArrowUpRight)
                    .small();
                if (if item.pending > 0
                    || (editable && item.questions > 0 && item.question_run.is_none())
                {
                    open.primary()
                } else {
                    open.ghost()
                })
                .clicked()
                {
                    *out = Intent::Select(item.session.id.clone());
                }
            });
        });
}

impl Desktop {
    pub fn overview(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let compact = ui.available_width() < 560.;
        let online = !self.offline && !self.view.version.is_empty();
        let manage = online && self.view.role.can_run();
        let mut intent = Intent::None;
        ui.scroll()
            .fill()
            .p(if compact { 14 } else { 24 })
            .gap(17)
            .children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let name = self
                        .view
                        .project(&self.project)
                        .map_or("工作概览", |p| &p.title);
                    ui.text(name).text_size(24).font_bold().truncate().w_fill();
                    if !compact && ui.button("搜索消息").outline().icon(I::Search).clicked() {
                        intent = Intent::Page(Page::Search);
                    }
                    if self.view.role.can_run()
                        && !self.view.agents.is_empty()
                        && ui.button("新建会话").primary().icon(I::Plus).clicked()
                    {
                        self.open_new_session(ui, None);
                    }
                });
                if !self.view.projects.is_empty()
                    && (self.collapsed || self.pane != 0 || ui.window_size().0 < 875.)
                {
                    self.project_picker(ui);
                }
                summary(
                    ui,
                    &self.view,
                    &self.project,
                    online,
                    self.current.kind() == HostType::Local,
                );
                let query = self.board.query.trim().to_lowercase();
                let matching = self
                    .view
                    .cards
                    .iter()
                    .filter(|c| self.board.matches(c, &query, &self.project))
                    .count();
                ui.row().gap(9).w_fill().items_center().children(|ui| {
                    ui.text("会话看板").font_semibold().text_size(18);
                    badge(ui, &matching.to_string(), t.accent);
                    ui.spacer();
                    if ui.button("归档").small().ghost().icon(I::Archive).clicked() {
                        intent = Intent::Page(Page::Archive);
                    }
                });
                self.board
                    .controls(ui, self.view.project_agents(&self.project));
                const PER_PAGE: usize = 12;
                let pages = matching.div_ceil(PER_PAGE);
                self.board.page = self.board.page.min(pages.saturating_sub(1));
                if matching == 0 {
                    let filtered = !query.is_empty()
                        || !self.board.agent.is_empty()
                        || self.board.filter != Scope::All;
                    panel(ui, |ui| {
                        ui.row().gap(12).w_fill().items_center().children(|ui| {
                            tile(
                                ui,
                                if filtered {
                                    I::Filter
                                } else {
                                    I::MessageCircle
                                },
                                t.accent,
                            );
                            ui.text(if filtered {
                                "没有匹配的会话"
                            } else {
                                "新建会话后，可在这里查看任务进展。"
                            })
                            .w_fill()
                            .muted();
                            if filtered && ui.button("清除筛选").outline().small().clicked() {
                                self.board.query.clear();
                                self.board.agent.clear();
                                self.board.filter = Scope::All;
                            }
                        });
                    });
                } else {
                    let count = (matching - PER_PAGE * self.board.page).min(PER_PAGE);
                    let cols =
                        (((ui.available_width() + 13.) / 283.) as usize).clamp(1, count.min(4));
                    ui.grid_cols(cols as u32).gap(13).children(|ui| {
                        for item in self
                            .view
                            .cards
                            .iter()
                            .filter(|c| self.board.matches(c, &query, &self.project))
                            .skip(PER_PAGE * self.board.page)
                            .take(PER_PAGE)
                        {
                            ui.key(&item.session.id, |ui| {
                                card(ui, item, self.view.role.can_run(), manage, &mut intent)
                            });
                        }
                    });
                }
                if pages > 1 {
                    ui.row()
                        .w_fill()
                        .gap(10)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            if ui
                                .button("上一页")
                                .small()
                                .outline()
                                .disabled(self.board.page == 0)
                                .clicked()
                            {
                                self.board.page = self.board.page.saturating_sub(1);
                            }
                            label(ui, &format!("{} / {pages}", self.board.page + 1));
                            if ui
                                .button("下一页")
                                .small()
                                .outline()
                                .disabled(self.board.page + 1 >= pages)
                                .clicked()
                            {
                                self.board.page += 1;
                            }
                        });
                }
                let notices = self.view.notices.iter().filter(|n| {
                    self.project.is_empty()
                        || self
                            .view
                            .sessions
                            .iter()
                            .any(|s| s.id == n.session && projects::includes(&self.project, s))
                });
                if notices.clone().next().is_some() {
                    ui.row().w_fill().gap(7).items_center().children(|ui| {
                        ui.text("最近动态").text_size(18).font_semibold().w_fill();
                        if ui
                            .button("收件箱")
                            .ghost()
                            .small()
                            .icon_end(I::ArrowRight)
                            .clicked()
                        {
                            intent = Intent::Page(Page::Inbox);
                        }
                    });
                    ui.column()
                        .w_fill()
                        .p(4)
                        .gap(1)
                        .rounded(15)
                        .border(1, t.border)
                        .bg(t.surface)
                        .children(|ui| {
                            for n in notices.take(4) {
                                activity::entry(ui, n, false, &mut intent);
                            }
                        });
                }
            });
        match intent {
            Intent::ConfirmStop {
                session,
                task,
                title,
            } => {
                self.board.confirm = Some(Confirmation::Stop {
                    session,
                    task,
                    title,
                });
            }
            Intent::ConfirmArchive { session, title } => {
                self.board.confirm = Some(Confirmation::Archive { session, title });
            }
            intent => self.navigate_board(intent),
        }
    }

    pub(crate) fn board_dialogs(&mut self, ui: &mut Ui<'_>) {
        let Some(confirm) = self.board.confirm.clone() else {
            return;
        };
        let online = !self.offline && !self.view.version.is_empty();
        let allowed = online && self.view.role.can_run();
        let pane = self.pane;
        let mut call = None;
        let mut close = false;
        let mut stale = false;
        match &confirm {
            Confirmation::Stop {
                session,
                task,
                title,
            } => {
                let key = ("overview-stop", pane);
                ui.open_dialog(key);
                let matching = stop_matches_snapshot(&self.view, session, task);
                ui.dialog(key).title("停止任务").children(|ui| {
                    let t = ui.theme();
                    ui.text(format!(
                        "将停止“{title}”当前运行的任务。已产生的文件改动会保留；排队任务会保留，是否继续由队列状态决定。"
                    ))
                    .w_fill();
                    if !allowed {
                        ui.text("当前角色或连接状态不允许停止任务。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if !matching {
                        ui.text("任务或会话状态已变化，无法按原快照停止。请关闭后核对最新状态。")
                            .w_fill()
                            .text_color(t.warning);
                    }
                    ui.row().w_fill().gap(8).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui.button("确认停止").danger().disabled(!allowed).clicked() {
                            if matching {
                                call = Some(Call::Cancel { id: task.clone() });
                            } else {
                                stale = true;
                            }
                            close = true;
                        }
                    });
                });
                if ui.dialog_dismissed(key) {
                    close = true;
                }
                if close {
                    ui.close_dialog(key);
                }
            }
            Confirmation::Archive { session, title } => {
                let key = ("overview-archive", pane);
                ui.open_dialog(key);
                let idle = archive_matches_snapshot(&self.view, session);
                let confirmable = allowed && idle;
                ui.dialog(key).title("归档会话").children(|ui| {
                    let t = ui.theme();
                    ui.text(format!("归档“{title}”？")).w_fill();
                    ui.text("归档后将取消置顶、禁用 routines，并可在归档页恢复。")
                        .w_fill();
                    if !allowed {
                        ui.text("当前角色或连接状态不允许归档会话。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if !idle {
                        ui.text("会话仍有任务、审批、提问或进行中/已暂停的工作流，当前不能归档。请先在工作室处理后再试。")
                            .w_fill()
                            .text_color(t.warning);
                    }
                    ui.text("服务器还会校验会话空闲状态，以及 worktree 会话的终端是否已关闭。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().w_fill().gap(8).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui
                            .button("确认归档")
                            .primary()
                            .disabled(!confirmable)
                            .clicked()
                        {
                            if confirmable {
                                call = Some(Call::Archive {
                                    session: session.clone(),
                                    archived: true,
                                });
                            } else {
                                stale = true;
                            }
                            close = true;
                        }
                    });
                });
                if ui.dialog_dismissed(key) {
                    close = true;
                }
                if close {
                    ui.close_dialog(key);
                }
            }
        }
        if close {
            self.board.confirm = None;
        }
        if let Some(call) = call {
            self.run(call);
        } else if stale {
            self.dispatch(Action::Refresh);
            if self.error.is_empty() {
                self.error = "会话或任务状态已变化，已取消操作并刷新最新状态。".into();
            }
        }
    }
}
