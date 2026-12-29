//! Original vector illustration for the welcome screen. No web content or render thread I/O.
use cpui::{Color, ColorStop, FillRule, GradientShape, IconName as I, Path, Rect, Sizing, Ui};
use std::f32::consts::{FRAC_PI_4, TAU};

pub fn constellation(ui: &mut Ui<'_>) {
    ui.canvas(Sizing::FILL, Sizing::FILL)
        .aria_label("服务器与多设备连接")
        .paint(|p| {
            let (w, h) = p.size();
            let unit = (w / 420.).min(h / 420.);
            if unit <= 0. {
                return;
            }
            let point = |x: f32, y: f32| (w * 0.5 + x * unit, h * 0.5 + y * unit);
            let square = |x: f32, y: f32, r: f32| {
                let (a, b) = point(x - r, y - r);
                Rect::new(a, b, r * 2. * unit, r * 2. * unit)
            };
            let c = Color::hex;
            let mint = c(0x79f4d9);
            let sky = c(0x88acff);
            let white = c(0xf6fbff);
            // A faint star field with deterministic positions keeps the first frame stable.
            for i in 0..112 {
                let k = i as f32;
                let x = 0.47 * (k * 27.16).sin() * w + w / 2.;
                let y = 0.48 * (k * 9.137 + 0.87).sin() * h + h / 2.;
                let d = (1. + (i % 5) as f32 * 0.35) * unit;
                p.rounded(
                    Rect::new(x, y, d, d),
                    d / 2.,
                    white.alpha(0.16 + (i % 5) as f32 * 0.07),
                );
            }
            for (i, r) in [194., 152., 114., 84.].iter().enumerate() {
                let tone = if i % 2 == 0 { sky } else { mint };
                p.circle(point(0., 0.), r * unit, unit, tone.alpha(0.13));
            }
            for (angle, color) in [(0.55, sky), (-0.55, mint)] {
                let ellipse = |v: f32| {
                    let (s, c) = f32::sin_cos(angle);
                    let a = v.cos() * 205.;
                    let b = v.sin() * 90.;
                    point(a * c - b * s, a * s + b * c)
                };
                for i in 0..140 {
                    let v = TAU * (i as f32 / 140.);
                    p.line(
                        ellipse(v),
                        ellipse(v + TAU / 140.),
                        1.1 * unit,
                        color.alpha(0.22 + 0.18 * v.cos()),
                    );
                }
                for a in [0.5, 2.28, 5.85] {
                    let center = ellipse(a);
                    let r = 3. * unit;
                    p.rounded(
                        Rect::new(center.0 - r, center.1 - r, 2. * r, 2. * r),
                        r,
                        color,
                    );
                    p.circle(center, 6. * unit, unit, color.alpha(0.4));
                }
            }
            for (x, y, icon, tone) in [
                (-135., -116., I::Laptop, sky),
                (146., -53., I::Smartphone, mint),
                (-95., 126., I::Terminal, sky),
                (124., 107., I::Server, mint),
            ] {
                p.rounded(square(x, y, 25.), 15. * unit, tone.alpha(0.35));
                p.rounded(square(x, y, 24.), 14. * unit, c(0x172a46));
                p.icon(icon, square(x, y, 11.), tone);
            }
            for n in (1..=12).rev() {
                p.rounded(
                    square(0., 0., 58. + n as f32 * 4.),
                    (26. + n as f32 * 4.) * unit,
                    sky.alpha(0.015),
                );
            }
            p.rounded(square(0., 0., 59.), 26. * unit, c(0x617999));
            p.fill_gradient(
                square(0., 0., 58.),
                25. * unit,
                GradientShape::Linear(150.),
                &[
                    ColorStop::new(c(0x203957), 0.),
                    ColorStop::new(c(0x0d1c32), 1.),
                ],
            );
            for i in 0..8 {
                let a = FRAC_PI_4 * i as f32;
                let vertex =
                    |u: f32, v: f32| point(u * a.cos() - v * a.sin(), u * a.sin() + v * a.cos());
                let (x, y) = vertex(9., 0.);
                let mut facet = Path::new();
                facet.move_to(x, y);
                for (x, y) in [vertex(23., 9.), vertex(45., 0.), vertex(23., -9.)] {
                    facet.line_to(x, y);
                }
                facet.close();
                p.fill_path(
                    &facet,
                    FillRule::NonZero,
                    if i % 2 == 0 { mint } else { sky },
                );
            }
            p.rounded(square(0., 0., 5.), 5. * unit, white);
        });
}
