//! Remote desktop lives outside the conversation and terminal event streams.
//! The UI asks for at most one frame at a time, only while the viewer is open.
use super::*;
use aster_protocol::{ScreenKey, ScreenModifier, ScreenReply, ScreenRequest};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Bitmap, Rect};
use std::time::{Duration, Instant};

struct Frame {
    desktop: (u16, u16),
    bitmap: Bitmap,
}

enum Event {
    Available { control: bool, platform: String },
    Disabled,
    Frame(Frame),
    Sent,
}

fn decode(reply: ScreenReply) -> anyhow::Result<Event> {
    match reply {
        ScreenReply::Status {
            enabled: true,
            control,
            platform,
        } => Ok(Event::Available { control, platform }),
        ScreenReply::Status { .. } => Ok(Event::Disabled),
        ScreenReply::Ok => Ok(Event::Sent),
        ScreenReply::Frame {
            width,
            height,
            jpeg,
        } => {
            anyhow::ensure!(
                width > 0 && height > 0 && jpeg.len() < 12 * 1024 * 1024,
                "无效画面"
            );
            let data = STANDARD.decode(jpeg)?;
            let mut reader = image::ImageReader::with_format(
                std::io::Cursor::new(data),
                image::ImageFormat::Jpeg,
            );
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(96 * 1024 * 1024);
            reader.limits(limits);
            let image = reader.decode()?.into_rgba8();
            let bitmap = Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
                .ok_or_else(|| anyhow::anyhow!("无效图像"))?;
            Ok(Event::Frame(Frame {
                desktop: (width, height),
                bitmap,
            }))
        }
    }
}

struct Channel {
    requests: mpsc::Sender<ScreenRequest>,
    replies: mpsc::Receiver<anyhow::Result<Event>>,
}

fn connect(host: Host, waker: cpui::Waker) -> Channel {
    let (requests, mut incoming) = mpsc::channel(12);
    let (out, replies) = mpsc::channel(4);
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        rt.block_on(async move {
            while let Some(request) = incoming.recv().await {
                if out.is_closed() {
                    break;
                }
                let result = tokio::select! {
                    _ = out.closed() => break,
                    result = host.screen(request) => result.and_then(decode),
                };
                if out.send(result).await.is_err() {
                    break;
                }
                waker.wake();
            }
        });
    });
    Channel { requests, replies }
}

#[derive(Default)]
pub struct Viewer {
    channel: Option<Channel>,
    available: Option<bool>,
    control: bool,
    controlling: bool,
    platform: String,
    error: String,
    frame: Option<Frame>,
    watching: bool,
    pending: bool,
    retrying: bool,
    next: Option<Instant>,
    quality: usize,
    text: String,
    drag_start: Option<(u16, u16)>,
}

pub(crate) fn map_position(
    point: (f32, f32),
    rect: Rect,
    desktop: (u16, u16),
) -> Option<(u16, u16)> {
    let (x, y) = (point.0 - rect.x, point.1 - rect.y);
    if !(0.0..rect.w).contains(&x)
        || !(0.0..rect.h).contains(&y)
        || desktop.0 == 0
        || desktop.1 == 0
    {
        return None;
    }
    Some((
        ((x / rect.w * desktop.0 as f32) as u16).min(desktop.0 - 1),
        ((y / rect.h * desktop.1 as f32) as u16).min(desktop.1 - 1),
    ))
}

impl Viewer {
    pub(crate) fn connected(&self) -> bool {
        self.channel.is_some()
    }

    fn request(&mut self, request: ScreenRequest) -> bool {
        if self
            .channel
            .as_ref()
            .is_some_and(|c| c.requests.try_send(request).is_ok())
        {
            return true;
        }
        self.error = "控制请求未发送，请重新连接或稍后重试。".into();
        false
    }

    fn receive(&mut self) {
        if let Some(channel) = &mut self.channel {
            while let Ok(event) = channel.replies.try_recv() {
                match event {
                    Ok(Event::Available { control, platform }) => {
                        self.available = Some(true);
                        self.control = control;
                        self.platform = platform;
                    }
                    Ok(Event::Disabled) => self.available = Some(false),
                    Ok(Event::Frame(frame)) => {
                        self.frame = Some(frame);
                        self.pending = false;
                        self.retrying = false;
                        self.next = Some(Instant::now() + Duration::from_millis(200));
                    }
                    Ok(Event::Sent) => {
                        self.retrying = false;
                        self.next = None;
                    }
                    Err(err) => {
                        if err.to_string().contains("429 Too Many Requests") {
                            self.retrying = true;
                            self.pending = false;
                            self.next = Some(Instant::now() + Duration::from_millis(700));
                            continue;
                        }
                        self.error = if err.to_string().contains("404 ") {
                            "此版本的主机尚未提供远程桌面。"
                        } else if err.to_string().contains("403 ") {
                            "主机未允许当前身份查看或控制屏幕。"
                        } else {
                            "无法读取屏幕或发送输入，请检查显示服务和主机授权。"
                        }
                        .into();
                        self.controlling = false;
                        self.watching = false;
                        self.frame = None;
                        self.text.clear();
                        self.pending = false;
                    }
                }
            }
            if channel.replies.is_closed() {
                self.error = "桌面连接已关闭。".into();
            }
        }
    }

    fn controls(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        if self.retrying {
            ui.text("主机暂时繁忙，画面请求将在片刻后重试。")
                .w_fill()
                .muted()
                .text_sm();
        }
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            let mut quality = self.quality;
            let _ = crate::navigation::popup_select!(
                ui,
                ui.select(&mut quality, &[(0, "均衡"), (1, "省流量"), (2, "高清")])
                    .w(104)
                    .small()
            );
            if quality != self.quality {
                self.quality = quality;
                self.next = None;
            }
            if let Some(frame) = &self.frame {
                ui.text(format!("{} × {}", frame.desktop.0, frame.desktop.1))
                    .text_sm()
                    .muted();
            }
            ui.spacer();
            if self.control {
                if self.controlling {
                    if ui
                        .button("停止控制")
                        .icon(I::Mouse)
                        .small()
                        .outline()
                        .clicked()
                    {
                        self.controlling = false;
                        self.text.clear();
                    }
                } else if ui
                    .button("启用控制")
                    .icon(I::Mouse)
                    .small()
                    .outline()
                    .clicked()
                {
                    ui.open_dialog("take-control");
                }
            }
            if ui.button("断开").icon(I::Power).small().outline().clicked() {
                *self = Self::default();
            }
        });
        ui.dialog("take-control")
            .title("允许向此电脑发送输入？")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("点击画面和发送按键会直接操作主机。离开此页即停止控制。")
                    .w_fill();
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        ui.close_dialog("take-control");
                    }
                    if ui.button("开始控制").primary().clicked() {
                        self.controlling = self.watching && self.control;
                        ui.close_dialog("take-control");
                    }
                });
            });
        let mut pointer_action = None;
        let max_height =
            (ui.window_size().1 - if self.controlling { 258. } else { 188. }).max(130.);
        ui.column()
            .fill()
            .items_center()
            .justify_center()
            .rounded(10)
            .bg(t.muted)
            .children(|ui| {
                if let Some(frame) = &self.frame {
                    let (w, h) = frame.bitmap.size();
                    let scale = ((ui.available_width() - 16.).max(50.) / w as f32)
                        .min(max_height / h as f32);
                    let (width, height) = (w as f32 * scale, h as f32 * scale);
                    ui.stack().w(width).h(height).children(|ui| {
                        ui.image(&frame.bitmap)
                            .size(width, height)
                            .alt("远程桌面画面");
                        if self.controlling {
                            let area = ui
                                .canvas(width, height)
                                .track_pointer()
                                .aria_label("点击远程屏幕")
                                .paint(|_| {});
                            if area.pressed()
                                && let Some(point) = ui.pointer()
                            {
                                self.drag_start = map_position(point, area.rect(), frame.desktop);
                            }
                            if area.released()
                                && let Some(point) = ui.pointer()
                                && let Some((x, y)) =
                                    map_position(point, area.rect(), frame.desktop)
                            {
                                if let Some((from_x, from_y)) = self.drag_start.take()
                                    && (from_x.abs_diff(x) > 3 || from_y.abs_diff(y) > 3)
                                {
                                    pointer_action = Some(ScreenRequest::Drag {
                                        x: from_x,
                                        y: from_y,
                                        to_x: x,
                                        to_y: y,
                                        button: 1,
                                        width: frame.desktop.0,
                                        height: frame.desktop.1,
                                    });
                                } else if area.clicked() || area.secondary_clicked() {
                                    pointer_action = Some(ScreenRequest::Click {
                                        x,
                                        y,
                                        button: if area.secondary_clicked() { 3 } else { 1 },
                                        width: frame.desktop.0,
                                        height: frame.desktop.1,
                                    });
                                }
                            }
                            if area.hovered() {
                                let input = ui.input();
                                let delta = if input.scroll_notches {
                                    -(input.scroll.signum() as i16) * 120
                                } else {
                                    (-(input.scroll * 3.).round() as i16).clamp(-1200, 1200)
                                };
                                if delta != 0
                                    && let Some(point) = ui.pointer()
                                    && let Some((x, y)) =
                                        map_position(point, area.rect(), frame.desktop)
                                {
                                    pointer_action = Some(ScreenRequest::Wheel {
                                        x,
                                        y,
                                        delta,
                                        width: frame.desktop.0,
                                        height: frame.desktop.1,
                                    });
                                }
                            }
                        }
                    });
                } else {
                    ui.text("正在读取画面…").muted();
                }
            });
        if let Some(request) = pointer_action {
            self.request(request);
        }
        if self.controlling {
            ui.row().w_fill().gap(5).items_center().children(|ui| {
                let enter = ui
                    .text_input(&mut self.text)
                    .w_fill()
                    .placeholder("发送可打印的英文字符")
                    .submitted();
                let valid = !self.text.is_empty()
                    && self.text.len() <= 256
                    && self.text.bytes().all(|b| (32..=126).contains(&b));
                if (ui.button("发送文本").small().disabled(!valid).clicked() || enter)
                    && valid
                    && self.request(ScreenRequest::Text {
                        text: self.text.clone(),
                    })
                {
                    self.text.clear();
                }
            });
            ui.flow().w_fill().gap(4).children(|ui| {
                for (label, key) in [
                    ("Enter", ScreenKey::Enter),
                    ("Esc", ScreenKey::Escape),
                    ("Tab", ScreenKey::Tab),
                    ("退格", ScreenKey::Backspace),
                    ("删除", ScreenKey::Delete),
                    ("←", ScreenKey::Left),
                    ("↑", ScreenKey::Up),
                    ("↓", ScreenKey::Down),
                    ("→", ScreenKey::Right),
                    ("Home", ScreenKey::Home),
                    ("End", ScreenKey::End),
                ] {
                    if ui.button(label).small().outline().clicked() {
                        self.request(ScreenRequest::Key { key });
                    }
                }
                for (label, key) in [
                    ("Ctrl+C", 'c'),
                    ("Ctrl+V", 'v'),
                    ("Ctrl+A", 'a'),
                    ("Ctrl+Z", 'z'),
                ] {
                    if ui.button(label).small().outline().clicked() {
                        self.request(ScreenRequest::Shortcut {
                            modifiers: vec![ScreenModifier::Control],
                            key: ScreenKey::Character(key),
                        });
                    }
                }
            });
        }
        if self.watching && !self.pending {
            let wait = self
                .next
                .map(|at| at.saturating_duration_since(Instant::now()))
                .unwrap_or_default();
            if wait.is_zero() {
                let (max_width, quality) = [(1280, 74), (800, 48), (1920, 88)][self.quality];
                self.pending = self.request(ScreenRequest::Frame { max_width, quality });
            } else {
                ui.request_repaint_after(wait);
            }
        }
    }
}

impl Desktop {
    pub(crate) fn remote_desktop(&mut self, ui: &mut Ui<'_>) {
        self.remote_content(ui, false);
    }

    pub(crate) fn remote_content(&mut self, ui: &mut Ui<'_>, embedded: bool) {
        let name = self.host_name().to_owned();
        let mut hosts = false;
        ui.column().fill().p(18).gap(12).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.icon(I::Monitor).size(18);
                ui.text(name).font_semibold().truncate().w_fill();
                if ui
                    .button("切换电脑")
                    .icon(I::Layers)
                    .small()
                    .outline()
                    .clicked()
                {
                    hosts = true;
                }
            });
            if self.offline || !self.view.role.can_shell() {
                design::empty(
                    ui,
                    I::Lock,
                    "远程桌面不可用",
                    "请连接已开放桌面的主机，并使用管理员或维护者身份。",
                );
                return;
            }
            let viewer = if embedded {
                &mut self.settings_scope.viewer
            } else {
                &mut self.remote
            };
            if viewer.channel.is_none() {
                viewer.channel = Some(connect(self.current.clone(), ui.waker()));
                viewer.request(ScreenRequest::Status);
            }
            viewer.receive();
            if !viewer.error.is_empty() {
                ui.text(&viewer.error).w_fill().muted();
                if ui.button("重新连接").outline().clicked() {
                    *viewer = Viewer::default();
                }
            } else if viewer.watching {
                viewer.controls(ui);
            } else {
                ui.column()
                    .fill()
                    .items_center()
                    .justify_center()
                    .gap(12)
                    .children(|ui| {
                        let color = ui.theme().muted_foreground;
                        ui.icon(I::Monitor).size(34).text_color(color);
                        match viewer.available {
                            Some(true) => {
                                ui.text(format!(
                                    "{} · {}",
                                    viewer.platform,
                                    if viewer.control {
                                        "可申请控制"
                                    } else {
                                        "仅查看"
                                    }
                                ))
                                .font_semibold();
                                ui.text("仅在查看期间传输画面，离开此页即断开。")
                                    .muted()
                                    .text_sm();
                                if ui.button("查看屏幕").primary().clicked() {
                                    viewer.watching = true;
                                }
                            }
                            Some(false) => {
                                ui.text("主机未开启桌面共享").font_semibold();
                                ui.text("请在主机配置中启用桌面共享。当前支持 Linux X11。")
                                    .text_sm()
                                    .muted();
                                if ui.button("检查主机状态").outline().clicked() {
                                    viewer.request(ScreenRequest::Status);
                                }
                            }
                            None => {
                                ui.text("正在检查主机能力…").muted();
                            }
                        }
                    });
            }
        });
        if hosts {
            self.open_computers();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scaled_bounds_reject_off_screen_clicks() {
        let rect = Rect::new(10., 20., 640., 360.);
        assert_eq!(
            map_position((330., 200.), rect, (1920, 1080)),
            Some((960, 540))
        );
        for point in [(9., 20.), (650., 100.), (30., 380.), (f32::NAN, 0.)] {
            assert_eq!(map_position(point, rect, (1920, 1080)), None);
        }
    }
}
