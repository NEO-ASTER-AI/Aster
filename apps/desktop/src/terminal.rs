use aster_protocol::{Event, Reply};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Rect, Ui};
use std::{
    num::NonZeroU16,
    time::{Duration, Instant},
};

pub const FONT_SIZE: i32 = 13;
pub const LINE_HEIGHT: i32 = 18;
pub const PADDING: i32 = 14;

pub const CONTROL_KEYS: [(&str, &str); 16] = [
    ("Ctrl+C", "\x03"),
    ("Ctrl+D", "\x04"),
    ("Ctrl+Z", "\x1a"),
    ("Ctrl+L", "\x0c"),
    ("Tab", "\t"),
    ("Esc", "\x1b"),
    ("↑", "\x1b[A"),
    ("↓", "\x1b[B"),
    ("←", "\x1b[D"),
    ("→", "\x1b[C"),
    ("Home", "\x1b[H"),
    ("End", "\x1b[F"),
    ("PgUp", "\x1b[5~"),
    ("PgDn", "\x1b[6~"),
    ("⌫", "\x7f"),
    ("Del", "\x1b[3~"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub rows: u16,
    pub cols: u16,
}

impl Grid {
    pub const STANDARD: Self = Self { rows: 24, cols: 80 };

    fn for_viewport(rect: Rect) -> Option<Self> {
        // Reserve padding and the scrollbar gutter. The width is for 13 px monospace cells.
        let width = rect.w - (2 * PADDING + 14) as f32;
        let height = rect.h - (2 * PADDING) as f32;
        (width >= 8.25 && height >= LINE_HEIGHT as f32).then(|| Self {
            rows: (height / LINE_HEIGHT as f32).floor().clamp(1., 500.) as u16,
            cols: (width / 8.25).floor().clamp(1., 1000.) as u16,
        })
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    #[default]
    Current,
    Fit,
    Standard,
    Wide,
    Large,
}

impl Size {
    pub const OPTIONS: [(Self, &'static str); 5] = [
        (Self::Current, "保持尺寸"),
        (Self::Fit, "适应窗口"),
        (Self::Standard, "80 × 24"),
        (Self::Wide, "100 × 32"),
        (Self::Large, "120 × 42"),
    ];

    pub fn fixed(self) -> Option<Grid> {
        match self {
            Self::Current | Self::Fit => None,
            Self::Standard => Some(Grid::STANDARD),
            Self::Wide => Some(Grid {
                rows: 32,
                cols: 100,
            }),
            Self::Large => Some(Grid {
                rows: 42,
                cols: 120,
            }),
        }
    }
}

#[derive(Default)]
pub struct Fit {
    candidate: Option<(Grid, Instant)>,
    sent: Option<Grid>,
}

impl Fit {
    pub fn resize(&mut self, ui: &mut Ui<'_>, viewport: Rect) -> Option<Grid> {
        const SETTLE: Duration = Duration::from_millis(160);
        let size = Grid::for_viewport(viewport)?;
        if self.sent == Some(size) {
            self.candidate = None;
            return None;
        }
        let now = Instant::now();
        let (candidate, since) = self.candidate.get_or_insert((size, now));
        if *candidate != size {
            (*candidate, *since) = (size, now);
        }
        let wait = SETTLE.saturating_sub(now.saturating_duration_since(*since));
        if !wait.is_zero() {
            ui.request_repaint_after(wait);
            return None;
        }
        self.sent = Some(size);
        self.candidate = None;
        Some(size)
    }
}

pub struct Frame {
    pub id: String,
    pub size: Grid,
    pub text: String,
    pub closed: bool,
}

impl Frame {
    pub fn from_snapshot(reply: Reply, terminal: &str) -> Option<(i64, Self)> {
        let Reply::TerminalScreen {
            id,
            rows,
            cols,
            lines,
            after,
            closed,
            ..
        } = reply
        else {
            return None;
        };
        if id != terminal || !(1..=500).contains(&rows) || !(1..=1000).contains(&cols) {
            return None;
        }
        Some((
            after,
            Self {
                id,
                size: Grid { rows, cols },
                text: lines.join("\n"),
                closed,
            },
        ))
    }
}

fn terminal_event(event: &Event, terminal: &str) -> Option<serde_json::Value> {
    if matches!(
        event.kind.as_str(),
        "TerminalOutput" | "TerminalClosed" | "TerminalResized"
    ) {
        let payload: serde_json::Value = serde_json::from_str(&event.text).ok()?;
        if payload["id"] == terminal {
            return Some(payload);
        }
    }
    None
}

pub fn latest_change(events: &[Event], id: &str) -> Option<i64> {
    events
        .iter()
        .rev()
        .find(|e| terminal_event(e, id).is_some())
        .map(|e| e.seq)
}

// Replay is used for a terminal opened in this pane and for older servers.
pub struct Replay {
    pub id: String,
    parser: vt100::Parser,
    closed: bool,
}

impl Replay {
    pub fn new(id: String, size: Grid) -> Self {
        let mut replay = Self {
            id,
            parser: vt100::Parser::default(),
            closed: false,
        };
        replay.resize(size);
        replay
    }

    pub fn resize(&mut self, size: Grid) {
        if let (Some(rows), Some(cols)) = (NonZeroU16::new(size.rows), NonZeroU16::new(size.cols)) {
            self.parser.set_size(rows, cols);
        }
    }

    pub fn consume(&mut self, events: &[Event]) -> Option<Frame> {
        let mut changed = false;
        for event in events {
            let Some(payload) = terminal_event(event, &self.id) else {
                continue;
            };
            match event.kind.as_str() {
                "TerminalClosed" => {
                    self.closed = true;
                    changed = true;
                }
                "TerminalResized" => {
                    if let (Some(rows), Some(cols)) =
                        (payload["rows"].as_u64(), payload["cols"].as_u64())
                        && (1..=500).contains(&rows)
                        && (1..=1000).contains(&cols)
                    {
                        self.resize(Grid {
                            rows: rows as u16,
                            cols: cols as u16,
                        });
                        changed = true;
                    }
                }
                _ => {
                    if let Some(data) = payload["base64"].as_str()
                        && let Ok(bytes) = STANDARD.decode(data)
                    {
                        self.parser.process(&bytes);
                        changed = true;
                    }
                }
            }
        }
        changed.then(|| {
            let screen = self.parser.screen();
            let (rows, cols) = screen.size();
            Frame {
                id: self.id.clone(),
                size: Grid {
                    rows: rows.get(),
                    cols: cols.get(),
                },
                text: screen.contents(),
                closed: self.closed,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::CONTROL_KEYS;

    #[test]
    fn terminal_controls_emit_terminal_protocol_sequences() {
        let controls = CONTROL_KEYS
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(controls["Ctrl+C"], "\x03");
        assert_eq!(controls["Ctrl+D"], "\x04");
        assert_eq!(controls["Tab"], "\t");
        assert_eq!(controls["Esc"], "\x1b");
        assert_eq!(controls["↑"], "\x1b[A");
        assert_eq!(controls["PgDn"], "\x1b[6~");
        assert_eq!(controls["⌫"], "\x7f");
    }
}
