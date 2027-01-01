use super::*;
use crate::experience::Experience;
use cpui::{Color, Rect, Sizing};

fn preview(ui: &mut Ui<'_>, flat: bool) {
    let t = ui.theme();
    ui.canvas(Sizing::FILL, 112)
        .rounded(8)
        .pointer_events_none()
        .paint(move |p| {
            let (w, h) = p.size();
            let scale = w / 263.;
            let mut block = |x: f32, y: f32, width: f32, height: f32, radius: f32, color| {
                p.rounded(
                    Rect::new(x * scale, y, width * scale, height),
                    radius,
                    color,
                );
            };
            let heading = t.surface.mix(t.foreground, 0.47);
            let line = t.surface.mix(t.foreground, 0.21);
            let faint = t.surface.mix(t.foreground, 0.12);
            let bot = Color::hex(0xffbea4);
            let project = Color::hex(0x46baff);
            block(0., 0., 263., h, 8., design::sidebar_bg(t.is_dark()));
            block(86., 5.5, 171.5, 101., 6., t.border);
            block(86.5, 6., 170.5, 100., 5.5, t.surface);
            for (y, width, ink) in [(13., 86., heading), (20., 125., faint), (27., 100., faint)] {
                block(93.5, y, width, 3., 1.5, ink);
            }
            block(93., 89.5, 157.5, 10., 5., t.border);
            block(93.5, 90., 156.5, 9., 4.5, t.surface);
            block(6., 103., 37.5, 3., 1.5, line);
            let mut item = |y: f32, width: f32, color: Color| {
                let size = if color == bot { 7. } else { 5. };
                let title = color == heading;
                block(
                    6.,
                    y - size / 2.,
                    size,
                    size,
                    if title { 2.5 } else { 1.5 },
                    color,
                );
                block(
                    9. + size,
                    y - 1.5,
                    width,
                    3.,
                    1.5,
                    if title { heading } else { line },
                );
            };
            if flat {
                for (i, width) in [46., 37., 43.].into_iter().enumerate() {
                    item(19. + 10.5 * i as f32, width, bot);
                }
                for (i, width) in [48., 39., 45., 34., 42.].into_iter().enumerate() {
                    item(56. + 8.5 * i as f32, width, project);
                }
                block(6., 9., 18., 3., 1.5, heading);
                block(6., 47., 22., 3., 1.5, heading);
            } else {
                for (y, width, color) in [
                    (13.5, 25., heading),
                    (23., 43., bot),
                    (32.5, 37., project),
                    (41., 46., project),
                    (51.5, 30., heading),
                    (61., 40., bot),
                    (70.5, 45., project),
                    (81., 22., heading),
                ] {
                    item(y, width, color);
                }
            }
        });
}

fn choice(ui: &mut Ui<'_>, flat: bool, selected: bool) -> bool {
    let t = ui.theme();
    let blue = Color::hex(0x3984fc);
    let (label, detail) = if flat {
        ("平铺", "Bot 在上，所有电脑的项目排在一起")
    } else {
        ("按电脑", "每台电脑一组，里面是它的 Bot 和项目")
    };
    let card = ui
        .stack()
        .w_fill()
        .rounded(12)
        .focus_within(|s| s.border(2, blue))
        .children(|ui| {
            ui.column()
                .w_fill()
                .rounded(12)
                .bg(t.surface)
                .border(
                    if selected { 2. } else { 1. },
                    if selected { blue } else { t.border },
                )
                .when(!selected, |c| c.shadow_sm())
                .p(10)
                .gap(4)
                .children(|ui| {
                    preview(ui, flat);
                    ui.row()
                        .w_fill()
                        .gap(4)
                        .pt(6)
                        .items_center()
                        .children(|ui| {
                            if selected {
                                ui.icon(I::Check).size(13).text_color(blue);
                            }
                            ui.text(label).text_size(13).font_medium().line_height(18);
                            if !flat {
                                ui.row()
                                    .rounded(4)
                                    .px(5)
                                    .bg(design::chip_bg(t.is_dark()))
                                    .children(|ui| {
                                        ui.text("默认").text_size(11).muted();
                                    });
                            }
                        });
                    ui.text(detail)
                        .w_fill()
                        .muted()
                        .text_size(12)
                        .line_height(17);
                });
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .keys(&[cpui::Key::Enter, cpui::Key::Space])
                .aria_role(cpui::accesskit::Role::Button)
                .aria_label(label)
                .aria_description(if selected { "已选择" } else { "未选择" })
                .paint(|_| {})
        });
    if card.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    card.clicked()
        || ui.key_pressed_on(&card, cpui::Key::Enter)
        || ui.key_pressed_on(&card, cpui::Key::Space)
}

fn panel(ui: &mut Ui<'_>, render: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .rounded(12)
        .border(1, t.border)
        .bg(t.surface)
        .shadow_sm()
        .children(render);
}

fn divider(ui: &mut Ui<'_>) {
    let border = ui.theme().border;
    ui.row().w_fill().h(1).bg(border).children(|_| {});
}

// Keep CPUI's switch for keyboard, focus and accessibility, and paint the
// rounded rectangular track within its native 36 x 20 hit target.
fn toggle(ui: &mut Ui<'_>, value: &mut bool, label: &str) {
    let t = ui.theme();
    ui.stack().size(36, 20).children(|ui| {
        let response = ui.switch(value, "").aria_label(label).response();
        let progress = ui.animate(label, if *value { 1. } else { 0. });
        let off = Color::hex(if t.is_dark() { 0x55555b } else { 0xc8c8cc });
        let track = off.mix(Color::hex(0x3984ef), progress);
        let track = if response.hovered() {
            track.mix(t.foreground, 0.08)
        } else {
            track
        };
        ui.canvas(36, 20).pointer_events_none().paint(|p| {
            p.rounded(Rect::new(0., 0., 36., 20.), 0., t.surface);
            p.rounded(Rect::new(2., 0., 32., 20.), 6., track);
            let x = 4. + 12. * progress;
            p.rounded(Rect::new(x, 3., 16., 16.), 4., Color::hex(0).alpha(0.12));
            p.rounded(Rect::new(x, 2., 16., 16.), 4., Color::hex(0xffffff));
        });
    });
}

fn setting(ui: &mut Ui<'_>, label: &str, detail: &str, value: Option<&mut bool>) {
    ui.row().w_fill().pl(16).pr(10).children(|ui| {
        row(ui, &mut true, label, detail, |ui| {
            if let Some(value) = value {
                toggle(ui, value, label);
            }
        });
    });
}

pub(super) fn render(ui: &mut Ui<'_>, options: &mut Experience) {
    let columns = if ui.available_width() < 500. { 1 } else { 2 };
    ui.grid_cols(columns).w_fill().gap(10).children(|ui| {
        for flat in [true, false] {
            if choice(ui, flat, options.flat_sidebar == flat) {
                options.flat_sidebar = flat;
            }
        }
    });
    panel(ui, |ui| {
        setting(
            ui,
            "悬停显示侧边栏",
            "侧边栏收起时，鼠标悬停在按钮上即浮出显示。",
            Some(&mut options.hover_sidebar),
        );
        divider(ui);
        setting(
            ui,
            "自动跟随当前会话",
            "切换会话时自动在侧边栏定位并滚到对应项。",
            Some(&mut options.auto_follow_session),
        );
        divider(ui);
        setting(
            ui,
            "在会话行显示最近活动时间",
            "空闲会话行尾显示 5m、2h 等活动时间。",
            Some(&mut options.show_activity_time),
        );
        divider(ui);
        setting(
            ui,
            "关闭最后一个标签页时收起侧边栏",
            "关掉最后一个标签页后直接收起侧边面板。",
            Some(&mut options.collapse_last_tab),
        );
    });
    panel(ui, |ui| {
        setting(
            ui,
            "侧边栏里的页面",
            "列在侧边栏顶部，拖动调整先后。隐藏后仍能从搜索打开。",
            None,
        );
        let mut order = options.sidebar_order();
        let mut visible = [
            &mut options.show_overview,
            &mut options.show_documents,
            &mut options.show_automations,
            &mut options.show_extensions,
            &mut options.show_usage,
            &mut options.show_remote,
        ];
        let t = ui.theme();
        ui.reorderable(&mut order, |i| *i)
            .w_fill()
            .gap(0)
            .show(|ui, index, _| {
                let (icon, label) = crate::navigation::sidebar_page(*index);
                ui.column().w_fill().children(|ui| {
                    divider(ui);
                    ui.row()
                        .w_fill()
                        .h(43)
                        .pl(14)
                        .pr(10)
                        .items_center()
                        .gap(9)
                        .children(|ui| {
                            ui.icon(I::GripVertical)
                                .size(13)
                                .text_color(t.muted_foreground);
                            ui.icon(icon).size(16).text_color(t.muted_foreground);
                            ui.text(label).text_size(13).w_fill();
                            toggle(ui, visible[*index], label);
                        });
                });
            });
        divider(ui);
        ui.row().h(48).pl(16).items_center().children(|ui| {
            let default = Experience::default().page_order;
            let unchanged = order == default && visible.iter().all(|v| **v);
            if ui
                .button("恢复默认")
                .outline()
                .disabled(unchanged)
                .clicked()
            {
                order = default;
                for v in visible {
                    *v = true;
                }
            }
        });
        options.page_order = order;
    });
}
