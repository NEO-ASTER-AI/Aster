//! Kettu-style tool launcher: a two-column grid of pastel cards with painted
//! previews. Each card is one click target; the illustration only draws.
use super::*;
use cpui::{Color, CursorIcon, Font, Painter, Rect, Sizing};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LauncherCard {
    Terminal,
    Browser,
    Side,
    Files,
    Git,
    Artifacts,
    Tasks,
    Device,
    Board,
    Requests,
}

impl LauncherCard {
    pub(super) const ALL: [Self; 10] = [
        Self::Terminal,
        Self::Browser,
        Self::Side,
        Self::Files,
        Self::Git,
        Self::Artifacts,
        Self::Tasks,
        Self::Device,
        Self::Board,
        Self::Requests,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Terminal => "终端",
            Self::Browser => "网页",
            Self::Side => "侧聊",
            Self::Files => "文件",
            Self::Git => "Git",
            Self::Artifacts => "产物",
            Self::Tasks => "任务",
            Self::Device => "移动设备",
            Self::Board => "看板",
            Self::Requests => "请求",
        }
    }

    fn icon(self) -> I {
        match self {
            Self::Terminal => I::Terminal,
            Self::Browser => I::Globe,
            Self::Side => I::MessageSquare,
            Self::Files => I::Folder,
            Self::Git => I::GitBranch,
            Self::Artifacts => I::Files,
            Self::Tasks => I::Layers,
            Self::Device => I::Smartphone,
            Self::Board => I::Table,
            Self::Requests => I::Layers,
        }
    }

    pub(super) fn enabled(self, access: Capabilities, can_run: bool) -> bool {
        match self {
            Self::Terminal => access.terminal,
            Self::Files => access.files,
            Self::Git => access.git,
            Self::Side => can_run,
            Self::Browser
            | Self::Artifacts
            | Self::Tasks
            | Self::Device
            | Self::Board
            | Self::Requests => true,
        }
    }

    fn denied(self) -> &'static str {
        match self {
            Self::Terminal => "当前主机未开放终端权限。",
            Self::Files => "当前主机未开放文件权限。",
            Self::Git => "当前主机未开放 Git 权限。",
            Self::Side => "当前角色不能发起侧聊。",
            Self::Browser
            | Self::Artifacts
            | Self::Tasks
            | Self::Device
            | Self::Board
            | Self::Requests => "",
        }
    }

    pub(super) fn background(self, dark: bool) -> Color {
        Color::hex(match (self, dark) {
            (Self::Terminal, false) => 0xf2f0fb,
            (Self::Terminal, true) => 0x252232,
            (Self::Browser, false) => 0xeef5fc,
            (Self::Browser, true) => 0x1f2833,
            (Self::Side, false) => 0xfbeef4,
            (Self::Side, true) => 0x33242b,
            (Self::Files, false) => 0xfbf6e8,
            (Self::Files, true) => 0x302b20,
            (Self::Git, false) => 0xf3effb,
            (Self::Git, true) => 0x282334,
            (Self::Artifacts, false) => 0xfcf1ea,
            (Self::Artifacts, true) => 0x34271f,
            (Self::Tasks, false) => 0xeaf6f4,
            (Self::Tasks, true) => 0x1f2f2e,
            (Self::Device, false) => 0xedf7ef,
            (Self::Device, true) => 0x223027,
            (Self::Board, false) => 0xe9f0f5,
            (Self::Board, true) => 0x1c3440,
            (Self::Requests, false) => 0xf1f6e9,
            (Self::Requests, true) => 0x252f1c,
        })
    }

    fn illustration(self, p: &mut Painter<'_>, dark: bool) {
        let (w, h) = p.size();
        if w <= 0. || h <= 0. {
            return;
        }
        let pad = 6.;
        let x = pad;
        let y = pad;
        let iw = (w - pad * 2.).max(1.);
        let ih = (h - pad * 2.).max(1.);
        match self {
            Self::Terminal => terminal_art(p, dark, x, y, iw, ih),
            Self::Browser => browser_art(p, dark, x, y, iw, ih),
            Self::Side => side_art(p, dark, x, y, iw, ih),
            Self::Files => files_art(p, dark, x, y, iw, ih),
            Self::Git => git_art(p, dark, x, y, iw, ih),
            Self::Artifacts => artifacts_art(p, dark, x, y, iw, ih),
            Self::Tasks => tasks_art(p, dark, x, y, iw, ih),
            Self::Device => devices_art(p, dark, x, y, iw, ih),
            Self::Board => board_art(p, dark, x, y, iw, ih),
            Self::Requests => requests_art(p, dark, x, y, iw, ih),
        }
    }
}

fn terminal_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let edge = Color::hex(0x2b2d38);
    let window = Color::hex(if dark { 0x101116 } else { 0x191a1f });
    p.rounded(Rect::new(x, y, w, h), 8., edge);
    p.rounded(Rect::new(x + 1., y + 1., w - 2., h - 2.), 7., window);
    p.rounded(
        Rect::new(x + 11., y + 11., 6., 6.),
        3.,
        Color::hex(0x53c47d),
    );
    p.text(
        Font::mono(11.),
        (x + 11., y + 22.),
        "$",
        Color::hex(0x5fd0e3),
    );
    p.rounded(
        Rect::new(x + 23., y + 26., (w * 0.46).max(16.), 4.),
        2.,
        Color::hex(0x8ea3b8),
    );
    p.rounded(
        Rect::new(x + 11., y + 37., (w * 0.66).max(20.), 4.),
        2.,
        Color::hex(0x4a4f5d),
    );
    p.rounded(
        Rect::new(x + 11., y + 46., (w * 0.44).max(16.), 4.),
        2.,
        Color::hex(0x3c404c),
    );
}

fn browser_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let page = Color::hex(if dark { 0x262c36 } else { 0xffffff });
    let top = Color::hex(if dark { 0x323a47 } else { 0xf2f3f6 });
    let address = Color::hex(if dark { 0x414b5c } else { 0xe6e8ee });
    p.rounded(Rect::new(x, y, w, h), 8., page);
    p.rounded(Rect::new(x + 10., y + 9., w - 20., 10.), 5., top);
    for (i, c) in [0xf26d5c, 0xf5bd4f, 0x5fc27e].into_iter().enumerate() {
        let dx = x + 14. + i as f32 * 8.;
        p.rounded(Rect::new(dx, y + 11.5, 5., 5.), 2.5, Color::hex(c));
    }
    p.rounded(
        Rect::new(x + 44., y + 11., (w - 56.).max(12.), 6.),
        3.,
        address,
    );
    let content_y = y + 26.;
    let gap = 6.;
    let block = ((w - 20. - gap * 2.) / 3.).max(10.);
    let bh = (h - 32.).max(14.);
    let orange = Color::hex(if dark { 0xc07c5a } else { 0xf6b08e });
    let blue = Color::hex(if dark { 0x4f6fa8 } else { 0x9dbcf5 });
    let green = Color::hex(if dark { 0x4f8a6a } else { 0x9ad7b2 });
    p.rounded(
        Rect::new(x + 10., content_y + 4., block, bh - 6.),
        6.,
        orange,
    );
    p.rounded(
        Rect::new(x + 10. + block + gap, content_y, block, bh),
        6.,
        blue,
    );
    p.rounded(
        Rect::new(x + 10. + (block + gap) * 2., content_y + 3., block, bh - 4.),
        6.,
        green,
    );
}

fn side_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, _h: f32) {
    let white = Color::hex(if dark { 0x2e2b31 } else { 0xffffff });
    let line = Color::hex(if dark { 0x57505c } else { 0xd8d5dc });
    let blue = Color::hex(if dark { 0x4f78b8 } else { 0x8fb6f4 });
    p.rounded(Rect::new(x + 2., y + 6., w * 0.64, 28.), 8., white);
    p.rounded(Rect::new(x + 12., y + 15., w * 0.42, 4.), 2., line);
    p.rounded(Rect::new(x + 12., y + 24., w * 0.28, 4.), 2., line);
    p.rounded(Rect::new(x + w * 0.48, y + 36., w * 0.48, 20.), 8., blue);
    p.rounded(
        Rect::new(x + w * 0.56, y + 44., w * 0.28, 4.),
        2.,
        Color::hex(if dark { 0xbcd2f7 } else { 0xffffff }),
    );
}

fn files_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let white = Color::hex(if dark { 0x2f2b24 } else { 0xffffff });
    let line = Color::hex(if dark { 0x5a5246 } else { 0xddd7c8 });
    let doc = Rect::new(x + w * 0.50, y + 4., w * 0.44, h - 8.);
    p.rounded(doc, 7., white);
    for (i, frac) in [0.62, 0.44, 0.54].into_iter().enumerate() {
        p.rounded(
            Rect::new(
                doc.x + 8.,
                doc.y + 10. + i as f32 * 9.,
                (doc.w - 16.) * frac,
                3.5,
            ),
            1.75,
            line,
        );
    }
    let colors = [0x5bb98b, 0x5f9fe8, 0xe3b14f, 0x6fa7ef];
    let indents = [0., 6., 6., 6.];
    let fracs = [0.62, 0.48, 0.70, 0.56];
    for i in 0..4 {
        let ry = y + 8. + i as f32 * 12.;
        let rx = x + 4. + indents[i];
        p.rounded(Rect::new(rx, ry, 8., 8.), 2.5, Color::hex(colors[i]));
        p.rounded(
            Rect::new(rx + 13., ry + 2.5, w * 0.30 * fracs[i], 3.5),
            1.75,
            line,
        );
    }
}

fn git_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, _h: f32) {
    let cap_bg = Color::hex(if dark { 0x3b3254 } else { 0xe8dcfa });
    let cap_ink = Color::hex(if dark { 0xcdb6f2 } else { 0x7b5ac4 });
    let line = Color::hex(if dark { 0x565066 } else { 0xddd7ea });
    p.rounded(
        Rect::new(x + 4., y + 4., (w * 0.44).max(44.), 18.),
        9.,
        cap_bg,
    );
    p.text(Font::mono(10.), (x + 13., y + 8.), "git", cap_ink);
    let dots = [0x5bb98b, 0xe8a65c, 0x9a94a8];
    let fracs = [0.72, 0.48, 0.60];
    for i in 0..3 {
        let ry = y + 30. + i as f32 * 11.;
        p.rounded(Rect::new(x + 6., ry, 6., 6.), 3., Color::hex(dots[i]));
        p.rounded(
            Rect::new(x + 17., ry + 1., (w * 0.56) * fracs[i], 4.),
            2.,
            line,
        );
    }
}

fn artifacts_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let back = Color::hex(if dark { 0x4a3a2e } else { 0xf1dcc9 });
    let mid = Color::hex(if dark { 0x5b4638 } else { 0xfaf0e6 });
    let front = Color::hex(if dark { 0x352e28 } else { 0xffffff });
    let line = Color::hex(if dark { 0x655a50 } else { 0xd9cfc4 });
    p.rounded(Rect::new(x + w * 0.32, y + 7., w * 0.46, h - 16.), 6., back);
    p.rounded(Rect::new(x + w * 0.21, y + 4., w * 0.46, h - 12.), 6., mid);
    let front_rect = Rect::new(x + w * 0.12, y + 9., w * 0.44, h - 18.);
    p.rounded(front_rect, 6., front);
    for (i, frac) in [0.66, 0.48, 0.58].into_iter().enumerate() {
        p.rounded(
            Rect::new(
                front_rect.x + 8.,
                front_rect.y + 10. + i as f32 * 8.5,
                (front_rect.w - 16.) * frac,
                3.5,
            ),
            1.75,
            line,
        );
    }
}

fn tasks_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let track = Color::hex(if dark { 0x2f4543 } else { 0xffffff });
    let colors = [0x5bb98b, 0x5f9fe8, 0xe8a65c];
    let fracs = [0.74, 0.52, 0.36];
    let left = w * 0.62;
    for i in 0..3 {
        let ry = y + 10. + i as f32 * 15.;
        p.rounded(Rect::new(x + 2., ry, left, 6.), 3., track);
        p.rounded(
            Rect::new(x + 2., ry, (left * fracs[i]).max(8.), 6.),
            3.,
            Color::hex(colors[i]),
        );
    }
    let cx = x + w * 0.84;
    let cy = y + h * 0.5;
    let r = (h * 0.27).max(9.);
    p.circle((cx, cy), r, 4., Color::hex(0x5bb98b));
    p.rounded(
        Rect::new(cx - 3., cy - 3., 6., 6.),
        3.,
        Color::hex(0xe8a65c),
    );
}

fn devices_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let purple = Color::hex(if dark { 0x6d5aa8 } else { 0x8d74d6 });
    let purple_screen = Color::hex(if dark { 0x2a2440 } else { 0xf1ebfc });
    let teal = Color::hex(if dark { 0x2f7d70 } else { 0x3fa08d });
    let teal_screen = Color::hex(if dark { 0x1e3f3a } else { 0xe8f6f2 });
    let rw = w * 0.36;
    let rh = h - 6.;
    let rx = x + w * 0.46;
    let ry = y + 2.;
    p.rounded(Rect::new(rx, ry, rw, rh), 8., purple);
    p.rounded(
        Rect::new(rx + 4., ry + 5., rw - 8., rh - 10.),
        5.,
        purple_screen,
    );
    for (i, c) in [0xf2a7c3, 0xf5c86b, 0x8fb6f4, 0x8ad3a8]
        .into_iter()
        .enumerate()
    {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        p.rounded(
            Rect::new(rx + 9. + col * 13., ry + 12. + row * 13., 7., 7.),
            2.,
            Color::hex(c),
        );
    }
    let fw = w * 0.38;
    let fh = h - 10.;
    let fx = x + w * 0.16;
    let fy = y + 8.;
    p.rounded(Rect::new(fx, fy, fw, fh), 8., teal);
    p.rounded(
        Rect::new(fx + 4., fy + 5., fw - 8., fh - 10.),
        5.,
        teal_screen,
    );
    for (i, c) in [0x5bb98b, 0xf5c86b, 0xf2a7c3, 0x8fb6f4]
        .into_iter()
        .enumerate()
    {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        p.rounded(
            Rect::new(fx + 10. + col * 12., fy + 11. + row * 12., 6., 6.),
            2.,
            Color::hex(c),
        );
    }
}

fn board_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let column = Color::hex(if dark { 0x263d48 } else { 0xffffff });
    let block = Color::hex(if dark { 0x34525f } else { 0xf3f7fa });
    let line = Color::hex(if dark { 0x6d8d9b } else { 0xc4d5de });
    let accents = [0x5bb98b, 0x5f9fe8, 0xe8a65c];
    let gap = (w * 0.05).max(4.);
    let col_w = ((w - gap * 2.) / 3.).max(10.);
    for (index, accent) in accents.into_iter().enumerate() {
        let cx = x + index as f32 * (col_w + gap);
        p.rounded(Rect::new(cx, y, col_w, h), 6., column);
        p.rounded(
            Rect::new(cx + 5., y + 6., (col_w * 0.42).max(5.), 4.),
            2.,
            Color::hex(accent),
        );
        let mut cy = y + 16.;
        let rows = if index == 0 { 2 } else { 1 };
        for _ in 0..rows {
            if cy + 12. > y + h {
                break;
            }
            p.rounded(Rect::new(cx + 4., cy, col_w - 8., 12.), 3., block);
            p.rounded(
                Rect::new(cx + 8., cy + 4.5, (col_w - 16.) * 0.7, 3.),
                1.5,
                line,
            );
            cy += 17.;
        }
    }
}

fn launcher_card(
    ui: &mut Ui<'_>,
    card: LauncherCard,
    dark: bool,
    enabled: bool,
    hint: &str,
) -> (bool, bool) {
    let t = ui.theme();
    // The transparent focusable canvas overlays the painted card without changing its
    // box or colors, while leaving the title label visible in the access tree.
    let (overlay, _) = ui
        .stack()
        .w_fill()
        .rounded(12)
        .hover(|s| s.border(1, t.border_strong))
        .children_with_response(|ui| {
            ui.column()
                .w_fill()
                .bg(card.background(dark))
                .border(1, t.border)
                .rounded(12)
                .p(10)
                .gap(8)
                .when(!enabled, |c| c.opacity(0.45))
                .children(|ui| {
                    ui.canvas(Sizing::FILL, 72)
                        .aria_label(card.title())
                        .pointer_events_none()
                        .paint(|p| card.illustration(p, dark));
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.icon(card.icon()).size(15).text_color(t.muted_foreground);
                        ui.text(card.title())
                            .text_size(13.)
                            .font_medium()
                            .w_fill()
                            .truncate();
                        if !hint.is_empty() {
                            ui.text(hint).text_size(11.).muted();
                        }
                    });
                });
            let overlay_canvas = ui
                .canvas(Sizing::FILL, Sizing::FILL)
                .keys(&[cpui::Key::Enter, cpui::Key::Space])
                .rounded(12)
                .aria_role(cpui::accesskit::Role::Button)
                .aria_label(card.title());
            let overlay_canvas = if enabled {
                overlay_canvas
            } else {
                overlay_canvas.aria_description(card.denied())
            };
            overlay_canvas.paint(|_| {})
        });
    let clicked = overlay.clicked()
        || ui.key_pressed_on(&overlay, cpui::Key::Enter)
        || ui.key_pressed_on(&overlay, cpui::Key::Space);
    (overlay.hovered(), clicked)
}

impl Desktop {
    pub(super) fn inspector_launcher(&mut self, ui: &mut Ui<'_>) {
        let dark = ui.theme().is_dark();
        let access = self.panel_access();
        let can_run = self.view.role.can_run();
        let has_session = self.view.active.is_some();
        let mut chosen = None;
        let mut open_terminal = false;
        let columns = if ui.available_width() < 260. { 1 } else { 2 };
        ui.scroll()
            .fill()
            .p(14)
            .gap(10)
            .scrollbar_gutter()
            .children(|ui| {
                ui.grid_cols(columns).w_fill().gap(10).children(|ui| {
                    for card in LauncherCard::ALL {
                        let enabled = match card {
                            LauncherCard::Terminal => access.terminal,
                            LauncherCard::Files => access.files,
                            LauncherCard::Git => access.git,
                            LauncherCard::Side => can_run && has_session,
                            LauncherCard::Requests => has_session,
                            _ => card.enabled(access, can_run),
                        };
                        let hint = match card {
                            LauncherCard::Terminal if enabled => "T",
                            LauncherCard::Browser if enabled => "P",
                            LauncherCard::Git if enabled => "G",
                            LauncherCard::Artifacts => "A",
                            LauncherCard::Files if enabled => {
                                if self.shelf.open_tabs.contains(&Tab::Files) {
                                    "已打开"
                                } else {
                                    ""
                                }
                            }
                            LauncherCard::Side if !has_session => "先发消息",
                            LauncherCard::Requests if !has_session => "先发消息",
                            LauncherCard::Device => "",
                            _ => "",
                        };
                        let (hovered, clicked) = launcher_card(ui, card, dark, enabled, hint);
                        if hovered {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if clicked {
                            if enabled {
                                chosen = Some(card);
                            } else if matches!(card, LauncherCard::Side | LauncherCard::Requests)
                                && !has_session
                            {
                                self.notice =
                                    "侧聊与请求面板需要先发送一条消息创建会话。".into();
                                self.request_composer_focus(composer::NEW_SESSION);
                            } else {
                                self.error = card.denied().to_owned();
                            }
                        }
                    }
                });
                let open_dir_terminal = ui
                    .button("在目录中打开终端")
                    .small()
                    .ghost()
                    .icon(I::Terminal)
                    .w_fill()
                    .disabled(!access.terminal)
                    .tooltip("在当前工作区目录中打开一个终端")
                    .clicked();
                if open_dir_terminal && access.terminal {
                    open_terminal = true;
                }
            });
        if let Some(card) = chosen {
            self.activate_launcher_card(card);
        }
        if open_terminal {
            self.open_tab(Tab::Terminal);
        }
    }

    pub(super) fn activate_launcher_card(&mut self, card: LauncherCard) {
        if !card.enabled(self.view.access, self.view.role.can_run()) {
            self.error = card.denied().to_owned();
            return;
        }
        match card {
            LauncherCard::Terminal => self.open_tab(Tab::Terminal),
            LauncherCard::Browser => self.open_browser_tab(),
            LauncherCard::Side => self.open_tab(Tab::Side),
            LauncherCard::Files => self.open_tab(Tab::Files),
            LauncherCard::Git => self.open_tab(Tab::Git),
            LauncherCard::Artifacts => self.open_tab(Tab::Artifacts),
            LauncherCard::Tasks => self.open_tab(Tab::Tasks),
            LauncherCard::Device => self.open(Page::Phone),
            LauncherCard::Board => self.open_tab(Tab::Board),
            LauncherCard::Requests => self.open_tab(Tab::Requests),
        }
    }
}

fn requests_art(p: &mut Painter<'_>, dark: bool, x: f32, y: f32, w: f32, h: f32) {
    let bg = Color::hex(if dark { 0x1d2417 } else { 0xffffff });
    let edge = Color::hex(if dark { 0x3c4a30 } else { 0xd8e0c8 });
    let bar1 = Color::hex(if dark { 0x8fd18a } else { 0x4b9e63 });
    let bar2 = Color::hex(if dark { 0x7fb3d5 } else { 0x4a90c2 });
    p.rounded(Rect::new(x, y, w, h), 8., bg);
    p.rounded(Rect::new(x + 1., y + 1., w - 2., h - 2.), 7., edge);
    for i in 0..3 {
        let row_y = y + 12. + i as f32 * ((h - 24.) / 3.).max(8.);
        let bw = (w * (0.72 - i as f32 * 0.16)).max(12.);
        p.rounded(
            Rect::new(x + 10., row_y, bw, 6.),
            3.,
            if i % 2 == 0 { bar1 } else { bar2 },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::Action;
    use aster_host::Host;
    use aster_protocol::{Capabilities, Role, Session};
    use tokio::sync::mpsc;

    fn desktop() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(16);
        app.actions = sender;
        app.view.role = Role::Admin;
        app.view.access = Capabilities {
            files: true,
            write_files: true,
            git: true,
            terminal: true,
            ..Default::default()
        };
        let session = Session {
            id: "main".into(),
            title: "Main".into(),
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
    fn launcher_opens_right_panel_without_registering_tabs() {
        let (mut app, _actions) = desktop();
        assert!(app.panel.chat());
        app.open_launcher();
        assert!(app.shelf.launcher);
        assert!(!app.browser.side);
        assert!(!app.panel.chat());
        assert!(app.shelf.open_tabs.is_empty());
    }

    #[test]
    fn open_tab_closes_launcher_and_dedups_open_tabs() {
        let (mut app, mut actions) = desktop();
        app.open_launcher();
        app.open_tab(Tab::Files);
        assert!(!app.shelf.launcher);
        assert_eq!(app.panel.tab(), Tab::Files);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Files]);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workspace {
                action: aster_protocol::WorkspaceAction::List { .. },
                ..
            }))
        ));
        app.open_tab(Tab::Files);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Files]);
        assert!(
            actions.try_recv().is_err(),
            "reopening the active tab must not fetch again"
        );
        app.open_tab(Tab::Git);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Files, Tab::Git]);
        assert_eq!(app.panel.tab(), Tab::Git);
    }

    #[test]
    fn closing_active_tab_switches_and_closing_last_closes_panel_when_enabled() {
        let (mut app, _actions) = desktop();
        let mut prefs = Preferences::default();
        prefs.experience.collapse_last_tab = true;
        app.changes = Some(Saver::detached(prefs));
        app.open_launcher();
        app.open_tab(Tab::Tasks);
        app.open_tab(Tab::Artifacts);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Tasks, Tab::Artifacts]);
        app.close_open_tab(Tab::Artifacts);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Tasks]);
        assert_eq!(app.panel.tab(), Tab::Tasks);
        assert!(!app.shelf.launcher);
        app.close_open_tab(Tab::Tasks);
        assert!(app.shelf.open_tabs.is_empty());
        assert!(app.panel.chat());
        assert!(!app.shelf.launcher);
        assert!(!app.browser.side);
    }

    #[test]
    fn toggle_inspector_opens_launcher_and_collapses_open_panel() {
        let (mut app, _actions) = desktop();
        app.toggle_inspector();
        assert!(app.shelf.launcher);
        assert!(!app.panel.chat());
        assert!(!app.browser.side);
        app.toggle_inspector();
        assert!(app.panel.chat());
        assert!(!app.shelf.launcher);
        app.toggle_inspector();
        app.open_tab(Tab::Files);
        app.toggle_inspector();
        assert!(app.panel.chat());
        assert!(!app.shelf.launcher);
        assert!(!app.browser.side);
    }

    #[test]
    fn launcher_cards_respect_permissions_and_report_denial() {
        let (mut app, _actions) = desktop();
        app.view.access = Capabilities::default();
        app.view.role = Role::Viewer;
        app.open_launcher();
        app.activate_launcher_card(LauncherCard::Terminal);
        assert!(app.shelf.launcher);
        assert!(!app.shelf.open_tabs.contains(&Tab::Terminal));
        assert!(!app.error.is_empty());
        app.error.clear();
        app.activate_launcher_card(LauncherCard::Files);
        assert!(app.shelf.launcher);
        assert!(!app.shelf.open_tabs.contains(&Tab::Files));
        assert!(!app.error.is_empty());
        app.error.clear();
        app.activate_launcher_card(LauncherCard::Git);
        assert!(app.shelf.launcher);
        assert!(!app.shelf.open_tabs.contains(&Tab::Git));
        app.error.clear();
        app.activate_launcher_card(LauncherCard::Side);
        assert!(app.shelf.launcher);
        assert!(!app.shelf.open_tabs.contains(&Tab::Side));
        assert!(!app.error.is_empty());
        app.error.clear();
        app.activate_launcher_card(LauncherCard::Tasks);
        assert!(!app.shelf.launcher);
        assert_eq!(app.panel.tab(), Tab::Tasks);
        assert_eq!(app.shelf.open_tabs, vec![Tab::Tasks]);
    }

    #[test]
    fn browser_card_opens_and_closes_side_tab() {
        let (mut app, _actions) = desktop();
        app.open_launcher();
        app.activate_launcher_card(LauncherCard::Browser);
        assert!(app.browser.side);
        assert!(app.shelf.open_browser_tab);
        assert!(!app.shelf.launcher);
        assert!(app.panel.chat());
        app.close_browser_tab();
        assert!(!app.browser.side);
        assert!(!app.shelf.open_browser_tab);
        assert!(!app.panel.chat());
        assert!(app.shelf.launcher);
    }

    #[test]
    fn device_card_navigates_to_phone_page() {
        let (mut app, _actions) = desktop();
        app.open_launcher();
        app.activate_launcher_card(LauncherCard::Device);
        assert!(matches!(app.page, Page::Phone));
    }

    struct RightPanel {
        app: Desktop,
        session: Session,
    }

    impl cpui::App for RightPanel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.app.dark {
                ui.set_theme(crate::design::theme(true));
            }
            if self.app.panel.chat() && !self.app.browser.side {
                ui.text("对话");
                return;
            }
            self.app.show_right_inspector(ui, &self.session);
        }
    }

    #[test]
    fn launcher_renders_and_whole_card_click_opens_tool() {
        use cpui_test::{Harness, Role, Setup};
        let (mut app, mut actions) = desktop();
        let session = app.view.active.clone().unwrap();
        app.open_launcher();
        let mut window = Harness::with(Setup::new().size(420, 640), RightPanel { app, session });
        assert!(window.find(Role::Button, "打开工具面板").is_some());
        let terminal = window.get(Role::Label, "终端");
        window.click_at(terminal.center());
        assert!(!window.app.app.shelf.launcher);
        assert_eq!(window.app.app.panel.tab(), Tab::Terminal);
        assert_eq!(window.app.app.shelf.open_tabs, vec![Tab::Terminal]);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workspace {
                action: aster_protocol::WorkspaceAction::Terminals,
                ..
            }))
        ));
        window.click(Role::Button, "关闭终端");
        assert!(!window.app.app.panel.chat());
        assert!(window.app.app.shelf.launcher);
        assert!(window.app.app.shelf.open_tabs.is_empty());
        window.frame();
        assert!(window.app.app.shelf.launcher);
        window.click(Role::Button, "关闭侧边面板");
        assert!(window.app.app.panel.chat());
        assert!(!window.app.app.shelf.launcher);
        window.app.app.open_tab(Tab::Terminal);
        window.frame();
        window.click(Role::Button, "打开工具面板");
        assert!(window.app.app.shelf.launcher);
        assert_eq!(window.app.app.panel.tab(), Tab::Terminal);
    }

    #[test]
    fn revoked_active_tool_falls_back_to_launcher() {
        use cpui_test::{Harness, Role, Setup};
        let (mut app, _actions) = desktop();
        app.open_tab(Tab::Files);
        let session = app.view.active.clone().unwrap();
        app.view.access.files = false;
        let mut window = Harness::with(Setup::new().size(420, 640), RightPanel { app, session });
        window.frame();
        assert!(window.app.app.shelf.launcher);
        assert!(!window.app.app.panel.chat());
        assert!(window.app.app.shelf.open_tabs.is_empty());
        assert!(window.find(Role::Label, "终端").is_some());
    }

    #[test]
    fn launcher_grid_renders_in_narrow_and_dark_widths() {
        use cpui_test::{Harness, Role, Setup};
        for (width, dark) in [(240, true), (460, false)] {
            let (mut app, _actions) = desktop();
            app.dark = dark;
            let session = app.view.active.clone().unwrap();
            app.open_launcher();
            let mut window =
                Harness::with(Setup::new().size(width, 600), RightPanel { app, session });
            window.frame();
            assert!(window.find(Role::Label, "移动设备").is_some());
        }
    }

    #[test]
    fn revoked_permissions_clean_open_tabs_and_close_active_tool() {
        let (mut app, _actions) = desktop();
        app.open_tab(Tab::Files);
        app.open_tab(Tab::Git);
        app.view.access.files = false;
        app.sync_open_tabs();
        assert_eq!(app.shelf.open_tabs, vec![Tab::Git]);
        app.view.access.git = false;
        app.sync_open_tabs();
        assert!(app.shelf.open_tabs.is_empty());
        assert!(app.panel.chat());
        assert!(app.shelf.tab.is_none());
    }

    struct LauncherOnly(Desktop);

    impl cpui::App for LauncherOnly {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.inspector_launcher(ui);
        }
    }

    #[test]
    fn launcher_cards_expose_button_role_tab_focus_and_keyboard_activation() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let (mut app, _actions) = desktop();
        app.open_launcher();
        app.view.access.terminal = false;
        let mut window = Harness::with(Setup::new().size(460, 640), LauncherOnly(app));

        let denied = window.get(TestRole::Button, "终端");
        assert!(!denied.node.is_disabled(), "denied card stays focusable");
        assert!(
            (100.0..=140.0).contains(&denied.rect().h) && denied.rect().w > 150.0,
            "card overlay keeps card geometry: {:?}",
            denied.rect()
        );
        assert_eq!(denied.node.description(), Some("当前主机未开放终端权限。"));
        assert!(window.get(TestRole::Button, "网页").rect().w > 0.);
        assert!(window.find(TestRole::Label, "终端").is_some());

        window.key(cpui::Key::Tab);
        assert_eq!(
            window.focused(),
            Some(window.get(TestRole::Button, "终端")),
            "Tab focuses the first launcher card button"
        );
        window.key(cpui::Key::Enter);
        assert!(window.app.0.shelf.launcher);
        assert!(!window.app.0.shelf.open_tabs.contains(&Tab::Terminal));
        assert!(window.app.0.error.contains("终端权限"));
        window.app.0.error.clear();

        window.key(cpui::Key::Tab);
        assert_eq!(window.focused(), Some(window.get(TestRole::Button, "网页")));
        window.key(cpui::Key::Space);
        assert!(
            window.app.0.browser.side,
            "Space activates the focused card"
        );
        assert!(window.app.0.error.is_empty());
    }
}
