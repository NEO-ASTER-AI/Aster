use anyhow::{Context, Result, ensure};
use aster_protocol::{ScreenKey, ScreenModifier, ScreenReply, ScreenRequest};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::{xproto::*, xtest::ConnectionExt as _},
};

pub(super) fn run(request: ScreenRequest, control: bool) -> Result<ScreenReply> {
    // Only the service's configured display is addressable. No network or
    // display address is ever taken from the client.
    let (conn, screen) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen];
    let root = screen.root;
    let size = conn.get_geometry(root)?.reply()?;
    let (w, h) = (size.width, size.height);
    ensure!(
        w > 0
            && h > 0
            && w <= i16::MAX as u16
            && h <= i16::MAX as u16
            && u32::from(w) * u32::from(h) <= 16_777_216,
        "unsupported display size"
    );
    match request {
        ScreenRequest::Status => {
            return Ok(ScreenReply::Status {
                enabled: true,
                control: control
                    && conn
                        .xtest_get_version(2, 2)
                        .is_ok_and(|c| c.reply().is_ok()),
                platform: "Linux X11".into(),
            });
        }
        ScreenRequest::Frame { max_width, quality } => {
            ensure!(
                (320..=1920).contains(&max_width) && (25..=90).contains(&quality),
                "frame limits"
            );
            let (pixels, visual_id) = Image::get(&conn, root, 0, 0, w, h)?;
            let visual = screen
                .allowed_depths
                .iter()
                .flat_map(|d| &d.visuals)
                .find(|v| v.visual_id == visual_id)
                .context("unsupported X11 visual")?;
            let layout = PixelLayout::from_visual_type(*visual)?;
            let scale = (max_width as f32 / w as f32).min(1920. / h as f32).min(1.);
            let width = (w as f32 * scale).round().max(1.) as u32;
            let height = (h as f32 * scale).round().max(1.) as u32;
            let image = RgbImage::from_fn(width, height, |x, y| {
                let pixel = pixels.get_pixel(
                    (x * u32::from(w) / width) as u16,
                    (y * u32::from(h) / height) as u16,
                );
                let (r, g, b) = layout.decode(pixel);
                Rgb([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8])
            });
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&image)?;
            return Ok(ScreenReply::Frame {
                width: w,
                height: h,
                jpeg: STANDARD.encode(jpeg),
            });
        }
        ScreenRequest::Click {
            x,
            y,
            button,
            width,
            height,
        } => {
            ensure!(
                control && point_valid(x, y, width, height, w, h) && matches!(button, 1 | 3),
                "invalid pointer input"
            );
            move_pointer(&conn, root, x, y)?;
            click(&conn, root, button)?;
        }
        ScreenRequest::Wheel {
            x,
            y,
            delta,
            width,
            height,
        } => {
            ensure!(
                control
                    && point_valid(x, y, width, height, w, h)
                    && delta != 0
                    && i32::from(delta).abs() <= 1200,
                "invalid wheel input"
            );
            move_pointer(&conn, root, x, y)?;
            let button = if delta > 0 { 4 } else { 5 };
            let steps = (i32::from(delta).abs() + 119) / 120;
            for _ in 0..steps {
                click(&conn, root, button)?;
            }
        }
        ScreenRequest::Drag {
            x,
            y,
            to_x,
            to_y,
            button,
            width,
            height,
        } => {
            ensure!(
                control
                    && point_valid(x, y, width, height, w, h)
                    && to_x < w
                    && to_y < h
                    && matches!(button, 1 | 3),
                "invalid drag input"
            );
            move_pointer(&conn, root, x, y)?;
            conn.xtest_fake_input(BUTTON_PRESS_EVENT, button, 0, root, 0, 0, 0)?
                .check()?;
            let moved = move_pointer(&conn, root, to_x, to_y);
            let released = release_button(&conn, root, button);
            moved?;
            released?;
        }
        ScreenRequest::Key { key } => {
            ensure!(control);
            let sym = match key {
                ScreenKey::Enter => 0xff0d,
                ScreenKey::Escape => 0xff1b,
                ScreenKey::Tab => 0xff09,
                ScreenKey::Backspace => 0xff08,
                ScreenKey::Delete => 0xffff,
                ScreenKey::Left => 0xff51,
                ScreenKey::Right => 0xff53,
                ScreenKey::Up => 0xff52,
                ScreenKey::Down => 0xff54,
                ScreenKey::Home => 0xff50,
                ScreenKey::End => 0xff57,
                ScreenKey::Space => 0x20,
                ScreenKey::Character(ch) if ch.is_ascii() && !ch.is_ascii_control() => ch as u32,
                ScreenKey::Character(_) => anyhow::bail!("invalid key character"),
            };
            keys(&conn, root, [sym])?;
        }
        ScreenRequest::Shortcut { modifiers, key } => {
            ensure!(
                control
                    && (1..=3).contains(&modifiers.len())
                    && modifiers
                        .iter()
                        .enumerate()
                        .all(|(i, m)| !modifiers[..i].contains(m)),
                "invalid shortcut"
            );
            let mut symbols = modifiers
                .iter()
                .map(|modifier| match modifier {
                    ScreenModifier::Control => 0xffe3,
                    ScreenModifier::Shift => 0xffe1,
                    ScreenModifier::Alt => 0xffe9,
                    ScreenModifier::Super => 0xffeb,
                })
                .collect::<Vec<_>>();
            symbols.push(match key {
                ScreenKey::Enter => 0xff0d,
                ScreenKey::Escape => 0xff1b,
                ScreenKey::Tab => 0xff09,
                ScreenKey::Backspace => 0xff08,
                ScreenKey::Delete => 0xffff,
                ScreenKey::Left => 0xff51,
                ScreenKey::Right => 0xff53,
                ScreenKey::Up => 0xff52,
                ScreenKey::Down => 0xff54,
                ScreenKey::Home => 0xff50,
                ScreenKey::End => 0xff57,
                ScreenKey::Space => 0x20,
                ScreenKey::Character(ch) if ch.is_ascii() && !ch.is_ascii_control() => ch as u32,
                ScreenKey::Character(_) => anyhow::bail!("invalid shortcut key"),
            });
            chord(&conn, root, &symbols)?;
        }
        ScreenRequest::Text { text } => {
            ensure!(
                control
                    && (1..=256).contains(&text.len())
                    && text.bytes().all(|c| (32..=126).contains(&c)),
                "invalid key sequence"
            );
            keys(&conn, root, text.bytes().map(u32::from))?;
        }
    }
    Ok(ScreenReply::Ok)
}

fn point_valid(x: u16, y: u16, width: u16, height: u16, screen_w: u16, screen_h: u16) -> bool {
    width == screen_w && height == screen_h && x < screen_w && y < screen_h
}

fn move_pointer(conn: &impl Connection, root: Window, x: u16, y: u16) -> Result<()> {
    conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, root, x as i16, y as i16, 0)?
        .check()?;
    Ok(())
}

fn click(conn: &impl Connection, root: Window, button: u8) -> Result<()> {
    conn.xtest_fake_input(BUTTON_PRESS_EVENT, button, 0, root, 0, 0, 0)?
        .check()?;
    release_button(conn, root, button)
}

fn release_button(conn: &impl Connection, root: Window, button: u8) -> Result<()> {
    match fake(conn, BUTTON_RELEASE_EVENT, button, root) {
        Ok(()) => Ok(()),
        Err(first) => {
            let retry = fake(conn, BUTTON_RELEASE_EVENT, button, root);
            if retry.is_ok() { Ok(()) } else { Err(first) }
        }
    }
}

fn release_key(conn: &impl Connection, root: Window, key: u8) -> Result<()> {
    match fake(conn, KEY_RELEASE_EVENT, key, root) {
        Ok(()) => Ok(()),
        Err(first) => {
            let retry = fake(conn, KEY_RELEASE_EVENT, key, root);
            if retry.is_ok() { Ok(()) } else { Err(first) }
        }
    }
}

fn fake(conn: &impl Connection, kind: u8, detail: u8, root: Window) -> Result<()> {
    conn.xtest_fake_input(kind, detail, 0, root, 0, 0, 0)?
        .check()?;
    Ok(())
}

fn chord(conn: &impl Connection, root: Window, symbols: &[u32]) -> Result<()> {
    let sequence = resolve_keys(conn, symbols.iter().copied())?;
    let mut held = Vec::new();
    let result: Result<()> = (|| {
        for (key, _) in sequence.iter().take(sequence.len() - 1) {
            held.push(*key);
            conn.xtest_fake_input(KEY_PRESS_EVENT, *key, 0, root, 0, 0, 0)?
                .check()?;
        }
        let (key, shifted) = *sequence.last().context("empty shortcut")?;
        if shifted {
            let shift = resolve_keys(conn, [0xffe1])?[0].0;
            held.push(shift);
            conn.xtest_fake_input(KEY_PRESS_EVENT, shift, 0, root, 0, 0, 0)?
                .check()?;
        }
        held.push(key);
        conn.xtest_fake_input(KEY_PRESS_EVENT, key, 0, root, 0, 0, 0)?
            .check()?;
        release_key(conn, root, key)?;
        held.pop();
        Ok(())
    })();
    let mut release_error = None;
    for key in held.into_iter().rev() {
        if let Err(error) = fake(conn, KEY_RELEASE_EVENT, key, root) {
            release_error.get_or_insert(error);
        }
    }
    result?;
    if let Some(error) = release_error {
        return Err(error);
    }
    Ok(())
}

fn keys(
    conn: &impl Connection,
    root: Window,
    symbols: impl IntoIterator<Item = u32>,
) -> Result<()> {
    let sequence = resolve_keys(conn, symbols)?;
    let shift = resolve_keys(conn, [0xffe1])?[0].0;
    for (key, shifted) in sequence {
        let mut held = Vec::new();
        let result: Result<()> = (|| {
            if shifted {
                held.push(shift);
                conn.xtest_fake_input(KEY_PRESS_EVENT, shift, 0, root, 0, 0, 0)?
                    .check()?;
            }
            held.push(key);
            conn.xtest_fake_input(KEY_PRESS_EVENT, key, 0, root, 0, 0, 0)?
                .check()?;
            release_key(conn, root, key)?;
            held.pop();
            Ok(())
        })();
        let mut release_error = None;
        for key in held.into_iter().rev() {
            if let Err(error) = release_key(conn, root, key) {
                release_error.get_or_insert(error);
            }
        }
        result?;
        if let Some(error) = release_error {
            return Err(error);
        }
    }
    conn.get_input_focus()?.reply()?;
    Ok(())
}

fn resolve_keys(
    conn: &impl Connection,
    symbols: impl IntoIterator<Item = u32>,
) -> Result<Vec<(u8, bool)>> {
    let first = conn.setup().min_keycode;
    let count = conn
        .setup()
        .max_keycode
        .checked_sub(first)
        .and_then(|v| v.checked_add(1))
        .context("invalid keyboard map")?;
    let mapping = conn.get_keyboard_mapping(first, count)?.reply()?;
    let n = usize::from(mapping.keysyms_per_keycode);
    ensure!(n > 0);
    let find = |sym: u32| {
        mapping
            .keysyms
            .chunks_exact(n)
            .enumerate()
            .find_map(|(i, row)| {
                row.iter()
                    .take(2)
                    .position(|&s| s == sym)
                    .map(|column| (first + i as u8, column == 1))
            })
            .context("key unavailable in the active layout")
    };
    // Resolve every symbol before emitting a keystroke.
    symbols.into_iter().map(find).collect()
}
