//! Shared CPUI typography, surfaces and semantic colors.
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

pub fn theme(dark: bool) -> Theme {
    let c = Color::hex;
    let base = if dark { Theme::dark() } else { Theme::light() };
    let mut t = base
        .with_font_size(14.)
        .with_radius(8.)
        .with_accent(c(if dark { 0x99acff } else { 0x485dde }));
    let pick = |light, dark_color| c(if dark { dark_color } else { light });
    t.background = pick(0xf8f8f8, 0x131417);
    t.foreground = pick(0x252526, 0xe9eaee);
    t.surface = pick(0xffffff, 0x1a1c20);
    t.muted = pick(0xf0f0f2, 0x232529);
    t.muted_foreground = pick(0x737376, 0x9b9ea8);
    t.border = pick(0xe4e4e7, 0x2a2c32);
    t.border_strong = pick(0xdadadc, 0x3e4149);
    t.secondary = pick(0xeeeef1, 0x26262b);
    t.secondary_foreground = pick(0x3a3d47, 0xd4d6dd);
    t.success = pick(0x087a66, 0x61dcc9);
    t.warning = pick(0x9d5a00, 0xe9b966);
    t.accent_foreground = pick(0xffffff, 0x102043);
    t.shadow = c(0x0d1b3d).alpha(if dark { 0.18 } else { 0.04 });
    t.radius_sm = 5.;
    t.radius = 8.;
    t.radius_lg = 10.;
    t.control_height = 30.;
    t.control_height_sm = 24.;
    t.control_height_lg = 36.;
    t.row_height = 28.;
    t
}
pub fn label(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).text_size(11).font_semibold().muted();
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
        .rounded(6)
        .gap(4)
        .items_center()
        .children(|ui| {
            ui.text(text).text_size(11).font_medium().text_color(color);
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
    ui.row()
        .gap(4)
        .items_center()
        .px(7)
        .py(2)
        .rounded(6)
        .bg(t.surface.mix(color, 0.09))
        .children(|ui| {
            ui.canvas(5, 5)
                .paint(|p| p.rounded(cpui::Rect::new(0., 0., 5., 5.), 2.5, color));
            ui.text(text).text_size(11).font_medium().text_color(color);
        });
}
pub fn empty(ui: &mut Ui<'_>, symbol: I, title: &str, description: &str) {
    let t = ui.theme();
    ui.column()
        .fill()
        .gap(5)
        .p(12)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.row()
                .bg(t.secondary)
                .border(1, t.border)
                .rounded(8)
                .p(8)
                .children(|ui| {
                    ui.icon(symbol).size(18).text_color(t.muted_foreground);
                });
            ui.text(title).text_size(14).font_medium();
            if !description.is_empty() {
                ui.text(description).muted().text_sm();
            }
        });
}
pub fn heading(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
    ui.column().gap(3).w_fill().children(|ui| {
        ui.text(title).font_semibold().text_size(16);
        ui.text(subtitle).muted().text_sm().w_fill();
    });
}
pub fn panel(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(10)
        .p(12)
        .gap(8)
        .children(render);
}
pub fn page(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    ui.scroll().fill().p(16).gap(12).children(render);
}
