//! Kettu-style animated working line: `[3x3 dots] 6 秒 · 处理中` with a moving glint.
//! Pattern geometry, trail keyframes, glint period and phase labels follow Kettu's
//! `thread.working` status component so both clients share the same motion cadence.
use crate::design;
use aster_protocol::{ProgressItem, Task};
use cpui::{Color, Font, Rect, Ui};
use std::time::Duration;

const FOX: u32 = 0xf2581b;
const TICK: Duration = Duration::from_millis(60);
const GRACE_AFTER_SUBMIT: Duration = Duration::from_secs(10);
const GLINT_PERIOD_MS: u64 = 1620;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Working,
    Execute(usize),
    Read(usize),
    Search,
    Fetch(usize),
    Edit(usize),
    Stopping,
}

impl Phase {
    fn label(self) -> String {
        match self {
            Self::Working => "处理中".into(),
            Self::Execute(n) => format!("正在运行 {n} 条命令"),
            Self::Read(n) => format!("正在读取 {n} 个文件"),
            Self::Search => "正在搜索".into(),
            Self::Fetch(n) => format!("正在获取 {n} 个网页"),
            Self::Edit(n) => format!("正在编辑 {n} 个文件"),
            Self::Stopping => "正在停止".into(),
        }
    }

    fn pattern(self) -> Pattern {
        match self {
            Self::Working | Self::Execute(_) | Self::Stopping => Pattern::Chase,
            Self::Read(_) => Pattern::Read,
            Self::Search => Pattern::Search,
            Self::Fetch(_) => Pattern::Fetch,
            Self::Edit(_) => Pattern::Edit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pattern {
    Chase,
    Read,
    Search,
    Fetch,
    Edit,
}

impl Pattern {
    fn period_ms(self) -> f32 {
        match self {
            Self::Chase => 960.0,
            Self::Read => 1500.0,
            Self::Search => 1600.0,
            Self::Fetch => 1200.0,
            Self::Edit => 1400.0,
        }
    }
}

/// Decides whether the animated line is shown for an in-thread turn and with which phase.
/// Hidden while queued, waiting on the user, or writing reply text, matching Kettu.
pub(super) fn task_phase(task: &Task) -> Option<Phase> {
    match task.state.as_str() {
        "cancelling" => return Some(Phase::Stopping),
        "running" => {}
        _ => return None,
    }
    if task.approval.is_some() || task.questions.iter().any(|q| q.state == "pending") {
        return None;
    }
    let p = &task.progress;
    let active_kinds: Vec<&str> = if p.items.is_empty() {
        p.tools
            .iter()
            .filter(|tool| tool.state.active())
            .map(|tool| tool.kind.as_str())
            .collect()
    } else {
        p.items
            .iter()
            .filter_map(|item| match item {
                ProgressItem::Tool { kind, state, .. } if state.active() => Some(kind.as_str()),
                _ => None,
            })
            .collect()
    };
    if let Some(first) = active_kinds.first().copied() {
        let count = |kind: &str| active_kinds.iter().filter(|k| **k == kind).count();
        return Some(match first {
            "exec" => Phase::Execute(count("exec")),
            "read" => Phase::Read(count("read")),
            "search" => Phase::Search,
            "fetch" => Phase::Fetch(count("fetch")),
            "edit" => Phase::Edit(count("edit")),
            _ => Phase::Working,
        });
    }
    if task.output.is_empty() {
        Some(Phase::Working)
    } else {
        None
    }
}

fn tool_started_hint_ms(task: &Task, now_unix: i64) -> u64 {
    let p = &task.progress;
    let mut earliest: Option<i64> = None;
    let mut visit = |started: Option<i64>| {
        if let Some(s) = started {
            earliest = Some(earliest.map_or(s, |e| e.min(s)));
        }
    };
    for tool in &p.tools {
        visit(tool.started);
    }
    for item in &p.items {
        if let ProgressItem::Tool { started, .. } = item {
            visit(*started);
        }
    }
    earliest
        .filter(|s| (0..=86_400).contains(&(now_unix - s)))
        .map_or(0, |s| (now_unix - s) as u64 * 1000)
}

struct PendingClock {
    id: String,
    start: Duration,
    last_seen: Duration,
}

/// Monotonic per-turn clocks kept on `Desktop` so widget tree changes never reset them.
#[derive(Default)]
pub struct Clocks {
    starts: std::collections::HashMap<String, Duration>,
    pending: Option<PendingClock>,
}

impl Clocks {
    pub fn task_elapsed(&mut self, task: &Task, now: Duration) -> u64 {
        let id = &task.id;
        let start = match self.starts.get(id) {
            Some(start) => *start,
            None => {
                let start = match self.pending.as_ref().filter(|p| &p.id == id) {
                    Some(pending) => pending.start,
                    None => {
                        let hint = Duration::from_millis(tool_started_hint_ms(
                            task,
                            crate::metrics::now(),
                        ));
                        now.saturating_sub(hint)
                    }
                };
                self.starts.insert(id.clone(), start);
                start
            }
        };
        now.saturating_sub(start).as_millis() as u64
    }

    /// Tracks the local submission clock until the task lands in `history`, bridging the
    /// window where `Update::Sent` has cleared `pending` but the refreshed view is not back yet.
    pub fn pending_elapsed(
        &mut self,
        now: Duration,
        pending_id: Option<&str>,
        enabled: bool,
        history: &[Task],
    ) -> Option<u64> {
        let landed = |id: &str| history.iter().any(|t| t.id == id);
        if !enabled {
            self.pending = None;
        } else if let Some(id) = pending_id.filter(|id| !landed(id)) {
            match self.pending.as_mut() {
                Some(clock) if clock.id == id => clock.last_seen = now,
                _ => {
                    self.pending = Some(PendingClock {
                        id: id.to_owned(),
                        start: now,
                        last_seen: now,
                    });
                }
            }
        } else if let Some(clock) = self.pending.as_ref()
            && (landed(&clock.id) || now.saturating_sub(clock.last_seen) > GRACE_AFTER_SUBMIT)
        {
            if landed(&clock.id) {
                self.starts.entry(clock.id.clone()).or_insert(clock.start);
            }
            self.pending = None;
        }
        let pending_id = self.pending.as_ref().map(|p| p.id.as_str());
        self.starts.retain(|id, _| {
            pending_id == Some(id.as_str())
                || history
                    .iter()
                    .any(|t| &t.id == id && matches!(t.state.as_str(), "running" | "cancelling"))
        });
        self.pending
            .as_ref()
            .map(|clock| now.saturating_sub(clock.start).as_millis() as u64)
    }
}

pub(super) fn show(ui: &mut Ui<'_>, phase: Phase, elapsed_ms: u64) {
    bar(ui, phase, elapsed_ms);
}

fn bar(ui: &mut Ui<'_>, phase: Phase, elapsed_ms: u64) {
    let t = ui.theme();
    let dark = t.is_dark();
    let muted = t.muted_foreground;
    let faint = muted.mix(design::app_bg(dark), 0.3);
    let white = Color::hex(0xffffff);
    let peak = if dark { 0.95 } else { 0.78 };
    let fox = Color::hex(FOX);
    let label = phase.label();

    ui.row()
        .w_fill()
        .h(20)
        .items_center()
        .gap(8)
        .children(|ui| {
            ui.canvas(12, 12).paint(move |p| {
                let opacities = dot_opacities(phase.pattern(), elapsed_ms);
                for (index, opacity) in opacities.iter().enumerate() {
                    let x = (index % 3) as f32 * 4.0 + 0.6;
                    let y = (index / 3) as f32 * 4.0 + 0.6;
                    p.rounded(Rect::new(x, y, 2.8, 2.8), 1.4, fox.alpha(*opacity));
                }
            });
            ui.text(format_elapsed(elapsed_ms))
                .text_size(12.5)
                .tabular_nums(true)
                .text_color(muted);
            ui.text("·").text_size(12.5).text_color(faint);

            let font = Font::ui(12.5);
            let fonts = ui.font_system();
            let mut byte_end = 0;
            let mut prev_width = 0.0;
            let mut centers = Vec::with_capacity(label.chars().count());
            for ch in label.chars() {
                byte_end += ch.len_utf8();
                let width = fonts.measure(font, &label[..byte_end]);
                centers.push((prev_width + width) * 0.5);
                prev_width = width;
            }
            let width = prev_width.max(1.0);
            let progress = (elapsed_ms % GLINT_PERIOD_MS) as f32 / GLINT_PERIOD_MS as f32;

            ui.rich_text::<()>(move |t| {
                for (ch, cx) in label.chars().zip(centers.iter().copied()) {
                    let strength = glint_strength(cx, width, progress);
                    t.text(ch).text_color(muted.mix(white, strength * peak));
                }
            })
            .text_size(12.5)
            .text_color(muted)
            .truncate();
        });
    ui.request_repaint_after(TICK);
}

fn glint_strength(cx: f32, width: f32, progress: f32) -> f32 {
    let band_center = (2.0 * progress - 0.5) * width;
    let half_band = (0.36 * width).max(1.0);
    (1.0 - (cx - band_center).abs() / half_band).clamp(0.0, 1.0)
}

fn format_elapsed(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1000;
    if secs < 60 {
        format!("{secs} 秒")
    } else if secs < 3600 {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    } else {
        format!("{} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
    }
}

const TRAIL: &[(f32, f32)] = &[(0.0, 1.0), (0.4, 0.22), (1.0, 0.22)];
const SWAP: &[(f32, f32)] = &[(0.0, 0.22), (0.5, 1.0), (1.0, 0.22)];
const SWEEP_EDGE: &[(f32, f32)] = &[
    (0.0, 1.0),
    (0.125, 0.74),
    (0.25, 0.22),
    (0.75, 0.22),
    (0.875, 0.74),
    (1.0, 1.0),
];
const SWEEP_MID: &[(f32, f32)] = &[
    (0.0, 0.22),
    (0.125, 0.36),
    (0.25, 1.0),
    (0.375, 0.36),
    (0.5, 0.22),
    (0.625, 0.36),
    (0.75, 1.0),
    (0.875, 0.36),
    (1.0, 0.22),
];
const CHASE_ORDER: [i32; 9] = [0, 1, 2, 7, -1, 3, 6, 5, 4];

fn cell_stops(
    pattern: Pattern,
    col: usize,
    row: usize,
) -> (Option<&'static [(f32, f32)]>, f32, bool) {
    match pattern {
        Pattern::Chase => {
            let k = CHASE_ORDER[row * 3 + col];
            if k < 0 {
                (None, 0.0, false)
            } else {
                (Some(TRAIL), k as f32 / 8.0, false)
            }
        }
        Pattern::Read => (
            Some(TRAIL),
            (row as f32 * 1.2 + col as f32 * 0.3) / 3.6,
            false,
        ),
        Pattern::Search => {
            if col == 1 {
                (Some(SWEEP_MID), 0.0, false)
            } else {
                (Some(SWEEP_EDGE), col as f32 / 4.0, false)
            }
        }
        Pattern::Fetch => {
            let dx = col as f32 - 1.0;
            let dy = row as f32 - 1.0;
            (Some(TRAIL), dx.hypot(dy) / 2.6, false)
        }
        Pattern::Edit => (
            Some(SWAP),
            if (col + row) % 2 == 1 { 0.5 } else { 0.0 },
            true,
        ),
    }
}

/// Row-major `[row * 3 + col]` opacities of the 3x3 dot matrix.
fn dot_opacities(pattern: Pattern, elapsed_ms: u64) -> [f32; 9] {
    let cycle = elapsed_ms as f32 / pattern.period_ms();
    let mut out = [0.22; 9];
    for row in 0..3 {
        for col in 0..3 {
            let (stops, at, ease) = cell_stops(pattern, col, row);
            if let Some(stops) = stops {
                let t = (cycle + (1.0 - at)).rem_euclid(1.0);
                out[row * 3 + col] = interpolate(stops, t, ease);
            }
        }
    }
    out
}

fn interpolate(stops: &[(f32, f32)], t: f32, ease: bool) -> f32 {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (t0, v0) = pair[0];
        let (t1, v1) = pair[1];
        if t <= t1 {
            let span = t1 - t0;
            let linear = if span > 0.0 { (t - t0) / span } else { 0.0 };
            let u = if ease { ease_in_out(linear) } else { linear };
            let value = v0 + (v1 - v0) * u;
            return (value * 100.0).round() / 100.0;
        }
    }
    stops[stops.len() - 1].1
}

fn ease_in_out(e: f32) -> f32 {
    if e <= 0.0 {
        return 0.0;
    }
    if e >= 1.0 {
        return 1.0;
    }
    let (t, n, r) = (1.26_f32, -0.78_f32, 0.52_f32);
    let mut x = e;
    for _ in 0..6 {
        let f = ((r * x + n) * x + t) * x - e;
        if f.abs() < 1e-6 {
            break;
        }
        let df = (3.0 * r * x + 2.0 * n) * x + t;
        if df.abs() < 1e-6 {
            break;
        }
        x = (x - f / df).clamp(0.0, 1.0);
    }
    x * x * (3.0 - 2.0 * x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::ActivityState as State;

    fn task(state: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t1",
            "session": "s1",
            "prompt": "hi",
            "output": "",
            "state": state
        }))
        .unwrap()
    }

    #[test]
    fn fresh_running_turn_shows_processing_and_queued_or_done_hides() {
        assert_eq!(task_phase(&task("running")), Some(Phase::Working));
        assert_eq!(task_phase(&task("queued")), None);
        assert_eq!(task_phase(&task("completed")), None);
        assert_eq!(task_phase(&task("failed")), None);
        assert_eq!(task_phase(&task("cancelling")), Some(Phase::Stopping));
    }

    #[test]
    fn approval_and_pending_question_hide_working_line() {
        let mut awaiting = task("running");
        awaiting.approval = Some("a1".into());
        assert_eq!(task_phase(&awaiting), None);
    }

    #[test]
    fn active_tools_map_to_kettu_phase_labels_and_counts() {
        let mut running = task("running");
        running.progress.tools = vec![
            aster_protocol::ToolActivity {
                id: "1".into(),
                kind: "exec".into(),
                name: Some("cargo test".into()),
                state: State::Running,
                started: None,
                updated: 0,
            },
            aster_protocol::ToolActivity {
                id: "2".into(),
                kind: "exec".into(),
                name: None,
                state: State::Running,
                started: None,
                updated: 0,
            },
        ];
        assert_eq!(task_phase(&running), Some(Phase::Execute(2)));
        assert!(running.progress.tools[0].state.active());
        assert_eq!(Phase::Execute(2).label(), "正在运行 2 条命令");

        running.progress.tools[1].kind = "mcp".into();
        assert_eq!(task_phase(&running), Some(Phase::Execute(1)));

        running.progress.tools[0].state = State::Completed;
        running.progress.tools[1].state = State::Completed;
        assert_eq!(task_phase(&running), Some(Phase::Working));

        running.output = "partial reply".into();
        assert_eq!(task_phase(&running), None);
    }

    #[test]
    fn format_elapsed_matches_kettu_chinese_duration() {
        assert_eq!(format_elapsed(0), "0 秒");
        assert_eq!(format_elapsed(6_999), "6 秒");
        assert_eq!(format_elapsed(65_000), "1 分 5 秒");
        assert_eq!(format_elapsed(3_660_000), "1 小时 1 分");
    }

    #[test]
    fn chase_pattern_moves_clockwise_and_keeps_center_dim() {
        // t = 0: cell 0 (perimeter index 0) peaks at 1.0; center (index 4) stays 0.22.
        let at0 = dot_opacities(Pattern::Chase, 0);
        assert_eq!(at0[0], 1.0);
        assert_eq!(at0[4], 0.22);
        // t = 120ms (1/8 of 960ms cycle): perimeter index 1 -> cell index 1 peaks.
        let at1 = dot_opacities(Pattern::Chase, 120);
        assert_eq!(at1[1], 1.0);
        assert_eq!(at1[4], 0.22);
        // After half a lap the trail decays back to the dim baseline.
        assert!(at0[1] < 0.3);
    }
}
