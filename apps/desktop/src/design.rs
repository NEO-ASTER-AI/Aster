//! Shared CPUI typography, surfaces and semantic colors.
use cpui::{Bitmap, Color, IconName as I, Theme, Ui};
use std::sync::OnceLock;

pub fn logo() -> &'static Bitmap {
    static MARK: OnceLock<Bitmap> = OnceLock::new();
    MARK.get_or_init(|| {
        Bitmap::from_png(include_bytes!("../../../resources/128.png")).expect("bundled Aster icon")
    })
}

pub fn theme(dark: bool) -> Theme {
    let c = Color::hex;
    let base = if dark { Theme::dark() } else { Theme::light() };
    let mut t = base
        .with_font_size(14.)
        .with_radius(8.)
        .with_accent(c(if dark { 0x8bb4ff } else { 0x305ee9 }));
    let pick = |light, dark_color| c(if dark { dark_color } else { light });
    t.background = pick(0xfafbfd, 0x10151e);
    t.foreground = pick(0x1b2b43, 0xe7edf8);
    t.surface = pick(0xffffff, 0x1a2230);
    t.muted = pick(0xedf1f8, 0x222e3f);
    t.muted_foreground = pick(0x60728d, 0x9eafc7);
    t.border = pick(0xdfe5ef, 0x2a3649);
    t.border_strong = pick(0xc1ccdf, 0x40526d);
    t.secondary = pick(0xe5edff, 0x243b5c);
    t.secondary_foreground = pick(0x2854cb, 0xb3d1ff);
    t.success = pick(0x087c69, 0x67dbc4);
    t.warning = pick(0x9d5a00, 0xe9b966);
    t.accent_foreground = pick(0xffffff, 0x102043);
    t.radius_lg = 14.;
    t.control_height = 35.;
    t.control_height_sm = 28.;
    t.row_height = 34.;
    t
}
pub fn label(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).text_size(12).font_semibold().muted();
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
    let bg = ui.theme().surface.mix(color, 0.11);
    ui.row()
        .px(8)
        .py(3)
        .bg(bg)
        .rounded(7)
        .gap(5)
        .items_center()
        .children(|ui| {
            ui.text(text).text_size(12).font_medium().text_color(color);
        });
}

pub fn state(ui: &mut Ui<'_>, value: &str) {
    let t = ui.theme();
    let (text, color) = match value {
        "completed" => ("已完成", t.success),
        "active" => ("已授权", t.success),
        "approved" => ("已批准", t.success),
        "idle" => ("就绪", t.muted_foreground),
        "running" => ("执行中", t.accent),
        "ready" => ("已就绪", t.accent),
        "question" => ("等待回答", t.warning),
        "answered" => ("已回答", t.success),
        "approval" => ("待审批", t.warning),
        "pending" => ("待确认", t.warning),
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
    badge(ui, text, color);
}
pub fn empty(ui: &mut Ui<'_>, symbol: I, title: &str, description: &str) {
    let t = ui.theme();
    ui.column()
        .fill()
        .gap(10)
        .p(16)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.row().bg(t.secondary).rounded(16).p(15).children(|ui| {
                ui.icon(symbol).size(26).text_color(t.secondary_foreground);
            });
            ui.text(title).text_size(19).font_semibold();
            ui.text(description).muted().text_sm();
        });
}
pub fn heading(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
    ui.column().gap(5).w_fill().children(|ui| {
        ui.text(title).font_bold().text_size(23);
        ui.text(subtitle).muted().w_fill();
    });
}
pub fn panel(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(12)
        .p(16)
        .gap(10)
        .children(render);
}
pub fn page(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    ui.scroll().fill().p(24).gap(18).children(render);
}
