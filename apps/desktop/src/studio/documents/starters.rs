use super::*;
use cpui::{Color, Rect, Sizing};

pub(super) struct Starter {
    pub format: Format,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub icon: I,
    pub draft_title: &'static str,
    pub body: &'static str,
}

pub(super) static STARTERS: [Starter; 6] = [
    Starter {
        format: Format::Markdown,
        title: "文档",
        subtitle: "说明、规格或笔记",
        icon: I::FileText,
        draft_title: "新文档",
        body: "# 标题\n\n写清背景与目标。\n\n## 要点\n\n- 第一点\n- 第二点\n",
    },
    Starter {
        format: Format::Slides,
        title: "幻灯片",
        subtitle: "分页讲解或分享的幻灯片",
        icon: I::Layers,
        draft_title: "未命名幻灯片",
        body: "# 标题\n\n副标题或要点\n\n---\n\n## 第二页\n\n- 要点一\n- 要点二\n",
    },
    Starter {
        format: Format::Sheet,
        title: "表格",
        subtitle: "行列数据与表格",
        icon: I::Table,
        draft_title: "未命名表格",
        body: "列 1,列 2\n内容 A,内容 B\n",
    },
    Starter {
        format: Format::Html,
        title: "网页",
        subtitle: "在预览中查看的静态网页",
        icon: I::Globe,
        draft_title: "未命名网页",
        body: "<section>\n<h1>标题</h1>\n<p>写清页面要展示的内容。</p>\n</section>\n",
    },
    Starter {
        format: Format::Canvas,
        title: "画布",
        subtitle: "按区域排布的形状与布局",
        icon: I::PenTool,
        draft_title: "未命名画布",
        body: "[\n  {\"x\":0.06,\"y\":0.10,\"w\":0.42,\"h\":0.34,\"color\":6000111},\n  {\"x\":0.54,\"y\":0.10,\"w\":0.40,\"h\":0.22,\"color\":10980346},\n  {\"x\":0.54,\"y\":0.36,\"w\":0.40,\"h\":0.30,\"color\":16098907},\n  {\"x\":0.06,\"y\":0.48,\"w\":0.42,\"h\":0.42,\"color\":6015152}\n]\n",
    },
    Starter {
        format: Format::Text,
        title: "纯文本",
        subtitle: "纯文本草稿与记录",
        icon: I::Text,
        draft_title: "未命名文本",
        body: "纯文本记录\n",
    },
];

pub(super) fn starter(format: Format) -> &'static Starter {
    STARTERS
        .iter()
        .find(|item| item.format == format)
        .unwrap_or(&STARTERS[0])
}

/// Paints the miniature preview for a starter card. Drawn with relative coordinates so the
/// illustration stays legible in both light and dark themes and at any card width.
pub(super) fn illustration(ui: &mut Ui<'_>, format: Format) {
    let dark = ui.theme().is_dark();
    ui.canvas(Sizing::FILL, 100)
        .rounded(10)
        .pointer_events_none()
        .paint(|p| {
            let (w, h) = p.size();
            let tile = if dark {
                Color::hex(0x1b1b1f)
            } else {
                Color::hex(0xf4f4f5)
            };
            let paper = if dark {
                Color::hex(0x26262b)
            } else {
                Color::hex(0xffffff)
            };
            let ink = if dark {
                Color::hex(0x3d3d44)
            } else {
                Color::hex(0xe4e4e7)
            };
            let ink_soft = if dark {
                Color::hex(0x33333a)
            } else {
                Color::hex(0xededf0)
            };
            let accent = if dark {
                Color::hex(0x6ea0ff)
            } else {
                Color::hex(0x2f6fed)
            };
            let shadow = Color::hex(0x000000).alpha(if dark { 0.25 } else { 0.06 });
            p.rounded(Rect::new(0., 0., w, h), 10., tile);
            let cw = w.min(h * 2.4);
            let ox = (w - cw) * 0.5;
            match format {
                Format::Markdown => {
                    let pw = cw * 0.60;
                    let px = ox + (cw - pw) * 0.5;
                    let py = 9.0;
                    let ph = h - 18.0;
                    p.rounded(Rect::new(px + 1.5, py + 2.0, pw, ph), 7., shadow);
                    p.rounded(Rect::new(px, py, pw, ph), 7., paper);
                    let inner_x = px + pw * 0.12;
                    let inner_w = pw * 0.76;
                    p.rounded(
                        Rect::new(inner_x, py + ph * 0.16, inner_w * 0.42, 5.0),
                        2.5,
                        accent,
                    );
                    for (i, ratio) in [0.92f32, 0.78, 0.86, 0.60].into_iter().enumerate() {
                        let y = py + ph * 0.34 + i as f32 * ph * 0.15;
                        p.rounded(Rect::new(inner_x, y, inner_w * ratio, 3.2), 1.6, ink);
                    }
                }
                Format::Slides => {
                    let sw = cw * 0.66;
                    let sx = ox + (cw - sw) * 0.5;
                    let sy = 12.0;
                    let sh = h - 24.0;
                    p.rounded(Rect::new(sx + 1.5, sy + 2.0, sw, sh), 8., shadow);
                    let slide = if dark {
                        Color::hex(0x274f9e)
                    } else {
                        Color::hex(0x2f6fed)
                    };
                    p.rounded(Rect::new(sx, sy, sw, sh), 8., slide);
                    p.rounded(
                        Rect::new(sx + sw * 0.10, sy + sh * 0.14, sw * 0.30, 4.5),
                        2.2,
                        Color::hex(0xffffff).alpha(0.9),
                    );
                    let base = sy + sh * 0.86;
                    let bar_w = sw * 0.10;
                    let gap = sw * 0.055;
                    for (i, ratio) in [0.22f32, 0.36, 0.28, 0.50].into_iter().enumerate() {
                        let bh = sh * ratio;
                        let bx = sx + sw * 0.10 + i as f32 * (bar_w + gap);
                        let color = if i == 3 {
                            Color::hex(0xffffff)
                        } else {
                            Color::hex(0xffffff).alpha(0.45)
                        };
                        p.rounded(Rect::new(bx, base - bh, bar_w, bh), 2.5, color);
                    }
                }
                Format::Sheet => {
                    let pw = cw * 0.64;
                    let px = ox + (cw - pw) * 0.5;
                    let py = 9.0;
                    let ph = h - 18.0;
                    p.rounded(Rect::new(px + 1.5, py + 2.0, pw, ph), 7., shadow);
                    p.rounded(Rect::new(px, py, pw, ph), 7., paper);
                    let gx = px + pw * 0.09;
                    let gy = py + ph * 0.12;
                    let gw = pw * 0.82;
                    let gh = ph * 0.76;
                    let (cols, rows) = (4, 4);
                    let gap = 3.0;
                    let cell_w = (gw - gap * (cols - 1) as f32) / cols as f32;
                    let cell_h = (gh - gap * (rows - 1) as f32) / rows as f32;
                    let header = if dark {
                        Color::hex(0x2e7550).alpha(0.55)
                    } else {
                        Color::hex(0x2e7550).alpha(0.18)
                    };
                    for r in 0..rows {
                        for c in 0..cols {
                            let x = gx + c as f32 * (cell_w + gap);
                            let y = gy + r as f32 * (cell_h + gap);
                            let color = if r == 0 {
                                header
                            } else if c == 0 {
                                accent.alpha(if dark { 0.25 } else { 0.14 })
                            } else if (r + c) % 2 == 0 {
                                ink
                            } else {
                                ink_soft
                            };
                            p.rounded(Rect::new(x, y, cell_w, cell_h), 2., color);
                        }
                    }
                }
                Format::Html => {
                    let fw = cw * 0.72;
                    let fx = ox + (cw - fw) * 0.5;
                    let fy = 10.0;
                    let fh = h - 20.0;
                    p.rounded(Rect::new(fx + 1.5, fy + 2.0, fw, fh), 8., shadow);
                    p.rounded(Rect::new(fx, fy, fw, fh), 8., paper);
                    let bar_h = fh * 0.20;
                    let bar = if dark {
                        Color::hex(0x2f2f35)
                    } else {
                        Color::hex(0xf0f0f3)
                    };
                    p.rounded(Rect::new(fx, fy, fw, bar_h), [8., 8., 0., 0.], bar);
                    for (i, dot) in [0xe57373u32, 0xf0c36b, 0x81c784].into_iter().enumerate() {
                        let cx = fx + 9.0 + i as f32 * 8.0;
                        let cy = fy + bar_h * 0.5;
                        p.rounded(
                            Rect::new(cx - 2.2, cy - 2.2, 4.4, 4.4),
                            2.2,
                            Color::hex(dot).alpha(0.9),
                        );
                    }
                    p.line((fx, fy + bar_h), (fx + fw, fy + bar_h), 1.0, ink);
                    let nx = fx + fw * 0.08;
                    let ny = fy + bar_h + fh * 0.10;
                    p.rounded(Rect::new(nx, ny, fw * 0.16, 5.0), 2.5, accent);
                    p.rounded(
                        Rect::new(nx + fw * 0.22, ny + 1.0, fw * 0.12, 3.0),
                        1.5,
                        ink,
                    );
                    p.rounded(
                        Rect::new(nx + fw * 0.38, ny + 1.0, fw * 0.10, 3.0),
                        1.5,
                        ink,
                    );
                    let cy = ny + fh * 0.12;
                    p.rounded(
                        Rect::new(nx, cy, fw * 0.34, 5.0),
                        2.5,
                        if dark {
                            Color::hex(0x55555e)
                        } else {
                            Color::hex(0x9a9aa3)
                        },
                    );
                    p.rounded(Rect::new(nx, cy + 9.0, fw * 0.50, 3.0), 1.5, ink);
                    p.rounded(Rect::new(nx, cy + 15.0, fw * 0.42, 3.0), 1.5, ink);
                    let by = cy + 21.0;
                    p.rounded(Rect::new(nx, by, fw * 0.16, 6.0), 3.0, accent);
                    let cards_y = by + 10.0;
                    let card_h = (fy + fh - 6.0 - cards_y).max(6.0);
                    let card_w = (fw * 0.82 - 6.0) / 3.0;
                    for i in 0..3 {
                        let bx = nx + i as f32 * (card_w + 3.0);
                        p.rounded(Rect::new(bx, cards_y, card_w, card_h), 3.0, ink_soft);
                    }
                }
                Format::Canvas => {
                    let step = 12.0;
                    let dot = if dark {
                        Color::hex(0x33333a)
                    } else {
                        Color::hex(0xd9d9de)
                    };
                    let mut gy = 8.0;
                    while gy < h - 4.0 {
                        let mut gx = ox + 4.0;
                        while gx < ox + cw - 4.0 {
                            p.rounded(Rect::new(gx, gy, 2.0, 2.0), 1.0, dot);
                            gx += step;
                        }
                        gy += step;
                    }
                    let bx = ox + cw * 0.12;
                    let by = 14.0;
                    let bw = cw * 0.76;
                    let bh = h - 28.0;
                    let line = accent.alpha(0.6);
                    p.line(
                        (bx + bw * 0.36, by + bh * 0.30),
                        (bx + bw * 0.46, by + bh * 0.17),
                        1.5,
                        line,
                    );
                    p.line(
                        (bx + bw * 0.50, by + bh * 0.32),
                        (bx + bw * 0.50, by + bh * 0.44),
                        1.5,
                        line,
                    );
                    p.line(
                        (bx + bw * 0.20, by + bh * 0.48),
                        (bx + bw * 0.20, by + bh * 0.60),
                        1.5,
                        line,
                    );
                    let blocks: [(f32, f32, f32, f32, u32); 4] = [
                        (
                            0.02,
                            0.10,
                            0.34,
                            0.38,
                            if dark { 0x3f6bb8 } else { 0x9fc0ff },
                        ),
                        (
                            0.46,
                            0.02,
                            0.32,
                            0.30,
                            if dark { 0x6a5bb0 } else { 0xc8b8ff },
                        ),
                        (
                            0.40,
                            0.44,
                            0.44,
                            0.44,
                            if dark { 0xb5793c } else { 0xffc99a },
                        ),
                        (
                            0.06,
                            0.60,
                            0.28,
                            0.30,
                            if dark { 0x3c8a7a } else { 0xa7e3d4 },
                        ),
                    ];
                    for (x, y, bw_ratio, bh_ratio, color) in blocks {
                        p.rounded(
                            Rect::new(bx + bw * x, by + bh * y, bw * bw_ratio, bh * bh_ratio),
                            5.0,
                            Color::hex(color),
                        );
                    }
                }
                Format::Text => {
                    let pw = cw * 0.66;
                    let px = ox + (cw - pw) * 0.5;
                    let py = 9.0;
                    let ph = h - 18.0;
                    p.rounded(Rect::new(px + 1.5, py + 2.0, pw, ph), 7., shadow);
                    p.rounded(
                        Rect::new(px, py, pw, ph),
                        7.,
                        if dark {
                            Color::hex(0x1f1f23)
                        } else {
                            Color::hex(0xfbfbfc)
                        },
                    );
                    let lx = px + pw * 0.10;
                    let lw = pw * 0.80;
                    for (i, ratio) in [0.62f32, 0.86, 0.48, 0.72, 0.56, 0.40]
                        .into_iter()
                        .enumerate()
                    {
                        let y = py + ph * 0.14 + i as f32 * ph * 0.13;
                        p.rounded(Rect::new(lx, y, lw * 0.06, 3.0), 1.5, ink_soft);
                        let color = match i % 3 {
                            0 => accent.alpha(0.75),
                            1 => ink,
                            _ => Color::hex(0x9a9aa3).alpha(if dark { 0.55 } else { 0.65 }),
                        };
                        p.rounded(
                            Rect::new(lx + lw * 0.12, y, lw * ratio * 0.82, 3.0),
                            1.5,
                            color,
                        );
                    }
                }
            }
        });
}
