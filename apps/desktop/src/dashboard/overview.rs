use super::*;

#[derive(Default)]
pub struct Board {
    filter: Scope,
    pub(super) inbox: activity::Filter,
    agent: String,
    query: String,
    page: usize,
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

// Decorative orbit and four-point stars. Workload numbers always come from Board.
fn orbit(ui: &mut Ui<'_>) {
    ui.canvas(180, 94).paint(|p| {
        let mint = Color::hex(0x6ce7ce);
        let blue = Color::hex(0x93b1ff);
        let center = (93., 47.);
        for (i, r) in [21., 32., 44.].into_iter().enumerate() {
            p.circle(center, r, 1., blue.alpha(0.45 - 0.10 * i as f32));
        }
        let pos = |a: f32| {
            (
                center.0 + 80. * a.cos() + 5. * a.sin(),
                center.1 - 26. * a.cos() + 12. * a.sin(),
            )
        };
        for i in 0..100 {
            let a = i as f32 * std::f32::consts::TAU / 100.;
            p.line(
                pos(a),
                pos(a + std::f32::consts::TAU / 100.),
                1.,
                mint.alpha(0.50),
            );
        }
        for (x, y, r, tint) in [
            (33., 18., 3., blue),
            (93., 47., 16., mint),
            (150., 76., 6., blue),
            (52., 58., 4., mint),
        ] {
            for i in 0..4 {
                let a = i as f32 * std::f32::consts::FRAC_PI_2;
                for j in 1..7 {
                    let d = r * j as f32 / 6.;
                    p.line(
                        (x, y),
                        (x + a.cos() * d, y + a.sin() * d),
                        r * 0.9 / (j as f32),
                        tint,
                    );
                }
            }
        }
        for (a, color) in [(0.7, blue), (2.9, mint), (4.4, blue)] {
            let (x, y) = pos(a);
            p.rounded(Rect::new(x - 3., y - 3., 6., 6.), 3., color);
            p.circle((x, y), 6., 1., color.alpha(0.4));
        }
    });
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
    let c = Color::hex;
    let mint = c(0x74efda);
    let pale = c(0xc6d5f6);
    ui.row()
        .w_fill()
        .px(if narrow { 16 } else { 22 })
        .py(15)
        .gap(14)
        .rounded(17)
        .bg(c(0x152742))
        .border(1, t.border.mix(c(0x2c4b75), 0.85))
        .items_center()
        .children(|ui| {
            ui.column().w_fill().gap(18).children(|ui| {
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    let color = if online { mint } else { c(0xf4c17a) };
                    ui.icon(if local { I::Laptop } else { I::Server })
                        .size(16)
                        .text_color(color);
                    ui.text(if !online {
                        "尚未连接"
                    } else if local {
                        "本机在线"
                    } else {
                        "远程在线"
                    })
                    .text_color(color)
                    .font_semibold()
                    .text_size(13);
                    ui.text(format!(
                        "  /   {} 个 Agent   ·   {active} 个会话",
                        view.project_agents(project).len()
                    ))
                    .text_color(pale)
                    .text_size(13)
                    .truncate()
                    .w_fill();
                });
                ui.grid_cols(3).gap(10).w_fill().children(|ui| {
                    for (name, value, symbol, tint) in [
                        ("执行中", running, I::Play, mint),
                        ("排队中", queued, I::Clock, c(0x9ab6ff)),
                        ("待处理", waiting, I::Shield, c(0xffc68d)),
                    ] {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(if online {
                                value.to_string()
                            } else {
                                "—".into()
                            })
                            .font_bold()
                            .text_size(26)
                            .text_color(c(0xf6faff));
                            ui.row().items_center().gap(6).children(|ui| {
                                ui.icon(symbol).size(14).text_color(tint);
                                ui.text(name).text_color(pale).text_size(12);
                            });
                        });
                    }
                });
            });
            if !narrow {
                orbit(ui);
            }
        });
}

fn card(ui: &mut Ui<'_>, item: &Card, editable: bool, out: &mut Intent) {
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
                if editable && icon(ui, pin.0, pin.1) {
                    *out = Intent::SetPin(item.session.id.clone(), !item.pinned);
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
                    && (self.collapsed || self.focused || ui.window_size().0 < 875.)
                {
                    self.project_picker(ui);
                }
                summary(
                    ui,
                    &self.view,
                    &self.project,
                    !self.offline && !self.view.version.is_empty(),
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
                                card(ui, item, self.view.role.can_run(), &mut intent)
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
        self.navigate_board(intent);
    }
}
