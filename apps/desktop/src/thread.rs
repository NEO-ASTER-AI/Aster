use super::*;
use crate::design::{empty, state};
use aster_protocol::BranchKind;

pub(crate) mod approval;
mod export;
pub(crate) mod find;
pub(crate) mod palette;
mod steps;
pub(crate) use steps::StepsMotion;
pub(crate) mod usage;
pub(crate) mod working;

const GRIP_HIT: f32 = 10.;
const GRIP_PILL_WIDTH: f32 = 3.;
const GRIP_PILL_HEIGHT: f32 = 40.;
const GRIP_PILL_INSET: f32 = 16.;
const GRIP_KEY_STEP: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ChatGripSide {
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct ChatWidthDrag {
    side: ChatGripSide,
    start_x: f32,
    start_width: f32,
}

#[derive(Clone, Copy)]
struct ChatGripLayout {
    center_x: f32,
    top: f32,
    height: f32,
    width: f32,
    most: f32,
}

fn clamp_chat_width(wanted: f32, available: f32) -> f32 {
    if !available.is_finite() || available <= 0. {
        return 0.;
    }
    wanted
        .clamp(crate::experience::MIN_CHAT_WIDTH.min(available), available)
        .round()
}

fn drag_chat_width(start_width: f32, available: f32, side: ChatGripSide, delta_x: f32) -> f32 {
    let sign = match side {
        ChatGripSide::Right => 1.,
        ChatGripSide::Left => -1.,
    };
    clamp_chat_width(start_width + 2. * sign * delta_x, available)
}

fn clamp_grip_offset(client_y: f32, top: f32, height: f32) -> f32 {
    if !client_y.is_finite() || !top.is_finite() || !height.is_finite() || height <= 0. {
        return 0.;
    }
    let half_track = (height / 2. - GRIP_PILL_HEIGHT / 2. - GRIP_PILL_INSET).max(0.);
    (client_y - (top + height / 2.))
        .clamp(-half_track, half_track)
        .round()
}

#[allow(clippy::too_many_arguments)]
fn highlight_text(
    ui: &mut Ui<'_>,
    text: &str,
    query: &str,
    active: Option<(usize, usize)>,
    normal_bg: cpui::Color,
    active_bg: cpui::Color,
    size: f32,
    line_height: f32,
    fill: bool,
) -> cpui::Response {
    let mut element = ui
        .rich_text::<()>(|t| {
            let mut cursor = 0usize;
            for (start, end) in find::find_ranges(text, query) {
                if start > cursor {
                    t.text(&text[cursor..start]);
                }
                let is_active = active == Some((start, end));
                if is_active {
                    t.text(&text[start..end]).bg(active_bg).underline();
                } else {
                    t.text(&text[start..end]).bg(normal_bg);
                }
                cursor = end;
            }
            if cursor < text.len() {
                t.text(&text[cursor..]);
            }
        })
        .text_size(size)
        .line_height(line_height)
        .selectable();
    if fill {
        element = element.w_fill();
    }
    element.response()
}

impl Desktop {
    pub(crate) fn open_find_in_session(&mut self) {
        if self.page != Page::Thread {
            self.open(Page::Thread);
        }
        self.thread_find_open = true;
        self.panel.find_focus = true;
    }

    pub fn thread(&mut self, ui: &mut Ui<'_>) {
        navigation::PopupScope::enter(ui, self.pane);
        let Some(session) = self.view.active.clone() else {
            if self.view.agents.is_empty() {
                if !self.view.version.is_empty() {
                    if self.provider_access().is_some() {
                        self.provider_welcome(ui);
                    } else {
                        empty(
                            ui,
                            I::Prompt,
                            "当前主机没有可用的 Agent",
                            "请检查主机上的 Agent 配置，或连接其他主机。",
                        );
                        if ui.button("电脑设置").primary().clicked() {
                            self.open_computers();
                        }
                    }
                } else if self.offline {
                    empty(ui, I::WifiOff, "主机未连接", "请检查服务地址和凭据。");
                } else if self.host.is_none() && self.actions.is_closed() {
                    empty(ui, I::Server, "尚未连接", "请在设置中选择要连接的电脑。");
                    if ui.button("电脑设置").primary().clicked() {
                        self.open_computers();
                    }
                } else {
                    empty(ui, I::Sync, "正在加载工作区", "正在获取 Agent 和会话状态。");
                }
                return;
            }
            self.home(ui);
            return;
        };
        let main_width = ui.available_width();
        let narrow = self.pane != 0 || main_width < 650.;
        let dark = ui.theme().is_dark();
        let available = self.view.workspace_available(&session);
        if self
            .reveal_turn
            .as_ref()
            .is_some_and(|(id, _)| id == &session.id)
        {
            self.panel.activate_chat();
        }
        ui.column()
            .fill()
            .bg(design::app_bg(dark))
            .px(if narrow { 12 } else { 18 })
            .pt(if self.dense { 5 } else { 12 })
            .pb(if self.dense {
                5
            } else if narrow {
                12
            } else {
                22
            })
            .gap(10)
            .children(|ui| {
                if session.archived {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.icon(I::Archive).size(16);
                        ui.text("已归档 · 只读").muted().w_fill();
                        if self.view.role.can_run() && ui.button("恢复会话").clicked() {
                            self.run(Call::Archive {
                                session: session.id.clone(),
                                archived: false,
                            });
                        }
                    });
                } else if !available {
                    ui.text("此会话的项目或 Agent 当前不可用。")
                        .muted()
                        .text_sm();
                }
                self.approvals(ui);
                self.chat_body(ui, &session, narrow);
            });
        self.reply_link_dialog(ui);
        self.thread_escape_key(ui, &session);
    }

    fn thread_escape_key(&mut self, ui: &mut Ui<'_>, session: &Session) {
        // CPUI claims Escape for popovers, menus, sheets and dialogs (across passes
        // as well as within this one). Never compete with those, the settings modal,
        // or an IME that is still composing.
        if !ui.input().preedit.is_empty()
            || self.settings_open
            || self.page == Page::Settings
            || !ui.key_pressed(cpui::Key::Escape)
            || (self.split_active
                && !self
                    .composer
                    .input
                    .as_ref()
                    .is_some_and(|input| input.focused())
                && !self.pointer_in_pane(ui))
        {
            return;
        }
        if self.thread_find_open {
            if ui.take_key(cpui::Key::Escape) {
                self.thread_find_open = false;
                self.panel.find_focus = false;
                ui.clear_focus();
            }
            return;
        }
        if let Some(target) = approval::escape_target(&self.view, &session.id, self.review_index) {
            let call = Call::Decide {
                id: target.id,
                allow: false,
            };
            let pressed = ui.take_key(cpui::Key::Escape);
            if pressed
                && target.can_reject_once
                && !self.offline
                && self.pending_acp.is_none()
                && self.view.role.permits(&call)
            {
                self.run(call);
            }
            // A pending approval owns this layer: an unauthorized or unsupported
            // rejection must not fall through into cancelling the running task.
            return;
        }
        let running = self.view.cards.iter().find(|card| {
            card.session.id == session.id && card.state == "running" && card.current_task.is_some()
        });
        let Some(task_id) = running.and_then(|card| card.current_task.clone()) else {
            return;
        };
        let cancel = Call::Cancel {
            id: task_id.clone(),
        };
        if self.view.role.permits(&cancel) && ui.take_key(cpui::Key::Escape) {
            // Reuse the existing snapshot-checked confirmation flow so a stale card
            // cannot cancel a queued or replacement task.
            self.board
                .confirm_stop(session.id.clone(), task_id, session.title.clone());
        }
    }

    fn chat_body(&mut self, ui: &mut Ui<'_>, session: &Session, narrow: bool) {
        let dark = ui.theme().is_dark();
        let pad = if narrow { 0. } else { 20. };
        let most = (ui.available_width() - pad * 2.).max(0.);
        let experience = self.experience();
        let max = if experience.chat_width > 0 {
            clamp_chat_width(experience.chat_width as f32, most)
        } else if experience.wide_chat {
            most.clamp(240., 1040.)
        } else {
            Self::conversation_width(ui)
        };
        let column = ui
            .column()
            .fill()
            .items_center()
            .bg(design::app_bg(dark))
            .children(|ui| {
                ui.column()
                    .fill()
                    .max_w(max + pad * 2.)
                    .px(pad)
                    .gap(if self.dense { 3 } else { 9 })
                    .children_with_response(|ui| {
                        let found = if self.thread_find_open {
                            self.search_marker = None;
                            self.find_bar(ui, session)
                        } else {
                            self.highlighted_search(ui, &session.id)
                        };
                        self.conversation(ui, session, narrow, found);
                    })
                    .1
            });
        if !narrow && most > crate::experience::MIN_CHAT_WIDTH {
            self.chat_width_grips(ui, column.rect(), pad, most);
        }
    }

    fn chat_width_grips(&mut self, ui: &mut Ui<'_>, rect: cpui::Rect, pad: f32, most: f32) {
        let width = (rect.w - pad * 2.).max(0.);
        let mut drag = ui.local("chat-width-drag", || None::<ChatWidthDrag>);
        let center_y = rect.y;
        let height = rect.h;
        self.chat_width_grip(
            ui,
            ChatGripSide::Left,
            ChatGripLayout {
                center_x: rect.x + pad / 2.,
                top: center_y,
                height,
                width,
                most,
            },
            &mut drag,
        );
        self.chat_width_grip(
            ui,
            ChatGripSide::Right,
            ChatGripLayout {
                center_x: rect.right() - pad / 2.,
                top: center_y,
                height,
                width,
                most,
            },
            &mut drag,
        );
        ui.local_mut(
            "chat-width-drag",
            || None::<ChatWidthDrag>,
            |kept| {
                *kept = drag;
            },
        );
    }

    fn chat_width_grip(
        &mut self,
        ui: &mut Ui<'_>,
        side: ChatGripSide,
        geo: ChatGripLayout,
        drag: &mut Option<ChatWidthDrag>,
    ) {
        let ChatGripLayout {
            center_x,
            top,
            height,
            width,
            most,
        } = geo;
        let x = center_x - GRIP_HIT / 2.;
        let pointer = ui.pointer();
        let dragging_this = drag.is_some_and(|d| d.side == side);
        let label = match side {
            ChatGripSide::Left => "会话宽度调节（左侧）",
            ChatGripSide::Right => "会话宽度调节（右侧）",
        };
        let response = ui
            .overlay(cpui::Place::At(x, top))
            .w(GRIP_HIT)
            .h(height)
            .p(0)
            .children(|ui| {
                ui.canvas(GRIP_HIT, height)
                    .track_pointer()
                    .keys(&[cpui::Key::Left, cpui::Key::Right, cpui::Key::Home])
                    .rounded(3)
                    .aria_role(cpui::accesskit::Role::Splitter)
                    .aria_label(label)
                    .aria_range(
                        f64::from(width),
                        f64::from(crate::experience::MIN_CHAT_WIDTH.min(most)),
                        f64::from(most),
                    )
                    .paint(move |p| {
                        let r = p.response();
                        if !(r.hovered() || r.pressed() || r.focused() || dragging_this) {
                            return;
                        }
                        let offset_y = if r.hovered() || r.pressed() {
                            pointer.map_or(0., |(_, py)| clamp_grip_offset(py, top, height))
                        } else {
                            0.
                        };
                        let (w, h) = p.size();
                        let dragging = r.pressed() || dragging_this;
                        let (line_color, pill_color) = {
                            let t = p.theme();
                            (
                                t.border_strong.alpha(0.55),
                                t.muted_foreground.alpha(if dragging { 0.9 } else { 0.6 }),
                            )
                        };
                        p.rect(
                            cpui::Rect::new((w - 1.) / 2., 12., 1., (h - 24.).max(0.)),
                            line_color,
                        );
                        p.rounded(
                            cpui::Rect::new(
                                (w - GRIP_PILL_WIDTH) / 2.,
                                (h - GRIP_PILL_HEIGHT) / 2. + offset_y,
                                GRIP_PILL_WIDTH,
                                GRIP_PILL_HEIGHT,
                            ),
                            GRIP_PILL_WIDTH / 2.,
                            pill_color,
                        );
                    })
            });

        if response.double_clicked() {
            *drag = None;
            self.set_chat_width(0.);
        } else if response.pressed() {
            let current = match *drag {
                Some(d) if d.side == side => d,
                _ => {
                    let start = ChatWidthDrag {
                        side,
                        start_x: ui.pointer().map_or(center_x, |p| p.0),
                        start_width: width,
                    };
                    *drag = Some(start);
                    start
                }
            };
            if let Some((px, _)) = pointer {
                self.set_chat_width(drag_chat_width(
                    current.start_width,
                    most,
                    side,
                    px - current.start_x,
                ));
            }
        } else if drag.is_some_and(|d| d.side == side) {
            *drag = None;
        }

        if ui.key_pressed_on(&response, cpui::Key::Home) {
            *drag = None;
            self.set_chat_width(0.);
        } else {
            let step = GRIP_KEY_STEP * if ui.input().shift { 4. } else { 1. };
            let mut delta = 0.;
            if ui.key_pressed_on(&response, cpui::Key::Left) {
                delta -= step;
            }
            if ui.key_pressed_on(&response, cpui::Key::Right) {
                delta += step;
            }
            if delta != 0. {
                let outward = match side {
                    ChatGripSide::Right => delta,
                    ChatGripSide::Left => -delta,
                };
                self.set_chat_width(clamp_chat_width(width + outward, most));
            }
        }
        if response.hovered() || response.pressed() {
            ui.set_cursor(cpui::CursorIcon::ResizeColumn);
        }
        ui.tooltip(&response, "拖动调整会话宽度 · 双击恢复预设 · 方向键微调");
    }

    fn conversation(
        &mut self,
        ui: &mut Ui<'_>,
        session: &Session,
        narrow: bool,
        found: Option<find::MessageMatch>,
    ) {
        let can_compose =
            self.view.role.can_run() && !session.archived && self.view.workspace_available(session);
        if can_compose {
            let (opened, action) = self.composer.review(ui, &self.view, session, self.offline);
            if let Some(call) = action {
                self.run(call)
            }
            if opened {
                return;
            }
        }
        let find_query = if self.thread_find_open {
            self.thread_find_query.clone()
        } else {
            String::new()
        };
        let find_hits = if find_query.trim().is_empty() {
            Vec::new()
        } else {
            find::find_occurrences(&self.view.history, &find_query)
        };
        let active_hit_index =
            (!find_hits.is_empty()).then(|| self.thread_find_index.min(find_hits.len() - 1));
        let active_hit = active_hit_index.map(|index| (index, find_hits[index]));
        let submitted = match &self.pending {
            Some(Call::Submit { session: s, id, .. })
            | Some(Call::SubmitWithOptions { session: s, id, .. })
            | Some(Call::Compose { session: s, id, .. })
                if s == &session.id =>
            {
                Some(id.clone())
            }
            _ => None,
        };
        let pending_elapsed = self.working_clocks.pending_elapsed(
            ui.elapsed(),
            submitted.as_deref(),
            !self.offline && self.error.is_empty(),
            &self.view.history,
        );
        let local_send_landed = ui.key(("thread-local-send", &session.id), |ui| {
            ui.local_mut("turn-ids", Vec::<String>::new, |ids: &mut Vec<String>| {
                if let Some(id) = submitted
                    && !ids.contains(&id)
                {
                    ids.push(id);
                }
                if ids.len() > 16 {
                    ids.drain(..ids.len() - 16);
                }
                let landed = ids
                    .iter()
                    .any(|id| self.view.history.iter().any(|t| &t.id == id));
                ids.retain(|id| !self.view.history.iter().any(|t| &t.id == id));
                landed
            })
        });
        if self.view.history.is_empty() {
            self.prompt_hint(ui, &session.agent);
            if let Some(elapsed_ms) = pending_elapsed {
                ui.key("pending-working-status", |ui| {
                    ui.column().w_fill().px(4).pt(8).children(|ui| {
                        working::show(ui, working::Phase::Working, elapsed_ms);
                    });
                });
            }
        } else {
            // Chat turns vary from a few lines to full code/diff blocks (hundreds of px).
            // Virtual lists with a small estimated row height misplace appended turns; a real
            // scroll container with sticky-end tracking lays out every turn at its true height.
            ui.key(&session.id, |ui| {
                let reveal_index = self.reveal_turn.as_ref().and_then(|(id, task)| {
                    if id == &session.id {
                        self.view.history.iter().position(|t| &t.id == task)
                    } else {
                        None
                    }
                });
                let mut reveal_response = None;
                let (_, area) = ui
                    .scroll()
                    .w_fill()
                    .fill()
                    .stick_to_end()
                    .children_with_response(|ui| {
                        for i in 0..self.view.history.len() {
                            let selected =
                                found.filter(|hit| hit.turn_index == i).map(|hit| hit.reply);
                            let (marker, row) = ui.column().w_fill().children_with_response(|ui| {
                                self.turn(
                                    ui,
                                    session,
                                    i,
                                    narrow,
                                    selected,
                                    &find_hits,
                                    active_hit,
                                    &find_query,
                                )
                            });
                            if Some(i) == reveal_index {
                                reveal_response = Some(marker.unwrap_or(row));
                            }
                        }
                        if let Some(elapsed_ms) = pending_elapsed {
                            ui.key("pending-working-status", |ui| {
                                ui.column()
                                    .w_fill()
                                    .px(if narrow { 2 } else { 4 })
                                    .pt(4)
                                    .children(|ui| {
                                        working::show(ui, working::Phase::Working, elapsed_ms);
                                    });
                            });
                        }
                    });
                if let Some(row) = reveal_response {
                    ui.scroll_into_view(&row);
                    self.reveal_turn = None;
                } else if local_send_landed {
                    // A locally sent turn reached the thread; follow it even if the user had
                    // scrolled up, so they land on their new turn.
                    self.reveal_turn = None;
                    ui.scroll_to_end(&area);
                } else if self
                    .reveal_turn
                    .as_ref()
                    .is_some_and(|(id, _)| id == &session.id)
                    && reveal_index.is_none()
                {
                    // Target turn is already gone (e.g. rewound); do not keep retrying forever.
                    self.reveal_turn = None;
                }
                if !ui.is_scrolled_to_end(&area) {
                    const JUMP_WIDTH: f32 = 116.;
                    let rect = area.rect();
                    let x = rect.x + (rect.w - JUMP_WIDTH).max(0.0) / 2.;
                    let y = (rect.bottom() - 44.).max(rect.y);
                    // Floating pill: it never takes flex space away from history or composer.
                    let clicked = ui
                        .overlay(cpui::Place::At(x, y))
                        .w(JUMP_WIDTH)
                        .p(0)
                        .children(|ui| {
                            ui.button("回到最新")
                                .small()
                                .primary()
                                .icon(I::ArrowDown)
                                .w_fill()
                                .tooltip("回到最新回合")
                                .clicked()
                        });
                    if clicked {
                        ui.scroll_to_end(&area);
                    }
                }
            });
        }
        if can_compose {
            self.compose(ui, Some(session), narrow);
        } else if !self.view.role.can_run() {
            label(ui, "当前设备仅有查看权限");
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn turn(
        &mut self,
        ui: &mut Ui<'_>,
        session: &Session,
        i: usize,
        narrow: bool,
        selected: Option<bool>,
        find_hits: &[find::FindHit],
        active_hit: Option<(usize, find::FindHit)>,
        find_query: &str,
    ) -> Option<cpui::Response> {
        let mut marker = None;
        let t = ui.theme();
        let dark = t.is_dark();
        let find_active = !find_query.trim().is_empty();
        let prompt_ranges = if find_active {
            find::find_ranges(&self.view.history[i].prompt, find_query)
        } else {
            Vec::new()
        };
        let prompt_active = active_hit
            .and_then(|(_, hit)| (hit.turn_index == i && !hit.reply).then_some(hit.range));
        let reply_hits = find_hits
            .iter()
            .filter(|hit| hit.turn_index == i && hit.reply)
            .count();
        let mut command = None;
        let mut edit = None;
        let mut clicked_link = None;
        let mut show_files: Option<String> = None;
        let mut copy_to_draft: Option<String> = None;
        let can_reedit = self.can_rewind_turn(&self.view.history[i].id);
        let task = &self.view.history[i];
        let formatted = self.view.formatted.get(i);
        let turn_changes = changes::available(&self.view);
        let changes_label =
            changes::turn_changes_label(self.file_history.as_ref(), &session.id, &task.id);
        ui.key(&task.id, |ui| {
            ui.column()
                .w_fill()
                .gap(12)
                .py(6)
                .px(if narrow { 2 } else { 4 })
                .children(|ui| {
                    let max_w = (ui.available_width() * 0.80).clamp(200., 640.);
                    ui.row().w_fill().justify_end().children(|ui| {
                        ui.column()
                            .max_w(max_w)
                            .items_end()
                            .gap(6)
                            .children(|ui| {
                                self.composer.history(ui, task);
                                ui.column()
                                    .px(14)
                                    .py(8)
                                    .gap(4)
                                    .bg(if selected == Some(false) { t.accent.alpha(0.15) } else { design::chip_bg(dark) })
                                    .rounded(12)
                                    .children(|ui| {
                                        let r = if find_active && !prompt_ranges.is_empty() {
                                            highlight_text(
                                                ui,
                                                &task.prompt,
                                                find_query,
                                                prompt_active,
                                                t.warning.alpha(0.30),
                                                t.accent.alpha(0.45),
                                                14.,
                                                22.,
                                                false,
                                            )
                                        } else {
                                            ui.text(&task.prompt)
                                                .text_size(14.)
                                                .line_height(22.)
                                                .selectable().response()
                                        };
                                        if selected == Some(false) { marker = Some(r); }
                                    });
                                let mut muted = t;
                                muted.foreground = t.muted_foreground;
                                ui.with_theme(muted, |ui| {
                                    ui.row()
                                        .w_fill()
                                        .justify_end()
                                        .gap(2)
                                        .items_center()
                                        .children(|ui| {
                                            if icon(ui, "复制问题", I::Copy) {
                                                ui.copy_text(&task.prompt);
                                            }
                                            if self.view.role.can_run() && task.state == "queued" {
                                                if icon(ui, "修改排队内容", I::Edit) {
                                                    edit = Some((
                                                        task.id.clone(),
                                                        task.prompt.clone(),
                                                    ));
                                                }
                                                if icon(ui, "排到最前", I::ArrowUp) {
                                                    command = Some(Call::Prioritize {
                                                        id: task.id.clone(),
                                                        interrupt: false,
                                                    });
                                                }
                                                if icon(
                                                    ui,
                                                    "停止当前轮并立即发送",
                                                    I::FastForward,
                                                ) {
                                                    command = Some(Call::Prioritize {
                                                        id: task.id.clone(),
                                                        interrupt: true,
                                                    });
                                                }
                                            }
                                            if self.view.role.can_run()
                                                && !session.archived
                                                && !task.prompt.trim().is_empty()
                                                && icon(ui, "复制到输入框", I::ArrowDown)
                                            {
                                                copy_to_draft = Some(task.prompt.clone());
                                            }
                                            let reedit_button = ui
                                                .button("从这里重新编辑")
                                                .small()
                                                .ghost()
                                                .icon(I::Undo)
                                                .icon_only()
                                                .aria_label("从这里重新编辑")
                                                .tooltip(crate::rewind::reedit_tooltip(can_reedit));
                                            if reedit_button
                                                .disabled(!can_reedit)
                                                .clicked()
                                            {
                                                command = Some(Call::RewindTurns {
                                                    session: session.id.clone(),
                                                    task: task.id.clone(),
                                                });
                                            }
                                            if self.view.fork_at && self.view.role.can_run()
                                                && !self.offline && !session.archived && task.state == "completed"
                                                && self.view.workspace_available(session)
                                                && ui.button("从此轮分支").small().ghost().icon(I::GitFork).icon_only()
                                                    .tooltip("复制截至此轮的已完成对话，共用当前工作目录，不回退文件。").clicked()
                                            {
                                                command = Some(Call::ForkAt {
                                                    session: session.id.clone(),
                                                    task: task.id.clone(),
                                                    title: format!("{} · 分支", &session.title[..session.title.floor_char_boundary(500)]),
                                                });
                                            }
                                        });
                                });
                            });
                    });
                    crate::composer::receipts(ui, task);
                    ui.column()
                        .w_fill()
                        .gap(10)
                        .px(if narrow { 0 } else { 2 })
                        .children(|ui| {
                            ui.row().w_fill().gap(7).items_center().children(|ui| {
                                let agent_icon = ui.image(logo()).size(16, 16).alt("Agent").response();
                                if selected == Some(true) {
                                    marker = Some(agent_icon);
                                    badge(ui, "查找匹配", t.accent);
                                }
                                state(ui, crate::design::turn_state(task));
                                if find_active && reply_hits > 0 && selected != Some(true) {
                                    badge(ui, &format!("{reply_hits} 处匹配"), t.muted_foreground);
                                }
                                if self.view.role.can_run()
                                    && matches!(task.state.as_str(), "running" | "queued")
                                    && icon(ui, "停止任务", I::Stop)
                                {
                                    command = Some(Call::Cancel {
                                        id: task.id.clone(),
                                    });
                                }
                                if !task.output.is_empty() && icon(ui, "复制回复", I::Copy)
                                {
                                    ui.copy_text(&task.output);
                                }
                            });
                            if steps::show(
                                ui,
                                task,
                                &mut self.panel.tool_expanded,
                                &self.panel.timeline_motion,
                            ) {
                                self.panel.progress_task = Some(task.id.clone());
                                ui.open_dialog(("progress", self.pane));
                            }
                            crate::composer::question_receipts(ui, task);
                            if let Some(doc) = formatted {
                                let active = active_hit.and_then(|(index, hit)| {
                                    (hit.turn_index == i && hit.reply).then(|| find::local_occurrence(find_hits, index))
                                });
                                clicked_link = doc.show_reply(ui, find_query, active);
                            } else if find_active
                                && !find::find_ranges(&task.output, find_query).is_empty()
                            {
                                let active_range = active_hit.and_then(|(_, hit)| {
                                    (hit.turn_index == i && hit.reply).then_some(hit.range)
                                });
                                let _ = highlight_text(
                                    ui,
                                    &task.output,
                                    find_query,
                                    active_range,
                                    t.warning.alpha(0.30),
                                    t.accent.alpha(0.45),
                                    14.,
                                    22.,
                                    true,
                                );
                            } else {
                                ui.text(&task.output).w_fill().selectable();
                            }
                            usage::button(
                                ui,
                                task,
                                self.view
                                    .turn_usage
                                    .as_ref()
                                    .and_then(|usage| usage.get(&task.id)),
                            );
                            if let Some(err) = &task.error {
                                ui.text(err)
                                    .w_fill()
                                    .text_size(13.)
                                    .text_color(t.danger)
                                    .selectable();
                            }
                            if let Some(call) = approval::card(
                                ui,
                                &self.view,
                                session,
                                task,
                                &mut self.review_open,
                                self.offline || self.pending_acp.as_deref().is_some_and(|id| task.approval.as_deref() == Some(id)),
                            ) {
                                command = Some(call);
                            }
                            if turn_changes
                                && ui
                                    .button(&changes_label)
                                    .small()
                                    .ghost()
                                    .icon(I::FileDiff)
                                    .tooltip("查看本轮文件变更并申请恢复（恢复需要审批）")
                                    .clicked()
                            {
                                show_files = Some(task.id.clone());
                            }
                            if let Some(phase) = working::task_phase(task) {
                                let elapsed_ms = self.working_clocks.task_elapsed(task, ui.elapsed());
                                working::show(ui, phase, elapsed_ms);
                            }
                        });
                });
        });
        if let Some(call) = command {
            self.run(call);
        }
        if let Some(url) = clicked_link {
            self.follow_reply_link(ui, url);
        }
        if let Some(prompt) = copy_to_draft {
            self.copy_prompt_to_draft(&prompt);
            if let Some(response) = self.composer.input.as_ref() {
                ui.focus(response);
            }
        }
        if let Some(task_id) = show_files {
            self.show_task_changes(ui, &task_id);
        }
        if let Some((id, body)) = edit {
            self.edit_id = id;
            self.editing = body;
            ui.open_dialog(("edit-queued", self.pane));
        }
        marker
    }

    fn copy_prompt_to_draft(&mut self, prompt: &str) {
        if !self.view.role.can_run()
            || self
                .view
                .active
                .as_ref()
                .is_none_or(|session| session.archived)
            || prompt.trim().is_empty()
        {
            return;
        }
        match steps::append_draft(&self.draft, prompt, aster_plugin::MAX_INPUT) {
            Ok(next) => {
                self.draft = next;
                self.pending = None;
                self.panel.activate_chat();
                self.browser.side = false;
                self.open(Page::Thread);
            }
            Err(message) => self.error = message.into(),
        }
    }
    fn approvals(&mut self, ui: &mut Ui<'_>) {
        let inline: std::collections::BTreeSet<&str> = self
            .view
            .history
            .iter()
            .filter_map(|task| task.approval.as_deref())
            .collect();
        let pending: Vec<_> = self
            .view
            .approvals
            .iter()
            .filter(|a| a.state == "pending")
            .filter(|a| !(self.view.role.can_review() && inline.contains(a.id.as_str())))
            .collect();
        if pending.is_empty() {
            return;
        }
        let t = ui.theme();
        self.review_index = self.review_index.min(pending.len() - 1);
        let item = pending[self.review_index];
        let mut action = None;
        ui.column()
            .w_fill()
            .border(1, t.surface.mix(t.warning, 0.50))
            .bg(t.surface.mix(t.warning, 0.055))
            .rounded(11)
            .p(10)
            .gap(6)
            .children(|ui| {
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.icon(I::ShieldCheck).size(18).text_color(t.warning);
                    ui.text(format!(
                        "{}  ·  待审批 {} / {}",
                        match item.kind.as_str() {
                            "git" => "Git 操作",
                            "file_restore" => "恢复文件",
                            "turn_restore" => "恢复整轮文件",
                            "turn_checkpoint" => "同时恢复对话与文件",
                            "command" => "命令",
                            "workflow" => "工作流",
                            "mcp" => "MCP 工具调用",
                            _ => "文件变更",
                        },
                        self.review_index + 1,
                        pending.len()
                    ))
                    .font_semibold()
                    .text_color(t.warning)
                    .w_fill();
                    if pending.len() > 1 && icon(ui, "下一项", I::ChevronRight) {
                        self.review_index = (self.review_index + 1) % pending.len();
                    }
                    if self.view.role.can_review()
                        && icon(
                            ui,
                            "切换审批详情",
                            if self.review_open {
                                I::ChevronUp
                            } else {
                                I::ChevronDown
                            },
                        )
                    {
                        self.review_open = !self.review_open;
                    }
                });
                if self.view.role.can_review() && self.review_open {
                    let details = self.view.reviews.get(&item.id).unwrap_or(&item.details);
                    let height = (ui.window_size().1 * 0.20).clamp(76., 200.);
                    ui.key(&item.id, |ui| {
                        ui.scroll()
                            .h(height)
                            .w_fill()
                            .bg(t.surface)
                            .rounded(7)
                            .children(|ui| {
                                if matches!(item.kind.as_str(), "workflow" | "command" | "mcp") {
                                    ui.text(details).w_fill().selectable();
                                } else {
                                    for line in details.lines() {
                                        content::diff_line(ui, line);
                                    }
                                }
                            });
                    });
                    ui.row().w_fill().gap(8).children(|ui| {
                        if icon(ui, "复制完整请求", I::Copy) {
                            ui.copy_text(&item.details);
                        }
                        ui.spacer();
                        if ui
                            .button(if item.kind == "workflow" {
                                "拒绝继续"
                            } else {
                                "拒绝变更"
                            })
                            .small()
                            .outline()
                            .tooltip("拒绝（Esc）")
                            .clicked()
                        {
                            action = Some(Call::Decide {
                                id: item.id.clone(),
                                allow: false,
                            });
                        }
                        if ui.button("批准一次").small().primary().clicked() {
                            action = Some(Call::Decide {
                                id: item.id.clone(),
                                allow: true,
                            });
                        }
                    });
                }
            });
        if let Some(call) = action {
            self.run(call);
        }
    }

    fn progress_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("progress", self.pane);
        if self.panel.progress_task.is_none() {
            self.composer.progress_details(ui, &self.view);
            return;
        }
        if !ui.is_dialog_open(key) {
            self.panel.progress_task = None;
            return;
        }
        let Some(id) = self.panel.progress_task.clone() else {
            return;
        };
        let pane = self.pane;
        let Some(task) = self.view.history.iter().find(|task| task.id == id) else {
            ui.close_dialog(key);
            self.panel.progress_task = None;
            return;
        };
        steps::details_sheet(ui, pane, task);
        if !ui.is_dialog_open(key) || ui.dialog_dismissed(key) {
            self.panel.progress_task = None;
        }
    }

    pub fn dialogs(&mut self, ui: &mut Ui<'_>) {
        self.progress_dialog(ui);
        self.file_history_sheet(ui);
        ui.dialog(("new", self.pane))
            .title("新建会话")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                if self.view.agents.is_empty() {
                    ui.text("请先连接已配置 Agent 的服务器。");
                    return;
                }
                if self.can_register()
                    && ui
                        .button("打开项目目录")
                        .icon(I::FolderPlus)
                        .ghost()
                        .clicked()
                {
                    ui.close_dialog(("new", self.pane));
                    self.open_registration(ui);
                }
                if !self.view.projects.is_empty() {
                    let mut projects = vec![(String::new(), "Agent 默认目录")];
                    projects.extend(
                        self.view
                            .projects
                            .iter()
                            .map(|p| (p.id.clone(), p.title.as_str())),
                    );
                    label(ui, "项目");
                    let mut permissions = false;
                    ui.row().gap(6).items_center().w_fill().children(|ui| {
                        let _ = crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut self.new_project, &projects).w_fill()
                        );
                        if !self.offline
                            && self.view.can_edit_access(&self.new_project)
                            && ui
                                .button("项目权限")
                                .icon(I::Shield)
                                .small()
                                .ghost()
                                .clicked()
                        {
                            permissions = true;
                        }
                    });
                    if permissions {
                        self.edit_access(ui, self.new_project.clone(), true);
                    }
                }
                let agents = self.view.project_agents(&self.new_project);
                let Some(first) = agents.first() else {
                    ui.text("此项目暂无可用 Agent。").muted();
                    return;
                };
                if !agents.contains(&self.agent) {
                    self.agent.clone_from(first);
                }
                let options: Vec<_> = agents
                    .iter()
                    .map(|agent| (agent.clone(), agent.as_str()))
                    .collect();
                label(ui, "选择 Agent");
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.agent, &options).w_fill()
                );
                if self
                    .view
                    .agent_details
                    .iter()
                    .find(|a| a.name == self.agent)
                    .and_then(|a| a.runtime.as_ref())
                    .is_some_and(|s| !s.enabled)
                {
                    let warning = ui.theme().warning;
                    ui.text("此 Agent 已暂停。发送的消息将排队，恢复后开始执行。")
                        .text_sm()
                        .w_fill()
                        .text_color(warning);
                }
                label(ui, "会话标题（可选）");
                let enter = ui
                    .text_input(&mut self.title)
                    .autofocus()
                    .placeholder("留空则在发送首条消息时自动命名")
                    .w_fill()
                    .submitted();
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        ui.close_dialog(("new", self.pane));
                    }
                    let title = self.title.trim();
                    let ready = title.len() <= 512 && self.launch_prompt.is_none();
                    if (ui.button("创建会话").primary().disabled(!ready).clicked() || enter)
                        && ready
                    {
                        if title.is_empty() {
                            // No title: fall back to the home draft, which names the session
                            // from the first prompt when it is sent.
                            self.select(composer::NEW_SESSION.into());
                        } else {
                            self.run(Call::Create {
                                agent: self.agent.clone(),
                                title: title.into(),
                                project: (!self.new_project.is_empty())
                                    .then(|| self.new_project.clone()),
                            });
                        }
                        self.title.clear();
                        ui.close_dialog(("new", self.pane));
                    }
                });
            });
        self.command_palette(ui);
        self.export_result(ui);
        let Some(s) = self.view.active.clone() else {
            return;
        };
        let latest_reedit = self
            .view
            .history
            .last()
            .map(|task| (task.id.clone(), self.can_rewind_turn(&task.id)));
        ui.dialog(("session-actions", self.pane))
            .title("会话操作")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                if self.view.role.can_run() {
                    if ui.button("重命名").icon(I::Edit).w_fill().clicked() {
                        self.editing = s.title.clone();
                        ui.close_dialog(("session-actions", self.pane));
                        ui.open_dialog(("rename", self.pane));
                    }
                    if let Some((latest, allowed)) = &latest_reedit
                        && ui
                            .button("从这里重新编辑")
                            .icon(I::Undo)
                            .w_fill()
                            .disabled(!allowed)
                            .tooltip(crate::rewind::reedit_tooltip(*allowed))
                            .clicked()
                    {
                        self.run(Call::RewindTurns {
                            session: s.id.clone(),
                            task: latest.clone(),
                        });
                        ui.close_dialog(("session-actions", self.pane));
                    }
                    if changes::available(&self.view)
                        && ui
                            .button("文件变更历史")
                            .icon(I::FileDiff)
                            .w_fill()
                            .clicked()
                    {
                        ui.close_dialog(("session-actions", self.pane));
                        self.show_changes(ui, None);
                    }
                    if !s.archived
                        && self.view.workspace_available(&s)
                        && ui.button("复制会话").icon(I::GitFork).w_fill().clicked()
                    {
                        self.run(Call::Fork {
                            session: s.id.clone(),
                            title: format!(
                                "{} · 分支",
                                &s.title[..s.title.floor_char_boundary(500)]
                            ),
                        });
                        ui.close_dialog(("session-actions", self.pane));
                    }
                    if !s.archived
                        && self.view.workspace_available(&s)
                        && ui.button("分支与交接").icon(I::GitFork).w_fill().clicked()
                    {
                        self.editing.clear();
                        self.branch_prompt.clear();
                        ui.close_dialog(("session-actions", self.pane));
                        ui.open_dialog(("branch", self.pane));
                    }
                    if ui
                        .button(if s.archived {
                            "恢复会话"
                        } else {
                            "归档会话"
                        })
                        .icon(I::Archive)
                        .w_fill()
                        .clicked()
                    {
                        if s.archived {
                            self.run(Call::Archive {
                                session: s.id.clone(),
                                archived: false,
                            });
                        } else {
                            self.board.confirm_archive(s.id.clone(), s.title.clone());
                        }
                        ui.close_dialog(("session-actions", self.pane));
                    }
                }
                self.export_actions(ui, &s);
                if ui.button("复制会话 ID").icon(I::Copy).w_fill().clicked() {
                    ui.copy_text(&s.id);
                    ui.close_dialog(("session-actions", self.pane));
                }
                if self.pane == 0
                    && ui
                        .button("在新窗口中打开")
                        .icon(I::FloatingWindow)
                        .w_fill()
                        .clicked()
                {
                    self.detached = true;
                    ui.close_dialog(("session-actions", self.pane));
                }
            });
        ui.dialog(("rename", self.pane))
            .title("重命名会话")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                let submit = ui
                    .text_input(&mut self.editing)
                    .autofocus()
                    .w_fill()
                    .submitted();
                let raw = self.editing.clone();
                // Same trim and length rule as the sidebar rename dialog.
                let valid = navigation::rename_title(&raw).is_some();
                if (ui.button("保存名称").primary().disabled(!valid).clicked() || submit) && valid
                {
                    self.rename_session(&s.id, &raw);
                    ui.close_dialog(("rename", self.pane));
                }
            });
        ui.dialog(("edit-queued", self.pane))
            .title("编辑排队任务")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.textarea(&mut self.editing).multiline(5).w_fill();
                if ui.button("更新任务").primary().clicked() {
                    self.run(Call::EditQueued {
                        id: self.edit_id.clone(),
                        prompt: self.editing.clone(),
                    });
                    ui.close_dialog(("edit-queued", self.pane));
                }
            });
        ui.dialog(("branch", self.pane))
            .title("分支与交接")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut self.branch,
                        &[
                            (0, "子任务 · 独立上下文"),
                            (1, "侧聊 · 复制已完成轮次"),
                            (2, "交接 · 复制给另一个 Agent"),
                        ],
                    )
                    .w_fill()
                );
                let agents = self
                    .view
                    .project_agents(s.project.as_deref().unwrap_or_default());
                let Some(first) = agents.first() else {
                    return;
                };
                if !agents.contains(&self.branch_agent) {
                    self.branch_agent.clone_from(first);
                }
                let options: Vec<_> = agents
                    .iter()
                    .map(|agent| (agent.clone(), agent.as_str()))
                    .collect();
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.branch_agent, &options).w_fill()
                );
                ui.text_input(&mut self.editing)
                    .placeholder("新会话标题")
                    .w_fill();
                ui.textarea(&mut self.branch_prompt)
                    .multiline(3)
                    .placeholder("首条任务，可选")
                    .w_fill();
                if ui
                    .button("创建分支")
                    .primary()
                    .disabled(self.editing.trim().is_empty())
                    .clicked()
                {
                    self.run(Call::Branch {
                        session: s.id.clone(),
                        title: self.editing.clone(),
                        agent: self.branch_agent.clone(),
                        kind: match self.branch {
                            0 => BranchKind::Subagent,
                            1 => BranchKind::Side,
                            _ => BranchKind::Handoff,
                        },
                        prompt: (!self.branch_prompt.trim().is_empty())
                            .then(|| self.branch_prompt.clone()),
                    });
                    ui.close_dialog(("branch", self.pane));
                }
            });
        ui.sheet(("reviews", self.pane))
            .size(480)
            .title("审批历史")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                if self.view.approvals.is_empty() {
                    empty(
                        ui,
                        I::ShieldCheck,
                        "暂无变更请求",
                        "文件和 Git 审批会出现在这里。",
                    );
                }
                ui.scroll().fill().gap(12).children(|ui| {
                    for a in &self.view.approvals {
                        ui.row().gap(8).children(|ui| {
                            ui.text(&a.kind);
                            state(ui, &a.state);
                        });
                        ui.text(&a.details)
                            .text_sm()
                            .line_clamp(8)
                            .w_fill()
                            .selectable();
                        if !a.details.is_empty() && icon(ui, "复制详情", I::Copy) {
                            ui.copy_text(&a.details);
                        }
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn task(id: &str, prompt: &str, output: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": "s1",
            "prompt": prompt,
            "output": output,
            "state": "completed"
        }))
        .unwrap()
    }

    fn thread_app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(12);
        app.actions = sender;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        let session = Session {
            id: "s1".into(),
            title: "Alpha".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        (app, receiver)
    }

    #[test]
    fn browser_reply_link_confirmation_displays_destination_and_cancel_stays_in_chat() {
        let (mut app, _actions) = thread_app();
        let body =
            "[查看网页](https://example.org/path?item=1) 和 [本地预览](http://localhost:3000/)";
        app.view.history = vec![task("t1", "Question", body)];
        app.view.formatted = vec![content::Document::parse(body)];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.settle();
        window.click(TestRole::Link, "查看网页");
        window.settle();
        assert!(window.find(TestRole::Dialog, "打开链接？").is_some());
        assert!(
            window
                .find(TestRole::Label, "https://example.org/path?item=1")
                .is_some()
        );
        assert!(window.find(TestRole::Button, "系统浏览器").is_some());
        window.click(TestRole::Button, "取消");
        window.settle();
        assert!(window.find(TestRole::Dialog, "打开链接？").is_none());
        assert_eq!(window.app.page, Page::Thread);
        window.click(TestRole::Link, "本地预览");
        window.settle();
        assert!(window.find(TestRole::Button, "系统浏览器").is_none());
        assert!(window.find(TestRole::Button, "会话浏览器").is_some());
        window.key(cpui::Key::Escape);
        window.settle();
        assert!(window.find(TestRole::Dialog, "打开链接？").is_none());
        assert!(!window.app.browser.side);
    }

    #[test]
    fn fork_from_turn_sends_exact_boundary_only_on_supported_hosts() {
        let (mut app, mut actions) = thread_app();
        app.view.history = vec![task("t1", "Question 1", "Answer 1")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        assert!(window.find(TestRole::Button, "从此轮分支").is_none());
        window.app.view.fork_at = true;
        window.frame();
        window.click(TestRole::Button, "从此轮分支");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::ForkAt { session, task, .. })) if session=="s1" && task=="t1")
        );
    }

    #[test]
    fn open_find_in_session_switches_to_thread_and_focuses() {
        let (mut app, _actions) = thread_app();
        app.page = Page::Settings;
        app.open_find_in_session();
        assert!(app.page == Page::Thread);
        assert!(app.thread_find_open);
        assert!(app.panel.find_focus);
    }

    #[test]
    fn copy_to_draft_appends_without_overwriting_the_draft() {
        let (mut app, _actions) = thread_app();
        app.draft = "keep me".into();
        app.view.history = vec![task("t1", "Question 1", "Answer 1")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "复制到输入框");
        window.frame();
        assert_eq!(window.app.draft, "keep me\nQuestion 1");
        let editor = window.only(TestRole::MultilineTextInput);
        assert_eq!(window.focused().map(|node| node.id), Some(editor.id));
    }

    #[test]
    fn inline_approval_card_decides_without_duplicating_the_banner() {
        let (mut app, mut actions) = thread_app();
        let details =
            serde_json::json!({"path":"a.txt","before":"old\n","after":"new\n"}).to_string();
        let mut item = task("t1", "Change a.txt", "");
        item.state = "running".into();
        item.approval = Some("approval-1".into());
        item.approval_details = Some(details.clone());
        app.view.history = vec![item];
        app.view.approvals = vec![Approval {
            id: "approval-1".into(),
            session: "s1".into(),
            kind: "file_write".into(),
            details,
            state: "pending".into(),
            decision: None,
        }];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "允许一次").is_some());
        assert!(window.find(TestRole::Button, "拒绝").is_some());
        assert!(window.find(TestRole::Button, "批准一次").is_none());
        assert!(window.find(TestRole::Label, "等待你的授权").is_some());
        window.click(TestRole::Button, "查看差异");
        window.frame();
        assert!(window.find(TestRole::Label, "+new").is_some());
        window.click(TestRole::Button, "允许一次");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: true })) if id == "approval-1"
        ));
        window.click(TestRole::Button, "拒绝");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: false })) if id == "approval-1"
        ));
    }

    #[test]
    fn turn_usage_action_uses_the_matching_task_id() {
        let (mut app, _actions) = thread_app();
        let mut turns = usage::TurnUsage::new("s1");
        turns.apply(&aster_protocol::Event {
            seq: 7,
            session: "s1".into(),
            task: Some("t1".into()),
            kind: "UsageUpdated".into(),
            text: serde_json::to_string(&aster_protocol::Usage {
                provider: "fixture".into(),
                model: "model-a".into(),
                input: 20,
                cached: 5,
                output: 6,
                ..Default::default()
            })
            .unwrap(),
        });
        app.view.turn_usage = Some(turns);
        app.view.history = vec![task("t1", "Question 1", "Answer 1")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(TestRole::Button, "本轮用量：26 token");
        assert!(window.find(TestRole::Label, "model-a").is_some());
        assert!(window.find(TestRole::Label, "20").is_some());
        assert!(window.find(TestRole::Label, "6").is_some());
        assert!(window.find(TestRole::Label, "5").is_some());
    }

    fn acp_window(
        role: Role,
        modern: bool,
        once: bool,
    ) -> (Harness<Desktop>, mpsc::Receiver<Action>) {
        let (mut app, actions) = thread_app();
        app.view.role = role;
        app.view.acp_permission_choices = modern;
        let mut options = vec![
            serde_json::json!({"kind":"allow_always","optionId":"server","name":"Server A"}),
            serde_json::json!({"kind":"allow_always","optionId":"tool","name":"Tool B"}),
            serde_json::json!({"kind":"reject_always","optionId":"never","name":"Deny tool"}),
        ];
        if once {
            options.push(serde_json::json!({"kind":"allow_once","optionId":"once"}));
            options.push(serde_json::json!({"kind":"reject_once","optionId":"no"}));
        }
        let mut pending = task("t1", "Read", "");
        pending.state = "running".into();
        pending.approval = Some("gate".into());
        pending.approval_details = Some(
            serde_json::json!({
                "toolCall":{"title":"Read file"},
                "options":options
            })
            .to_string(),
        );
        app.view.history.push(pending);
        (Harness::with(Setup::new().size(560, 700), app), actions)
    }

    #[test]
    fn acp_scope_confirmation_is_safe_and_returns_the_exact_selected_id_once() {
        use aster_protocol::{AcpDecision, AcpPermissionKind};
        let (mut window, mut actions) = acp_window(Role::Admin, true, true);
        window.frame();
        window.click(TestRole::Button, "更多审批选项");
        window.click(TestRole::MenuItem, "始终允许 · Tool B");
        assert!(window.find(TestRole::Button, "确认始终允许").is_some());
        assert_eq!(
            window
                .focused()
                .and_then(|n| n.name().map(str::to_owned))
                .as_deref(),
            Some("返回")
        );
        window.key(cpui::Key::Tab);
        assert_eq!(
            window
                .focused()
                .and_then(|n| n.name().map(str::to_owned))
                .as_deref(),
            Some("确认始终允许")
        );
        assert!(actions.try_recv().is_err());
        window.key(cpui::Key::Escape);
        assert!(window.find(TestRole::Button, "确认始终允许").is_none());
        assert!(actions.try_recv().is_err());
        window.click(TestRole::Button, "更多审批选项");
        window.click(TestRole::MenuItem, "始终允许 · Tool B");
        window.click(TestRole::Button, "确认始终允许");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::DecideAcp {
            id, choice: AcpDecision::Select {kind: AcpPermissionKind::AllowAlways, option_id}
        })) if id == "gate" && option_id == "tool")
        );
        assert!(window.get(TestRole::Button, "允许一次").node.is_disabled());
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn acp_persistent_only_escape_is_inert_but_cancel_is_an_explicit_outcome() {
        let (mut window, mut actions) = acp_window(Role::Admin, true, false);
        window.frame();
        assert!(window.find(TestRole::Button, "允许一次").is_none());
        assert!(window.find(TestRole::Button, "拒绝").is_none());
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());
        window.click(TestRole::Button, "选择权限");
        window.click(TestRole::MenuItem, "始终拒绝 · Deny tool");
        window.key(cpui::Key::Enter);
        assert!(window.find(TestRole::Button, "确认始终拒绝").is_none());
        assert!(actions.try_recv().is_err());
        window.click(TestRole::Button, "取消请求");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::DecideAcp {
            id, choice:aster_protocol::AcpDecision::Cancel,
        })) if id == "gate")
        );
    }

    #[test]
    fn acp_choice_does_not_survive_a_role_change_or_a_replaced_request() {
        for replaced in [false, true] {
            let (mut window, mut actions) = acp_window(Role::Admin, true, true);
            window.click(TestRole::Button, "更多审批选项");
            window.click(TestRole::MenuItem, "始终允许 · Server A");
            assert!(window.find(TestRole::Button, "确认始终允许").is_some());
            if replaced {
                window.app.view.history[0].approval = Some("replacement".into());
            } else {
                window.app.view.role = Role::Reviewer;
            }
            window.frame();
            window.settle();
            assert!(window.find(TestRole::Button, "确认始终允许").is_none());
            assert!(actions.try_recv().is_err());
        }
    }

    #[test]
    fn acp_reviewer_only_sees_enabled_once_options_and_legacy_never_selects_persistence() {
        for (modern, role) in [(true, Role::Reviewer), (false, Role::Admin)] {
            let (mut window, mut actions) = acp_window(role, modern, true);
            if modern {
                window.click(TestRole::Button, "更多审批选项");
                assert!(
                    window
                        .get(TestRole::MenuItem, "始终允许 · Server A")
                        .node
                        .is_disabled()
                );
                window.key(cpui::Key::Escape);
            } else {
                assert!(window.find(TestRole::Button, "更多审批选项").is_none());
            }
            assert!(actions.try_recv().is_err());
            window.click(TestRole::Button, "允许一次");
            if modern {
                assert!(
                    matches!(actions.try_recv(), Ok(Action::Run(Call::DecideAcp {
                    id, choice: aster_protocol::AcpDecision::Select {kind:aster_protocol::AcpPermissionKind::AllowOnce, option_id}
                })) if id == "gate" && option_id == "once")
                );
            } else {
                assert!(matches!(actions.try_recv(), Ok(Action::Run(Call::Decide {
                    id, allow: true
                })) if id == "gate"));
            }
        }
    }

    fn running_card(session: &Session, state: &str, current_task: Option<&str>) -> Card {
        Card {
            session: session.clone(),
            parent: None,
            origin: "chat".into(),
            state: state.into(),
            queued: 1,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: false,
            current_task: current_task.map(str::to_owned),
            updated: 1,
            preview: String::new(),
        }
    }

    fn pending_approval(app: &mut Desktop, details: &str, inline: bool) {
        app.view.approvals.push(Approval {
            id: "approval-1".into(),
            session: "s1".into(),
            kind: "command".into(),
            details: details.into(),
            state: "pending".into(),
            decision: None,
        });
        if inline {
            let mut item = task("t1", "Run command", "");
            item.state = "running".into();
            item.approval = Some("approval-1".into());
            item.approval_details = Some(details.into());
            app.view.history.push(item);
        }
    }

    fn drain_actions(actions: &mut mpsc::Receiver<Action>) {
        while actions.try_recv().is_ok() {}
    }

    #[test]
    fn escape_rejects_pending_approval_when_permitted_and_once_reject_exists() {
        let (mut app, mut actions) = thread_app();
        app.view.role = aster_protocol::Role::Reviewer;
        pending_approval(&mut app, "cargo test", true);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "拒绝").is_some());
        drain_actions(&mut actions);
        let editor = window.only(TestRole::MultilineTextInput).center();
        window.click_at(editor);
        assert_eq!(
            window.focused().map(|node| node.node.role()),
            Some(TestRole::MultilineTextInput)
        );

        window.key(cpui::Key::Escape);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: false })) if id == "approval-1"
        ));
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn first_escape_closes_plus_menu_without_deciding_then_second_rejects() {
        let (mut app, mut actions) = thread_app();
        pending_approval(&mut app, "cargo test", true);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "添加文件、记忆或引用");
        assert!(
            window
                .find(TestRole::MenuItem, "添加本地文件或照片…")
                .is_some()
        );
        drain_actions(&mut actions);

        window.key(cpui::Key::Escape);
        window.frame();
        assert!(
            window
                .find(TestRole::MenuItem, "添加本地文件或照片…")
                .is_none(),
            "first Escape should dismiss the + popover"
        );
        assert!(
            !matches!(actions.try_recv(), Ok(Action::Run(Call::Decide { .. }))),
            "first Escape must not decide while a popover is open"
        );

        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: false })) if id == "approval-1"
        ));
    }

    #[test]
    fn escape_does_not_reject_or_stop_for_ime_permission_or_acp_limits() {
        // Viewer can neither reject nor cancel; the pending approval still blocks stop.
        let (mut app, mut actions) = thread_app();
        app.view.role = aster_protocol::Role::Viewer;
        pending_approval(&mut app, "cargo test", false);
        let session = app.view.active.clone().unwrap();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());

        // Operator can run/cancel, but cannot Decide: must not reject or fall through to stop.
        let (mut app, mut actions) = thread_app();
        app.view.role = aster_protocol::Role::Operator;
        pending_approval(&mut app, "cargo test", true);
        let session = app.view.active.clone().unwrap();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());

        // ACP reject_always-only exposes no one-time rejection: Escape must not bypass it.
        let (mut app, mut actions) = thread_app();
        pending_approval(
            &mut app,
            r#"{"options":[{"kind":"allow_always","optionId":"yes"},{"kind":"reject_always","optionId":"no"}]}"#,
            true,
        );
        let session = app.view.active.clone().unwrap();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "拒绝").is_none());
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());

        // Active IME composition belongs to the input method, not thread Escape.
        let (mut app, mut actions) = thread_app();
        pending_approval(&mut app, "cargo test", true);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        let editor = window.only(TestRole::MultilineTextInput).center();
        window.click_at(editor);
        window.compose("ceshi");
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn running_escape_uses_snapshot_confirmation_for_current_task_only() {
        let (mut app, mut actions) = thread_app();
        app.view.version = "test".into();
        let session = app.view.active.clone().unwrap();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        // Queued and background rows exist, but must never be the target of current_task.
        let mut queued = task("queued-task", "queued", "");
        queued.state = "queued".into();
        let mut other = task("other-running", "other", "");
        other.state = "running".into();
        app.view.history = vec![queued, other];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);

        window.key(cpui::Key::Escape);
        assert!(window.find(TestRole::Button, "确认停止").is_some());
        assert!(actions.try_recv().is_err());

        window.click(TestRole::Button, "确认停止");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Cancel { id })) if id == "task-current"
        ));
    }

    #[test]
    fn running_escape_without_permission_current_task_or_overlay_does_nothing() {
        // No Decide permission (Viewer): no Cancel confirmation either.
        let (mut app, mut actions) = thread_app();
        app.view.role = aster_protocol::Role::Viewer;
        let session = app.view.active.clone().unwrap();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(window.find(TestRole::Button, "确认停止").is_none());
        assert!(actions.try_recv().is_err());

        // Queued state or missing current_task is never stoppable via Escape.
        for card in [
            running_card(&session, "queued", Some("task-current")),
            running_card(&session, "running", None),
        ] {
            let (mut app, mut actions) = thread_app();
            app.view.cards = vec![card];
            let mut window = Harness::with(Setup::new().size(1240, 820), app);
            window.frame();
            drain_actions(&mut actions);
            window.key(cpui::Key::Escape);
            assert!(window.find(TestRole::Button, "确认停止").is_none());
            assert!(actions.try_recv().is_err());
        }

        // A running card with another session's id is not this thread's task.
        let (mut app, mut actions) = thread_app();
        let mut other_session = session.clone();
        other_session.id = "s-other".into();
        app.view.cards = vec![running_card(
            &other_session,
            "running",
            Some("foreign-task"),
        )];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(window.find(TestRole::Button, "确认停止").is_none());
        assert!(actions.try_recv().is_err());

        // Inspector sheet consumes the first Escape instead of stopping the task.
        let (mut app, mut actions) = thread_app();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        let mut window = Harness::with(Setup::new().size(875, 700), app);
        window.frame();
        window.click(TestRole::Button, "会话面板");
        window.frame();
        window.frame();
        assert!(window.find(TestRole::Button, "返回会话").is_some());
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.app.panel.chat());
        assert!(window.find(TestRole::Button, "确认停止").is_none());
        assert!(actions.try_recv().is_err());

        // Find bar closes first without cancelling or rejecting.
        let (mut app, mut actions) = thread_app();
        app.view.cards = vec![running_card(&session, "running", Some("task-current"))];
        app.open_find_in_session();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        drain_actions(&mut actions);
        window.key(cpui::Key::Escape);
        assert!(!window.app.thread_find_open);
        assert!(window.find(TestRole::Button, "确认停止").is_none());
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn compact_tool_flow_opens_the_progress_sheet() {
        let (mut app, _actions) = thread_app();
        let item: Task = serde_json::from_value(serde_json::json!({
            "id": "t1",
            "session": "s1",
            "prompt": "Run tests",
            "output": "",
            "state": "running",
            "progress": {
                "plan": [],
                "tools": [{
                    "id": "tool-1",
                    "kind": "exec",
                    "name": "cargo test",
                    "state": "running",
                    "started": 10,
                    "updated": 10
                }],
                "more_steps": false,
                "more_tools": false
            }
        }))
        .unwrap();
        app.view.history = vec![item];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(
            window
                .find(TestRole::Label, "正在执行 cargo test")
                .is_some()
        );
        window.click(TestRole::Button, "详情");
        window.frame();
        assert!(window.find(TestRole::Label, "执行进度").is_some());
        assert_eq!(window.app.panel.progress_task.as_deref(), Some("t1"));
        window.click(TestRole::Button, "关闭进度");
        window.frame();
        assert!(window.app.panel.progress_task.is_none());
    }

    #[test]
    fn find_in_session_focuses_and_cycles_matches() {
        let (mut app, _actions) = thread_app();
        app.view.history = vec![
            task("t1", "Alpha start", "one"),
            task("t2", "Beta", "two"),
            task("t3", "Gamma", "alpha end"),
        ];
        app.open_find_in_session();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.type_text("alpha");
        window.frame();
        assert!(window.find(TestRole::Label, "1 / 2 · 问题").is_some());
        window.key(cpui::Key::Enter);
        assert!(window.find(TestRole::Label, "2 / 2 · 回复").is_some());
        window.key(cpui::Key::Enter);
        assert!(window.find(TestRole::Label, "1 / 2 · 问题").is_some());
        window.click(TestRole::Button, "关闭查找");
        window.frame();
        assert!(!window.app.thread_find_open);
        assert!(window.find(TestRole::Label, "1 / 2 · 问题").is_none());
    }

    fn long_history(count: usize) -> Vec<Task> {
        (0..count)
            .map(|i| {
                let output = (0..10)
                    .map(|line| format!("第 {i} 轮回复第 {line} 行内容，用来撑开滚动高度"))
                    .collect::<Vec<_>>()
                    .join("\n");
                task(&format!("t{i}"), &format!("长回合问题 {i}"), &output)
            })
            .collect()
    }

    #[test]
    fn narrow_and_small_main_width_open_inspector_sheet_and_escape_returns_to_chat() {
        for (w, h) in [(1100, 820), (875, 700), (560, 700)] {
            let (mut app, _actions) = thread_app();
            app.view.history = vec![task("t1", "初始问题", "初始回复")];
            app.draft = format!("未发送草稿 {w}");
            let mut window = Harness::with(Setup::new().size(w, h), app);
            window.frame();
            assert!(
                window.find(TestRole::Button, "会话面板").is_some(),
                "size {w}x{h}"
            );
            assert!(
                window.find(TestRole::Button, "返回会话").is_none(),
                "size {w}x{h}"
            );

            window.click(TestRole::Button, "会话面板");
            window.frame();
            window.frame();
            assert!(!window.app.panel.chat(), "inspector open at {w}x{h}");
            assert!(
                window.find(TestRole::Button, "返回会话").is_some(),
                "sheet at {w}x{h}"
            );
            // Chat remains mounted underneath the sheet; draft and session are untouched.
            assert!(
                window.app.composer.input.is_some(),
                "chat mounted at {w}x{h}"
            );
            assert_eq!(window.app.draft, format!("未发送草稿 {w}"));
            assert_eq!(
                window.app.view.active.as_ref().map(|s| s.id.as_str()),
                Some("s1")
            );

            window.key(cpui::Key::Escape);
            window.frame();
            assert!(
                window.app.panel.chat(),
                "Esc closes sheet to chat at {w}x{h}"
            );
            assert!(
                window.find(TestRole::Button, "返回会话").is_none(),
                "sheet closed at {w}x{h}"
            );
            assert_eq!(window.app.draft, format!("未发送草稿 {w}"));

            window.click(TestRole::Button, "会话面板");
            window.frame();
            window.frame();
            assert!(
                window.find(TestRole::Button, "返回会话").is_some(),
                "reopened at {w}x{h}"
            );
            window.click(TestRole::Button, "返回会话");
            window.frame();
            assert!(
                window.app.panel.chat(),
                "explicit close returns to chat at {w}x{h}"
            );
            assert!(window.find(TestRole::Button, "返回会话").is_none());
            assert_eq!(window.app.draft, format!("未发送草稿 {w}"));
        }
    }

    #[test]
    fn split_mode_uses_inspector_sheet_even_when_pane_is_wide() {
        let (mut app, _actions) = thread_app();
        app.view.history = long_history(20);
        app.draft = "分屏草稿".into();
        app.collapsed = true;
        let (mut right, _right_actions) = thread_app();
        right.pane = 1;
        right.view.active = Some(Session {
            id: "s2".into(),
            ..app.view.active.clone().unwrap()
        });
        app.companions.push(right);
        let mut window = Harness::with(Setup::new().size(2400, 1000), app);
        window.frame();
        assert!(window.app.split_active);
        window.app.open_tab(crate::workspace::Tab::Tasks);
        window.frame();
        window.frame();
        assert!(window.app.split_active);
        assert!(window.find(TestRole::Button, "返回会话").is_some());
        assert!(
            window.app.composer.input.is_some(),
            "primary chat stays mounted"
        );
        assert_eq!(window.app.draft, "分屏草稿");

        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.app.panel.chat());
        assert!(window.find(TestRole::Button, "返回会话").is_none());
        assert_eq!(window.app.draft, "分屏草稿");
    }

    #[test]
    fn wide_screen_keeps_chat_and_inspector_side_by_side_without_sheet() {
        let (mut app, _actions) = thread_app();
        app.view.history = vec![task("t1", "宽屏问题", "宽屏回复")];
        app.open_tab(crate::workspace::Tab::Tasks);
        let mut window = Harness::with(Setup::new().size(1440, 900), app);
        window.frame();
        assert!(!window.app.panel.chat());
        assert!(window.app.composer.input.is_some());
        assert!(window.find(TestRole::Button, "返回会话").is_none());
        // Both panes render at once on a wide main area.
        let matches = window
            .all(TestRole::Label)
            .into_iter()
            .filter(|el| el.name() == Some("宽屏问题"))
            .count();
        assert_eq!(matches, 2);
    }

    #[test]
    fn scrolling_up_shows_floating_back_to_latest_and_click_scrolls_to_end() {
        let (mut app, _actions) = thread_app();
        app.view.history = long_history(30);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "回到最新").is_none());
        let editor_before = window.only(TestRole::MultilineTextInput).rect();

        window.scroll_at((window_x(&window), 240.), 0., -900.);
        window.frame();
        let button = window
            .find(TestRole::Button, "回到最新")
            .expect("back-to-latest button after scrolling up");
        let editor_scrolled = window.only(TestRole::MultilineTextInput).rect();
        // Floating overlay: composer geometry does not move when the button appears.
        assert_eq!(editor_before.y, editor_scrolled.y);
        assert_eq!(editor_before.h, editor_scrolled.h);
        assert!(button.rect().y < editor_scrolled.y);

        window.click(TestRole::Button, "回到最新");
        window.frame();
        assert!(window.find(TestRole::Button, "回到最新").is_none());
        let editor_after = window.only(TestRole::MultilineTextInput).rect();
        assert_eq!(editor_before.y, editor_after.y);
        let last_prompt = window.get(TestRole::Label, "长回合问题 29").rect();
        assert!(last_prompt.y < editor_after.y && last_prompt.bottom() <= editor_after.y + 1.);
    }

    fn window_x(window: &Harness<Desktop>) -> f32 {
        let rect = window.only(TestRole::MultilineTextInput).rect();
        rect.x + rect.w / 2.
    }

    #[test]
    fn local_send_landing_in_history_jumps_to_new_turn_even_when_scrolled_up() {
        let (mut app, mut actions) = thread_app();
        app.view.history = long_history(30);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.scroll_at((window_x(&window), 240.), 0., -1200.);
        window.frame();
        assert!(window.find(TestRole::Button, "回到最新").is_some());

        window.app.draft = "本地发送的新回合".into();
        window.frame();
        window.click(TestRole::Button, "发送");
        let sent_id = match actions.try_recv() {
            Ok(Action::Run(Call::Submit {
                session,
                id,
                prompt,
            })) => {
                assert_eq!(session, "s1");
                assert_eq!(prompt, "本地发送的新回合");
                id
            }
            _ => panic!("expected local submit action"),
        };
        window
            .app
            .view
            .history
            .push(task(&sent_id, "本地发送的新回合", "新回合回复"));
        window.frame();
        window.frame();

        assert!(window.find(TestRole::Button, "回到最新").is_none());
        let editor = window.only(TestRole::MultilineTextInput).rect();
        let new_prompt = window.get(TestRole::Label, "本地发送的新回合").rect();
        assert!(new_prompt.y < editor.y && new_prompt.bottom() <= editor.y + 1.);
    }

    #[test]
    fn working_line_animates_seconds_and_stops_when_turn_finishes() {
        let (mut app, _actions) = thread_app();
        let mut running = task("t1", "Question", "");
        running.state = "running".into();
        app.view.history = vec![running];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.settle();
        assert!(window.find(TestRole::Label, "0 秒").is_some());
        assert!(window.find(TestRole::Label, "处理中").is_some());

        window.advance(std::time::Duration::from_secs(6));
        assert!(window.find(TestRole::Label, "6 秒").is_some());
        assert!(window.find(TestRole::Label, "处理中").is_some());

        window.app.view.history[0].state = "completed".into();
        window.app.view.history[0].output = "完成回复".into();
        window.frame();
        assert!(window.find(TestRole::Label, "处理中").is_none());

        window.app.view.history[0].state = "running".into();
        window.app.view.history[0].approval = Some("gate".into());
        window.frame();
        assert!(window.find(TestRole::Label, "处理中").is_none());
    }

    #[test]
    fn local_send_shows_working_line_immediately_and_bridges_refresh_gap() {
        let (app, mut actions) = thread_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        window.app.draft = "发出去看看".into();
        window.frame();
        window.click(TestRole::Button, "发送");
        let sent_id = match actions.try_recv() {
            Ok(Action::Run(Call::Submit { id, .. })) => id,
            _ => panic!("expected local submit action"),
        };
        window.frame();
        assert!(window.find(TestRole::Label, "处理中").is_some());

        // Update::Sent clears pending before the refreshed view returns.
        window.app.pending = None;
        window.frame();
        assert!(window.find(TestRole::Label, "处理中").is_some());
        window.advance(std::time::Duration::from_secs(6));
        assert!(window.find(TestRole::Label, "6 秒").is_some());

        let mut landed = task(&sent_id, "发出去看看", "");
        landed.state = "running".into();
        window.app.view.history.push(landed);
        window.frame();
        assert!(window.find(TestRole::Label, "处理中").is_some());
        assert!(window.find(TestRole::Label, "6 秒").is_some());
    }

    #[test]
    fn right_panel_wheel_scrolling_does_not_move_main_thread() {
        let (mut app, _actions) = thread_app();
        app.view.history = long_history(30);
        app.open_tab(crate::workspace::Tab::Tasks);
        let mut window = Harness::with(Setup::new().size(1440, 900), app);
        window.frame();
        assert!(!window.app.panel.chat());

        // Move main thread slightly away from the bottom so sticky-end is detached.
        window.scroll_at((560., 240.), 0., -400.);
        window.frame();
        assert!(window.find(TestRole::Button, "回到最新").is_some());
        let before: Vec<f32> = window
            .all(TestRole::Label)
            .into_iter()
            .filter(|el| {
                el.name().is_some_and(|n| n.starts_with("长回合问题 ")) && el.rect().x < 900.
            })
            .map(|el| el.rect().y)
            .collect();
        assert!(!before.is_empty());
        let top_task_before = window
            .all(TestRole::Label)
            .into_iter()
            .filter(|el| {
                el.name().is_some_and(|n| {
                    n.strip_prefix('第')
                        .and_then(|s| s.strip_suffix(" 轮"))
                        .is_some_and(|digits| {
                            let digits = digits.trim();
                            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
                        })
                }) && el.rect().x > 950.
            })
            .min_by(|a, b| a.rect().y.total_cmp(&b.rect().y))
            .and_then(|el| el.name().map(str::to_owned))
            .unwrap();

        // Wheel over the inspector's right-hand task list, several notches down and up.
        window.scroll_at((1240., 320.), 0., 600.);
        window.frame();
        let top_task_after_wheel = window
            .all(TestRole::Label)
            .into_iter()
            .filter(|el| {
                el.name().is_some_and(|n| {
                    n.strip_prefix('第')
                        .and_then(|s| s.strip_suffix(" 轮"))
                        .is_some_and(|digits| {
                            let digits = digits.trim();
                            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
                        })
                }) && el.rect().x > 950.
            })
            .min_by(|a, b| a.rect().y.total_cmp(&b.rect().y))
            .and_then(|el| el.name().map(str::to_owned))
            .unwrap();
        assert_ne!(
            top_task_before, top_task_after_wheel,
            "inspector list itself scrolled"
        );
        for dy in [600., -600.] {
            window.scroll_at((1240., 320.), 0., dy);
            window.frame();
        }
        let after: Vec<f32> = window
            .all(TestRole::Label)
            .into_iter()
            .filter(|el| {
                el.name().is_some_and(|n| n.starts_with("长回合问题 ")) && el.rect().x < 900.
            })
            .map(|el| el.rect().y)
            .collect();
        assert_eq!(before, after);
    }

    struct NewSessionDialog(Desktop);

    impl cpui::App for NewSessionDialog {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.open_dialog(("new", self.0.pane));
            self.0.dialogs(ui);
        }
    }

    #[test]
    fn new_session_dialog_title_is_optional_and_falls_back_to_draft_naming() {
        let (app, mut actions) = thread_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), NewSessionDialog(app));
        window.frame();
        assert!(window.find(TestRole::Dialog, "新建会话").is_some());

        // No title: nothing is created, the draft names the session from the first prompt.
        window.click(TestRole::Button, "创建会话");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == composer::NEW_SESSION
        ));
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn new_session_dialog_creates_with_the_trimmed_title_when_one_is_given() {
        let (mut app, mut actions) = thread_app();
        app.title = "  检查变更  ".into();
        let mut window = Harness::with(Setup::new().size(1240, 820), NewSessionDialog(app));
        window.frame();
        window.click(TestRole::Button, "创建会话");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::Create { agent, title, project }))
                if agent == "cli" && title == "检查变更" && project.is_none())
        );
        assert!(window.app.0.title.is_empty());
    }

    #[test]
    fn new_session_dialog_keeps_an_overlong_title_disabled() {
        let (mut app, _actions) = thread_app();
        app.title = "x".repeat(513);
        let mut window = Harness::with(Setup::new().size(1240, 820), NewSessionDialog(app));
        window.frame();
        assert!(window.get(TestRole::Button, "创建会话").node.is_disabled());
    }

    #[test]
    fn thread_rename_dialog_shares_the_sidebar_trim_and_length_rules() {
        let (app, mut actions) = thread_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "更多操作");
        window.click(TestRole::Button, "重命名");
        window.frame();
        window.app.editing = "  新名字  ".into();
        window.frame();
        window.click(TestRole::Button, "保存名称");
        assert!(
            matches!(actions.try_recv(), Ok(Action::Run(Call::Rename { session, title }))
                if session == "s1" && title == "新名字")
        );

        // The dialog closed on save: open it again for the rejected input.
        window.click(TestRole::Button, "更多操作");
        window.click(TestRole::Button, "重命名");
        window.frame();
        window.app.editing = "x".repeat(navigation::RENAME_TITLE_LIMIT + 1);
        window.frame();
        assert!(window.get(TestRole::Button, "保存名称").node.is_disabled());
        window.click(TestRole::Button, "保存名称");
        assert!(actions.try_recv().is_err());

        window.app.editing = "   ".into();
        window.frame();
        assert!(window.get(TestRole::Button, "保存名称").node.is_disabled());
    }

    #[test]
    fn reply_header_shows_agent_icon_without_agent_name_label() {
        let (mut app, _actions) = thread_app();
        if let Some(session) = app.view.active.as_mut() {
            session.agent = "pi".into();
        }
        app.view.history = vec![task("t1", "问题", "回复内容")];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.settle();

        assert!(window.find(TestRole::Image, "Agent").is_some());
        assert!(window.find(TestRole::Label, "pi").is_none());
        assert!(window.find(TestRole::Label, "已完成").is_some());
        assert!(window.find(TestRole::Button, "复制回复").is_some());
    }

    #[test]
    fn chat_width_drag_math_clamps_to_bounds_and_available_room() {
        let min = crate::experience::MIN_CHAT_WIDTH;
        assert_eq!(clamp_chat_width(672., 1000.), 672.);
        assert_eq!(clamp_chat_width(100., 1000.), min);
        assert_eq!(clamp_chat_width(5000., 1000.), 1000.);
        assert_eq!(clamp_chat_width(300., 320.), 320.);
        assert_eq!(clamp_chat_width(672., 0.), 0.);
        assert_eq!(clamp_chat_width(672., f32::NAN), 0.);

        // Centered column: moving either edge by dx moves both edges, changing width by 2 * dx.
        assert_eq!(drag_chat_width(672., 1200., ChatGripSide::Right, 40.), 752.);
        assert_eq!(drag_chat_width(672., 1200., ChatGripSide::Left, -40.), 752.);
        assert_eq!(drag_chat_width(672., 1200., ChatGripSide::Left, 40.), 592.);

        // Pill offset stays within the track's vertical insets.
        let half_track = (800. / 2.) - GRIP_PILL_HEIGHT / 2. - GRIP_PILL_INSET;
        assert_eq!(clamp_grip_offset(400., 0., 800.), 0.);
        assert_eq!(clamp_grip_offset(-500., 0., 800.), -half_track);
        assert_eq!(clamp_grip_offset(1500., 0., 800.), half_track);
        assert_eq!(clamp_grip_offset(500., 100., 0.), 0.);
    }

    #[test]
    fn chat_width_grips_drag_symmetrically_clamp_reset_and_step_by_keyboard() {
        let min = crate::experience::MIN_CHAT_WIDTH;
        let (mut app, _actions) = thread_app();
        app.view.history = vec![task("t1", "宽表问题", "宽表回复")];
        app.changes = Some(crate::preferences::Saver::detached(
            crate::preferences::Preferences::default(),
        ));
        let mut window = Harness::with(Setup::new().size(1440, 900), app);
        window.settle();

        let right_label = "会话宽度调节（右侧）";
        let left_label = "会话宽度调节（左侧）";
        let left0 = window.get(TestRole::Splitter, left_label).rect();
        let right0 = window.get(TestRole::Splitter, right_label).rect();
        let editor0 = window.only(TestRole::MultilineTextInput).rect();
        let editor_w0 = editor0.w;
        let preset_width = window.app.experience().chat_width;
        assert_eq!(preset_width, 0);

        // Drag the right hidden border 60px outward: centered column widens by 120px.
        let from = (right0.x + right0.w / 2., right0.y + 200.);
        window.drag_at(from, (from.0 + 60., from.1));
        window.frame();
        assert_eq!(window.app.experience().chat_width, 792);
        let editor1 = window.only(TestRole::MultilineTextInput).rect();
        assert!(
            (editor1.w - (editor_w0 + 120.)).abs() < 1.5,
            "editor w {} -> {}",
            editor_w0,
            editor1.w
        );
        assert!(
            (editor1.x - (editor0.x - 60.)).abs() < 1.5,
            "editor x {} -> {}",
            editor0.x,
            editor1.x
        );
        let left1 = window.get(TestRole::Splitter, left_label).rect();
        let right1 = window.get(TestRole::Splitter, right_label).rect();
        assert!(((right1.x - right0.x) - 60.).abs() < 1.5);
        assert!(((left1.x - left0.x) + 60.).abs() < 1.5);

        // Left grip follows the pointer leftward as well.
        let lfrom = (left1.x + left1.w / 2., left1.y + 200.);
        window.drag_at(lfrom, (lfrom.0 - 20., lfrom.1));
        assert_eq!(window.app.experience().chat_width, 832);

        // Narrowing past the minimum stops at MIN_CHAT_WIDTH.
        let r1 = window.get(TestRole::Splitter, right_label).rect();
        window.drag_at((r1.x + r1.w / 2., r1.y + 200.), (r1.x - 2000., r1.y + 200.));
        assert_eq!(window.app.experience().chat_width, min as u32);

        // Widening past the room clamps to the available width instead of overflowing.
        let r2 = window.get(TestRole::Splitter, right_label).rect();
        window.drag_at((r2.x + r2.w / 2., r2.y + 200.), (r2.x + 3000., r2.y + 200.));
        let maxed = window.app.experience().chat_width;
        assert!(maxed as f32 > editor_w0);
        assert!(window.only(TestRole::MultilineTextInput).rect().right() < 1440.);

        // Double-click resets to the Appearance preset.
        window.double_click(TestRole::Splitter, right_label);
        assert_eq!(window.app.experience().chat_width, 0);
        window.frame();
        let editor_reset = window.only(TestRole::MultilineTextInput).rect();
        assert!((editor_reset.w - editor_w0).abs() < 1.);

        // Keyboard arrows step by 48 (Shift x4), Home resets to the preset.
        window.click(TestRole::Splitter, right_label);
        window.key(cpui::Key::Right);
        assert_eq!(window.app.experience().chat_width, 720);
        window.shortcut(cpui::Shortcut::new(cpui::Key::Left).shift());
        assert_eq!(window.app.experience().chat_width, 528);
        window.key(cpui::Key::Home);
        assert_eq!(window.app.experience().chat_width, 0);

        // Narrow viewports without a side gutter hide the grips.
        window.resize(640, 800);
        window.settle();
        assert!(window.find(TestRole::Splitter, right_label).is_none());
        assert!(window.find(TestRole::Splitter, left_label).is_none());
    }
}
