//! 本机 Android 设备查看器。仅列出 adb 已授权且在线的设备；所有输入都需要逐类显式启用。
use cpui::{Bitmap, IconName as I, Ui};
use std::{
    io::{self, Read},
    process::{Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Device {
    serial: String,
    details: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Platform {
    #[default]
    Android,
    IosSimulator,
}

#[derive(Clone, Debug)]
enum Request {
    List,
    Capture(String),
    Tap {
        serial: String,
        x: u32,
        y: u32,
    },
    Swipe {
        serial: String,
        x1: u32,
        y1: u32,
        x2: u32,
        y2: u32,
        ms: u32,
    },
    Key {
        serial: String,
        key: &'static str,
    },
    Simulators,
    SimulatorCapture(String),
    OpenSimulator(String),
}

enum Reply {
    Devices(Platform, Vec<Device>),
    Frame(Bitmap, u32, u32),
    Done,
    Error(String),
}

struct Worker {
    requests: Sender<Request>,
    replies: Receiver<Reply>,
    cancelled: Arc<AtomicBool>,
}

impl Worker {
    fn start(adb: std::path::PathBuf, xcrun: std::path::PathBuf, waker: cpui::Waker) -> Self {
        let (send, receive) = mpsc::channel();
        let (reply_send, replies) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        thread::spawn(move || {
            while !worker_cancelled.load(Ordering::Relaxed) {
                let Ok(request) = receive.recv() else { break };
                if worker_cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let reply = match run_request(&adb, &xcrun, request, &worker_cancelled) {
                    Ok(reply) => reply,
                    Err(error) => Reply::Error(error),
                };
                let failed = matches!(&reply, Reply::Error(_));
                if reply_send.send(reply).is_err() {
                    break;
                }
                waker.wake();
                if failed {
                    break;
                }
            }
        });
        Self {
            requests: send,
            replies,
            cancelled,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

const ADB_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_SCREEN_BYTES: usize = 20 * 1024 * 1024;
const MAX_DEVICE_LIST_BYTES: usize = 1024 * 1024;
const MAX_COMMAND_OUTPUT_BYTES: usize = 4096;

fn bounded_read<R: Read + Send + 'static>(
    reader: R,
    limit: usize,
) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        reader
            .take(limit.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn output_limited(
    adb: &std::path::Path,
    args: &[&str],
    stdout_limit: usize,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Output, String> {
    let mut child = Command::new(adb)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动 adb，请确认 Android 平台工具已安装。".to_owned())?;
    let stdout = bounded_read(child.stdout.take().expect("piped stdout"), stdout_limit);
    let stderr = bounded_read(
        child.stderr.take().expect("piped stderr"),
        MAX_COMMAND_OUTPUT_BYTES,
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        if cancelled.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("设备面板已关闭，adb 操作已取消。".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法读取 adb 进程状态。".into());
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("adb 响应超时，请检查设备连接后重试。".into());
        }
        thread::sleep(Duration::from_millis(15));
    };
    let stdout = stdout
        .join()
        .map_err(|_| "无法读取 adb 输出。".to_owned())?
        .map_err(|_| "无法读取 adb 输出。".to_owned())?;
    let stderr = stderr
        .join()
        .map_err(|_| "无法读取 adb 错误输出。".to_owned())?
        .map_err(|_| "无法读取 adb 错误输出。".to_owned())?;
    if stdout.len() > stdout_limit || stderr.len() > MAX_COMMAND_OUTPUT_BYTES {
        return Err("adb 输出超过安全上限。".into());
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn output(adb: &std::path::Path, args: &[&str], cancelled: &AtomicBool) -> Result<Output, String> {
    let limit = if args == ["devices", "-l"] {
        MAX_DEVICE_LIST_BYTES
    } else if args.contains(&"screencap") {
        MAX_SCREEN_BYTES
    } else {
        MAX_COMMAND_OUTPUT_BYTES
    };
    output_limited(adb, args, limit, ADB_TIMEOUT, cancelled)
}

fn successful(out: Output) -> Result<Vec<u8>, String> {
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let message = String::from_utf8_lossy(&out.stderr);
        Err(if message.trim().is_empty() {
            "adb 命令失败，请检查设备连接。".into()
        } else {
            message.lines().next().unwrap_or("adb 命令失败").to_owned()
        })
    }
}

fn valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 128
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn parse_devices(data: &[u8]) -> Vec<Device> {
    String::from_utf8_lossy(data)
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let serial = fields.next()?;
            let state = fields.next()?;
            // "device" means adb has already authorized this connection. Do not show or act on
            // offline, unauthorized, or bootloader entries.
            if state != "device" || !valid_serial(serial) {
                return None;
            }
            Some(Device {
                serial: serial.to_owned(),
                details: fields.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

fn valid_udid(udid: &str) -> bool {
    udid.len() == 36
        && udid.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn parse_simulators(data: &[u8]) -> Vec<Device> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) else {
        return Vec::new();
    };
    let Some(groups) = value.get("devices").and_then(serde_json::Value::as_object) else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    for (runtime, items) in groups {
        let Some(items) = items.as_array() else {
            continue;
        };
        for item in items {
            let Some(udid) = item.get("udid").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if item.get("state").and_then(serde_json::Value::as_str) != Some("Booted")
                || !valid_udid(udid)
            {
                continue;
            }
            let name = item
                .get("name")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("iOS Simulator");
            devices.push(Device {
                serial: udid.to_owned(),
                details: format!(
                    "{name} · {}",
                    runtime.trim_start_matches("com.apple.CoreSimulator.SimRuntime.")
                ),
            });
        }
    }
    devices.sort_by(|a, b| a.details.cmp(&b.details).then(a.serial.cmp(&b.serial)));
    devices
}

fn read_file_limited(path: &std::path::Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|_| "无法读取 Simulator 截图。".to_owned())?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取 Simulator 截图。".to_owned())?;
    if bytes.len() > limit {
        return Err("Simulator 截图超过安全上限。".into());
    }
    Ok(bytes)
}

fn run_request(
    adb: &std::path::Path,
    xcrun: &std::path::Path,
    request: Request,
    cancelled: &AtomicBool,
) -> Result<Reply, String> {
    match request {
        Request::List => Ok(Reply::Devices(
            Platform::Android,
            parse_devices(&successful(output(adb, &["devices", "-l"], cancelled)?)?),
        )),
        Request::Capture(serial) if valid_serial(&serial) => {
            let bytes = successful(output(
                adb,
                &["-s", &serial, "exec-out", "screencap", "-p"],
                cancelled,
            )?)?;
            if bytes.is_empty() || bytes.len() > MAX_SCREEN_BYTES {
                return Err("设备返回的截图无效或过大。".into());
            }
            let mut reader = image::ImageReader::with_format(
                std::io::Cursor::new(bytes),
                image::ImageFormat::Png,
            );
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(96 * 1024 * 1024);
            reader.limits(limits);
            let img = reader
                .decode()
                .map_err(|_| "无法解码设备截图。".to_owned())?
                .into_rgba8();
            if img.width() == 0
                || img.height() == 0
                || img.width() > 4096
                || img.height() > 4096
                || u64::from(img.width()) * u64::from(img.height()) > 16_777_216
            {
                return Err("设备截图尺寸无效。".into());
            }
            let (w, h) = (img.width(), img.height());
            let bitmap = Bitmap::from_rgba(w, h, img.into_raw())
                .ok_or_else(|| "无法生成设备画面。".to_owned())?;
            Ok(Reply::Frame(bitmap, w, h))
        }
        Request::Capture(_) => Err("设备标识无效。".into()),
        Request::Tap { serial, x, y } if valid_serial(&serial) => {
            successful(output(
                adb,
                &[
                    "-s",
                    &serial,
                    "shell",
                    "input",
                    "tap",
                    &x.to_string(),
                    &y.to_string(),
                ],
                cancelled,
            )?)?;
            Ok(Reply::Done)
        }
        Request::Swipe {
            serial,
            x1,
            y1,
            x2,
            y2,
            ms,
        } if valid_serial(&serial) && ms <= 5000 => {
            successful(output(
                adb,
                &[
                    "-s",
                    &serial,
                    "shell",
                    "input",
                    "swipe",
                    &x1.to_string(),
                    &y1.to_string(),
                    &x2.to_string(),
                    &y2.to_string(),
                    &ms.to_string(),
                ],
                cancelled,
            )?)?;
            Ok(Reply::Done)
        }
        Request::Key { serial, key }
            if valid_serial(&serial)
                && matches!(
                    key,
                    "KEYCODE_BACK"
                        | "KEYCODE_HOME"
                        | "KEYCODE_ENTER"
                        | "KEYCODE_DPAD_UP"
                        | "KEYCODE_DPAD_DOWN"
                        | "KEYCODE_DPAD_LEFT"
                        | "KEYCODE_DPAD_RIGHT"
                ) =>
        {
            successful(output(
                adb,
                &["-s", &serial, "shell", "input", "keyevent", key],
                cancelled,
            )?)?;
            Ok(Reply::Done)
        }
        Request::Simulators => Ok(Reply::Devices(
            Platform::IosSimulator,
            parse_simulators(&successful(output(
                xcrun,
                &["simctl", "list", "devices", "booted", "-j"],
                cancelled,
            )?)?),
        )),
        Request::SimulatorCapture(serial) if valid_udid(&serial) => {
            let path = std::env::temp_dir().join(format!("aster-sim-{}.png", uuid::Uuid::new_v4()));
            let result = (|| {
                successful(output(
                    xcrun,
                    &[
                        "simctl",
                        "io",
                        &serial,
                        "screenshot",
                        path.to_str()
                            .ok_or_else(|| "临时截图路径无效。".to_owned())?,
                    ],
                    cancelled,
                )?)?;
                let bytes = read_file_limited(&path, MAX_SCREEN_BYTES)?;
                if bytes.is_empty() {
                    return Err("Simulator 未生成截图。".into());
                }
                let mut reader = image::ImageReader::with_format(
                    std::io::Cursor::new(bytes),
                    image::ImageFormat::Png,
                );
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(4096);
                limits.max_image_height = Some(4096);
                limits.max_alloc = Some(96 * 1024 * 1024);
                reader.limits(limits);
                let image = reader
                    .decode()
                    .map_err(|_| "无法解码 Simulator 截图。".to_owned())?
                    .into_rgba8();
                if image.width() == 0
                    || image.height() == 0
                    || u64::from(image.width()) * u64::from(image.height()) > 16_777_216
                {
                    return Err("Simulator 截图尺寸无效。".into());
                }
                let (width, height) = (image.width(), image.height());
                let bitmap = Bitmap::from_rgba(width, height, image.into_raw())
                    .ok_or_else(|| "无法生成 Simulator 画面。".to_owned())?;
                Ok(Reply::Frame(bitmap, width, height))
            })();
            let _ = std::fs::remove_file(path);
            result
        }
        Request::OpenSimulator(serial) if valid_udid(&serial) => {
            successful(output(
                std::path::Path::new("/usr/bin/open"),
                &["-a", "Simulator", "--args", "-CurrentDeviceUDID", &serial],
                cancelled,
            )?)?;
            Ok(Reply::Done)
        }
        Request::SimulatorCapture(_) | Request::OpenSimulator(_) => {
            Err("Simulator 标识无效。".into())
        }
        _ => Err("输入请求无效。".into()),
    }
}

#[derive(Default)]
pub struct DevicePanel {
    worker: Option<Worker>,
    platform: Platform,
    devices: Vec<Device>,
    selected: Option<String>,
    frame: Option<(Bitmap, u32, u32)>,
    viewing: bool,
    touch_enabled: bool,
    keys_enabled: bool,
    touch_start: Option<(u32, u32)>,
    pending: bool,
    listed: bool,
    next_frame: Option<Instant>,
    error: String,
}

impl DevicePanel {
    fn send(&mut self, request: Request) {
        if matches!(&request, Request::List | Request::Simulators) {
            self.error.clear();
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.requests.send(request).is_ok())
        {
            self.pending = true;
        } else {
            self.error = "设备工作线程已关闭。".into();
        }
    }

    fn receive(&mut self) {
        let replies = self
            .worker
            .as_ref()
            .map(|worker| worker.replies.try_iter().collect::<Vec<_>>())
            .unwrap_or_default();
        let mut disconnect = false;
        for reply in replies {
            self.pending = false;
            match reply {
                Reply::Devices(platform, devices) => {
                    if platform != self.platform {
                        continue;
                    }
                    self.listed = true;
                    if self
                        .selected
                        .as_ref()
                        .is_some_and(|s| !devices.iter().any(|d| &d.serial == s))
                    {
                        self.selected = None;
                        self.viewing = false;
                        self.frame = None;
                        self.touch_enabled = false;
                        self.keys_enabled = false;
                    }
                    self.devices = devices;
                }
                Reply::Frame(bitmap, w, h) => {
                    self.frame = Some((bitmap, w, h));
                    self.next_frame = Some(Instant::now() + Duration::from_millis(600));
                }
                Reply::Done => {}
                Reply::Error(error) => {
                    self.error = error;
                    self.touch_enabled = false;
                    self.keys_enabled = false;
                    self.touch_start = None;
                    self.viewing = false;
                    self.devices.clear();
                    self.selected = None;
                    self.listed = false;
                    self.next_frame = None;
                    disconnect = true;
                }
            }
        }
        if disconnect {
            self.worker = None;
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) {
        if self.worker.is_none() {
            self.worker = Some(Worker::start("adb".into(), "xcrun".into(), ui.waker()));
        }
        self.receive();
        if !self.listed
            && !self.pending
            && self.error.is_empty()
            && (self.platform == Platform::Android || cfg!(target_os = "macos"))
        {
            self.send(match self.platform {
                Platform::Android => Request::List,
                Platform::IosSimulator => Request::Simulators,
            });
        }
        let mut selected = self.selected.clone().unwrap_or_default();
        let mut platform = self.platform;
        let mut start = false;
        let mut touch_confirm = false;
        let mut keys_confirm = false;
        let mut touch = None;
        ui.column().fill().p(18).gap(12).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.icon(I::Smartphone).size(18);
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut platform,
                        &[
                            (Platform::Android, "Android"),
                            (Platform::IosSimulator, "iOS Simulator"),
                        ],
                    )
                    .small()
                );
                if ui
                    .button("刷新设备")
                    .icon(I::Refresh)
                    .small()
                    .outline()
                    .disabled(platform == Platform::IosSimulator && !cfg!(target_os = "macos"))
                    .clicked()
                {
                    self.send(match platform {
                        Platform::Android => Request::List,
                        Platform::IosSimulator => Request::Simulators,
                    });
                }
            });
            if platform != self.platform {
                self.platform = platform;
                self.devices.clear();
                self.selected = None;
                selected.clear();
                self.frame = None;
                self.viewing = false;
                self.touch_enabled = false;
                self.keys_enabled = false;
                self.touch_start = None;
                self.next_frame = None;
                self.listed = false;
                self.error.clear();
            }
            let choices = self
                .devices
                .iter()
                .map(|d| {
                    (
                        d.serial.clone(),
                        if d.details.is_empty() {
                            d.serial.clone()
                        } else {
                            format!("{} · {}", d.serial, d.details)
                        },
                    )
                })
                .collect::<Vec<_>>();
            if choices.is_empty() {
                if platform == Platform::IosSimulator && !cfg!(target_os = "macos") {
                    ui.text("iOS Simulator 截图仅能在 macOS 上读取。")
                        .w_fill()
                        .muted();
                    ui.text("请在 macOS 打开此面板并选择一个已启动的模拟器。")
                        .w_fill()
                        .text_sm()
                        .muted();
                } else if platform == Platform::IosSimulator {
                    ui.text(if self.pending {
                        "正在读取已启动的 iOS 模拟器…"
                    } else {
                        "没有已启动的 iOS 模拟器。"
                    })
                    .w_fill()
                    .muted();
                    ui.text("此面板只读取已启动模拟器的画面，不会启动或配对模拟器。")
                        .w_fill()
                        .text_sm()
                        .muted();
                } else {
                    ui.text(if self.pending {
                        "正在读取 adb 已授权设备…"
                    } else {
                        "未发现 adb 已授权且在线的设备。"
                    })
                    .w_fill()
                    .muted();
                    ui.text("此面板不会配对或连接新设备。请先在本机完成授权，再刷新列表。")
                        .w_fill()
                        .text_sm()
                        .muted();
                }
            } else {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut selected, &choices).w_fill().small()
                    );
                    if selected != self.selected.clone().unwrap_or_default() {
                        self.selected = Some(selected.clone());
                        self.viewing = false;
                        self.frame = None;
                        self.touch_enabled = false;
                        self.keys_enabled = false;
                        self.touch_start = None;
                    }
                    if ui
                        .button(if self.viewing {
                            "停止查看"
                        } else {
                            "查看画面"
                        })
                        .primary()
                        .small()
                        .clicked()
                    {
                        start = true;
                    }
                    if ui
                        .button("停止接管")
                        .small()
                        .outline()
                        .disabled(!self.touch_enabled && !self.keys_enabled)
                        .clicked()
                    {
                        self.touch_enabled = false;
                        self.keys_enabled = false;
                    }
                });
                if start {
                    if self.viewing {
                        self.viewing = false;
                        self.frame = None;
                        self.touch_enabled = false;
                        self.keys_enabled = false;
                    } else if let Some(serial) = self.selected.clone() {
                        self.viewing = true;
                        self.send(match platform {
                            Platform::Android => Request::Capture(serial),
                            Platform::IosSimulator => Request::SimulatorCapture(serial),
                        });
                    }
                }
                if self.viewing {
                    if platform == Platform::IosSimulator {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            if ui.button("打开 Simulator 交互").small().outline().clicked()
                                && let Some(serial) = self.selected.clone()
                            {
                                self.send(Request::OpenSimulator(serial));
                            }
                            ui.text("面板只读；触屏输入由 Simulator 应用接收。")
                                .text_sm()
                                .muted();
                        });
                    } else {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            if ui
                                .button(if self.touch_enabled {
                                    "关闭触屏操作"
                                } else {
                                    "启用触屏操作"
                                })
                                .small()
                                .outline()
                                .clicked()
                            {
                                touch_confirm = true;
                            }
                            if ui
                                .button(if self.keys_enabled {
                                    "关闭按键操作"
                                } else {
                                    "启用按键操作"
                                })
                                .small()
                                .outline()
                                .clicked()
                            {
                                keys_confirm = true;
                            }
                            ui.text("查看画面不会发送输入").text_sm().muted();
                        });
                        if touch_confirm {
                            ui.open_dialog("device-touch");
                        }
                        if keys_confirm {
                            ui.open_dialog("device-keys");
                        }
                        ui.dialog("device-touch")
                            .title("允许触屏操作此设备？")
                            .children(|ui| {
                                crate::navigation::PopupScope::open(ui);
                                ui.text("画面点击和滑动将直接操作所选设备。").w_fill();
                                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                                    if ui.button("取消").ghost().clicked() {
                                        ui.close_dialog("device-touch");
                                    }
                                    if ui.button("开始触屏操作").primary().clicked() {
                                        self.touch_enabled = true;
                                        ui.close_dialog("device-touch");
                                    }
                                });
                            });
                        ui.dialog("device-keys")
                            .title("允许向此设备发送按键？")
                            .children(|ui| {
                                crate::navigation::PopupScope::open(ui);
                                ui.text("下方按键会直接发送给所选设备。").w_fill();
                                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                                    if ui.button("取消").ghost().clicked() {
                                        ui.close_dialog("device-keys");
                                    }
                                    if ui.button("开始按键操作").primary().clicked() {
                                        self.keys_enabled = true;
                                        ui.close_dialog("device-keys");
                                    }
                                });
                            });
                    }
                    let max_height = (ui.window_size().1 - 250.).max(120.);
                    let muted = ui.theme().muted;
                    ui.column()
                        .fill()
                        .items_center()
                        .justify_center()
                        .rounded(10)
                        .bg(muted)
                        .children(|ui| {
                            if let Some((bitmap, w, h)) = &self.frame {
                                let (bw, bh) = bitmap.size();
                                let scale = ((ui.available_width() - 16.).max(60.) / bw as f32)
                                    .min(max_height / bh as f32);
                                let (width, height) = (bw as f32 * scale, bh as f32 * scale);
                                ui.stack().w(width).h(height).children(|ui| {
                                    ui.image(bitmap).size(width, height).alt(
                                        if platform == Platform::Android {
                                            "本机 Android 设备画面"
                                        } else {
                                            "iOS Simulator 画面"
                                        },
                                    );
                                    if self.touch_enabled {
                                        let area = ui
                                            .canvas(width, height)
                                            .track_pointer()
                                            .aria_label("触屏操作设备")
                                            .paint(|_| {});
                                        if area.pressed()
                                            && let Some(point) = ui
                                                .pointer()
                                                .and_then(|p| map_point(p, area.rect(), (*w, *h)))
                                        {
                                            self.touch_start.get_or_insert(point);
                                        }
                                        if area.released() {
                                            let end = ui
                                                .pointer()
                                                .and_then(|p| map_point(p, area.rect(), (*w, *h)));
                                            if let Some(start) = self.touch_start.take()
                                                && let Some(end) = end
                                            {
                                                touch = Some((start, end));
                                            }
                                        }
                                    }
                                });
                            } else {
                                ui.text(if self.pending {
                                    "正在读取设备画面…"
                                } else {
                                    "等待下一帧…"
                                })
                                .muted();
                            }
                        });
                    if let Some((start, end)) = touch
                        && let Some(serial) = self.selected.clone()
                    {
                        if start == end {
                            self.send(Request::Tap {
                                serial,
                                x: end.0,
                                y: end.1,
                            });
                        } else {
                            self.send(Request::Swipe {
                                serial,
                                x1: start.0,
                                y1: start.1,
                                x2: end.0,
                                y2: end.1,
                                ms: 350,
                            });
                        }
                    }
                    if self.keys_enabled {
                        ui.flow().w_fill().gap(5).children(|ui| {
                            for (label, key) in [
                                ("返回", "KEYCODE_BACK"),
                                ("主页", "KEYCODE_HOME"),
                                ("Enter", "KEYCODE_ENTER"),
                                ("↑", "KEYCODE_DPAD_UP"),
                                ("↓", "KEYCODE_DPAD_DOWN"),
                                ("←", "KEYCODE_DPAD_LEFT"),
                                ("→", "KEYCODE_DPAD_RIGHT"),
                            ] {
                                if ui.button(label).small().outline().clicked()
                                    && let Some(serial) = self.selected.clone()
                                {
                                    self.send(Request::Key { serial, key });
                                }
                            }
                        });
                    }
                    if !self.pending {
                        let delay = self
                            .next_frame
                            .map(|at| at.saturating_duration_since(Instant::now()))
                            .unwrap_or_default();
                        if delay.is_zero() {
                            if let Some(serial) = self.selected.clone() {
                                self.send(match platform {
                                    Platform::Android => Request::Capture(serial),
                                    Platform::IosSimulator => Request::SimulatorCapture(serial),
                                });
                            }
                        } else {
                            ui.request_repaint_after(delay);
                        }
                    }
                }
            }
            if !self.error.is_empty() {
                ui.text(&self.error).w_fill().muted();
            }
        });
    }
}

fn map_point(point: (f32, f32), rect: cpui::Rect, device: (u32, u32)) -> Option<(u32, u32)> {
    let x = point.0 - rect.x;
    let y = point.1 - rect.y;
    if !(0.0..rect.w).contains(&x) || !(0.0..rect.h).contains(&y) || device.0 == 0 || device.1 == 0
    {
        return None;
    }
    Some((
        (x / rect.w * device.0 as f32) as u32,
        (y / rect.h * device.1 as f32) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Writing an executable fake command while another test forks lets that child inherit the
    // writable descriptor, so exec can fail with ETXTBSY. Serialize the tests that create and
    // run fake commands.
    #[cfg(unix)]
    static FAKE_COMMAND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(unix)]
    fn lock_fake_commands() -> std::sync::MutexGuard<'static, ()> {
        FAKE_COMMAND_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn only_authorized_online_devices_are_listed() {
        let rows = parse_devices(b"List of devices attached\nphone-01 device product:p model:Pixel_8\noffline offline\nnot-authorized unauthorized\nboot bootloader\n");
        assert_eq!(
            rows,
            vec![Device {
                serial: "phone-01".into(),
                details: "product:p model:Pixel_8".into()
            }]
        );
    }

    #[test]
    fn only_booted_simulators_with_valid_udids_are_listed() {
        let data = br#"{
          "devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-18-0": [
              {"name":"iPhone 16","udid":"00000000-0000-0000-0000-000000000001","state":"Booted"},
              {"name":"iPhone 15","udid":"00000000-0000-0000-0000-000000000002","state":"Shutdown"},
              {"name":"Bad","udid":"not-an-id","state":"Booted"}
            ]
          }
        }"#;
        let devices = parse_simulators(data);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].serial, "00000000-0000-0000-0000-000000000001");
        assert_eq!(devices[0].details, "iPhone 16 · iOS-18-0");
    }

    #[test]
    fn touch_coordinates_are_scaled_and_clipped_to_the_frame() {
        let rect = cpui::Rect::new(10.0, 20.0, 100.0, 200.0);
        assert_eq!(map_point((60.0, 120.0), rect, (400, 800)), Some((200, 400)));
        assert_eq!(map_point((110.0, 120.0), rect, (400, 800)), None);
        assert_eq!(map_point((60.0, 19.0), rect, (400, 800)), None);
    }

    #[cfg(unix)]
    #[test]
    fn fake_adb_receives_only_allowlisted_selected_device_commands() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let _fake_commands = lock_fake_commands();
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("adb-fake");
        let log = dir.path().join("args");
        fs::write(&fake, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = devices ]; then printf 'List of devices attached\\nphone-01 device model:Fake\\nnew unauthorized\\n'; fi\n", log.display())).unwrap();
        let mut permissions = fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&fake, permissions).unwrap();
        let cancelled = AtomicBool::new(false);
        let listed = run_request(&fake, &fake, Request::List, &cancelled).unwrap();
        assert!(
            matches!(listed, Reply::Devices(Platform::Android, ref d) if d.len() == 1 && d[0].serial == "phone-01")
        );
        run_request(
            &fake,
            &fake,
            Request::Tap {
                serial: "phone-01".into(),
                x: 12,
                y: 34,
            },
            &cancelled,
        )
        .unwrap();
        let calls = fs::read_to_string(log).unwrap();
        assert_eq!(calls, "devices -l\n-s phone-01 shell input tap 12 34\n");
        assert!(!calls.contains("connect") && !calls.contains("pair"));
    }

    #[cfg(unix)]
    #[test]
    fn fake_xcrun_lists_only_booted_simulators_without_starting_any() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let _fake_commands = lock_fake_commands();
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("xcrun-fake");
        let log = dir.path().join("args");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\nprintf '%s' '{{\"devices\":{{\"com.apple.CoreSimulator.SimRuntime.iOS-18-0\":[{{\"name\":\"iPhone 16\",\"udid\":\"00000000-0000-0000-0000-000000000001\",\"state\":\"Booted\"}}]}}}}'\n",
                log.display()
            ),
        )
        .unwrap();
        let mut permissions = fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&fake, permissions).unwrap();
        let reply =
            run_request(&fake, &fake, Request::Simulators, &AtomicBool::new(false)).unwrap();
        assert!(
            matches!(reply, Reply::Devices(Platform::IosSimulator, ref devices) if devices.len() == 1)
        );
        assert_eq!(
            fs::read_to_string(log).unwrap(),
            "simctl list devices booted -j\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn fake_xcrun_captures_selected_simulator_to_bounded_temporary_file() {
        use std::{fs, io::Cursor, os::unix::fs::PermissionsExt};
        let _fake_commands = lock_fake_commands();
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("xcrun-fake");
        let source = dir.path().join("source.png");
        let log = dir.path().join("args");
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2, 3)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        fs::write(&source, png.into_inner()).unwrap();
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\ncp '{}' \"$5\"\n",
                log.display(),
                source.display()
            ),
        )
        .unwrap();
        let mut permissions = fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&fake, permissions).unwrap();
        let udid = "00000000-0000-0000-0000-000000000001";
        let reply = run_request(
            &fake,
            &fake,
            Request::SimulatorCapture(udid.into()),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(matches!(reply, Reply::Frame(_, 2, 3)));
        let call = fs::read_to_string(log).unwrap();
        assert!(call.starts_with(&format!("simctl io {udid} screenshot ")));
        let output_path = call.split_whitespace().last().unwrap();
        assert!(!std::path::Path::new(output_path).exists());
    }

    #[cfg(unix)]
    #[test]
    fn adb_timeout_output_limit_and_panel_cancellation_are_enforced() {
        use std::{fs, os::unix::fs::PermissionsExt, sync::atomic::AtomicBool};
        let _fake_commands = lock_fake_commands();
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("adb-fake");
        fs::write(&fake, "#!/bin/sh\nexec sleep 5\n").unwrap();
        let mut permissions = fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&fake, permissions).unwrap();
        let cancelled = AtomicBool::new(false);
        let began = Instant::now();
        let timeout = output_limited(
            &fake,
            &["devices", "-l"],
            1024,
            Duration::from_millis(75),
            &cancelled,
        )
        .unwrap_err();
        assert!(timeout.contains("超时"));
        assert!(began.elapsed() < Duration::from_secs(2));

        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let stopper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            stop.store(true, Ordering::Relaxed);
        });
        let result = output_limited(
            &fake,
            &["devices", "-l"],
            1024,
            Duration::from_secs(2),
            &cancelled,
        );
        stopper.join().unwrap();
        assert!(result.unwrap_err().contains("已取消"));

        fs::write(
            &fake,
            "#!/bin/sh\ndd if=/dev/zero bs=128 count=1 2>/dev/null\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&fake).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&fake, permissions).unwrap();
        assert!(
            output_limited(
                &fake,
                &["devices", "-l"],
                32,
                Duration::from_secs(1),
                &AtomicBool::new(false),
            )
            .unwrap_err()
            .contains("安全上限")
        );
    }
}
