//! Windows primary-display capture and input through GDI and SendInput.
//! The host's explicit sharing/control policy is checked before this module is called.
use anyhow::{Result, ensure};
use aster_protocol::{ScreenKey, ScreenModifier, ScreenReply, ScreenRequest};
use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use std::{collections::BTreeSet, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, RGBQUAD, ReleaseDC, SRCCOPY,
        SelectObject,
    },
    UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN},
    },
};

pub(super) fn run(request: ScreenRequest, control: bool) -> Result<ScreenReply> {
    let (width, height) = dimensions()?;
    match request {
        ScreenRequest::Status => Ok(ScreenReply::Status {
            enabled: true,
            control,
            platform: "Windows desktop (primary display)".into(),
        }),
        ScreenRequest::Frame { max_width, quality } => {
            ensure!(
                (320..=1920).contains(&max_width) && (25..=90).contains(&quality),
                "frame limits"
            );
            let pixels = capture(width, height)?;
            let scale = (max_width as f32 / width as f32)
                .min(1920. / height as f32)
                .min(1.);
            let out_w = (width as f32 * scale).round().max(1.) as u32;
            let out_h = (height as f32 * scale).round().max(1.) as u32;
            let frame = RgbImage::from_fn(out_w, out_h, |x, y| {
                *pixels.get_pixel(x * width as u32 / out_w, y * height as u32 / out_h)
            });
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&frame)?;
            Ok(ScreenReply::Frame {
                width,
                height,
                jpeg: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, jpeg),
            })
        }
        ScreenRequest::Click {
            x,
            y,
            button,
            width: req_w,
            height: req_h,
        } => {
            ensure!(
                control
                    && point_valid(x, y, req_w, req_h, width, height)
                    && matches!(button, 1 | 3),
                "invalid pointer input"
            );
            let (down, up) = mouse_button(button)?;
            inject(&[
                mouse(x, y, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, width, height),
                mouse(0, 0, down, width, height),
                mouse(0, 0, up, width, height),
            ])?;
            Ok(ScreenReply::Ok)
        }
        ScreenRequest::Wheel {
            x,
            y,
            delta,
            width: req_w,
            height: req_h,
        } => {
            ensure!(
                control
                    && point_valid(x, y, req_w, req_h, width, height)
                    && delta != 0
                    && i32::from(delta).abs() <= 1200,
                "invalid wheel input"
            );
            let mut inputs = vec![mouse(
                x,
                y,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                width,
                height,
            )];
            for _ in 0..(i32::from(delta).abs() + 119) / 120 {
                inputs.push(mouse_data(
                    if delta > 0 { 120 } else { (-120i32) as u32 },
                    MOUSEEVENTF_WHEEL,
                ));
            }
            inject(&inputs)?;
            Ok(ScreenReply::Ok)
        }
        ScreenRequest::Drag {
            x,
            y,
            to_x,
            to_y,
            button,
            width: req_w,
            height: req_h,
        } => {
            ensure!(
                control
                    && point_valid(x, y, req_w, req_h, width, height)
                    && to_x < width
                    && to_y < height
                    && matches!(button, 1 | 3),
                "invalid drag input"
            );
            let (down, up) = mouse_button(button)?;
            inject(&[
                mouse(x, y, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, width, height),
                mouse(0, 0, down, width, height),
                mouse(
                    to_x,
                    to_y,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                    width,
                    height,
                ),
                mouse(0, 0, up, width, height),
            ])?;
            Ok(ScreenReply::Ok)
        }
        ScreenRequest::Key { key } => {
            ensure!(control);
            send_key(key, &[])?;
            Ok(ScreenReply::Ok)
        }
        ScreenRequest::Shortcut { modifiers, key } => {
            ensure!(
                control && (1..=3).contains(&modifiers.len()),
                "invalid shortcut"
            );
            for (i, modifier) in modifiers.iter().enumerate() {
                ensure!(
                    !modifiers[..i].contains(modifier),
                    "duplicate shortcut modifier"
                );
            }
            send_key(key, &modifiers)?;
            Ok(ScreenReply::Ok)
        }
        ScreenRequest::Text { text } => {
            ensure!(
                control
                    && !text.is_empty()
                    && text.encode_utf16().count() <= 256
                    && text.chars().all(|ch| !ch.is_control()),
                "invalid text"
            );
            let mut inputs = Vec::new();
            for unit in text.encode_utf16() {
                inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
                inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
            inject(&inputs)?;
            Ok(ScreenReply::Ok)
        }
    }
}

fn dimensions() -> Result<(u16, u16)> {
    // SAFETY: GetSystemMetrics has no pointer arguments and is valid on this process' desktop.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ensure!(
        w > 0
            && h > 0
            && w <= i16::MAX as i32
            && h <= i16::MAX as i32
            && w as u64 * h as u64 <= 16_777_216,
        "unsupported display size"
    );
    Ok((w as u16, h as u16))
}

fn capture(width: u16, height: u16) -> Result<RgbImage> {
    // SAFETY: Handles are checked and each acquired GDI resource is released on all paths below.
    unsafe {
        let screen = GetDC(null_mut());
        ensure!(!screen.is_null(), "GetDC failed");
        let memory = CreateCompatibleDC(screen);
        if memory.is_null() {
            ReleaseDC(null_mut(), screen);
            anyhow::bail!("CreateCompatibleDC failed");
        }
        let bitmap = CreateCompatibleBitmap(screen, i32::from(width), i32::from(height));
        if bitmap.is_null() {
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            anyhow::bail!("CreateCompatibleBitmap failed");
        }
        let old = SelectObject(memory, bitmap);
        let result = (|| -> Result<RgbImage> {
            ensure!(
                BitBlt(
                    memory,
                    0,
                    0,
                    i32::from(width),
                    i32::from(height),
                    screen,
                    0,
                    0,
                    SRCCOPY
                ) != 0,
                "BitBlt failed"
            );
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: i32::from(width),
                    biHeight: -i32::from(height),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [RGBQUAD {
                    rgbBlue: 0,
                    rgbGreen: 0,
                    rgbRed: 0,
                    rgbReserved: 0,
                }],
            };
            let mut bgra = vec![0u8; usize::from(width) * usize::from(height) * 4];
            SelectObject(memory, old);
            ensure!(
                GetDIBits(
                    screen,
                    bitmap,
                    0,
                    u32::from(height),
                    bgra.as_mut_ptr().cast(),
                    &mut info,
                    DIB_RGB_COLORS
                ) == i32::from(height),
                "GetDIBits failed"
            );
            let mut rgb = RgbImage::new(u32::from(width), u32::from(height));
            let (pixels, _) = bgra.as_chunks::<4>();
            for (&[blue, green, red, _], dst) in pixels.iter().zip(rgb.pixels_mut()) {
                *dst = Rgb([red, green, blue]);
            }
            Ok(rgb)
        })();
        SelectObject(memory, old);
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(null_mut(), screen);
        result
    }
}

fn point_valid(x: u16, y: u16, rw: u16, rh: u16, w: u16, h: u16) -> bool {
    rw == w && rh == h && x < w && y < h
}
fn norm(v: u16, extent: u16) -> i32 {
    ((u32::from(v) * 65535) / u32::from(extent - 1).max(1)) as i32
}
fn mouse(x: u16, y: u16, flags: u32, width: u16, height: u16) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: norm(x, width),
                dy: norm(y, height),
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn mouse_data(data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
fn mouse_button(button: u8) -> Result<(u32, u32)> {
    match button {
        1 => Ok((MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)),
        3 => Ok((MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)),
        _ => anyhow::bail!("unsupported mouse button"),
    }
}
fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_key(key: ScreenKey, modifiers: &[ScreenModifier]) -> Result<()> {
    let mut vks = modifiers
        .iter()
        .map(|m| match m {
            ScreenModifier::Control => VK_CONTROL,
            ScreenModifier::Shift => VK_SHIFT,
            ScreenModifier::Alt => VK_MENU,
            ScreenModifier::Super => VK_LWIN,
        })
        .collect::<Vec<_>>();
    let (vk, needs_shift) = match key {
        ScreenKey::Enter => (VK_RETURN, false),
        ScreenKey::Escape => (VK_ESCAPE, false),
        ScreenKey::Tab => (VK_TAB, false),
        ScreenKey::Backspace => (VK_BACK, false),
        ScreenKey::Delete => (VK_DELETE, false),
        ScreenKey::Left => (VK_LEFT, false),
        ScreenKey::Right => (VK_RIGHT, false),
        ScreenKey::Up => (VK_UP, false),
        ScreenKey::Down => (VK_DOWN, false),
        ScreenKey::Home => (VK_HOME, false),
        ScreenKey::End => (VK_END, false),
        ScreenKey::Space => (VK_SPACE, false),
        ScreenKey::Character(ch) if ch.is_ascii() && !ch.is_ascii_control() => {
            // SAFETY: VkKeyScanW accepts any UTF-16 code unit and has no side effects.
            let value = unsafe { VkKeyScanW(ch as u16) };
            ensure!(value != -1, "key unavailable in the active layout");
            let modifiers = (value as u16) >> 8;
            if modifiers & 2 != 0 && !vks.contains(&VK_CONTROL) {
                vks.push(VK_CONTROL);
            }
            if modifiers & 4 != 0 && !vks.contains(&VK_MENU) {
                vks.push(VK_MENU);
            }
            (value as u16 & 0xff, modifiers & 1 != 0)
        }
        ScreenKey::Character(_) => anyhow::bail!("invalid key character"),
    };
    if needs_shift && !vks.contains(&VK_SHIFT) {
        vks.push(VK_SHIFT);
    }
    let mut inputs = vks.iter().map(|v| key_input(*v, 0, 0)).collect::<Vec<_>>();
    inputs.push(key_input(vk, 0, 0));
    inputs.push(key_input(vk, 0, KEYEVENTF_KEYUP));
    inputs.extend(vks.iter().rev().map(|v| key_input(*v, 0, KEYEVENTF_KEYUP)));
    inject(&inputs)
}

fn inject(inputs: &[INPUT]) -> Result<()> {
    ensure!(
        !inputs.is_empty() && inputs.len() <= 1024,
        "input batch limit"
    );
    // SAFETY: INPUT values are fully initialized and the pointer stays valid for this call.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        // A short SendInput may accept a press without its matching release. Best effort release
        // every key and pointer button represented in this bounded batch before reporting failure.
        let mut keys = BTreeSet::new();
        let mut buttons = 0u32;
        for input in inputs {
            if input.r#type == INPUT_KEYBOARD {
                // SAFETY: the union arm matches INPUT_KEYBOARD, as set by our constructors.
                let key = unsafe { input.Anonymous.ki };
                keys.insert((key.wVk, key.wScan, key.dwFlags & KEYEVENTF_UNICODE));
            } else if input.r#type == INPUT_MOUSE {
                // SAFETY: the union arm matches INPUT_MOUSE, as set by our constructors.
                let flags = unsafe { input.Anonymous.mi.dwFlags };
                if flags & MOUSEEVENTF_LEFTDOWN != 0 {
                    buttons |= MOUSEEVENTF_LEFTUP;
                }
                if flags & MOUSEEVENTF_RIGHTDOWN != 0 {
                    buttons |= MOUSEEVENTF_RIGHTUP;
                }
            }
        }
        let mut releases = keys
            .into_iter()
            .map(|(vk, scan, unicode)| key_input(vk, scan, unicode | KEYEVENTF_KEYUP))
            .collect::<Vec<_>>();
        for up in [MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTUP] {
            if buttons & up != 0 {
                releases.push(mouse_data(0, up));
            }
        }
        if !releases.is_empty() {
            // SAFETY: cleanup inputs are initialized and bounded by the original batch.
            unsafe {
                SendInput(
                    releases.len() as u32,
                    releases.as_ptr(),
                    size_of::<INPUT>() as i32,
                );
            }
        }
    }
    ensure!(
        sent as usize == inputs.len(),
        "SendInput rejected the input batch"
    );
    Ok(())
}
