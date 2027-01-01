//! An isolated local browser can be used side by side with a session. Nothing
//! is sent to the selected host until the user attaches and submits a frame.
mod engine;
mod transport;
use super::*;
use cpui::Key;
use engine::{Command, Extent, Frame, MAX_TABS, Request, Worker};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Browser {
    worker: Option<Worker>,
    frame: Option<Frame>,
    address: String,
    edited: bool,
    pending: usize,
    next: Option<Instant>,
    problem: String,
    paused: bool,
    find_open: bool,
    find_query: String,
    pub side: bool,
    pub(crate) confirm_clear: bool,
}

enum Event {
    Close,
    Expand,
    Attach(Vec<u8>),
}

const KEYS: [(Key, &str, u8); 13] = [
    (Key::Backspace, "Backspace", 8),
    (Key::Delete, "Delete", 46),
    (Key::Tab, "Tab", 9),
    (Key::Enter, "Enter", 13),
    (Key::Escape, "Escape", 27),
    (Key::Left, "ArrowLeft", 37),
    (Key::Up, "ArrowUp", 38),
    (Key::Right, "ArrowRight", 39),
    (Key::Down, "ArrowDown", 40),
    (Key::Home, "Home", 36),
    (Key::End, "End", 35),
    (Key::PageUp, "PageUp", 33),
    (Key::PageDown, "PageDown", 34),
];

impl Browser {
    pub(crate) fn clear_data(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn open_find(&mut self) {
        if self.frame.is_some() {
            self.find_open = true;
        }
    }

    fn receive(&mut self, refresh_ms: u64) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        while let Ok(reply) = worker.receiver.try_recv() {
            self.pending = self.pending.saturating_sub(1);
            match reply {
                Ok(frame) => {
                    if !self.edited
                        || self
                            .frame
                            .as_ref()
                            .is_some_and(|old| old.target != frame.target)
                    {
                        self.address.clone_from(&frame.address);
                        self.edited = false;
                    }
                    if let Some(message) = &frame.error {
                        self.problem.clone_from(message);
                    }
                    self.frame = Some(frame);
                    self.next = Some(Instant::now() + Duration::from_millis(refresh_ms));
                }
                Err(error) => {
                    self.problem = error.to_string();
                    self.worker = None;
                    self.frame = None;
                    self.pending = 0;
                    return;
                }
            }
        }
        if worker.receiver.is_closed() {
            self.worker = None;
            self.frame = None;
            self.pending = 0;
            self.problem = "浏览器连接已断开。请重新打开网页。".into();
        }
    }

    fn send(&mut self, ui: &mut Ui<'_>, op: Command, size: Extent) {
        if let Command::Navigate(_) = op {
            self.problem.clear();
            self.edited = false;
            self.paused = false;
            self.worker.get_or_insert_with(|| Worker::start(ui.waker()));
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let target = self.frame.as_ref().map(|f| f.target.clone());
        if worker.sender.try_send(Request { op, size, target }).is_ok() {
            self.pending += 1;
        } else {
            self.problem = "操作过快，请稍后重试。".into();
        }
    }

    fn viewport(&mut self, ui: &mut Ui<'_>, size: Extent, commands: &mut Vec<Command>) {
        let t = ui.theme();
        ui.column()
            .fill()
            .bg(t.muted)
            .rounded(8)
            .border(1, t.border)
            .overflow_hidden()
            .justify_center()
            .items_center()
            .children(|ui| {
                let Some(frame) = &self.frame else {
                    ui.column()
                        .w_fill()
                        .p(16)
                        .gap(9)
                        .items_center()
                        .children(|ui| {
                            ui.icon(I::Globe).size(32).text_color(t.muted_foreground);
                            ui.text(if self.worker.is_some() {
                                "正在打开网页…"
                            } else {
                                "输入网址，开始浏览"
                            })
                            .font_semibold();
                            ui.text("使用独立的临时浏览器配置。关闭后清除本次浏览数据。")
                                .text_sm()
                                .muted()
                                .w_fill();
                            #[cfg(windows)]
                            ui.text("浏览期间会在本机回环地址开启临时调试端口。")
                                .muted()
                                .w_fill()
                                .text_sm();
                        });
                    return;
                };
                let (w, h) = (frame.size.width as f32, frame.size.height as f32);
                let scale = ((ui.available_width() - 3.) / w)
                    .min(size.height as f32 / h)
                    .clamp(0.15, 1.);
                ui.stack().w(w * scale).h(h * scale).children(|ui| {
                    ui.image(&frame.bitmap)
                        .size(w * scale, h * scale)
                        .alt("网页内容");
                    let keys = KEYS.map(|(key, _, _)| key);
                    let area = ui
                        .canvas(w * scale, h * scale)
                        .track_pointer()
                        .keys(&keys)
                        .ime()
                        .aria_label("浏览网页，可单击、滚动或键入内容")
                        .paint(|_| {});
                    if let Some(point) = ui.pointer()
                        && let Some((x, y)) = remote::map_position(
                            point,
                            area.rect(),
                            (frame.size.width, frame.size.height),
                        )
                    {
                        if area.clicked() {
                            ui.focus(&area);
                            commands.push(Command::Click(x, y));
                        }
                        if area.hovered() {
                            let input = ui.input();
                            let factor = if input.scroll_notches { -72. } else { -1. };
                            if input.scroll != 0. || input.scroll_x != 0. {
                                commands.push(Command::Wheel(
                                    x,
                                    y,
                                    input.scroll_x * factor,
                                    input.scroll * factor,
                                ));
                            }
                        }
                    }
                    for (key, name, code) in KEYS {
                        if ui.key_pressed_on(&area, key) {
                            commands.push(Command::Key(name, code));
                        }
                    }
                    if let Some(ime) = ui.ime_on(&area) {
                        let text = ime.text();
                        if !text.is_empty() {
                            if text.len() <= 8192 {
                                commands.push(Command::Text(text.to_owned()));
                            } else {
                                self.problem = "单次输入不能超过 8 KiB。".into();
                            }
                        }
                    }
                });
            });
    }

    fn show(&mut self, ui: &mut Ui<'_>, can_attach: bool, refresh_ms: u64) -> Option<Event> {
        self.receive(refresh_ms);
        let mut event = None;
        let mut commands = Vec::new();
        let size = Extent {
            width: (ui.available_width() - 8.).clamp(280., 1920.) as u16,
            height: (ui.window_size().1
                - if self.side { 214. } else { 208. }
                - if self.find_open { 34. } else { 0. })
            .clamp(160., 1400.) as u16,
        };
        ui.row().w_fill().items_center().gap(5).children(|ui| {
            if let Some(frame) = &self.frame {
                let mut tab = frame.target.clone();
                if crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut tab, &frame.tabs).small().w_fill()
                )
                .changed()
                {
                    commands.push(Command::Switch(tab));
                    self.find_open = false;
                    self.find_query.clear();
                }
                if frame.tabs.len() < MAX_TABS && icon(ui, "新标签页", I::Plus) {
                    commands.push(Command::NewTab);
                    self.find_open = false;
                    self.find_query.clear();
                }
                if frame.tabs.len() > 1 && icon(ui, "关闭标签页", I::Close) {
                    commands.push(Command::Close);
                    self.find_open = false;
                    self.find_query.clear();
                }
                if icon(
                    ui,
                    if self.paused {
                        "恢复实时预览"
                    } else {
                        "暂停实时预览"
                    },
                    if self.paused { I::Play } else { I::Pause },
                ) {
                    self.paused = !self.paused;
                    self.next = None;
                }
                if can_attach && icon(ui, "将网页截图加入草稿", I::Camera) {
                    event = Some(Event::Attach(frame.jpeg.clone()));
                }
            } else {
                ui.text("本机浏览器").font_semibold().w_fill();
            }
            if self.side && icon(ui, "全屏浏览", I::Expand) {
                event = Some(Event::Expand);
            }
            if icon(ui, "关闭浏览器", I::Power) {
                event = Some(Event::Close);
            }
        });
        ui.row().w_fill().items_center().gap(4).children(|ui| {
            let nav = self.frame.as_ref();
            for (name, symbol, allowed, op) in [
                (
                    "后退一页",
                    I::ArrowLeft,
                    nav.is_some_and(|f| f.back),
                    Command::Travel(-1),
                ),
                (
                    "前进一页",
                    I::ArrowRight,
                    nav.is_some_and(|f| f.forward),
                    Command::Travel(1),
                ),
                ("重新加载", I::Refresh, nav.is_some(), Command::Reload),
            ] {
                if ui
                    .button(name)
                    .small()
                    .ghost()
                    .icon(symbol)
                    .icon_only()
                    .tooltip(name)
                    .disabled(!allowed)
                    .clicked()
                {
                    commands.push(op);
                    self.edited = false;
                }
            }
            let input = ui
                .text_input(&mut self.address)
                .placeholder("输入网址或 localhost:端口")
                .w_fill()
                .response();
            if input.changed() {
                self.edited = true;
            }
            if ui.shortcut_pressed(Shortcut::command('l')) {
                ui.focus(&input);
            }
            if input.submitted() || icon(ui, "打开网址", I::ArrowRight) {
                match engine::address(&self.address) {
                    Ok(url) => commands.push(Command::Navigate(url)),
                    Err(_) => self.problem = "请输入 HTTP 或 HTTPS 地址，不要附带登录凭据。".into(),
                }
            }
            if let Some(f) = nav
                && icon(ui, "复制网址", I::Copy)
            {
                ui.copy_text(&f.address);
            }
            if nav.is_some() && icon(ui, "在页面中查找", I::Search) {
                self.find_open = !self.find_open;
                if self.find_open {
                    commands.push(Command::Find(self.find_query.clone()));
                } else {
                    self.find_query.clear();
                    commands.push(Command::Find(String::new()));
                }
            }
        });
        if self.frame.is_some() && self.find_open {
            ui.row().w_fill().items_center().gap(5).children(|ui| {
                let input = ui
                    .text_input(&mut self.find_query)
                    .placeholder("查找页面文字")
                    .autofocus()
                    .w_fill()
                    .response();
                if input.changed() {
                    commands.push(Command::Find(self.find_query.clone()));
                }
                if input.submitted() {
                    commands.push(Command::FindNext(if ui.input().shift { -1 } else { 1 }));
                }
                let (count, index) = self
                    .frame
                    .as_ref()
                    .map_or((0, 0), |f| (f.find_count, f.find_index));
                let can_step = count > 0 || !self.find_query.trim().is_empty();
                ui.text(if count == 0 {
                    "无匹配项".to_owned()
                } else {
                    format!("{} / {}", index + 1, count)
                })
                .text_sm()
                .muted();
                if ui
                    .button("上一个匹配项")
                    .small()
                    .ghost()
                    .icon(I::ChevronUp)
                    .icon_only()
                    .tooltip("上一个匹配项（Shift+Enter）")
                    .disabled(!can_step)
                    .clicked()
                {
                    commands.push(Command::FindNext(-1));
                }
                if ui
                    .button("下一个匹配项")
                    .small()
                    .ghost()
                    .icon(I::ChevronDown)
                    .icon_only()
                    .tooltip("下一个匹配项（Enter）")
                    .disabled(!can_step)
                    .clicked()
                {
                    commands.push(Command::FindNext(1));
                }
                if icon(ui, "关闭页面查找", I::Close) {
                    self.find_open = false;
                    self.find_query.clear();
                    commands.push(Command::Find(String::new()));
                }
            });
        }
        if !self.problem.is_empty() {
            let danger = ui.theme().danger;
            ui.row().gap(6).items_center().w_fill().children(|ui| {
                ui.text(&self.problem)
                    .text_sm()
                    .text_color(danger)
                    .w_fill()
                    .line_clamp(2);
                if icon(ui, "关闭错误提示", I::Close) {
                    self.problem.clear();
                }
            });
        }
        self.viewport(ui, size, &mut commands);
        if self.worker.is_some() && commands.is_empty() && self.pending == 0 {
            let wait = self
                .next
                .map(|when| when.saturating_duration_since(Instant::now()))
                .unwrap_or_default();
            if !self.paused {
                if wait.is_zero() {
                    commands.push(Command::Refresh);
                } else {
                    ui.request_repaint_after(wait);
                }
            }
        }
        for op in commands {
            self.send(ui, op, size);
        }
        event
    }
}

impl Desktop {
    pub(crate) fn clear_browser_data(&mut self) {
        self.browser.clear_data();
        if self.page == Page::Browser {
            self.open(Page::Thread);
        }
    }

    pub(crate) fn open_browser(&mut self) {
        self.browser.side = !self.experience().full_browser
            && self.page == Page::Thread
            && self.view.active.is_some()
            && !self.split_active;
        if self.browser.side {
            self.panel.activate_chat();
        } else {
            self.open(Page::Browser);
        }
    }

    pub(crate) fn show_browser(&mut self, ui: &mut Ui<'_>) {
        let can_attach =
            self.view.role.can_run() && self.view.active.as_ref().is_none_or(|s| !s.archived);
        let side = self.page == Page::Thread;
        self.browser.side = side;
        let mut output = None;
        ui.column()
            .fill()
            .p(if side { 4 } else { 14 })
            .gap(7)
            .children(|ui| {
                output = self
                    .browser
                    .show(ui, can_attach, self.experience().refresh_ms());
            });
        match output {
            Some(Event::Close) => self.clear_browser_data(),
            Some(Event::Expand) => {
                self.browser.side = false;
                self.open(Page::Browser);
            }
            Some(Event::Attach(jpeg)) => {
                let session = self
                    .view
                    .active
                    .as_ref()
                    .map_or_else(|| composer::NEW_SESSION.to_owned(), |s| s.id.clone());
                self.dispatch(Action::Collect(session, composer::Source::Screenshot(jpeg)));
                if !side {
                    self.open(Page::Thread);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_data_resets_browser_session_and_confirmation() {
        let mut browser = Browser {
            side: true,
            address: "https://example.org".into(),
            edited: true,
            pending: 2,
            paused: true,
            find_open: true,
            problem: "failed".into(),
            confirm_clear: true,
            ..Default::default()
        };
        browser.clear_data();
        assert!(!browser.side);
        assert!(browser.address.is_empty());
        assert!(!browser.edited);
        assert_eq!(browser.pending, 0);
        assert!(!browser.paused);
        assert!(!browser.find_open);
        assert!(browser.problem.is_empty());
        assert!(!browser.confirm_clear);
        assert!(browser.worker.is_none());
        assert!(browser.frame.is_none());
    }
}
