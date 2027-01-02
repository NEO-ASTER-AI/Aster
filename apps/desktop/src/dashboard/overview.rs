use super::*;
use crate::design::{attention, blue, blue_soft, chip_bg, hover_bg, soft_primary_theme};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Board {
    filter: Scope,
    pub(super) inbox: activity::Inbox,
    agent: String,
    query: String,
    confirm: Option<Confirmation>,
    waiting_seq: Option<i64>,
    pub(super) collapsed_groups: BTreeSet<String>,
    pub(super) overview_selecting: bool,
    pub(super) picked: BTreeSet<String>,
    pub(super) inbox_project: String,
    pub(super) later_custom: Option<activity::LaterCustom>,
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
    Delete {
        session: String,
        title: String,
    },
    ArchiveIdle {
        sessions: Vec<(String, String)>,
        excluded: usize,
    },
    StopBatch {
        targets: Vec<(String, String, String)>,
        skipped: usize,
    },
    ArchivePicked {
        sessions: Vec<(String, String)>,
        excluded_workflows: usize,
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

fn stoppable(card: &Card) -> bool {
    card.state == "running" && card.current_task.is_some()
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

fn archive_picked_matches_snapshot(view: &View, session: &str) -> bool {
    view.cards.iter().any(|card| {
        !card.session.archived && card.session.id == session && card.active_workflows == 0
    })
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

/// One flat row of the compact overview list.
pub(super) enum Row<'a> {
    Group {
        key: String,
        title: String,
        count: usize,
        waiting: usize,
        collapsed: bool,
    },
    Session(&'a Card),
}

/// Waiting items sort first, then running/queued work, failures and finally idle sessions.
pub(super) fn priority(card: &Card) -> u8 {
    if card.pending + card.questions > 0 {
        0
    } else if matches!(card.state.as_str(), "running" | "cancelling") || card.queued > 0 {
        1
    } else if matches!(card.state.as_str(), "failed" | "interrupted") {
        2
    } else {
        3
    }
}

pub(super) fn status_text(card: &Card) -> &str {
    if card.pending > 0 {
        "待审批"
    } else if card.questions > 0 {
        "等待回答"
    } else {
        match card.state.as_str() {
            "completed" => "已完成",
            "idle" => "就绪",
            "running" => "执行中",
            "queued" => "排队中",
            "failed" => "失败",
            "interrupted" => "已中断",
            "cancelling" => "停止中",
            "cancelled" => "已取消",
            "paused" => "已暂停",
            other => other,
        }
    }
}

/// Inline row summary: the first line of the latest real preview, or the agent and state.
pub(super) fn preview_line(card: &Card) -> String {
    let first = card.preview.lines().next().unwrap_or_default().trim();
    if first.is_empty() {
        format!("{} · {}", card.session.agent, status_text(card))
    } else {
        first.to_owned()
    }
}

pub(super) fn relative_time(updated: i64, now: i64) -> String {
    if updated <= 0 {
        return "刚刚".into();
    }
    match now.saturating_sub(updated) {
        n if n < 60 => "刚刚".into(),
        n if n < 3600 => format!("{}m", n / 60),
        n if n < 86400 => format!("{}h", n / 3600),
        n if n < 604800 => format!("{}d", n / 86400),
        n => format!("{}w", n / 604800),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn project_title(view: &View, key: &str) -> String {
    if key.is_empty() {
        "不在项目里".into()
    } else {
        view.project(key)
            .map_or_else(|| key.to_owned(), |project| project.title.clone())
    }
}

fn group_rank(view: &View, key: &str) -> (u8, usize, String) {
    if key.is_empty() {
        (2, 0, String::new())
    } else if let Some(index) = view.projects.iter().position(|project| project.id == key) {
        (0, index, String::new())
    } else {
        (1, 0, key.to_owned())
    }
}

/// Flattens filtered cards into collapsible project groups ordered by priority then recency.
pub(super) fn group_rows<'a>(
    view: &'a View,
    cards: Vec<&'a Card>,
    collapsed: &BTreeSet<String>,
    force_expanded: bool,
) -> Vec<Row<'a>> {
    let mut groups: BTreeMap<&'a str, Vec<&'a Card>> = BTreeMap::new();
    for card in cards {
        let key = card.session.project.as_deref().unwrap_or("");
        groups.entry(key).or_default().push(card);
    }
    let mut keys: Vec<&'a str> = groups.keys().copied().collect();
    keys.sort_by_key(|key| group_rank(view, key));
    let mut rows = Vec::new();
    for key in keys {
        let mut items = groups.remove(key).unwrap_or_default();
        items.sort_by(|a, b| {
            priority(a)
                .cmp(&priority(b))
                .then_with(|| b.updated.cmp(&a.updated))
                .then_with(|| a.session.id.cmp(&b.session.id))
        });
        let waiting = items
            .iter()
            .filter(|card| card.pending + card.questions > 0)
            .count();
        let count = items.len();
        let folded = !force_expanded && collapsed.contains(key);
        rows.push(Row::Group {
            key: key.to_owned(),
            title: project_title(view, key),
            count,
            waiting,
            collapsed: folded,
        });
        if !folded {
            rows.extend(items.into_iter().map(Row::Session));
        }
    }
    rows
}

fn row_status(card: &Card, t: &cpui::Theme, dark: bool) -> (I, Color) {
    if card.pending > 0 {
        (I::Shield, attention(dark))
    } else if card.questions > 0 {
        (I::Help, attention(dark))
    } else {
        match card.state.as_str() {
            "running" => (I::Play, t.accent),
            "cancelling" => (I::Stop, t.warning),
            "queued" => (I::Clock, t.warning),
            "failed" => (I::Alert, t.danger),
            "interrupted" => (I::Warning, t.danger),
            "completed" => (I::Check, t.success),
            "paused" => (I::Pause, t.muted_foreground),
            _ if card.queued > 0 => (I::Clock, t.warning),
            _ if card.paused => (I::Pause, t.muted_foreground),
            _ => (I::Circle, t.muted_foreground),
        }
    }
}

impl Board {
    pub(crate) fn pending_arrival_order(&self, view: &View) -> Vec<i64> {
        self.inbox.pending_order(view, &self.inbox_project)
    }

    pub(crate) fn select_pending_in_order(&mut self, seq: i64, order: Vec<i64>) {
        self.inbox.select_in_order(seq, order);
    }

    pub(crate) fn selected_pending(&self) -> Option<i64> {
        self.inbox.selected
    }

    #[cfg(test)]
    pub(crate) fn pending_detail(&self) -> bool {
        self.inbox.detail
    }

    pub(crate) fn keyboard_decision(
        &self,
        view: &View,
        allow: bool,
    ) -> Option<(i64, String, crate::thread::approval::Decision)> {
        self.inbox.keyboard_decision(view, allow)
    }

    pub(crate) fn confirm_stop(&mut self, session: String, task: String, title: String) {
        self.confirm = Some(Confirmation::Stop {
            session,
            task,
            title,
        });
    }

    pub(crate) fn confirm_archive(&mut self, session: String, title: String) {
        self.confirm = Some(Confirmation::Archive { session, title });
    }

    pub(crate) fn confirm_delete(&mut self, session: String, title: String) {
        self.confirm = Some(Confirmation::Delete { session, title });
    }

    fn confirm_archive_idle(&mut self, sessions: Vec<(String, String)>, excluded: usize) {
        self.confirm = Some(Confirmation::ArchiveIdle { sessions, excluded });
    }

    fn prune_picked(&mut self, view: &View) {
        self.picked.retain(|id| {
            view.cards
                .iter()
                .any(|card| card.session.id == *id && !card.session.archived)
        });
    }

    fn toggle_pick(&mut self, id: &str) {
        if !self.picked.remove(id) {
            self.picked.insert(id.to_owned());
        }
    }

    fn picked_cards<'a>(&self, view: &'a View) -> Vec<&'a Card> {
        view.cards
            .iter()
            .filter(|card| !card.session.archived && self.picked.contains(&card.session.id))
            .collect()
    }

    fn stoppable_cards<'a>(&self, view: &'a View) -> Vec<&'a Card> {
        self.picked_cards(view)
            .into_iter()
            .filter(|card| stoppable(card))
            .collect()
    }

    fn archive_targets<'a>(&self, view: &'a View) -> (Vec<&'a Card>, usize) {
        let mut targets = Vec::new();
        let mut excluded = 0;
        for card in self.picked_cards(view) {
            if card.active_workflows > 0 {
                excluded += 1;
            } else {
                targets.push(card);
            }
        }
        (targets, excluded)
    }

    fn confirm_batch_stop(&mut self, view: &View) {
        let targets: Vec<(String, String, String)> = self
            .stoppable_cards(view)
            .into_iter()
            .filter_map(|card| {
                card.current_task.as_ref().map(|task| {
                    (
                        card.session.id.clone(),
                        task.clone(),
                        card.session.title.clone(),
                    )
                })
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let picked = self.picked_cards(view).len();
        let skipped = picked.saturating_sub(targets.len());
        self.confirm = Some(Confirmation::StopBatch { targets, skipped });
    }

    fn confirm_archive_picked(&mut self, view: &View) {
        if self.picked_cards(view).is_empty() {
            return;
        }
        let (targets, excluded_workflows) = self.archive_targets(view);
        let sessions: Vec<(String, String)> = targets
            .into_iter()
            .map(|card| (card.session.id.clone(), card.session.title.clone()))
            .collect();
        self.confirm = Some(Confirmation::ArchivePicked {
            sessions,
            excluded_workflows,
        });
    }

    fn filtering(&self, terms: &str, project: &str) -> bool {
        !terms.is_empty()
            || !self.agent.is_empty()
            || self.filter != Scope::All
            || !project.is_empty()
    }

    fn visible_cards<'a>(&self, view: &'a View, terms: &str, project: &str) -> Vec<&'a Card> {
        view.cards
            .iter()
            .filter(|card| self.matches(card, terms, project))
            .collect()
    }

    fn rows<'a>(&self, view: &'a View, terms: &str, project: &str) -> Vec<Row<'a>> {
        let cards = self.visible_cards(view, terms, project);
        let force_expanded = self.filtering(terms, project);
        group_rows(view, cards, &self.collapsed_groups, force_expanded)
    }

    fn waiting_panel(
        &mut self,
        ui: &mut Ui<'_>,
        view: &View,
        project: &str,
        terms: &str,
        online: bool,
        intent: &mut Intent,
    ) {
        // Keep the default list stable as new requests arrive.
        if self.filter != Scope::Waiting {
            return;
        }
        let cards: std::collections::HashMap<_, _> = view
            .cards
            .iter()
            .filter(|c| self.matches(c, terms, project))
            .map(|c| (c.session.id.as_str(), c))
            .collect();
        let mut items = Vec::new();
        for notice in self.inbox.active_notices(view) {
            if inbox::Target::from_notice(notice).is_none() {
                continue;
            }
            let Some(card) = cards.get(notice.session.as_str()) else {
                continue;
            };
            let kind = match notice.kind.as_str() {
                "AgentQuestion" => "Agent 提问",
                "WorkflowQuestion" => "工作流提问",
                _ => "请求审批",
            };
            let caption = format!("{kind} · {} · #{}", card.session.title, notice.seq);
            items.push((notice, caption));
        }
        let Some(first) = items.first() else {
            self.waiting_seq = None;
            return;
        };
        let mut seq = self
            .waiting_seq
            .filter(|id| items.iter().any(|(n, _)| n.seq == *id))
            .unwrap_or(first.0.seq);
        let options: Vec<_> = items
            .iter()
            .map(|(n, title)| (n.seq, title.as_str()))
            .collect();
        panel(ui, |ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(format!("待处理 · {}", items.len())).font_semibold();
                ui.spacer();
                if ui
                    .button("打开会话")
                    .small()
                    .ghost()
                    .icon_end(I::ArrowUpRight)
                    .clicked()
                    && let Some((n, _)) = items.iter().find(|(n, _)| n.seq == seq)
                {
                    *intent = Intent::Select(n.session.clone());
                }
            });
            if options.len() > 1 {
                let _ =
                    crate::navigation::popup_select!(ui, ui.select(&mut seq, &options).w_fill());
            } else {
                ui.text(&first.1).w_fill().truncate().tooltip(&first.1);
            }
            self.waiting_seq = Some(seq);
            if let Some((n, _)) = items.iter().find(|(n, _)| n.seq == seq) {
                ui.key(("board-waiting", seq), |ui| {
                    activity::direct_handling(ui, &mut self.inbox, n, online, view, intent)
                });
            }
        });
    }

    pub fn project_changed(&mut self) {
        self.waiting_seq = None;
        self.agent.clear();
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

    fn idle_archive_snapshot(
        &self,
        view: &View,
        terms: &str,
        project: &str,
    ) -> (Vec<(String, String)>, usize) {
        let mut sessions = Vec::new();
        let mut excluded = 0;
        for card in view
            .cards
            .iter()
            .filter(|card| self.matches(card, terms, project))
        {
            if clearly_idle(card) {
                sessions.push((card.session.id.clone(), card.session.title.clone()));
            } else {
                excluded += 1;
            }
        }
        (sessions, excluded)
    }

    fn controls(&mut self, ui: &mut Ui<'_>, agents: &[String]) {
        let mut names = vec![(String::new(), "所有 Agent")];
        names.extend(agents.iter().map(|s| (s.clone(), s.as_str())));
        if !names.iter().any(|(k, _)| k == &self.agent) {
            self.agent.clear();
        }
        let width = ui.available_width();
        let mut changed = false;
        if width < 700. {
            if width < 365. {
                changed |= crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.filter, &SCOPES).w_fill()
                )
                .changed();
            } else {
                changed |= ui.tabs(&mut self.filter, &SCOPES).changed();
            }
        }
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            if width >= 700. {
                changed |= ui.tabs(&mut self.filter, &SCOPES).changed();
                ui.spacer();
            }
            changed |= crate::navigation::popup_select!(
                ui,
                ui.select(&mut self.agent, &names)
                    .w(if width < 440. { 115. } else { 138. })
            )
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
        let _ = changed;
    }
}

fn session_row(
    ui: &mut Ui<'_>,
    board: &mut Board,
    card: &Card,
    manage: bool,
    narrow: bool,
    now: i64,
    intent: &mut Intent,
) {
    let t = ui.theme();
    let dark = t.is_dark();
    let id = card.session.id.clone();
    let selecting = board.overview_selecting;
    let picked = board.picked.contains(&id);
    let (symbol, tone) = row_status(card, &t, dark);
    let title = card.session.title.clone();
    let summary = preview_line(card);
    let time = relative_time(card.updated, now);
    let title_max = if narrow { 140. } else { 240. };
    let picked_bg = blue_soft(dark);
    let hover = hover_bg(dark);
    let row_bg = if selecting && picked {
        picked_bg
    } else {
        crate::design::app_bg(dark)
    };
    ui.key(id.as_str(), |ui| {
        let mut clicked_control = false;
        let mut toggle = false;
        let mut activate_row = false;
        let (_, response) = ui
            .row()
            .w_fill()
            .h(40.)
            .px(8.)
            .rounded(8.)
            .gap(8.)
            .items_center()
            .bg(row_bg)
            .hover(move |s| {
                s.bg(if selecting && picked {
                    picked_bg
                } else {
                    hover
                })
            })
            .children_with_response(|ui| {
                if selecting {
                    let mut checked = picked;
                    if ui
                        .checkbox(&mut checked, "")
                        .aria_label(format!("选择 {title}"))
                        .changed()
                    {
                        toggle = true;
                        clicked_control = true;
                    }
                }
                // Keyboard/AT target for opening or picking the session. Keeping the
                // painted content in a sibling stack branch leaves its labels visible,
                // and the action buttons below stay outside the overlay.
                let overlay =
                    ui.stack()
                        .w_fill()
                        .h_fill()
                        .children_with_response(|ui| {
                            ui.row()
                                .w_fill()
                                .h_fill()
                                .gap(8.)
                                .items_center()
                                .children(|ui| {
                                    ui.row().w(20.).items_center().justify_center().children(
                                        |ui| {
                                            ui.icon(symbol).size(16.).text_color(tone);
                                        },
                                    );
                                    ui.row().max_w(title_max).children(|ui| {
                                        ui.text(&title)
                                            .font_medium()
                                            .text_size(12.5)
                                            .truncate()
                                            .tooltip(&title);
                                    });
                                    if !narrow {
                                        ui.text(&summary)
                                            .text_size(12.)
                                            .muted()
                                            .truncate()
                                            .w_fill()
                                            .tooltip(&summary);
                                        ui.text(&time).text_size(11.5).muted();
                                    } else {
                                        ui.spacer();
                                    }
                                });
                            ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                                .keys(&[cpui::Key::Enter, cpui::Key::Space])
                                .rounded(8.)
                                .aria_role(cpui::accesskit::Role::Button)
                                .aria_label(&title)
                                .aria_description(&summary)
                                .paint(|_| {})
                        })
                        .0;
                ui.tooltip(&overlay, &summary);
                if overlay.clicked()
                    || ui.key_pressed_on(&overlay, cpui::Key::Enter)
                    || ui.key_pressed_on(&overlay, cpui::Key::Space)
                {
                    activate_row = true;
                }
                if !narrow && manage && (card.pending > 0 || card.questions > 0) {
                    let go = ui.with_theme(soft_primary_theme(t, true, dark), |ui| {
                        ui.button("去处理").small().primary().clicked()
                    });
                    if go {
                        *intent = Intent::Select(id.clone());
                        clicked_control = true;
                    }
                } else if !narrow
                    && manage
                    && card.state == "running"
                    && let Some(task) = &card.current_task
                    && ui.button("停止").small().ghost().clicked()
                {
                    board.confirm_stop(id.clone(), task.clone(), title.clone());
                    clicked_control = true;
                }
                if !narrow && manage && ui.button("归档").small().ghost().clicked() {
                    board.confirm_archive(id.clone(), title.clone());
                    clicked_control = true;
                }
                let more = ui
                    .button("更多操作")
                    .icon(I::More)
                    .icon_only()
                    .small()
                    .ghost()
                    .tooltip("更多操作")
                    .response();
                if more.clicked() {
                    clicked_control = true;
                }
                ui.popover(&more)
                    .side(cpui::Side::Bottom)
                    .align(cpui::Align::End)
                    .w(176.)
                    .children(|ui| {
                        crate::navigation::PopupScope::open(ui);
                        if ui.menu_item("打开会话").icon(I::MessageSquare).clicked() {
                            *intent = Intent::Select(id.clone());
                            clicked_control = true;
                        }
                        if manage {
                            let pin = if card.pinned {
                                ("取消置顶", I::PinOff)
                            } else {
                                ("置顶会话", I::Pin)
                            };
                            if ui.menu_item(pin.0).icon(pin.1).clicked() {
                                *intent = Intent::SetPin(id.clone(), !card.pinned);
                                clicked_control = true;
                            }
                            if card.state == "running"
                                && let Some(task) = &card.current_task
                                && ui.menu_item("停止任务").icon(I::Stop).clicked()
                            {
                                board.confirm_stop(id.clone(), task.clone(), title.clone());
                                clicked_control = true;
                            }
                            if ui.menu_item("归档会话").icon(I::Archive).clicked() {
                                board.confirm_archive(id.clone(), title.clone());
                                clicked_control = true;
                            }
                        }
                        if let Some(run) = &card.question_run
                            && ui.menu_item("查看提问").icon(I::Help).clicked()
                        {
                            *intent = Intent::Inspect(run.clone());
                            clicked_control = true;
                        }
                        if ui.menu_item("复制会话 ID").icon(I::Copy).clicked() {
                            ui.copy_text(&id);
                            clicked_control = true;
                        }
                    });
            });
        if toggle {
            board.toggle_pick(&id);
        } else if (activate_row || response.clicked()) && !clicked_control {
            if selecting {
                board.toggle_pick(&id);
            } else {
                *intent = Intent::Select(id.clone());
            }
        }
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
    });
}

// Keep the keyboard behavior tests beside the row renderer they exercise.
#[allow(clippy::items_after_test_module)]
#[cfg(test)]
mod session_row_tests {
    use super::*;
    use aster_protocol::Session;
    use cpui_test::{Harness, Role, Setup};

    fn test_card(id: &str) -> Card {
        Card {
            session: Session {
                id: id.into(),
                title: format!("Session {id}"),
                agent: "CLI".into(),
                archived: false,
                project: None,
                worktree: None,
            },
            parent: None,
            origin: "user".into(),
            state: "idle".into(),
            queued: 0,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: true,
            current_task: None,
            updated: 0,
            preview: "preview".into(),
        }
    }

    struct RowsApp {
        cards: Vec<Card>,
        board: Board,
        manage: bool,
        selected: Vec<String>,
    }

    impl cpui::App for RowsApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().w_fill().p(8).children(|ui| {
                for card in &self.cards {
                    let mut intent = Intent::None;
                    session_row(
                        ui,
                        &mut self.board,
                        card,
                        self.manage,
                        false,
                        0,
                        &mut intent,
                    );
                    if let Intent::Select(id) = intent {
                        self.selected.push(id);
                    }
                }
            });
        }
    }

    #[test]
    fn session_rows_expose_buttons_and_open_via_tab_enter_and_space() {
        let mut window = Harness::with(
            Setup::new().size(720, 200),
            RowsApp {
                cards: vec![test_card("s1"), test_card("s2")],
                board: Board::default(),
                manage: false,
                selected: Vec::new(),
            },
        );
        let label = window.get(Role::Label, "Session s1");
        let row_button = window.get(Role::Button, "Session s1");
        assert!((row_button.rect().h - 40.0).abs() < 0.5);
        assert!(row_button.rect().w > 500.0, "row keeps full content width");
        assert!(label.rect().x > row_button.rect().x && label.rect().x < 60.0);
        assert_eq!(row_button.node.description(), Some("preview"));

        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(Role::Button, "Session s1"))
        );
        window.key(cpui::Key::Enter);
        assert_eq!(window.app.selected, vec!["s1".to_owned()]);
        window.app.selected.clear();

        window.key(cpui::Key::Tab);
        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(Role::Button, "Session s2"))
        );
        window.key(cpui::Key::Space);
        assert_eq!(window.app.selected, vec!["s2".to_owned()]);
    }

    #[test]
    fn selecting_mode_rows_toggle_pick_while_more_actions_stay_independent() {
        let board = Board {
            overview_selecting: true,
            ..Default::default()
        };
        let mut window = Harness::with(
            Setup::new().size(720, 200),
            RowsApp {
                cards: vec![test_card("s1"), test_card("s2")],
                board,
                manage: true,
                selected: Vec::new(),
            },
        );
        assert_eq!(
            window.get(Role::CheckBox, "选择 Session s1").node.toggled(),
            Some(cpui::accesskit::Toggled::False)
        );

        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(Role::CheckBox, "选择 Session s1")),
            "the explicit pick checkbox keeps its own Tab stop"
        );
        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(Role::Button, "Session s1"))
        );
        window.key(cpui::Key::Space);
        assert!(window.app.board.picked.contains("s1"));
        assert!(window.app.selected.is_empty());
        assert_eq!(
            window.get(Role::CheckBox, "选择 Session s1").node.toggled(),
            Some(cpui::accesskit::Toggled::True)
        );

        let more = window
            .all(Role::Button)
            .into_iter()
            .find(|button| button.name() == Some("更多操作"))
            .expect("more-actions button");
        window.click_at(more.center());
        window.click(Role::MenuItem, "打开会话");
        assert_eq!(window.app.selected, vec!["s1".to_owned()]);
    }
}

fn switch_segment(ui: &mut Ui<'_>, label: &str, active: bool) -> bool {
    let t = ui.theme();
    let dark = t.is_dark();
    if active {
        let mut pill = t;
        pill.radius = 999.;
        pill.control_height = 26.;
        pill.accent = crate::design::app_bg(dark);
        pill.accent_hover = crate::design::app_bg(dark);
        pill.accent_active = crate::design::app_bg(dark);
        pill.accent_foreground = t.foreground;
        ui.with_theme(pill, |ui| ui.button(label).small().primary().clicked())
    } else {
        let mut ghost = t;
        ghost.radius = 999.;
        ghost.control_height = 26.;
        ghost.muted = t.surface.mix(t.foreground, 0.08);
        ui.with_theme(ghost, |ui| ui.button(label).small().ghost().clicked())
    }
}

impl Desktop {
    /// Compact `总览 | 收件箱` switcher for the shared sheet top bar.
    pub(crate) fn overview_inbox_switcher(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let dark = t.is_dark();
        let inbox_active = self.page == Page::Inbox;
        let (unread, _) = self.inbox_counts();
        let waiting = self
            .board
            .inbox
            .active_notices(&self.view)
            .into_iter()
            .filter(|notice| notice.waiting)
            .count();
        let mut switch = None;
        ui.row()
            .w_fill()
            .h(42.)
            .pl(8.)
            .pr(8.)
            .gap(8.)
            .items_center()
            .children(|ui| {
                ui.row()
                    .h(32.)
                    .p(2.)
                    .gap(2.)
                    .rounded(999.)
                    .bg(chip_bg(dark))
                    .items_center()
                    .children(|ui| {
                        if switch_segment(ui, "总览", !inbox_active) {
                            switch = Some(Page::Overview);
                        }
                        if switch_segment(ui, "收件箱", inbox_active) {
                            switch = Some(Page::Inbox);
                        }
                        if waiting > 0 {
                            ui.row()
                                .px(6.)
                                .py(1.)
                                .rounded(999.)
                                .bg(attention(dark).alpha(0.16))
                                .children(|ui| {
                                    ui.text(waiting.to_string())
                                        .text_size(10.)
                                        .font_semibold()
                                        .text_color(attention(dark))
                                        .aria_label(format!("{waiting} 件等待处理"));
                                });
                        } else if unread > 0 {
                            ui.canvas(6, 6).aria_label("有未读通知").paint(move |p| {
                                p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., blue(dark));
                            });
                        }
                    });
                ui.spacer();
                if !inbox_active {
                    let manage =
                        !self.offline && !self.view.version.is_empty() && self.view.role.can_run();
                    let (idle_archive, excluded) = self.board.idle_archive_snapshot(
                        &self.view,
                        &self.board.query.trim().to_lowercase(),
                        &self.project,
                    );
                    let mut idle_clicked = false;
                    let mut archive_page = false;
                    let mut new_clicked = false;
                    if manage {
                        let idle_btn = ui
                            .button("归档空闲会话")
                            .small()
                            .ghost()
                            .disabled(idle_archive.is_empty());
                        if idle_btn.clicked() {
                            idle_clicked = true;
                        }
                        if ui.button("已归档").small().ghost().clicked() {
                            archive_page = true;
                        }
                    }
                    if self.view.role.can_run()
                        && !self.view.agents.is_empty()
                        && ui
                            .button("新建会话")
                            .small()
                            .ghost()
                            .icon(I::Plus)
                            .clicked()
                    {
                        new_clicked = true;
                    }
                    let label = if self.board.overview_selecting {
                        "取消"
                    } else {
                        "选择"
                    };
                    if ui.button(label).small().ghost().clicked() {
                        self.board.overview_selecting = !self.board.overview_selecting;
                        self.board.picked.clear();
                    }
                    if idle_clicked {
                        self.board.confirm_archive_idle(idle_archive, excluded);
                    }
                    if archive_page {
                        self.open(Page::Archive);
                    }
                    if new_clicked {
                        self.open_new_session_entry(ui);
                    }
                }
            });
        if let Some(page) = switch
            && self.page != page
        {
            self.open(page);
        }
    }

    pub fn overview(&mut self, ui: &mut Ui<'_>) {
        navigation::PopupScope::enter(ui, self.pane);
        let t = ui.theme();
        let compact = ui.available_width() < 560.;
        let online = !self.offline && !self.view.version.is_empty();
        let manage = online && self.view.role.can_run();
        let project = self.project.clone();
        let collapsed = self.collapsed;
        let pane = self.pane;
        let now = unix_now();
        self.board.prune_picked(&self.view);
        let mut intent = Intent::None;
        let mut new_project = None;
        {
            let view = &self.view;
            let board = &mut self.board;
            ui.column()
                .fill()
                .p(if compact { 12. } else { 20. })
                .pt(8.)
                .gap(if compact { 8. } else { 10. })
                .children(|ui| {
                    if !view.projects.is_empty()
                        && (collapsed || pane != 0 || ui.window_size().0 < 875.)
                    {
                        let mut options = vec![(String::new(), "所有项目".to_owned())];
                        options.extend(
                            view.projects
                                .iter()
                                .map(|project| (project.id.clone(), project.title.clone())),
                        );
                        let mut chosen = project.clone();
                        if crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut chosen, &options).w_fill()
                        )
                        .changed()
                        {
                            new_project = Some(chosen);
                        }
                    }
                    let query = board.query.trim().to_lowercase();
                    let matching = board.visible_cards(view, &query, &project).len();
                    let filtered =
                        !query.is_empty() || !board.agent.is_empty() || board.filter != Scope::All;
                    board.controls(ui, view.project_agents(&project));
                    if board.overview_selecting {
                        let picked = board.picked_cards(view).len();
                        let stoppable_count = board.stoppable_cards(view).len();
                        ui.row()
                            .w_fill()
                            .gap(8.)
                            .items_center()
                            .px(10.)
                            .py(6.)
                            .rounded(9.)
                            .bg(blue_soft(t.is_dark()))
                            .children(|ui| {
                                ui.text(format!("选了 {picked} 件"))
                                    .font_medium()
                                    .text_size(12.);
                                if ui
                                    .button("全选当前结果")
                                    .small()
                                    .outline()
                                    .disabled(matching == 0)
                                    .clicked()
                                {
                                    for card in board.visible_cards(view, &query, &project) {
                                        board.picked.insert(card.session.id.clone());
                                    }
                                }
                                if ui
                                    .button("清空")
                                    .small()
                                    .ghost()
                                    .disabled(picked == 0)
                                    .clicked()
                                {
                                    board.picked.clear();
                                }
                                ui.spacer();
                                if ui
                                    .button(format!("停止 {stoppable_count} 件"))
                                    .small()
                                    .outline()
                                    .disabled(stoppable_count == 0 || !manage)
                                    .clicked()
                                {
                                    board.confirm_batch_stop(view);
                                }
                                if ui
                                    .button(format!("归档 {picked} 件"))
                                    .small()
                                    .primary()
                                    .disabled(picked == 0 || !manage)
                                    .clicked()
                                {
                                    board.confirm_archive_picked(view);
                                }
                                if ui.button("完成").small().ghost().clicked() {
                                    board.overview_selecting = false;
                                    board.picked.clear();
                                }
                            });
                    }
                    board.waiting_panel(ui, view, &project, &query, online, &mut intent);
                    let force_expanded = board.filtering(&query, &project);
                    let rows = board.rows(view, &query, &project);
                    if rows.is_empty() {
                        if filtered {
                            panel(ui, |ui| {
                                ui.row().gap(12.).w_fill().items_center().children(|ui| {
                                    tile(ui, I::Filter, t.accent);
                                    ui.text("没有匹配的会话").w_fill().muted();
                                    if ui.button("清除筛选").outline().small().clicked() {
                                        board.query.clear();
                                        board.agent.clear();
                                        board.filter = Scope::All;
                                    }
                                });
                            });
                        } else {
                            empty(
                                ui,
                                I::Check,
                                "现在都很安静",
                                "当前没有运行中或等待处理的会话",
                            );
                        }
                    } else {
                        let dark = t.is_dark();
                        let narrow = ui.available_width() < 520.;
                        let hover = hover_bg(dark);
                        ui.list(rows.len())
                            .row_height(40.)
                            .fill()
                            .show(|ui, index| match &rows[index] {
                                Row::Group {
                                    key,
                                    title,
                                    count,
                                    waiting,
                                    collapsed,
                                } => {
                                    let mut clicked = false;
                                    ui.key(("overview-group", key.as_str()), |ui| {
                                        let (_, response) = ui
                                            .row()
                                            .w_fill()
                                            .h(40.)
                                            .px(8.)
                                            .gap(6.)
                                            .items_center()
                                            .rounded(8.)
                                            .hover(move |s| s.bg(hover))
                                            .children_with_response(|ui| {
                                                ui.icon(if *collapsed {
                                                    I::ChevronRight
                                                } else {
                                                    I::ChevronDown
                                                })
                                                .size(14.)
                                                .text_color(t.muted_foreground);
                                                ui.text(title)
                                                    .text_size(12.5)
                                                    .font_semibold()
                                                    .truncate()
                                                    .tooltip(title);
                                                if *collapsed && *waiting > 0 {
                                                    ui.text(format!("{waiting} 件等你"))
                                                        .text_size(12.)
                                                        .font_medium()
                                                        .text_color(attention(dark));
                                                } else {
                                                    ui.text(count.to_string())
                                                        .text_size(12.)
                                                        .muted();
                                                }
                                            });
                                        if response.hovered() {
                                            ui.set_cursor(cpui::CursorIcon::Pointer);
                                        }
                                        clicked = response.clicked();
                                    });
                                    if clicked
                                        && !force_expanded
                                        && !board.collapsed_groups.remove(key.as_str())
                                    {
                                        board.collapsed_groups.insert(key.clone());
                                    }
                                }
                                Row::Session(card) => {
                                    session_row(ui, board, card, manage, narrow, now, &mut intent)
                                }
                            });
                    }
                });
        }
        if let Some(project) = new_project {
            self.select_project(project);
        }
        self.handle_activity(intent, compact);
    }

    pub(crate) fn board_dialogs(&mut self, ui: &mut Ui<'_>) {
        self.confirm_dialog(ui);
        self.later_custom_dialog(ui);
    }

    fn confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(confirm) = self.board.confirm.clone() else {
            return;
        };
        let online = !self.offline && !self.view.version.is_empty();
        let allowed = online && self.view.role.can_run();
        let pane = self.pane;
        let mut call = None;
        let mut archive_idle = None;
        let mut cancel_batch: Option<(Vec<(String, String)>, usize)> = None;
        let mut cancel_batch_stale = None;
        let mut archive_picked: Option<(Vec<String>, usize)> = None;
        let mut archive_picked_stale = None;
        let mut delete: Option<String> = None;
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
                    crate::navigation::PopupScope::open(ui);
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
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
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
                    crate::navigation::PopupScope::open(ui);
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
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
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
            Confirmation::ArchiveIdle { sessions, excluded } => {
                let key = ("overview-archive-idle", pane);
                ui.open_dialog(key);
                let current = sessions
                    .iter()
                    .all(|(session, _)| archive_matches_snapshot(&self.view, session));
                let confirmable = allowed && !sessions.is_empty();
                ui.dialog(key).title("批量归档空闲会话").children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    let t = ui.theme();
                    ui.text(format!(
                        "将归档 {} 个空闲会话，排除 {excluded} 个非空闲会话。",
                        sessions.len()
                    ))
                    .w_fill();
                    if !sessions.is_empty() {
                        let mut titles = sessions
                            .iter()
                            .take(5)
                            .map(|(_, title)| format!("“{title}”"))
                            .collect::<Vec<_>>()
                            .join("、");
                        if sessions.len() > 5 {
                            titles.push_str(&format!(" 等 {} 个", sessions.len()));
                        }
                        ui.text(titles).text_sm().muted().w_fill();
                    }
                    ui.text("归档后将取消置顶、禁用 routines，并可在归档页恢复。")
                        .w_fill();
                    if !allowed {
                        ui.text("当前角色或连接状态不允许归档会话。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if !current {
                        ui.text("有目标会话已归档、移除或不再空闲；确认将取消整批操作并刷新。")
                            .w_fill()
                            .text_color(t.warning);
                    }
                    ui.text("服务器还会逐项校验会话空闲状态，以及 worktree 会话的终端是否已关闭。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui
                            .button("确认归档")
                            .primary()
                            .disabled(!confirmable)
                            .clicked()
                        {
                            if current {
                                archive_idle = Some(sessions.clone());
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
            Confirmation::StopBatch { targets, skipped } => {
                let key = ("overview-stop-batch", pane);
                ui.open_dialog(key);
                let still: Vec<(String, String)> = targets
                    .iter()
                    .filter(|(session, task, _)| stop_matches_snapshot(&self.view, session, task))
                    .map(|(session, task, _)| (session.clone(), task.clone()))
                    .collect();
                let stale_targets = targets.len() - still.len();
                let confirmable = allowed && !targets.is_empty();
                ui.dialog(key).title("批量停止任务").children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    let t = ui.theme();
                    ui.text(format!("将停止 {} 个运行中的任务。", targets.len()))
                        .w_fill();
                    if *skipped > 0 {
                        ui.text(format!("已跳过 {skipped} 个非运行会话。"))
                            .text_sm()
                            .muted()
                            .w_fill();
                    }
                    let mut titles = targets
                        .iter()
                        .take(5)
                        .map(|(_, _, title)| format!("“{title}”"))
                        .collect::<Vec<_>>()
                        .join("、");
                    if targets.len() > 5 {
                        titles.push_str(&format!(" 等 {} 个", targets.len()));
                    }
                    ui.text(titles).text_sm().muted().w_fill();
                    ui.text("已产生的文件改动会保留；排队任务会保留，是否继续由队列状态决定。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    if !allowed {
                        ui.text("当前角色或连接状态不允许停止任务。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if stale_targets > 0 {
                        ui.text(format!(
                            "有 {stale_targets} 个任务已变化或结束，确认时将跳过这些项。"
                        ))
                        .w_fill()
                        .text_color(t.warning);
                    }
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui
                            .button("确认停止")
                            .danger()
                            .disabled(!confirmable)
                            .clicked()
                        {
                            if still.is_empty() {
                                cancel_batch_stale = Some(targets.len());
                            } else {
                                cancel_batch = Some((still.clone(), *skipped + stale_targets));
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
            Confirmation::ArchivePicked {
                sessions,
                excluded_workflows,
            } => {
                let key = ("overview-archive-picked", pane);
                ui.open_dialog(key);
                let still: Vec<(String, String)> = sessions
                    .iter()
                    .filter(|(session, _)| archive_picked_matches_snapshot(&self.view, session))
                    .cloned()
                    .collect();
                let stale_targets = sessions.len() - still.len();
                let confirmable = allowed && !sessions.is_empty();
                ui.dialog(key).title("批量归档会话").children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    let t = ui.theme();
                    ui.text(format!(
                        "将归档 {} 个会话，排除 {excluded_workflows} 个仍有活动工作流的会话。",
                        sessions.len()
                    ))
                    .w_fill();
                    let mut titles = sessions
                        .iter()
                        .take(5)
                        .map(|(_, title)| format!("“{title}”"))
                        .collect::<Vec<_>>()
                        .join("、");
                    if sessions.len() > 5 {
                        titles.push_str(&format!(" 等 {} 个", sessions.len()));
                    }
                    ui.text(titles).text_sm().muted().w_fill();
                    ui.text("归档后将取消置顶、禁用 routines，并可在归档页恢复。")
                        .w_fill();
                    if !allowed {
                        ui.text("当前角色或连接状态不允许归档会话。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if stale_targets > 0 {
                        ui.text(format!(
                            "有 {stale_targets} 个目标会话状态已变化，确认时将跳过。"
                        ))
                        .w_fill()
                        .text_color(t.warning);
                    }
                    ui.text("服务器还会逐项校验会话状态，仍有任务、审批或 worktree 终端的会话可能失败。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui
                            .button("确认归档")
                            .primary()
                            .disabled(!confirmable)
                            .clicked()
                        {
                            if still.is_empty() {
                                archive_picked_stale = Some(sessions.len());
                            } else {
                                archive_picked = Some((
                                    still.iter().map(|(session, _)| session.clone()).collect(),
                                    stale_targets,
                                ));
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
            Confirmation::Delete { session, title } => {
                let key = ("overview-delete", pane);
                ui.open_dialog(key);
                let current = self.view.sessions.iter().find(|s| s.id == *session);
                let exists = current.is_some();
                let can_purge = online && self.view.role == aster_protocol::Role::Admin;
                let idle = self
                    .view
                    .cards
                    .iter()
                    .find(|card| card.session.id == *session)
                    .is_none_or(clearly_idle);
                let confirmable = can_purge && exists && idle;
                ui.dialog(key).title("永久删除会话").children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    let t = ui.theme();
                    ui.text(format!("永久删除「{title}」？")).w_fill();
                    ui.text("将永久删除该会话及其子会话（如有）在 Aster 中的全部消息、任务、工具记录和产物记录，不会进入回收站。")
                        .w_fill();
                    ui.text("此操作不可恢复，不会删除磁盘上的项目文件。")
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                    if !can_purge {
                        ui.text("永久删除仅限管理员角色执行，且需保持主机连接在线。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if !exists {
                        ui.text("会话已不存在或已被移除，请刷新后再试。")
                            .w_fill()
                            .text_color(t.warning);
                    } else if !idle {
                        ui.text(
                            "会话仍有运行或排队任务、待处理审批、提问或活动工作流，请先停止任务并处理完请求后再删除。",
                        )
                        .w_fill()
                        .text_color(t.warning);
                    }
                    ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                        if ui.button("取消").ghost().clicked() {
                            close = true;
                        }
                        if ui
                            .button("永久删除")
                            .danger()
                            .disabled(!confirmable)
                            .clicked()
                        {
                            if confirmable {
                                delete = Some(session.clone());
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
        if let Some((targets, skipped)) = cancel_batch {
            let count = targets.len();
            if self.dispatch(Action::CancelBatch(targets)) && skipped > 0 {
                self.notice = format!(
                    "已跳过 {skipped} 个状态已变化或非运行的任务，正在停止 {count} 个任务。"
                );
            }
        } else if let Some(total) = cancel_batch_stale {
            self.dispatch(Action::Refresh);
            if self.error.is_empty() {
                self.error = format!("任务状态已变化，已跳过全部 {total} 项并刷新最新状态。");
            }
        } else if let Some((sessions, skipped)) = archive_picked {
            let count = sessions.len();
            if self.dispatch(Action::ArchivePickedBatch(sessions)) && skipped > 0 {
                self.notice =
                    format!("已跳过 {skipped} 个状态已变化的会话，正在归档 {count} 个会话。");
            }
        } else if let Some(total) = archive_picked_stale {
            self.dispatch(Action::Refresh);
            if self.error.is_empty() {
                self.error = format!("目标会话状态已变化，已跳过全部 {total} 项并取消批量归档。");
            }
        } else if let Some(sessions) = archive_idle {
            self.dispatch(Action::ArchiveBatch(sessions));
        } else if let Some(session) = delete {
            self.run(Call::Purge { session });
        } else if let Some(call) = call {
            self.run(call);
        } else if stale {
            self.dispatch(Action::Refresh);
            if self.error.is_empty() {
                self.error = "会话或任务状态已变化，已取消操作并刷新最新状态。".into();
            }
        }
    }

    fn later_custom_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(custom) = self.board.later_custom.as_mut() else {
            return;
        };
        let key = ("inbox-later-custom", self.pane);
        let server_now = self.view.server_now;
        if !self.view.later || activity::find_notice(&self.view, custom.seq).is_none() {
            self.board.later_custom = None;
            return;
        }
        ui.open_dialog(key);
        let mut close = false;
        let mut submit = None;
        ui.dialog(key).title("自定义稍后时间").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let t = ui.theme();
            ui.text(format!("将通知 #{} 延后处理。", custom.seq))
                .w_fill();
            ui.text(
                "填写数值并选择单位（小时或天），最多 720 小时；到期后会重新出现在活跃收件箱。",
            )
            .text_sm()
            .muted()
            .w_fill();
            let entered = ui
                .text_input(&mut custom.hours)
                .placeholder("数值")
                .w_fill()
                .submitted();
            ui.tabs(&mut custom.unit, &activity::LaterUnit::ALL);
            ui.text(custom.unit.hint()).text_size(12.).muted().w_fill();
            match custom.preview(server_now) {
                Ok(deadline) => {
                    custom.error.clear();
                    ui.text(format!("到期时间：{deadline}"))
                        .text_size(12.)
                        .text_color(t.accent)
                        .w_fill();
                }
                Err(reason) => {
                    // Typed input is checked before any click; an empty form stays quiet.
                    if !custom.hours.trim().is_empty() || !custom.error.is_empty() {
                        custom.error = reason;
                    }
                    if !custom.error.is_empty() {
                        ui.text(&custom.error)
                            .text_size(12.)
                            .text_color(t.danger)
                            .w_fill();
                    }
                }
            }
            ui.row().w_fill().gap(8.).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() {
                    close = true;
                }
                if ui.button("确认稍后").primary().clicked() || entered {
                    match custom.validate(server_now) {
                        Ok(until) => submit = Some((custom.seq, until)),
                        Err(error) => custom.error = error,
                    }
                }
            });
        });
        if ui.dialog_dismissed(key) {
            close = true;
        }
        if close || submit.is_some() {
            ui.close_dialog(key);
        }
        if let Some((seq, until)) = submit {
            self.board.later_custom = None;
            self.write_notice_later(seq, Some(until));
        } else if close {
            self.board.later_custom = None;
        }
    }
}
