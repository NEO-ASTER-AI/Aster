use super::*;
use aster_protocol::{UsageDay, UsageReport};
use cpui::FileDialog;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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

fn timeline(ui: &mut Ui<'_>, data: &[UsageDay], selected: &mut usize) {
    let t = ui.theme();
    let last = data.len() - 1;
    let default = (*selected).min(last);
    let max = data
        .iter()
        .map(|d| d.input.saturating_add(d.output))
        .max()
        .unwrap_or_default();
    let alt = format!(
        "每日 Token 用量，{} 至 {}，峰值 {}。",
        data[0].date,
        data[last].date,
        digits(max)
    );
    let chart = ui
        .canvas(Sizing::FILL, 142)
        .track_pointer()
        .aria_label(alt)
        .paint(|p| {
            let (width, height) = p.size();
            let h = height - 23.;
            let dx = width / data.len() as f32;
            let bw = (dx * 0.6).clamp(1., 42.);
            let scale = (h - 10.) / max.max(1) as f32;
            for i in 0..=3 {
                let y = h - 2. - (h - 10.) * i as f32 / 3.;
                p.line((0., y), (width, y), 1., t.border);
            }
            let labels = (width / 74.).floor().max(2.) as usize;
            let every = last.div_ceil(labels - 1).max(1);
            for (i, d) in data.iter().enumerate() {
                if (i.is_multiple_of(every) && last - i >= every) || i == last {
                    let x = (dx * (i as f32 + 0.5) - 17.).clamp(0., (width - 37.).max(0.));
                    let day = d.date.get(5..).unwrap_or("");
                    p.text(cpui::Font::mono(11.), (x, h + 5.), day, t.muted_foreground);
                }
                let x = dx * i as f32 + (dx - bw) * 0.5;
                if i == default {
                    p.rounded(
                        Rect::new(i as f32 * dx, 0., dx, h),
                        4.,
                        t.accent.alpha(0.07),
                    );
                }
                let top = h - 2. - scale * (d.input as f32 + d.output as f32);
                for (y, v, color) in [
                    (top, d.output, t.success),
                    (top + scale * d.output as f32, d.input, t.accent),
                ] {
                    if v > 0 {
                        let height = v as f32 * scale;
                        p.rounded(
                            Rect::new(x, y, bw, height.max(1.)),
                            (bw * 0.2).min(height * 0.2).min(4.),
                            color,
                        );
                    }
                }
            }
        });
    let mut cursor = default;
    if (chart.hovered() || chart.clicked())
        && let Some((x, _)) = ui.pointer()
    {
        let r = chart.rect();
        cursor = (((x - r.x) / r.w.max(1.) * data.len() as f32) as usize).min(last);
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
    let d = &data[cursor];
    ui.text(if d.turns == 0 {
        "当天没有上报记录".to_owned()
    } else {
        format!(
            "{} 轮   ·   缓存读取 {}   ·   费用 {}",
            digits(d.turns),
            digits(d.cached),
            fee(d.cost_usd)
        )
    })
    .w_fill()
    .text_size(12)
    .muted();
}

fn legend(ui: &mut Ui<'_>, title: &str, value: i64, color: Color) {
    ui.row().items_center().gap(6).px(4).children(|ui| {
        ui.canvas(9, 9)
            .paint(|p| p.rounded(Rect::new(0., 0., 9., 9.), 3., color));
        ui.text(format!("{title} {}", digits(value)))
            .text_size(13)
            .font_medium();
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
        let narrow = ui.available_width() < 590.;
        if let Some([path]) = ui.file_dialog_result("usage-export")
            && let Some(body) = self.usage.export.take()
        {
            self.dispatch(Action::Export(path.clone(), body.into_bytes()));
        }
        let mut changed = false;
        ui.scroll().fill().p(if narrow { 14 } else { 24 }).gap(16).children(|ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.text("模型用量").font_bold().text_size(24).w_fill();
                if !narrow {
                    badge(ui, "UTC", t.accent);
                }
            });
            ui.text("仅统计 Agent 上报的轮次，按 UTC 自然日汇总；输入 Token 已包含缓存读取。项目范围按项目内会话逐一查询后求和。")
                .w_fill()
                .text_sm()
                .muted();
            let scopes = [(0, "全部项目"), (1, "指定项目"), (2, "指定会话")];
            let mut projects = vec![(String::new(), "选择项目")];
            projects.extend(self.view.projects.iter().map(|p| (p.id.clone(), p.title.as_str())));
            let mut sessions = vec![(String::new(), "选择会话")];
            sessions.extend(self.view.sessions.iter().map(|s| (s.id.clone(), s.title.as_str())));
            if !sessions.iter().any(|(id, _)| id == &self.usage.id) {
                self.usage.id.clear();
                if self.usage.scope == 2 {
                    changed = true;
                }
            }
            let periods = [(7, "近 7 天"), (30, "近 30 天"), (90, "近 90 天"), (0, "累计")];
            if narrow {
                changed |= ui.select(&mut self.usage.scope, &scopes).w_fill().changed();
                if self.usage.scope == 1 {
                    changed |= ui.select(&mut self.usage.project, &projects).w_fill().changed();
                } else if self.usage.scope == 2 {
                    changed |= ui.select(&mut self.usage.id, &sessions).w_fill().changed();
                }
                changed |= ui.tabs(&mut self.usage.days, &periods).changed();
            } else {
                ui.row().w_fill().gap(9).children(|ui| {
                    changed |= ui.select(&mut self.usage.scope, &scopes).w(145).changed();
                    if self.usage.scope == 1 {
                        changed |= ui.select(&mut self.usage.project, &projects).w(220).changed();
                    } else if self.usage.scope == 2 {
                        changed |= ui.select(&mut self.usage.id, &sessions).w(220).changed();
                    }
                    ui.spacer();
                    changed |= ui.tabs(&mut self.usage.days, &periods).changed();
                });
            }
            if self.usage.scope == 1 && self.usage.project.is_empty() {
                self.usage.project = self.project.clone();
            }
            if changed {
                self.usage.loaded = false;
                self.usage.selected = usize::MAX;
            }
            if !self.usage.loaded || self.usage.rows.is_empty() {
                panel(ui, |ui| {
                    ui.row().gap(13).w_fill().items_center().children(|ui| {
                        tile(ui, I::History, t.accent);
                        ui.column().w_fill().gap(5).children(|ui| {
                            ui.text(if !self.usage.loaded {
                                "正在读取用量"
                            } else {
                                "暂无用量记录"
                            })
                            .font_semibold();
                            ui.text("可切换范围和时间，或用 Agent / 服务商汇总和查询。纯文本程序可能不提供 Token 统计。")
                                .text_sm()
                                .muted()
                                .w_fill();
                        });
                    });
                });
                return;
            }
            let all_rows = &self.usage.rows;
            let total = all_rows.iter().fold([0i64; 3], |mut totals, r| {
                for (t, n) in totals.iter_mut().zip([r.input, r.output, r.cached]) {
                    *t = t.saturating_add(n);
                }
                totals
            });
            let amount: Option<f64> = all_rows.iter().map(|r| r.cost_usd).sum();
            ui.grid_cols(if narrow { 2 } else { 4 }).gap(10).children(|ui| {
                for (name, value, symbol, tone) in [
                    ("输入 Token", digits(total[0]), I::ArrowDownLeft, t.accent),
                    ("输出 Token", digits(total[1]), I::ArrowUpRight, t.success),
                    ("缓存读取", digits(total[2]), I::Database, t.secondary_foreground),
                    ("费用 · USD", fee(amount), I::DollarSign, t.warning),
                ] {
                    panel(ui, |ui| {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.icon(symbol).size(15).text_color(tone);
                            label(ui, name);
                        });
                        ui.text(&value)
                            .text_size(if value.len() > 11 { 15 } else { 20 })
                            .font_bold()
                            .w_fill()
                            .truncate()
                            .tooltip(&value);
                    });
                }
            });
            if !self.usage.timeline.is_empty() {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        ui.text("每日用量").text_size(16).font_semibold().w_fill();
                        if !narrow {
                            label(ui, "点击柱形图查看当天明细");
                        }
                    });
                    timeline(ui, &self.usage.timeline, &mut self.usage.selected);
                });
            }
            let groupings = [(0, "模型"), (1, "Agent"), (2, "服务商")];
            let mut visible = visible_rows(all_rows, self.usage.grouping, &self.usage.query);
            visible.sort_by_cached_key(|row| match self.usage.grouping {
                1 => row.agent.to_lowercase(),
                2 => row.provider.to_lowercase(),
                _ => row.model.to_lowercase(),
            });
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("用量明细").text_size(18).font_semibold().w_fill();
                if !visible.is_empty()
                    && ui.button("导出 CSV").small().outline().icon(I::Download).clicked()
                {
                    self.usage.export = Some(csv_rows(&visible));
                    ui.show_file_dialog(
                        "usage-export",
                        FileDialog::save_file().file_name("aster-usage.csv"),
                    );
                }
            });
            ui.row().w_fill().gap(8).children(|ui| {
                ui.tabs(&mut self.usage.grouping, &groupings);
                ui.text_input(&mut self.usage.query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .placeholder("查询 Agent、服务商或模型");
            });
            for r in &visible {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        tile(ui, I::Cpu, t.accent);
                        ui.column().w_fill().gap(3).children(|ui| {
                            let title = match self.usage.grouping {
                                1 => if r.agent.is_empty() { "未报告 Agent" } else { &r.agent },
                                2 => if r.provider.is_empty() { "未报告服务商" } else { &r.provider },
                                _ => if r.model.is_empty() { "未报告模型" } else { &r.model },
                            };
                            ui.text(title).font_semibold().w_fill().truncate();
                            ui.text(if self.usage.grouping == 1 {
                                "按 Agent 汇总".to_owned()
                            } else if self.usage.grouping == 2 {
                                "按服务商汇总".to_owned()
                            } else if r.provider.is_empty() {
                                r.agent.clone()
                            } else {
                                format!("{}   /   {}", r.provider, r.agent)
                            })
                            .text_sm()
                            .muted()
                            .w_fill()
                            .truncate();
                        });
                        ui.text(fee(r.cost_usd)).text_size(13).font_semibold();
                    });
                    ui.text(format!(
                        "{} 轮    输入 {}    输出 {}    缓存 {}",
                        digits(r.turns),
                        digits(r.input),
                        digits(r.output),
                        digits(r.cached)
                    ))
                    .w_fill()
                    .muted()
                    .text_sm();
                });
            }
            if visible.is_empty() {
                empty(ui, I::Search, "没有匹配的用量", "更换查询词或汇总方式。");
            }
        });
        if changed {
            self.request_usage();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
