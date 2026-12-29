use super::*;
use aster_protocol::{UsageDay, UsageReport};

pub struct UsageView {
    days: u16,
    id: String,
    rows: Vec<Usage>,
    timeline: Vec<UsageDay>,
    selected: usize,
    loaded: bool,
}

impl Default for UsageView {
    fn default() -> Self {
        Self {
            days: 7,
            id: String::new(),
            rows: vec![],
            timeline: vec![],
            selected: usize::MAX,
            loaded: false,
        }
    }
}

impl UsageView {
    fn scope(&self) -> Option<String> {
        (!self.id.is_empty()).then(|| self.id.clone())
    }
    pub(crate) fn receive(&mut self, report: UsageReport) {
        if self.days == report.days && self.scope() == report.session {
            self.rows = report.rows;
            self.timeline = report.timeline;
            self.loaded = true;
        }
    }
    pub(crate) fn receive_all(&mut self, session: Option<String>, rows: Vec<Usage>) {
        if self.days == 0 && self.scope() == session {
            self.rows = rows;
            self.timeline.clear();
            self.loaded = true;
        }
    }
    fn call(&self) -> Call {
        let session = self.scope();
        if self.days == 0 {
            Call::Usage { session, since: 0 }
        } else {
            Call::UsageReport {
                session,
                days: self.days,
            }
        }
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
        self.run(self.usage.call());
    }
    pub fn usage(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let narrow = ui.available_width() < 590.;
        let mut changed = false;
        ui.scroll().fill().p(if narrow{14}else{24}).gap(16).children(|ui|{
            ui.row().w_fill().gap(12).items_center().children(|ui|{
                ui.text("模型用量").font_bold().text_size(24).w_fill();
                if !narrow{badge(ui,"UTC",t.accent);}
            });
            ui.text("仅统计 Agent 上报的轮次，按 UTC 自然日汇总。输入已包含缓存读取。").w_fill().text_sm().muted();
            let mut sessions=vec![(String::new(),"全部会话")];
            sessions.extend(self.view.sessions.iter().map(|s|(s.id.clone(),s.title.as_str())));
            if !sessions.iter().any(|(id,_)|*id==self.usage.id){
                self.usage.id.clear();
                changed=true;
            }
            let periods=[(7,"近 7 天"),(30,"近 30 天"),(90,"近 90 天"),(0,"累计")];
            if narrow {changed|=ui.select(&mut self.usage.id,&sessions).w_fill().changed();}
            ui.row().w_fill().gap(12).items_center().children(|ui|{
                changed|=ui.tabs(&mut self.usage.days,&periods).changed();
                if !narrow {
                    ui.spacer();
                    changed|=ui.select(&mut self.usage.id,&sessions).w(230).changed();
                }
            });
            if changed{
                self.usage.loaded=false;
                self.usage.selected=usize::MAX;
            }
            if !self.usage.loaded || self.usage.rows.is_empty(){
                panel(ui,|ui|{
                    ui.row().gap(13).w_fill().items_center().children(|ui|{
                        tile(ui,I::History,t.accent);
                        ui.column().w_fill().gap(5).children(|ui|{
                            ui.text(if !self.usage.loaded{"正在读取用量"}else{"暂无用量记录"}).font_semibold();
                            ui.text("可切换时间范围或选择其他会话。纯文本程序可能不提供 Token 统计。").text_sm().muted().w_fill();
                        });
                    });
                });
                return;
            }
            let rows=&self.usage.rows;
            let total=rows.iter().fold([0i64;3],|mut totals,r|{
                for (t,n) in totals.iter_mut().zip([r.input,r.output,r.cached]){*t=t.saturating_add(n);}
                totals
            });
            let amount:Option<f64>=rows.iter().map(|r|r.cost_usd).sum();
            ui.grid_cols(if narrow{2}else{4}).gap(10).children(|ui|{
                for (name,value,symbol,tone) in [
                    ("输入 Token",digits(total[0]),I::ArrowDownLeft,t.accent),
                    ("输出 Token",digits(total[1]),I::ArrowUpRight,t.success),
                    ("缓存读取",digits(total[2]),I::Database,t.secondary_foreground),
                    ("费用 · USD",fee(amount),I::DollarSign,t.warning),
                ]{
                    panel(ui,|ui|{
                        ui.row().gap(6).items_center().children(|ui|{
                            ui.icon(symbol).size(15).text_color(tone);
                            label(ui,name);
                        });
                        ui.text(&value).text_size(if value.len()>11{15}else{20}).font_bold().w_fill().truncate().tooltip(&value);
                    });
                }
            });
            if !self.usage.timeline.is_empty(){
                panel(ui,|ui|{
                    ui.row().w_fill().gap(6).items_center().children(|ui|{
                        ui.text("每日用量").text_size(16).font_semibold().w_fill();
                        if !narrow {label(ui,"点击柱形图查看当天明细");}
                    });
                    timeline(ui,&self.usage.timeline,&mut self.usage.selected);
                });
            }
            ui.text("模型与服务商").text_size(18).font_semibold();
            for r in rows{
                panel(ui,|ui|{
                    ui.row().w_fill().gap(8).items_center().children(|ui|{
                        tile(ui,I::Cpu,t.accent);
                        ui.column().w_fill().gap(3).children(|ui|{
                            ui.text(if r.model.is_empty(){"未报告模型"}else{&r.model}).font_semibold().w_fill().truncate();
                            ui.text(if r.provider.is_empty(){r.agent.clone()}else{format!("{}   /   {}",r.provider,r.agent)}).text_sm().muted().w_fill().truncate();
                        });
                        ui.text(fee(r.cost_usd)).text_size(13).font_semibold();
                    });
                    ui.text(format!("{} 轮    输入 {}    输出 {}    缓存 {}",digits(r.turns),digits(r.input),digits(r.output),digits(r.cached))).w_fill().muted().text_sm();
                });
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
}
