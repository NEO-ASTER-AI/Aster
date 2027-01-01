use super::*;
use crate::design::hover_bg;
use aster_protocol::{UsageDay, UsageReport};
use cpui::{Align, FileDialog, Path, StrokeStyle};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Time ranges offered by the usage page. Non-zero values map to
/// `Call::UsageReport { days }`, which the server accepts in `1..=366` UTC days ending today
/// (`days = 1` is today only). `0` maps to the all-time `Call::Usage { since: 0 }` path, which
/// returns no daily timeline.
const PERIODS: [(u16, &str); 5] = [
    (1, "今天"),
    (7, "7 天"),
    (30, "30 天"),
    (90, "90 天"),
    (0, "全部"),
];

/// Grouping dimensions backed by `grouped()`: 0 = model, 1 = agent, 2 = provider.
const GROUPINGS: [(usize, &str); 3] = [(0, "模型"), (1, "Agent"), (2, "服务商")];

pub struct UsageView {
    days: u16,
    id: String,
    project: String,
    scope: usize,
    rows: Vec<Usage>,
    timeline: Vec<UsageDay>,
    expected: BTreeSet<String>,
    received: BTreeMap<String, (Vec<Usage>, Vec<UsageDay>)>,
    pending: VecDeque<Call>,
    in_flight: usize,
    selected: usize,
    loaded: bool,
    grouping: usize,
    query: String,
    export: Option<String>,
}

impl Default for UsageView {
    fn default() -> Self {
        Self {
            days: 7,
            id: String::new(),
            project: String::new(),
            scope: 0,
            rows: vec![],
            timeline: vec![],
            expected: BTreeSet::new(),
            received: BTreeMap::new(),
            pending: VecDeque::new(),
            in_flight: 0,
            selected: usize::MAX,
            loaded: false,
            grouping: 0,
            query: String::new(),
            export: None,
        }
    }
}

impl UsageView {
    fn key(session: Option<&str>) -> String {
        session.unwrap_or_default().to_owned()
    }
    pub(crate) fn receive(&mut self, report: UsageReport) {
        if self.days == report.days {
            let key = Self::key(report.session.as_deref());
            if self.expected.contains(&key) && !self.received.contains_key(&key) {
                self.in_flight = self.in_flight.saturating_sub(1);
                self.received.insert(key, (report.rows, report.timeline));
                self.rebuild();
            }
        }
    }
    pub(crate) fn receive_all(&mut self, session: Option<String>, rows: Vec<Usage>) {
        let key = Self::key(session.as_deref());
        if self.days == 0 && self.expected.contains(&key) && !self.received.contains_key(&key) {
            self.in_flight = self.in_flight.saturating_sub(1);
            self.received.insert(key, (rows, vec![]));
            self.rebuild();
        }
    }
    fn prepare_calls(&mut self, sessions: &[Session]) {
        let scoped: Vec<Option<String>> = match self.scope {
            1 => sessions
                .iter()
                .filter(|s| s.project.as_deref() == Some(self.project.as_str()))
                .map(|s| Some(s.id.clone()))
                .collect(),
            2 => {
                if self.id.is_empty() {
                    vec![]
                } else {
                    vec![Some(self.id.clone())]
                }
            }
            _ => vec![None],
        };
        self.expected = scoped.iter().map(|id| Self::key(id.as_deref())).collect();
        self.received.clear();
        self.pending.clear();
        self.in_flight = 0;
        self.rows.clear();
        self.timeline.clear();
        self.loaded = self.expected.is_empty();
        if self.loaded {
            return;
        }
        self.pending = scoped
            .into_iter()
            .map(|session| {
                if self.days == 0 {
                    Call::Usage { session, since: 0 }
                } else {
                    Call::UsageReport {
                        session,
                        days: self.days,
                    }
                }
            })
            .collect();
    }
    fn rebuild(&mut self) {
        self.loaded = self
            .expected
            .iter()
            .all(|key| self.received.contains_key(key));
        let mut rows = BTreeMap::<(String, String, String), Usage>::new();
        let mut days = BTreeMap::<String, UsageDay>::new();
        for key in &self.expected {
            let Some((incoming, timeline)) = self.received.get(key) else {
                continue;
            };
            for usage in incoming {
                let k = (
                    usage.agent.clone(),
                    usage.provider.clone(),
                    usage.model.clone(),
                );
                if let Some(current) = rows.get_mut(&k) {
                    current.turns = current.turns.saturating_add(usage.turns);
                    current.input = current.input.saturating_add(usage.input);
                    current.cached = current.cached.saturating_add(usage.cached);
                    current.output = current.output.saturating_add(usage.output);
                    current.cost_usd = match (current.cost_usd, usage.cost_usd) {
                        (Some(a), Some(b)) => Some(a + b),
                        _ => None,
                    };
                } else {
                    rows.insert(k, usage.clone());
                }
            }
            for day in timeline {
                if let Some(current) = days.get_mut(&day.date) {
                    current.turns = current.turns.saturating_add(day.turns);
                    current.input = current.input.saturating_add(day.input);
                    current.cached = current.cached.saturating_add(day.cached);
                    current.output = current.output.saturating_add(day.output);
                    current.cost_usd = if day.turns == 0 {
                        current.cost_usd
                    } else if current.turns == day.turns {
                        // This date was first observed with an empty bucket.
                        day.cost_usd
                    } else {
                        match (current.cost_usd, day.cost_usd) {
                            (Some(a), Some(b)) => Some(a + b),
                            _ => None,
                        }
                    };
                } else {
                    days.insert(day.date.clone(), day.clone());
                }
            }
        }
        self.rows = rows.into_values().collect();
        self.timeline = days.into_values().collect();
    }
}

fn digits(n: i64) -> String {
    let value = n.to_string();
    let mut result = String::new();
    for (i, ch) in value.chars().enumerate() {
        if i > 0 && (value.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(ch);
    }
    result
}
fn fee(amount: Option<f64>) -> String {
    match amount {
        Some(v) if v > 0. && v < 0.0001 => "< $0.0001".into(),
        Some(v) if v.is_finite() => format!("${v:.4}"),
        _ => "未完整上报".into(),
    }
}

/// Compact token count for headline numbers, reusing the navigation badge units.
fn compact(n: i64) -> String {
    if n >= 10_000 {
        crate::metrics::tokens(n)
    } else {
        digits(n)
    }
}

/// Dollar amount for KPI cards: small totals keep four decimals, ordinary totals two, and a
/// reported zero stays `$0` instead of looking like an estimate.
fn money(amount: f64) -> String {
    if !amount.is_finite() {
        return "—".into();
    }
    if amount == 0.0 {
        return "$0".into();
    }
    if amount.abs() < 0.0001 {
        return "< $0.0001".into();
    }
    if amount.abs() < 1.0 {
        format!("${amount:.4}")
    } else {
        format!("${amount:.2}")
    }
}

fn day_tokens(day: &UsageDay) -> i64 {
    day.input.saturating_add(day.output)
}

fn tokens_of(row: &Usage) -> i64 {
    row.input.saturating_add(row.output)
}

/// Totals over the loaded rows. `cost` follows `rebuild`'s rule: it is only `Some` when every
/// row reported a price, while `priced`/`unpriced` remember what was missing.
#[derive(Clone, Debug, Default, PartialEq)]
struct Totals {
    turns: i64,
    input: i64,
    cached: i64,
    output: i64,
    cost: Option<f64>,
    priced: bool,
    unpriced: bool,
}

impl Totals {
    fn of(rows: &[Usage]) -> Self {
        let mut totals = Self::default();
        let mut sum = 0.0;
        let mut complete = true;
        for row in rows {
            totals.turns = totals.turns.saturating_add(row.turns);
            totals.input = totals.input.saturating_add(row.input);
            totals.cached = totals.cached.saturating_add(row.cached);
            totals.output = totals.output.saturating_add(row.output);
            match row.cost_usd {
                Some(cost) => {
                    totals.priced = true;
                    sum += cost;
                }
                None => {
                    totals.unpriced = true;
                    complete = false;
                }
            }
        }
        if !rows.is_empty() && complete {
            totals.cost = Some(sum);
        }
        totals
    }
    fn tokens(&self) -> i64 {
        self.input.saturating_add(self.output)
    }
}

/// Cache hit rate over reported input tokens. Every runtime folds cache reads into `input`
/// (`structured.rs` adds Claude cache reads to `input`; OpenAI `prompt_tokens` and ACP
/// `inputTokens` already include cached tokens), so the rate is `cached / input`.
fn cache_hit_rate(input: i64, cached: i64) -> Option<f64> {
    (input > 0).then(|| (cached.max(0) as f64 / input as f64).clamp(0.0, 1.0))
}

fn cost_summary(totals: &Totals) -> (String, &'static str) {
    match totals.cost {
        Some(cost) => (money(cost), "仅含上报价格的请求"),
        None if totals.priced => ("—".into(), "部分模型无价格"),
        None => ("—".into(), "模型未提供价格"),
    }
}

fn percent(share: f64) -> String {
    let pct = share.clamp(0.0, 1.0) * 100.0;
    if pct <= 0.0 {
        "0%".into()
    } else if pct < 1.0 {
        "<1%".into()
    } else if pct < 10.0 {
        format!("{pct:.1}%")
    } else if pct > 99.5 {
        "100%".into()
    } else {
        format!("{pct:.0}%")
    }
}

fn rate(share: f64) -> String {
    format!("{:.1}%", share.clamp(0.0, 1.0) * 100.0)
}

fn grouped(rows: &[Usage], grouping: usize) -> Vec<Usage> {
    if grouping == 0 {
        return rows.to_vec();
    }
    let mut grouped = BTreeMap::<String, Usage>::new();
    for row in rows {
        let key = if grouping == 1 {
            if row.agent.is_empty() {
                "未报告 Agent"
            } else {
                &row.agent
            }
        } else if row.provider.is_empty() {
            "未报告服务商"
        } else {
            &row.provider
        };
        if let Some(current) = grouped.get_mut(key) {
            current.turns += row.turns;
            current.input = current.input.saturating_add(row.input);
            current.cached = current.cached.saturating_add(row.cached);
            current.output = current.output.saturating_add(row.output);
            current.cost_usd = match (current.cost_usd, row.cost_usd) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
        } else {
            grouped.insert(
                key.to_owned(),
                Usage {
                    agent: if grouping == 1 {
                        key.to_owned()
                    } else {
                        String::new()
                    },
                    provider: if grouping == 2 {
                        key.to_owned()
                    } else {
                        String::new()
                    },
                    model: String::new(),
                    ..row.clone()
                },
            );
        }
    }
    grouped.into_values().collect()
}

fn group_label(row: &Usage, grouping: usize) -> &str {
    match grouping {
        1 if !row.agent.is_empty() => &row.agent,
        1 => "未报告 Agent",
        2 if !row.provider.is_empty() => &row.provider,
        2 => "未报告服务商",
        _ if !row.model.is_empty() => &row.model,
        _ => "未报告模型",
    }
}

fn grouping_unit(grouping: usize) -> &'static str {
    match grouping {
        1 => "个 Agent",
        2 => "个服务商",
        _ => "个模型",
    }
}

fn grouping_count(grouping: usize, count: usize) -> String {
    format!("{count} {}", grouping_unit(grouping))
}

fn row_subtitle(row: &Usage, grouping: usize) -> String {
    match grouping {
        1 => "按 Agent 汇总".to_owned(),
        2 => "按服务商汇总".to_owned(),
        _ => match (row.provider.is_empty(), row.agent.is_empty()) {
            (true, true) => String::new(),
            (true, false) => row.agent.clone(),
            (false, true) => row.provider.clone(),
            (false, false) => format!("{} / {}", row.provider, row.agent),
        },
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Slice {
    label: String,
    tokens: i64,
    share: f64,
}

/// Real per-group token shares for the active grouping, largest first.
fn slices(rows: &[Usage], grouping: usize) -> Vec<Slice> {
    let mut groups = grouped(rows, grouping);
    let total = groups
        .iter()
        .fold(0i64, |sum, row| sum.saturating_add(tokens_of(row)));
    groups.sort_by(|a, b| {
        tokens_of(b)
            .cmp(&tokens_of(a))
            .then_with(|| group_label(a, grouping).cmp(group_label(b, grouping)))
    });
    groups
        .iter()
        .map(|row| {
            let tokens = tokens_of(row);
            Slice {
                label: group_label(row, grouping).to_owned(),
                tokens,
                share: if total > 0 {
                    tokens as f64 / total as f64
                } else {
                    0.0
                },
            }
        })
        .collect()
}

/// Keeps at most `max` slices; the tail becomes a real aggregated `其他 N 项` slice so the ring
/// and list still cover the whole total.
fn fold_slices(mut slices: Vec<Slice>, max: usize) -> Vec<Slice> {
    if max < 2 || slices.len() <= max {
        return slices;
    }
    let rest = slices.split_off(max - 1);
    let count = rest.len();
    let tokens = rest
        .iter()
        .fold(0i64, |sum, slice| sum.saturating_add(slice.tokens));
    let share = rest.iter().fold(0.0, |sum, slice| sum + slice.share);
    slices.push(Slice {
        label: format!("其他 {count} 项"),
        tokens,
        share,
    });
    slices
}

fn visible_rows(rows: &[Usage], grouping: usize, query: &str) -> Vec<Usage> {
    let query = query.trim().to_lowercase();
    grouped(rows, grouping)
        .into_iter()
        .filter(|row| {
            query.is_empty()
                || row.agent.to_lowercase().contains(&query)
                || row.provider.to_lowercase().contains(&query)
                || row.model.to_lowercase().contains(&query)
        })
        .collect()
}
fn csv_cell(value: &str) -> String {
    if value
        .chars()
        .any(|ch| matches!(ch, ',' | '"' | '\n' | '\r'))
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}
fn csv_rows(rows: &[Usage]) -> String {
    let mut csv = String::from(
        "Agent,Provider,Model,Turns,Input tokens,Cached tokens,Output tokens,Cost USD\n",
    );
    for row in rows {
        let fields = [
            csv_cell(&row.agent),
            csv_cell(&row.provider),
            csv_cell(&row.model),
            row.turns.to_string(),
            row.input.to_string(),
            row.cached.to_string(),
            row.output.to_string(),
            row.cost_usd
                .map_or_else(String::new, |cost| format!("{cost:.8}")),
        ];
        csv.push_str(&fields.join(","));
        csv.push('\n');
    }
    csv
}

/// Upper bound for the daily chart axis: a step from `{1,2,4,6,8,10} × 10^n` whose midpoint is
/// always an integer, so the half gridline label is exact.
fn axis_max(peak: i64) -> i64 {
    if peak <= 0 {
        return 2;
    }
    let magnitude = 10f64.powf((peak as f64).log10().floor());
    let normalized = peak as f64 / magnitude;
    let steps: &[f64] = if magnitude >= 10.0 {
        &[1.0, 2.0, 4.0, 6.0, 8.0, 10.0]
    } else {
        &[2.0, 4.0, 6.0, 8.0, 10.0]
    };
    let step = steps
        .iter()
        .copied()
        .find(|step| normalized <= step + 1e-9)
        .unwrap_or(10.0);
    ((step * magnitude).ceil() as i64).max(2)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TimelineSummary {
    active_days: usize,
    peak_date: String,
    peak_tokens: i64,
}

fn timeline_summary(data: &[UsageDay]) -> TimelineSummary {
    let mut summary = TimelineSummary::default();
    for day in data {
        let tokens = day_tokens(day);
        if day.turns > 0 || tokens > 0 {
            summary.active_days += 1;
        }
        if tokens > summary.peak_tokens {
            summary.peak_tokens = tokens;
            summary.peak_date = day.date.clone();
        }
    }
    summary
}

fn slice_color(t: &cpui::Theme, index: usize) -> Color {
    match index % 6 {
        0 => t.accent,
        1 => t.success,
        2 => t.warning,
        3 => t.danger,
        4 => t.accent.mix(t.success, 0.55),
        _ => t.muted_foreground,
    }
}

fn export_clicked(ui: &mut Ui<'_>, visible: &[Usage]) -> bool {
    !visible.is_empty()
        && ui
            .button("导出 CSV")
            .small()
            .ghost()
            .icon(I::Download)
            .tooltip("导出当前筛选结果")
            .clicked()
}

fn refresh_clicked(ui: &mut Ui<'_>) -> bool {
    ui.button("刷新用量")
        .small()
        .ghost()
        .icon_only()
        .icon(I::Refresh)
        .tooltip("重新读取用量")
        .clicked()
}

/// A thin single-value bar on a muted track.
fn thin_bar(ui: &mut Ui<'_>, fraction: f64, color: Color, alt: impl Into<String>) {
    let t = ui.theme();
    let fraction = fraction.clamp(0.0, 1.0) as f32;
    ui.canvas(Sizing::FILL, 6)
        .aria_label(alt.into())
        .paint(move |p| {
            let (width, height) = p.size();
            p.rounded(Rect::new(0.0, 0.0, width, height), 3.0, t.muted);
            if fraction > 0.0 {
                let fill = (width * fraction).max(2.0).min(width);
                p.rounded(Rect::new(0.0, 0.0, fill, height), 3.0, color);
            }
        });
}

/// A two-segment stacked bar on a muted track.
fn split_bar(
    ui: &mut Ui<'_>,
    first: f64,
    second: f64,
    first_color: Color,
    second_color: Color,
    alt: impl Into<String>,
) {
    let t = ui.theme();
    let first = first.clamp(0.0, 1.0) as f32;
    let second = second.clamp(0.0, 1.0) as f32;
    ui.canvas(Sizing::FILL, 6)
        .aria_label(alt.into())
        .paint(move |p| {
            let (width, height) = p.size();
            p.rounded(Rect::new(0.0, 0.0, width, height), 3.0, t.muted);
            let a = (width * first).min(width);
            if a > 0.0 {
                p.rounded(
                    Rect::new(0.0, 0.0, a.max(2.0).min(width), height),
                    3.0,
                    first_color,
                );
            }
            let b = (width * second).min(width - a);
            if b > 0.0 {
                p.rounded(
                    Rect::new(a, 0.0, b.max(2.0).min(width - a), height),
                    3.0,
                    second_color,
                );
            }
        });
}

/// Subtle baseline for cards whose data has no meaningful proportion to draw.
fn baseline(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.canvas(Sizing::FILL, 6).paint(move |p| {
        let (width, height) = p.size();
        p.line((0.0, height - 0.5), (width, height - 0.5), 1.0, t.border);
    });
}

fn spark_bars(ui: &mut Ui<'_>, timeline: &[UsageDay]) {
    let t = ui.theme();
    let recent = if timeline.len() > 30 {
        &timeline[timeline.len() - 30..]
    } else {
        timeline
    };
    let peak = recent.iter().map(day_tokens).max().unwrap_or_default();
    let alt = if peak > 0 {
        format!("最近 {} 天每日 Token 用量", recent.len())
    } else {
        "暂无每日用量趋势".to_owned()
    };
    ui.canvas(Sizing::FILL, 44).aria_label(alt).paint(move |p| {
        let (width, height) = p.size();
        let base = height - 1.0;
        p.line((0.0, base), (width, base), 1.0, t.border);
        if peak <= 0 || recent.is_empty() {
            return;
        }
        let count = recent.len();
        let step = width / count as f32;
        let bar = (step * 0.56).clamp(1.5, 12.0);
        let scale = (height - 5.0) / peak as f32;
        for (index, day) in recent.iter().enumerate() {
            let value = day_tokens(day);
            if value <= 0 {
                continue;
            }
            let bar_height = (value as f32 * scale).max(1.5);
            let x = step * index as f32 + (step - bar) * 0.5;
            let color = if index + 1 == count {
                t.accent
            } else {
                t.accent.alpha(0.35)
            };
            p.rounded(
                Rect::new(x, base - bar_height, bar, bar_height),
                (bar * 0.25).min(3.0),
                color,
            );
        }
    });
}

fn hero_total(ui: &mut Ui<'_>, days: u16, totals: &Totals, timeline: &[UsageDay]) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .rounded(14)
        .border(1, t.border)
        .bg(t.surface)
        .p(18)
        .gap(8)
        .children(|ui| {
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.icon(I::Sigma).size(15).text_color(t.accent);
                ui.text("用量统计")
                    .text_size(13)
                    .font_medium()
                    .text_color(t.foreground)
                    .w_fill();
                ui.text("UTC 自然日").text_size(12).muted();
            });
            let label = match days {
                0 => "累计 token".to_owned(),
                1 => "今天的 token".to_owned(),
                days => format!("近 {days} 天 token"),
            };
            ui.row().w_fill().gap(8).items_baseline().children(|ui| {
                let value = compact(totals.tokens());
                ui.text(&value)
                    .text_size(28)
                    .font_bold()
                    .text_color(t.foreground)
                    .tooltip(digits(totals.tokens()));
                ui.text(&label)
                    .text_size(13)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&label);
            });
            let detail = format!(
                "输入 {} · 输出 {} · 请求 {} 次",
                compact(totals.input),
                compact(totals.output),
                digits(totals.turns)
            );
            ui.text(&detail)
                .text_size(12)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(&detail);
            ui.spacer();
            spark_bars(ui, timeline);
        });
}

fn hero_composition(ui: &mut Ui<'_>, rows: &[Usage], totals: &Totals) {
    let t = ui.theme();
    let models = slices(rows, 0);
    let top = models.first();
    let cache = cache_hit_rate(totals.input, totals.cached);
    ui.column()
        .w_fill()
        .rounded(14)
        .border(1, t.border)
        .bg(t.surface)
        .p(18)
        .gap(10)
        .children(|ui| {
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.icon(I::Layers).size(15).text_color(t.accent);
                ui.text("构成概览")
                    .text_size(13)
                    .font_medium()
                    .text_color(t.foreground)
                    .w_fill();
            });
            ui.column().w_fill().gap(5).children(|ui| {
                ui.row().w_fill().gap(8).items_baseline().children(|ui| {
                    ui.text("缓存命中率").text_size(12).muted().w_fill();
                    let value = cache.map_or_else(|| "—".to_owned(), rate);
                    ui.text(value)
                        .text_size(22)
                        .font_bold()
                        .text_color(t.foreground);
                });
                thin_bar(
                    ui,
                    cache.unwrap_or(0.0),
                    t.success,
                    format!(
                        "缓存读取 {}，输入 {}",
                        compact(totals.cached),
                        compact(totals.input)
                    ),
                );
                ui.text(format!(
                    "缓存读取 {} · 未命中 {}",
                    compact(totals.cached),
                    compact(totals.input.saturating_sub(totals.cached).max(0))
                ))
                .text_size(12)
                .muted()
                .w_fill()
                .truncate();
            });
            ui.column().w_fill().gap(5).children(|ui| {
                ui.row().w_fill().gap(8).items_baseline().children(|ui| {
                    ui.text("最常用模型").text_size(12).muted().w_fill();
                    let share = top.map_or_else(|| "—".to_owned(), |slice| percent(slice.share));
                    ui.text(share)
                        .text_size(22)
                        .font_bold()
                        .text_color(t.foreground);
                });
                let name = top.map_or_else(|| "—".to_owned(), |slice| slice.label.clone());
                ui.text(&name)
                    .text_size(14)
                    .font_semibold()
                    .w_fill()
                    .truncate()
                    .tooltip(&name);
                let share = top.map_or(0.0, |slice| slice.share);
                let detail = match top {
                    Some(slice) => format!(
                        "{} token · 共 {} 个模型",
                        compact(slice.tokens),
                        models.len()
                    ),
                    None => "暂无模型上报".to_owned(),
                };
                thin_bar(
                    ui,
                    share,
                    t.accent,
                    format!("{} 占全部 Token 的 {}", name, percent(share)),
                );
                ui.text(&detail)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&detail);
            });
        });
}

fn kpi(
    ui: &mut Ui<'_>,
    symbol: I,
    title: &str,
    value: &str,
    detail: &str,
    bar: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .min_h(126.)
        .rounded(12)
        .border(1, t.border)
        .bg(t.surface)
        .p(14)
        .gap(6)
        .children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.icon(symbol).size(14).text_color(t.muted_foreground);
                label(ui, title);
            });
            ui.text(value)
                .text_size(24)
                .font_bold()
                .text_color(t.foreground)
                .w_fill()
                .truncate()
                .tooltip(value);
            ui.text(detail)
                .text_size(12)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(detail);
            ui.spacer();
            bar(ui);
        });
}

fn kpi_cards(ui: &mut Ui<'_>, cols: u32, totals: &Totals) {
    let t = ui.theme();
    let tokens = totals.tokens();
    let cache = cache_hit_rate(totals.input, totals.cached);
    let (cost, cost_note) = cost_summary(totals);
    let average = if totals.turns > 0 {
        tokens / totals.turns
    } else {
        0
    };
    let token_detail = format!(
        "输入 {} · 输出 {}",
        compact(totals.input),
        compact(totals.output)
    );
    let request_detail = if totals.turns > 0 {
        format!("平均每次 {} token", compact(average))
    } else {
        "尚无上报请求".to_owned()
    };
    let cache_detail = if totals.input > 0 {
        format!(
            "读取 {} · 未命中 {}",
            compact(totals.cached),
            compact(totals.input.saturating_sub(totals.cached).max(0))
        )
    } else {
        "尚无输入 token".to_owned()
    };
    ui.grid_cols(cols).gap(12).w_fill().children(|ui| {
        let input_share = if tokens > 0 {
            totals.input as f64 / tokens as f64
        } else {
            0.0
        };
        let output_share = if tokens > 0 {
            totals.output as f64 / tokens as f64
        } else {
            0.0
        };
        kpi(
            ui,
            I::Hash,
            "Token",
            &compact(tokens),
            &token_detail,
            |ui| {
                split_bar(
                    ui,
                    input_share,
                    output_share,
                    t.accent,
                    t.success,
                    format!(
                        "输入 {}，输出 {}",
                        compact(totals.input),
                        compact(totals.output)
                    ),
                );
            },
        );
        kpi(
            ui,
            I::Send,
            "请求数",
            &digits(totals.turns),
            &request_detail,
            baseline,
        );
        kpi(ui, I::Receipt, "估算费用", &cost, cost_note, baseline);
        kpi(
            ui,
            I::Database,
            "缓存",
            &cache.map_or_else(|| "—".to_owned(), rate),
            &cache_detail,
            |ui| {
                let hit = cache.unwrap_or(0.0);
                split_bar(
                    ui,
                    hit,
                    1.0 - hit,
                    t.success,
                    t.accent,
                    format!("缓存命中 {:.1}%", hit * 100.0),
                );
            },
        );
    });
}

fn daily_empty(ui: &mut Ui<'_>, days: u16, totals: &Totals) {
    let t = ui.theme();
    let message = match days {
        0 => "全部时间范围不返回按日时间线；选择 7 天、30 天或 90 天查看每日柱状图。".to_owned(),
        1 => format!(
            "今天（UTC）已上报 {} token；选择 7 天以上查看每日柱状图。",
            compact(totals.tokens())
        ),
        _ => "当前时间范围没有按日用量数据。".to_owned(),
    };
    ui.column()
        .w_fill()
        .min_h(200.)
        .items_center()
        .justify_center()
        .gap(8)
        .children(|ui| {
            ui.row().bg(t.muted).rounded(11).p(10).children(|ui| {
                ui.icon(I::History).size(18).text_color(t.muted_foreground);
            });
            ui.text(message)
                .text_size(13)
                .muted()
                .text_align(Align::Center)
                .line_clamp(3)
                .w_fill();
        });
}

const CHART_LEFT: f32 = 46.0;
const CHART_RIGHT: f32 = 6.0;
const CHART_TOP: f32 = 18.0;
const CHART_BOTTOM: f32 = 22.0;

fn daily_chart(ui: &mut Ui<'_>, data: &[UsageDay], selected: &mut usize) {
    let t = ui.theme();
    let last = data.len() - 1;
    let default = (*selected).min(last);
    let peak = data.iter().map(day_tokens).max().unwrap_or_default();
    let scale_max = axis_max(peak);
    let alt = format!(
        "每日 Token 用量，{} 至 {}，峰值 {}。",
        data[0].date,
        data[last].date,
        digits(peak)
    );
    let chart = ui
        .canvas(Sizing::FILL, 216)
        .track_pointer()
        .aria_label(alt)
        .paint(move |p| {
            let (width, height) = p.size();
            let plot_w = (width - CHART_LEFT - CHART_RIGHT).max(1.0);
            let plot_h = (height - CHART_TOP - CHART_BOTTOM).max(1.0);
            let base = CHART_TOP + plot_h;
            let label_font = cpui::Font::mono(10.5);
            let label_color = t.muted_foreground;
            let dashes = [4.0, 4.0];
            for (index, value) in [0, scale_max / 2, scale_max].into_iter().enumerate() {
                let y = base - plot_h * index as f32 / 2.0;
                if index > 0 {
                    let mut path = Path::new();
                    path.move_to(CHART_LEFT, y).line_to(CHART_LEFT + plot_w, y);
                    p.stroke_path(&path, StrokeStyle::new(1.0).dash(&dashes, 0.0), t.border);
                } else {
                    p.line((CHART_LEFT, y), (CHART_LEFT + plot_w, y), 1.0, t.border);
                }
                let label = compact(value);
                let label_w = p.measure(label_font, &label);
                p.text(
                    label_font,
                    (CHART_LEFT - 8.0 - label_w, y - 6.0),
                    label,
                    label_color,
                );
            }
            let count = data.len();
            let step = plot_w / count as f32;
            let bar = (step * 0.56).clamp(2.0, 36.0);
            let scale = plot_h / scale_max.max(1) as f32;
            let labels = ((plot_w / 64.0).floor() as usize).clamp(2, 7);
            let every = last.div_ceil(labels - 1).max(1);
            for (index, day) in data.iter().enumerate() {
                let x = CHART_LEFT + step * index as f32 + (step - bar) * 0.5;
                let input = day.input.max(0);
                let output = day.output.max(0);
                let total = day_tokens(day);
                if index == default {
                    p.rounded(
                        Rect::new(
                            CHART_LEFT + step * index as f32 + 1.0,
                            CHART_TOP - 4.0,
                            step - 2.0,
                            plot_h + 4.0,
                        ),
                        6.0,
                        t.accent.alpha(0.06),
                    );
                }
                if total > 0 {
                    let total_h = (total as f32 * scale).max(1.5);
                    let top = base - total_h;
                    let radius = (bar * 0.22).min(3.5);
                    if input > 0 && output > 0 {
                        let input_h = (input as f32 * scale).max(1.0);
                        let output_h = (output as f32 * scale).max(1.0);
                        p.rounded(
                            Rect::new(x, base - input_h, bar, input_h),
                            [0.0, 0.0, radius, radius],
                            t.accent,
                        );
                        p.rounded(
                            Rect::new(x, top, bar, output_h),
                            [radius, radius, 0.0, 0.0],
                            t.success,
                        );
                    } else {
                        p.rounded(
                            Rect::new(x, top, bar, total_h),
                            radius.min(total_h),
                            t.accent,
                        );
                    }
                    if index == default {
                        let value = compact(total);
                        let font = cpui::Font::ui(11.0).bold();
                        let value_w = p.measure(font, &value);
                        let value_x = (CHART_LEFT + step * (index as f32 + 0.5) - value_w / 2.0)
                            .clamp(CHART_LEFT, (width - CHART_RIGHT - value_w).max(CHART_LEFT));
                        p.text(font, (value_x, (top - 15.0).max(0.0)), value, t.foreground);
                    }
                }
                if (index.is_multiple_of(every) && last - index >= every) || index == last {
                    let label = day.date.get(5..).unwrap_or(&day.date);
                    let label_w = p.measure(label_font, label);
                    let label_x = (CHART_LEFT + step * (index as f32 + 0.5) - label_w / 2.0)
                        .clamp(0.0, (width - label_w).max(0.0));
                    p.text(label_font, (label_x, base + 7.0), label, label_color);
                }
            }
        });
    let mut cursor = default;
    if (chart.hovered() || chart.clicked())
        && let Some((x, _)) = ui.pointer()
    {
        let rect = chart.rect();
        let plot_w = (rect.w - CHART_LEFT - CHART_RIGHT).max(1.0);
        let relative = ((x - rect.x - CHART_LEFT) / plot_w).clamp(0.0, 0.999_999);
        cursor = ((relative * data.len() as f32) as usize).min(last);
        if chart.clicked() {
            *selected = cursor;
        }
    }
    let narrow = ui.available_width() < 490.;
    ui.row().w_fill().gap(5).items_center().children(|ui| {
        if ui
            .button("前一天")
            .small()
            .icon_only()
            .icon(I::ChevronLeft)
            .ghost()
            .disabled(cursor == 0)
            .tooltip("前一天")
            .clicked()
        {
            cursor = cursor.saturating_sub(1);
            *selected = cursor;
        }
        ui.text(&data[cursor].date).font_semibold().text_size(13);
        if ui
            .button("后一天")
            .small()
            .icon_only()
            .icon(I::ChevronRight)
            .ghost()
            .disabled(cursor >= last)
            .tooltip("后一天")
            .clicked()
        {
            cursor = (cursor + 1).min(last);
            *selected = cursor;
        }
        ui.spacer();
        if !narrow {
            legend(ui, "输入", data[cursor].input, t.accent);
            legend(ui, "输出", data[cursor].output, t.success);
        }
    });
    if narrow {
        ui.row().gap(9).w_fill().children(|ui| {
            legend(ui, "输入", data[cursor].input, t.accent);
            legend(ui, "输出", data[cursor].output, t.success);
        });
    }
    let day = &data[cursor];
    ui.text(if day.turns == 0 {
        "当天没有上报记录".to_owned()
    } else {
        format!(
            "{} 轮   ·   缓存读取 {}   ·   费用 {}",
            digits(day.turns),
            digits(day.cached),
            fee(day.cost_usd)
        )
    })
    .w_fill()
    .text_size(12)
    .muted();
    let summary = timeline_summary(data);
    let line = if summary.peak_tokens > 0 {
        format!(
            "共 {} 天有用量 · 最高 {} {}",
            summary.active_days,
            summary.peak_date,
            compact(summary.peak_tokens)
        )
    } else {
        format!("共 {} 天有用量", summary.active_days)
    };
    ui.text(line).w_fill().text_size(12).muted();
}

fn legend(ui: &mut Ui<'_>, title: &str, value: i64, color: Color) {
    ui.row().items_center().gap(6).px(4).children(|ui| {
        ui.canvas(9, 9)
            .paint(move |p| p.rounded(Rect::new(0., 0., 9., 9.), 3., color));
        ui.text(format!("{title} {}", digits(value)))
            .text_size(13)
            .font_medium();
    });
}

fn daily_card(
    ui: &mut Ui<'_>,
    days: u16,
    data: &[UsageDay],
    totals: &Totals,
    selected: &mut usize,
    narrow: bool,
) {
    let t = ui.theme();
    ui.column()
        .w(Sizing::Grow(2.0))
        .rounded(12)
        .border(1, t.border)
        .bg(t.surface)
        .p(14)
        .gap(10)
        .children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("每日用量").text_size(16).font_semibold().w_fill();
                if !narrow {
                    ui.text("点击柱形图查看当天明细").text_size(12).muted();
                }
            });
            if data.len() < 2 {
                daily_empty(ui, days, totals);
            } else {
                daily_chart(ui, data, selected);
            }
        });
}

fn donut(ui: &mut Ui<'_>, slices: &[Slice], total: i64) {
    let t = ui.theme();
    let segments = slices.iter().filter(|slice| slice.tokens > 0).count();
    let alt = if total > 0 {
        format!("{segments} 个分组的 Token 占比环形图")
    } else {
        "暂无分组占比".to_owned()
    };
    ui.canvas(132, 132).aria_label(alt).paint(move |p| {
        let (width, height) = p.size();
        let center = (width / 2.0, height / 2.0);
        let thickness = 14.0;
        let radius = (width.min(height) / 2.0 - thickness / 2.0 - 1.0).max(1.0);
        p.circle(center, radius, thickness, t.muted);
        if total <= 0 {
            return;
        }
        let mut angle = -std::f32::consts::FRAC_PI_2;
        for (index, slice) in slices.iter().enumerate() {
            if slice.tokens <= 0 {
                continue;
            }
            let sweep = slice.share.clamp(0.0, 1.0) as f32 * std::f32::consts::TAU;
            if sweep <= 0.0 {
                continue;
            }
            let gap = if segments > 1 && sweep > 0.06 {
                0.025
            } else {
                0.0
            };
            let from = angle + gap;
            let to = angle + sweep - gap;
            if to > from {
                let mut path = Path::new();
                path.arc(center, radius, from, to);
                p.stroke_path(&path, StrokeStyle::new(thickness), slice_color(&t, index));
            }
            angle += sweep;
        }
    });
}

fn detail_card(ui: &mut Ui<'_>, rows: &[Usage], grouping: &mut usize, totals: &Totals) {
    let t = ui.theme();
    let all = slices(rows, *grouping);
    let count = all.len();
    let folded = fold_slices(all, 6);
    let total = totals.tokens();
    let cost_line = match totals.cost {
        Some(cost) => money(cost),
        None if totals.priced => "部分模型无价格".to_owned(),
        None => "模型未提供价格".to_owned(),
    };
    ui.column()
        .w(Sizing::Grow(1.0))
        .rounded(12)
        .border(1, t.border)
        .bg(t.surface)
        .p(14)
        .gap(12)
        .children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("明细").text_size(16).font_semibold().w_fill();
                ui.segmented(&mut *grouping)
                    .small()
                    .aria_label("汇总维度")
                    .children(|group| {
                        for (value, name) in GROUPINGS {
                            group.item(value, name);
                        }
                    });
            });
            ui.row().w_fill().gap(14).items_center().children(|ui| {
                donut(ui, &folded, total);
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(compact(total))
                        .text_size(22)
                        .font_bold()
                        .text_color(t.foreground)
                        .w_fill()
                        .truncate()
                        .tooltip(digits(total));
                    ui.text(grouping_count(*grouping, count))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    ui.text(cost_line).text_size(12).muted().w_fill().truncate();
                });
            });
            ui.column().w_fill().gap(0).children(|ui| {
                for (index, slice) in folded.iter().enumerate() {
                    let color = slice_color(&t, index);
                    ui.row()
                        .w_fill()
                        .gap(8)
                        .items_center()
                        .h(30)
                        .children(|ui| {
                            ui.canvas(8, 8).paint(move |p| {
                                p.rounded(Rect::new(0.0, 0.0, 8.0, 8.0), 2.5, color);
                            });
                            ui.text(&slice.label)
                                .text_size(13)
                                .w_fill()
                                .truncate()
                                .tooltip(&slice.label);
                            ui.text(compact(slice.tokens))
                                .text_size(12)
                                .text_color(t.foreground)
                                .w(58.)
                                .text_align(Align::End);
                            ui.text(percent(slice.share))
                                .text_size(12)
                                .muted()
                                .w(44.)
                                .text_align(Align::End);
                        });
                }
            });
        });
}

impl Desktop {
    pub fn request_usage(&mut self) {
        self.usage.prepare_calls(&self.view.sessions);
        self.dispatch_usage_call();
    }
    fn dispatch_usage_call(&mut self) {
        if self.usage.in_flight == 0
            && let Some(call) = self.usage.pending.front().cloned()
            && self.actions.try_send(Action::Run(call)).is_ok()
        {
            self.usage.pending.pop_front();
            self.usage.in_flight = 1;
        }
    }
    pub fn usage(&mut self, ui: &mut Ui<'_>) {
        self.dispatch_usage_call();
        let t = ui.theme();
        let width = ui.available_width();
        let narrow = width < 720.;
        let kpi_cols = if width < 520. {
            1
        } else if width < 960. {
            2
        } else {
            4
        };
        if let Some([path]) = ui.file_dialog_result("usage-export")
            && let Some(body) = self.usage.export.take()
        {
            self.dispatch(Action::Export(path.clone(), body.into_bytes()));
        }
        let scopes = [(0, "全部项目"), (1, "指定项目"), (2, "指定会话")];
        let mut projects = vec![(String::new(), "选择项目")];
        projects.extend(
            self.view
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.title.as_str())),
        );
        let mut sessions = vec![(String::new(), "选择会话")];
        sessions.extend(
            self.view
                .sessions
                .iter()
                .map(|s| (s.id.clone(), s.title.as_str())),
        );
        let mut changed = false;
        let mut refresh = false;
        if !sessions.iter().any(|(id, _)| id == &self.usage.id) {
            self.usage.id.clear();
            if self.usage.scope == 2 {
                changed = true;
            }
        }
        if self.usage.scope == 1 && self.usage.project.is_empty() {
            self.usage.project = self.project.clone();
        }
        let mut export_rows =
            visible_rows(&self.usage.rows, self.usage.grouping, &self.usage.query);
        export_rows.sort_by(|a, b| {
            tokens_of(b).cmp(&tokens_of(a)).then_with(|| {
                group_label(a, self.usage.grouping)
                    .to_lowercase()
                    .cmp(&group_label(b, self.usage.grouping).to_lowercase())
            })
        });
        ui.scroll().fill().p(if narrow { 14 } else { 24 }).children(|ui| {
            ui.row().w_fill().justify_center().children(|ui| {
                ui.column().w_fill().max_w(1120.).gap(16).children(|ui| {
                    if narrow {
                        ui.column().w_fill().gap(8).children(|ui| {
                            changed |= ui
                                .segmented(&mut self.usage.days)
                                .small()
                                .w_fill()
                                .aria_label("时间范围")
                                .children(|group| {
                                    for (days, name) in PERIODS {
                                        group.item(days, name);
                                    }
                                });
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                changed |= crate::navigation::popup_select!(ui, ui
                                    .select(&mut self.usage.scope, &scopes)
                                    .small()
                                    .w_fill()
                                    ).changed();
                                if export_clicked(ui, &export_rows) {
                                    self.usage.export = Some(csv_rows(&export_rows));
                                    ui.show_file_dialog(
                                        "usage-export",
                                        FileDialog::save_file().file_name("aster-usage.csv"),
                                    );
                                }
                                if refresh_clicked(ui) {
                                    refresh = true;
                                }
                            });
                            if self.usage.scope == 1 {
                                changed |= crate::navigation::popup_select!(ui, ui
                                    .select(&mut self.usage.project, &projects)
                                    .small()
                                    .w_fill()
                                    ).changed();
                            } else if self.usage.scope == 2 {
                                changed |= crate::navigation::popup_select!(ui, ui
                                    .select(&mut self.usage.id, &sessions)
                                    .small()
                                    .w_fill()
                                    ).changed();
                            }
                        });
                    } else {
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            changed |= ui
                                .segmented(&mut self.usage.days)
                                .small()
                                .aria_label("时间范围")
                                .children(|group| {
                                    for (days, name) in PERIODS {
                                        group.item(days, name);
                                    }
                                });
                            changed |= crate::navigation::popup_select!(ui, ui
                                .select(&mut self.usage.scope, &scopes)
                                .small()
                                .w(128)
                                ).changed();
                            if self.usage.scope == 1 {
                                changed |= crate::navigation::popup_select!(ui, ui
                                    .select(&mut self.usage.project, &projects)
                                    .small()
                                    .w(200)
                                    ).changed();
                            } else if self.usage.scope == 2 {
                                changed |= crate::navigation::popup_select!(ui, ui
                                    .select(&mut self.usage.id, &sessions)
                                    .small()
                                    .w(200)
                                    ).changed();
                            }
                            ui.spacer();
                            if export_clicked(ui, &export_rows) {
                                self.usage.export = Some(csv_rows(&export_rows));
                                ui.show_file_dialog(
                                    "usage-export",
                                    FileDialog::save_file().file_name("aster-usage.csv"),
                                );
                            }
                            if refresh_clicked(ui) {
                                refresh = true;
                            }
                        });
                    }
                    if changed || refresh {
                        self.usage.loaded = false;
                        self.usage.selected = usize::MAX;
                    }
                    if !self.usage.loaded || self.usage.rows.is_empty() {
                        if !self.usage.loaded {
                            panel(ui, |ui| {
                                ui.row().w_fill().gap(12).items_center().children(|ui| {
                                    ui.icon(I::Loader).size(16).text_color(t.accent);
                                    ui.column().w_fill().gap(4).children(|ui| {
                                        ui.text("正在汇总用量…").font_semibold();
                                        ui.text(
                                            "按 UTC 自然日汇总 Agent 上报的轮次；输入 Token 已包含缓存读取。",
                                        )
                                        .text_size(12)
                                        .muted()
                                        .w_fill();
                                    });
                                    if (self.offline || !self.error.is_empty())
                                        && ui.button("重试").small().outline().clicked()
                                    {
                                        refresh = true;
                                    }
                                });
                            });
                        } else {
                            panel(ui, |ui| {
                                ui.row().w_fill().gap(12).items_center().children(|ui| {
                                    tile(ui, I::History, t.accent);
                                    ui.column().w_fill().gap(4).children(|ui| {
                                        ui.text("暂无用量记录").font_semibold();
                                        ui.text(
                                            "可切换范围和时间，或用 Agent / 服务商汇总和查询。纯文本程序可能不提供 Token 统计。",
                                        )
                                        .text_size(12)
                                        .muted()
                                        .w_fill();
                                    });
                                });
                            });
                        }
                        return;
                    }
                    let all_rows = &self.usage.rows;
                    let totals = Totals::of(all_rows);
                    if narrow {
                        ui.column().w_fill().gap(12).children(|ui| {
                            hero_total(ui, self.usage.days, &totals, &self.usage.timeline);
                            hero_composition(ui, all_rows, &totals);
                        });
                    } else {
                        ui.row().w_fill().gap(14).items_stretch().children(|ui| {
                            hero_total(ui, self.usage.days, &totals, &self.usage.timeline);
                            hero_composition(ui, all_rows, &totals);
                        });
                    }
                    kpi_cards(ui, kpi_cols, &totals);
                    if narrow {
                        ui.column().w_fill().gap(14).children(|ui| {
                            daily_card(
                                ui,
                                self.usage.days,
                                &self.usage.timeline,
                                &totals,
                                &mut self.usage.selected,
                                narrow,
                            );
                            detail_card(ui, all_rows, &mut self.usage.grouping, &totals);
                        });
                    } else {
                        ui.row().w_fill().gap(14).items_stretch().children(|ui| {
                            daily_card(
                                ui,
                                self.usage.days,
                                &self.usage.timeline,
                                &totals,
                                &mut self.usage.selected,
                                narrow,
                            );
                            detail_card(ui, all_rows, &mut self.usage.grouping, &totals);
                        });
                    }
                    panel(ui, |ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("用量明细").text_size(16).font_semibold().w_fill();
                            ui.text_input(&mut self.usage.query)
                                .icon(I::Search)
                                .clearable()
                                .w(if narrow { 180. } else { 260. })
                                .placeholder("查询 Agent、服务商或模型");
                        });
                        let mut visible = visible_rows(all_rows, self.usage.grouping, &self.usage.query);
                        visible.sort_by(|a, b| {
                            tokens_of(b).cmp(&tokens_of(a)).then_with(|| {
                                group_label(a, self.usage.grouping)
                                    .to_lowercase()
                                    .cmp(&group_label(b, self.usage.grouping).to_lowercase())
                            })
                        });
                        if !narrow {
                            ui.row()
                                .w_fill()
                                .gap(10)
                                .items_center()
                                .px(8)
                                .py(4)
                                .children(|ui| {
                                    ui.row().w(8.).children(|_| {});
                                    ui.text("名称")
                                        .text_size(11.5)
                                        .font_semibold()
                                        .muted()
                                        .w_fill();
                                    for (title, column) in [
                                        ("轮次", 56.),
                                        ("输入", 84.),
                                        ("输出", 84.),
                                        ("缓存", 84.),
                                        ("费用", 84.),
                                    ] {
                                        ui.text(title)
                                            .text_size(11.5)
                                            .font_semibold()
                                            .muted()
                                            .w(column)
                                            .text_align(Align::End);
                                    }
                                });
                            ui.row().h(1).w_fill().bg(t.border).children(|_| {});
                        }
                        for (index, row) in visible.iter().enumerate() {
                            let color = slice_color(&t, index);
                            if narrow {
                                ui.column().w_fill().gap(4).px(8).py(8).children(|ui| {
                                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                                        ui.canvas(8, 8).paint(move |p| {
                                            p.rounded(
                                                Rect::new(0.0, 0.0, 8.0, 8.0),
                                                2.5,
                                                color,
                                            );
                                        });
                                        ui.text(group_label(row, self.usage.grouping))
                                            .text_size(13)
                                            .font_medium()
                                            .w_fill()
                                            .truncate();
                                        ui.text(fee(row.cost_usd))
                                            .text_size(13)
                                            .font_semibold();
                                    });
                                    ui.text(format!(
                                        "{} 轮 · 输入 {} · 输出 {} · 缓存 {}",
                                        digits(row.turns),
                                        digits(row.input),
                                        digits(row.output),
                                        digits(row.cached)
                                    ))
                                    .text_size(12)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                                });
                            } else {
                                ui.row()
                                    .w_fill()
                                    .gap(10)
                                    .items_center()
                                    .px(8)
                                    .py(7)
                                    .rounded(8)
                                    .hover(|s| s.bg(hover_bg(t.is_dark())))
                                    .children(|ui| {
                                        ui.canvas(8, 8).paint(move |p| {
                                            p.rounded(
                                                Rect::new(0.0, 0.0, 8.0, 8.0),
                                                2.5,
                                                color,
                                            );
                                        });
                                        ui.column().w_fill().gap(2).children(|ui| {
                                            let name = group_label(row, self.usage.grouping);
                                            ui.text(name)
                                                .text_size(13)
                                                .font_medium()
                                                .w_fill()
                                                .truncate()
                                                .tooltip(name);
                                            ui.text(row_subtitle(row, self.usage.grouping))
                                                .text_size(11.5)
                                                .muted()
                                                .w_fill()
                                                .truncate();
                                        });
                                        ui.text(digits(row.turns))
                                            .text_size(13)
                                            .w(56.)
                                            .text_align(Align::End);
                                        ui.text(digits(row.input))
                                            .text_size(13)
                                            .w(84.)
                                            .text_align(Align::End);
                                        ui.text(digits(row.output))
                                            .text_size(13)
                                            .w(84.)
                                            .text_align(Align::End);
                                        ui.text(digits(row.cached))
                                            .text_size(13)
                                            .w(84.)
                                            .text_align(Align::End);
                                        ui.text(fee(row.cost_usd))
                                            .text_size(13)
                                            .font_semibold()
                                            .w(84.)
                                            .text_align(Align::End);
                                    });
                            }
                            if index + 1 < visible.len() {
                                ui.row().h(1).w_fill().bg(t.border).children(|_| {});
                            }
                        }
                        if visible.is_empty() {
                            ui.column().w_fill().items_center().gap(6).p(18).children(|ui| {
                                ui.icon(I::Search).size(18).text_color(t.muted_foreground);
                                ui.text("没有匹配的用量").text_size(13).font_semibold();
                                ui.text("更换查询词或汇总方式。").text_size(12).muted();
                            });
                        }
                    });
                    ui.text("按 UTC 自然日汇总 Agent 上报的轮次；输入 Token 已包含缓存读取。项目范围按项目内会话逐一查询后求和。")
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .line_height(18);
                });
            });
        });
        if changed || refresh {
            self.request_usage();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn usage_row(
        agent: &str,
        provider: &str,
        model: &str,
        turns: i64,
        input: i64,
        cached: i64,
        output: i64,
        cost_usd: Option<f64>,
    ) -> Usage {
        Usage {
            agent: agent.into(),
            provider: provider.into(),
            model: model.into(),
            turns,
            input,
            cached,
            output,
            cost_usd,
        }
    }

    fn session(id: &str, project: Option<&str>) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: "agent".into(),
            archived: false,
            project: project.map(str::to_owned),
            worktree: None,
        }
    }

    #[test]
    fn ignore_stale_periods_and_other_sessions() {
        let mut v = UsageView {
            id: "new".into(),
            ..Default::default()
        };
        v.expected.insert("new".into());
        v.in_flight = 1;
        v.receive_all(Some("new".into()), vec![]);
        let report = |id: &str, days| UsageReport {
            session: Some(id.into()),
            days,
            rows: vec![],
            timeline: vec![],
        };
        v.receive(report("old", 7));
        v.receive(report("new", 30));
        assert!(!v.loaded);
        v.receive(report("new", 7));
        assert!(v.loaded);
        assert_eq!(digits(90234329), "90,234,329");
        assert_ne!(fee(None), fee(Some(0.0)));
    }

    #[test]
    fn project_reports_aggregate_rows_and_utc_days_after_all_sessions_arrive() {
        let mut view = UsageView {
            expected: BTreeSet::from(["s1".into(), "s2".into()]),
            in_flight: 1,
            ..Default::default()
        };
        let report = |session: &str, input, cost| UsageReport {
            session: Some(session.into()),
            days: 7,
            rows: vec![Usage {
                agent: "agent-a".into(),
                provider: "provider-a".into(),
                model: "model-a".into(),
                turns: 1,
                input,
                cached: 2,
                output: 3,
                cost_usd: Some(cost),
            }],
            timeline: vec![UsageDay {
                date: "2025-01-01".into(),
                turns: 1,
                input,
                cached: 2,
                output: 3,
                cost_usd: Some(cost),
            }],
        };
        view.receive(report("s1", 10, 0.1));
        assert!(!view.loaded);
        view.in_flight = 1;
        view.receive(report("s2", 20, 0.2));
        assert!(view.loaded);
        assert_eq!(view.rows[0].input, 30);
        assert!((view.rows[0].cost_usd.unwrap() - 0.3).abs() < f64::EPSILON * 2.0);
        assert_eq!(view.timeline[0].input, 30);
        assert!((view.timeline[0].cost_usd.unwrap() - 0.3).abs() < f64::EPSILON * 2.0);
    }

    #[test]
    fn agent_provider_search_and_csv_escape_are_bounded_to_visible_rows() {
        let rows = vec![Usage {
            agent: "agent,one".into(),
            provider: "provider-a".into(),
            model: "model-a".into(),
            turns: 2,
            input: 12,
            cached: 4,
            output: 8,
            cost_usd: Some(0.2),
        }];
        let agents = visible_rows(&rows, 1, "AGENT");
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].turns, 2);
        assert!(visible_rows(&rows, 2, "missing").is_empty());
        assert!(csv_rows(&agents).contains("\"agent,one\""));
    }

    #[test]
    fn periods_stay_within_the_server_report_window() {
        assert_eq!(PERIODS[0], (1, "今天"));
        assert!(PERIODS.contains(&(7, "7 天")));
        assert!(PERIODS.contains(&(30, "30 天")));
        assert!(PERIODS.contains(&(90, "90 天")));
        assert!(PERIODS.contains(&(0, "全部")));
        for (days, _) in PERIODS {
            assert!(
                days == 0 || (1..=366).contains(&days),
                "server accepts 1..=366 UTC days or the all-time path, got {days}"
            );
        }
        assert!(
            PERIODS
                .iter()
                .any(|(days, _)| *days == UsageView::default().days)
        );
    }

    #[test]
    fn prepare_calls_covers_every_expected_key() {
        let sessions = vec![
            session("s1", Some("p")),
            session("s2", Some("p")),
            session("s3", Some("other")),
        ];
        let mut view = UsageView {
            scope: 1,
            project: "p".into(),
            days: 30,
            ..Default::default()
        };
        view.prepare_calls(&sessions);
        assert_eq!(
            view.expected,
            BTreeSet::from(["s1".to_owned(), "s2".to_owned()])
        );
        assert_eq!(view.pending.len(), 2);
        assert!(!view.loaded);
        for call in &view.pending {
            match call {
                Call::UsageReport {
                    session: Some(id),
                    days,
                } => {
                    assert_eq!(*days, 30);
                    assert!(view.expected.contains(&UsageView::key(Some(id))));
                }
                _ => panic!("expected a UsageReport call per project session"),
            }
        }

        let mut all = UsageView {
            days: 0,
            ..Default::default()
        };
        all.prepare_calls(&sessions);
        assert_eq!(all.expected, BTreeSet::from([String::new()]));
        assert_eq!(all.pending.len(), 1);
        match all.pending.front() {
            Some(Call::Usage { session, since }) => {
                assert!(session.is_none());
                assert_eq!(*since, 0);
            }
            _ => panic!("expected the all-time Usage call"),
        }

        let mut empty = UsageView {
            scope: 1,
            project: "missing".into(),
            ..Default::default()
        };
        empty.prepare_calls(&sessions);
        assert!(empty.expected.is_empty());
        assert!(empty.pending.is_empty());
        assert!(empty.loaded);
    }

    #[test]
    fn totals_keep_missing_cost_and_guard_cache_denominator() {
        let rows = vec![
            usage_row("a", "p", "m1", 2, 100, 20, 30, Some(0.25)),
            usage_row("a", "p", "m2", 1, 50, 10, 20, None),
        ];
        let totals = Totals::of(&rows);
        assert_eq!(totals.turns, 3);
        assert_eq!(totals.input, 150);
        assert_eq!(totals.cached, 30);
        assert_eq!(totals.output, 50);
        assert_eq!(totals.tokens(), 200);
        assert_eq!(totals.cost, None);
        assert!(totals.priced && totals.unpriced);
        assert_eq!(cost_summary(&totals), ("—".to_owned(), "部分模型无价格"));

        let unpriced = Totals::of(&[usage_row("a", "p", "m1", 1, 10, 0, 5, None)]);
        assert_eq!(cost_summary(&unpriced), ("—".to_owned(), "模型未提供价格"));

        let free = Totals::of(&[usage_row("a", "p", "m1", 1, 10, 0, 5, Some(0.0))]);
        assert_eq!(cost_summary(&free), ("$0".to_owned(), "仅含上报价格的请求"));

        let priced = Totals::of(&[usage_row("a", "p", "m1", 1, 10, 0, 5, Some(1.5))]);
        assert_eq!(
            cost_summary(&priced),
            ("$1.50".to_owned(), "仅含上报价格的请求")
        );

        assert_eq!(
            cost_summary(&Totals::of(&[])),
            ("—".to_owned(), "模型未提供价格")
        );
        assert_eq!(cache_hit_rate(0, 0), None);
        assert_eq!(cache_hit_rate(0, 5), None);
        assert_eq!(cache_hit_rate(100, 25), Some(0.25));
        assert_eq!(cache_hit_rate(100, 150), Some(1.0));
        assert_eq!(cache_hit_rate(100, -5), Some(0.0));
    }

    #[test]
    fn slices_sum_to_whole_and_pick_the_top_model() {
        let rows = vec![
            usage_row("a1", "p1", "model-b", 1, 10, 2, 0, Some(0.1)),
            usage_row("a2", "p2", "model-a", 3, 50, 10, 10, Some(0.2)),
            usage_row("a1", "p1", "model-c", 1, 5, 0, 5, None),
        ];
        let by_model = slices(&rows, 0);
        assert_eq!(by_model.len(), 3);
        assert_eq!(by_model[0].label, "model-a");
        assert_eq!(by_model[0].tokens, 60);
        assert_eq!(by_model[1].label, "model-b");
        assert_eq!(by_model[2].label, "model-c");
        let sum: f64 = by_model.iter().map(|slice| slice.share).sum();
        assert!((sum - 1.0).abs() < 1e-9, "shares sum to {sum}");

        let zero = slices(&[usage_row("a", "p", "m", 0, 0, 0, 0, None)], 0);
        assert_eq!(zero.len(), 1);
        assert_eq!(zero[0].share, 0.0);
        assert!(slices(&[], 0).is_empty());

        let folded = fold_slices(by_model.clone(), 2);
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0].label, "model-a");
        assert_eq!(folded[1].label, "其他 2 项");
        assert_eq!(folded[1].tokens, by_model[1].tokens + by_model[2].tokens);
        assert!((folded[1].share - (by_model[1].share + by_model[2].share)).abs() < 1e-12);
    }

    #[test]
    fn grouping_labels_follow_the_aggregated_field() {
        assert_eq!(GROUPINGS, [(0, "模型"), (1, "Agent"), (2, "服务商")]);
        let row = usage_row("agent-x", "provider-y", "model-z", 1, 10, 2, 3, Some(0.1));
        assert_eq!(group_label(&row, 0), "model-z");
        assert_eq!(group_label(&row, 1), "agent-x");
        assert_eq!(group_label(&row, 2), "provider-y");

        let blank = usage_row("", "", "", 0, 0, 0, 0, None);
        assert_eq!(group_label(&blank, 0), "未报告模型");
        assert_eq!(group_label(&blank, 1), "未报告 Agent");
        assert_eq!(group_label(&blank, 2), "未报告服务商");

        let by_agent = grouped(
            &[
                row,
                usage_row("agent-x", "other", "model-w", 2, 20, 0, 0, Some(0.2)),
            ],
            1,
        );
        assert_eq!(by_agent.len(), 1);
        assert_eq!(group_label(&by_agent[0], 1), "agent-x");
        assert_eq!(by_agent[0].turns, 3);
        assert_eq!(grouping_count(1, by_agent.len()), "1 个 Agent");
        assert_eq!(grouping_count(0, 2), "2 个模型");
        assert_eq!(grouping_count(2, 3), "3 个服务商");
    }

    #[test]
    fn axis_and_percent_formatting_stay_readable() {
        for (peak, want) in [
            (0, 2),
            (1, 2),
            (3, 4),
            (10, 10),
            (12, 20),
            (123, 200),
            (999, 1000),
        ] {
            let max = axis_max(peak);
            assert_eq!(max, want, "peak {peak}");
            assert_eq!(max % 2, 0, "half gridline stays an integer for peak {peak}");
        }
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.004), "<1%");
        assert_eq!(percent(0.053), "5.3%");
        assert_eq!(percent(0.5), "50%");
        assert_eq!(percent(1.0), "100%");
        assert_eq!(rate(0.542), "54.2%");
        assert_eq!(money(0.0), "$0");
        assert_eq!(money(0.000_05), "< $0.0001");
        assert_eq!(money(0.5), "$0.5000");
        assert_eq!(money(12.346), "$12.35");
    }

    #[test]
    fn timeline_summary_counts_only_reported_days() {
        let day = |date: &str, turns, input, output| UsageDay {
            date: date.into(),
            turns,
            input,
            cached: 0,
            output,
            cost_usd: None,
        };
        let data = vec![
            day("2025-01-01", 0, 0, 0),
            day("2025-01-02", 1, 10, 5),
            day("2025-01-03", 2, 100, 20),
            day("2025-01-04", 1, 0, 0),
        ];
        let summary = timeline_summary(&data);
        assert_eq!(summary.active_days, 3);
        assert_eq!(summary.peak_date, "2025-01-03");
        assert_eq!(summary.peak_tokens, 120);
        assert_eq!(timeline_summary(&[]), TimelineSummary::default());
    }

    use cpui_test::{Harness, Role, Setup};

    fn app(rows: Vec<Usage>, timeline: Vec<UsageDay>) -> Desktop {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, _receiver) = mpsc::channel(16);
        app.actions = sender;
        app.page = Page::Usage;
        app.view.version = "test".into();
        app.usage.expected = BTreeSet::from([String::new()]);
        app.usage.received.insert(String::new(), (rows, timeline));
        app.usage.rebuild();
        app
    }

    #[test]
    fn usage_page_renders_kpi_and_detail_wide_and_narrow() {
        let rows = vec![
            usage_row(
                "agent-a",
                "provider-a",
                "model-a",
                2,
                1000,
                250,
                500,
                Some(0.12),
            ),
            usage_row("agent-b", "provider-b", "model-b", 1, 400, 100, 100, None),
        ];
        let timeline = vec![
            UsageDay {
                date: "2025-01-01".into(),
                turns: 1,
                input: 500,
                cached: 100,
                output: 200,
                cost_usd: Some(0.05),
            },
            UsageDay {
                date: "2025-01-02".into(),
                turns: 0,
                input: 0,
                cached: 0,
                output: 0,
                cost_usd: None,
            },
            UsageDay {
                date: "2025-01-03".into(),
                turns: 2,
                input: 900,
                cached: 250,
                output: 400,
                cost_usd: Some(0.07),
            },
        ];
        let window = Harness::with(
            Setup::new().size(1280, 1300),
            app(rows.clone(), timeline.clone()),
        );
        assert!(window.find(Role::Button, "刷新用量").is_some());
        assert!(window.find(Role::Button, "导出 CSV").is_some());
        let window = Harness::with(Setup::new().size(520, 900), app(rows, timeline));
        assert!(window.find(Role::Button, "刷新用量").is_some());
    }
}
