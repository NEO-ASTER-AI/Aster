//! Shared CPUI typography, surfaces and semantic colors aligned with the Kettu workbench.
mod orbit;
use cpui::{Bitmap, Color, IconName as I, Theme, Ui};
pub use orbit::constellation;
use std::sync::OnceLock;

pub fn logo() -> &'static Bitmap {
    static MARK: OnceLock<Bitmap> = OnceLock::new();
    MARK.get_or_init(|| {
        Bitmap::from_png(include_bytes!("../../../resources/128.png")).expect("bundled Aster icon")
    })
}

/// Primary application canvas (`bg-app`).
pub fn app_bg(dark: bool) -> Color {
    Color::hex(if dark { 0x141416 } else { 0xffffff })
}

/// Desk and sidebar background (`bg-sidebar`).
pub fn sidebar_bg(dark: bool) -> Color {
    Color::hex(if dark { 0x0e0e10 } else { 0xf8f8f8 })
}

/// Opaque sidebar row hover fill matching a `sidebar_item`'s hover tint on `sidebar_bg`.
/// Rows with trailing controls paint this once on the row so child buttons do not split it.
pub fn sidebar_row_hover_bg(theme: &Theme) -> Color {
    sidebar_bg(theme.is_dark()).mix(theme.muted, 0.5)
}

/// Composer white card surface.
pub fn composer_card(dark: bool) -> Color {
    Color::hex(if dark { 0x1c1c1e } else { 0xffffff })
}

/// Composer footer tray surface.
pub fn composer_tray(dark: bool) -> Color {
    Color::hex(if dark { 0x161618 } else { 0xf5f5f5 })
}

/// Subtle chip / secondary surface.
pub fn chip_bg(dark: bool) -> Color {
    Color::hex(if dark { 0x2a2a2d } else { 0xf4f4f5 })
}

/// Hover tint relative to the underlying surface.
pub fn hover_bg(dark: bool) -> Color {
    Color::hex(if dark { 0xffffff } else { 0x000000 }).alpha(if dark { 0.06 } else { 0.04 })
}

/// Selected tint relative to the underlying surface.
pub fn active_bg(dark: bool) -> Color {
    Color::hex(if dark { 0xffffff } else { 0x000000 }).alpha(if dark { 0.08 } else { 0.06 })
}

pub fn blue(dark: bool) -> Color {
    Color::hex(if dark { 0x5b9aff } else { 0x0060e2 })
}

pub fn blue_soft(dark: bool) -> Color {
    blue(dark).alpha(if dark { 0.16 } else { 0.09 })
}

pub fn blue_ink(dark: bool) -> Color {
    Color::hex(if dark { 0xa3c6ff } else { 0x0a59cc })
}

/// Orange attention dot for items waiting on the user.
pub fn attention(dark: bool) -> Color {
    Color::hex(if dark { 0xfa6e28 } else { 0xfa5615 })
}

/// Soft blue-tinted primary capsule/circle button theme (send, approve once, primary pills).
pub fn soft_primary_theme(t: Theme, enabled: bool, dark: bool) -> Theme {
    let mut out = t;
    out.radius = 999.;
    out.radius_sm = 999.;
    out.radius_lg = 999.;
    out.control_height = 28.;
    out.control_height_sm = 24.;
    if enabled {
        out.accent = blue_soft(dark);
        out.accent_hover = blue(dark).alpha(if dark { 0.24 } else { 0.15 });
        out.accent_active = blue(dark).alpha(if dark { 0.30 } else { 0.20 });
        out.accent_foreground = blue_ink(dark);
    } else {
        out.accent = chip_bg(dark);
        out.accent_hover = chip_bg(dark);
        out.accent_active = chip_bg(dark);
        out.accent_foreground = t.muted_foreground;
    }
    out
}

pub fn theme(dark: bool) -> Theme {
    let c = Color::hex;
    let mut t = if dark { Theme::dark() } else { Theme::light() };
    t.font_size = 13.;
    t.font_size_sm = 11.5;
    t.font_size_heading = 16.5;
    t.font_size_title = 22.;
    t.radius_sm = 5.;
    t.radius = 6.;
    t.radius_lg = 12.;
    t.control_height = 28.;
    t.control_height_sm = 24.;
    t.control_height_lg = 36.;
    t.row_height = 30.;
    t.spacing = 8.;
    if dark {
        t.background = c(0x0e0e10);
        t.surface = c(0x212124);
        t.muted = c(0x2a2a2d);
        t.foreground = c(0xd0d0d0);
        t.muted_foreground = c(0x98989b);
        t.border = Color::hex(0xffffff).alpha(0.08);
        t.border_strong = Color::hex(0xffffff).alpha(0.18);
        t.accent = c(0x5b9aff);
        t.accent_hover = c(0x7db1ff);
        t.accent_active = c(0x4587f2);
        t.accent_foreground = c(0x0e0e10);
        t.secondary = c(0x2a2a2d);
        t.secondary_foreground = c(0xd0d0d0);
        t.success = c(0x6fbf8f);
        t.warning = c(0xd9b463);
        t.danger = c(0xea8a7d);
        t.shadow = Color::hex(0x000000).alpha(0.40);
        t.ring = blue(dark).alpha(0.35);
        t.scrim = Color::hex(0x000000).alpha(0.55);
    } else {
        t.background = c(0xf8f8f8);
        t.surface = c(0xffffff);
        t.muted = c(0xf4f4f5);
        t.foreground = c(0x383838);
        t.muted_foreground = c(0x686868);
        t.border = Color::hex(0x000000).alpha(0.06);
        t.border_strong = Color::hex(0x000000).alpha(0.16);
        t.accent = c(0x0060e2);
        t.accent_hover = c(0x0052c2);
        t.accent_active = c(0x004aa8);
        t.accent_foreground = c(0xffffff);
        t.secondary = c(0xf4f4f5);
        t.secondary_foreground = c(0x383838);
        t.success = c(0x2e7550);
        t.warning = c(0x936600);
        t.danger = c(0xac3b2d);
        t.shadow = Color::hex(0x000000).alpha(0.10);
        t.ring = blue(dark).alpha(0.22);
        t.scrim = Color::hex(0x000000).alpha(0.24);
    }
    t.switch_thumb_off = c(0xffffff);
    t
}

pub fn label(ui: &mut Ui<'_>, text: &str) {
    ui.text(text)
        .text_size(11.5)
        .font_semibold()
        .muted()
        .letter_spacing(0.2);
}
pub fn icon(ui: &mut Ui<'_>, name: &str, icon: I) -> bool {
    ui.button(name)
        .icon(icon)
        .icon_only()
        .ghost()
        .small()
        .tooltip(name)
        .clicked()
}

pub fn badge(ui: &mut Ui<'_>, text: &str, color: Color) {
    let bg = ui.theme().surface.mix(color, 0.10);
    ui.row()
        .px(7)
        .py(2)
        .bg(bg)
        .rounded(5)
        .gap(4)
        .items_center()
        .children(|ui| {
            ui.text(text)
                .text_size(11)
                .font_semibold()
                .text_color(color);
        });
}

pub fn turn_state(task: &aster_protocol::Task) -> &str {
    if task.state == "running" {
        if task.questions.iter().any(|q| q.state == "pending") {
            return "question";
        }
        if task.approval.is_some() {
            return "approval";
        }
    }
    &task.state
}

pub fn state(ui: &mut Ui<'_>, value: &str) {
    let t = ui.theme();
    let dark = t.is_dark();
    let (text, color) = match value {
        "completed" => ("已完成", t.success),
        "active" => ("已授权", t.success),
        "approved" => ("已批准", t.success),
        "idle" => ("就绪", t.muted_foreground),
        "running" => ("执行中", t.accent),
        "ready" => ("已就绪", t.accent),
        "question" => ("等待回答", attention(dark)),
        "answered" => ("已回答", t.success),
        "approval" => ("待审批", attention(dark)),
        "pending" => ("待确认", attention(dark)),
        "queued" => ("排队中", t.warning),
        "failed" => ("失败", t.danger),
        "rejected" => ("已拒绝", t.danger),
        "revoked" => ("已撤销", t.danger),
        "expired" => ("已过期", t.muted_foreground),
        "cancelling" => ("停止中", t.warning),
        "cancelled" => ("已取消", t.muted_foreground),
        "interrupted" => ("已中断", t.warning),
        other => (other, t.muted_foreground),
    };
    ui.row()
        .gap(5)
        .items_center()
        .px(6)
        .py(2)
        .rounded(5)
        .bg(color.alpha(0.09))
        .children(|ui| {
            ui.canvas(6, 6)
                .paint(|p| p.rounded(cpui::Rect::new(0., 0., 6., 6.), 3., color));
            ui.text(text).text_size(11).font_medium().text_color(color);
        });
}
pub fn empty(ui: &mut Ui<'_>, symbol: I, title: &str, description: &str) {
    let t = ui.theme();
    ui.column()
        .fill()
        .gap(6)
        .p(24)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.row().bg(t.muted).rounded(11).p(10).children(|ui| {
                ui.icon(symbol).size(18).text_color(t.muted_foreground);
            });
            ui.text(title).text_size(14).font_semibold();
            if !description.is_empty() {
                ui.text(description)
                    .muted()
                    .text_sm()
                    .line_height(20)
                    .line_clamp(3);
            }
        });
}
pub fn heading(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
    ui.column().gap(4).w_fill().children(|ui| {
        ui.text(title).font_semibold().text_size(20);
        if !subtitle.is_empty() {
            ui.text(subtitle).muted().text_sm().w_fill().line_height(20);
        }
    });
}
pub fn panel(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(12)
        .p(14)
        .gap(8)
        .children(render);
}
pub fn page(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    ui.scroll().fill().p(20).gap(14).children(render);
}
