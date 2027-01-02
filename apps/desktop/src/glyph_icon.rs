//! A glyph as a bitmap whose ink is centered in its box and scaled to fill it.
//!
//! A font centers a glyph by its advance, which leaves an emoji or a wide letter off-center and
//! small in a fixed tile. Drawing the glyph off-screen and cropping to its ink fixes both.

use cpui::{Bitmap, Color, Context, Offscreen, Theme};
use std::{cell::RefCell, collections::HashMap};

/// The canvas the glyph is drawn on, in logical pixels, and the font it is drawn at.
const CANVAS: f32 = 160.;
const FONT: f32 = 96.;

thread_local! {
    /// Rendered glyphs by their text, box size and ink color. Each thread draws only its own
    /// interface, so the cache needs no lock.
    static CACHE: RefCell<HashMap<(String, u32, u32), Option<Bitmap>>> =
        RefCell::new(HashMap::new());
}

/// The glyph's ink in a `size`×`size` bitmap, centered and scaled so its longer side fills the
/// box, or `None` when the glyph draws nothing.
pub(crate) fn filled(glyph: &str, size: u32, ink: Color) -> Option<Bitmap> {
    let key = (glyph.to_string(), size, packed(ink));
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(&key) {
            let bitmap =
                render(glyph, size, ink).and_then(|rgba| Bitmap::from_rgba(size, size, rgba));
            cache.insert(key.clone(), bitmap);
        }
        cache.get(&key).cloned().flatten()
    })
}

struct Glyph {
    text: String,
    ink: Color,
}

impl cpui::App for Glyph {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        ui.text(&self.text).text_size(FONT).text_color(self.ink);
    }
}

/// The glyph's ink as `size`×`size` non-premultiplied RGBA bytes.
fn render(glyph: &str, size: u32, ink: Color) -> Option<Vec<u8>> {
    let mut target = Offscreen::new_transparent(CANVAS, CANVAS, 2.).ok()?;
    let mut context = Context::new(Theme::light());
    context.frame(
        &mut target,
        &mut Glyph {
            text: glyph.to_string(),
            ink,
        },
    );
    let shot = target.snapshot();
    let pixel = |x: u32, y: u32| shot.pixels[(y * shot.width + x) as usize] >> 24;
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..shot.height {
        for x in 0..shot.width {
            if pixel(x, y) != 0 {
                left = left.min(x);
                top = top.min(y);
                right = right.max(x);
                bottom = bottom.max(y);
            }
        }
    }
    if left > right {
        return None;
    }
    let (width, height) = (right - left + 1, bottom - top + 1);
    // The snapshot is premultiplied ARGB; keep it premultiplied while scaling.
    let mut crop = image::RgbaImage::new(width, height);
    for (x, y, out) in crop.enumerate_pixels_mut() {
        let argb = shot.pixels[((top + y) * shot.width + left + x) as usize];
        *out = image::Rgba([
            (argb >> 16) as u8,
            (argb >> 8) as u8,
            argb as u8,
            (argb >> 24) as u8,
        ]);
    }
    let scale = size as f32 / width.max(height) as f32;
    let (scaled_width, scaled_height) = (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    );
    let scaled = image::imageops::resize(
        &crop,
        scaled_width,
        scaled_height,
        image::imageops::FilterType::Lanczos3,
    );
    let mut canvas = image::RgbaImage::new(size, size);
    image::imageops::replace(
        &mut canvas,
        &scaled,
        ((size - scaled_width) / 2) as i64,
        ((size - scaled_height) / 2) as i64,
    );
    let mut rgba = canvas.into_raw();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(rgba)
}

fn packed(color: Color) -> u32 {
    let channel = |value: f32| (value.clamp(0., 1.) * 255. + 0.5) as u32;
    (channel(color.r) << 16) | (channel(color.g) << 8) | channel(color.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink_box(rgba: &[u8], size: u32) -> Option<(u32, u32, u32, u32)> {
        let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..size {
            for x in 0..size {
                if rgba[((y * size + x) * 4 + 3) as usize] != 0 {
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x);
                    bottom = bottom.max(y);
                }
            }
        }
        (left <= right).then_some((left, top, right, bottom))
    }

    #[test]
    fn ink_is_centered_and_its_longer_side_fills_the_box() {
        for glyph in ["🦉", "🐻", "R", "研"] {
            for size in [48, 20] {
                let rgba = render(glyph, size, Color::hex(0x383838)).expect("glyph draws");
                assert_eq!(rgba.len(), (size * size * 4) as usize);
                let (left, top, right, bottom) = ink_box(&rgba, size).expect("ink");
                let (width, height) = (right - left + 1, bottom - top + 1);
                assert_eq!(width.max(height), size, "{glyph} at {size} fills the box");
                let slack = |extent: u32| (size - extent) / 2;
                assert!(
                    left.abs_diff(slack(width)) <= 1 && top.abs_diff(slack(height)) <= 1,
                    "{glyph} at {size}: ink at {left},{top} {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn blank_text_draws_nothing() {
        assert!(render(" ", 48, Color::hex(0x000000)).is_none());
    }

    #[test]
    fn the_cache_returns_the_same_bitmap_for_the_same_glyph() {
        let first = filled("🦉", 48, Color::hex(0x383838)).expect("owl draws");
        let again = filled("🦉", 48, Color::hex(0x383838)).expect("owl draws");
        assert_eq!(first, again);
        assert_eq!(first.size(), (48, 48));
        assert!(filled("🦉", 48, Color::hex(0xd0d0d0)).is_some());
    }
}
