//! Bounded native tables, with a reversible chart view for comparable numeric rows.
use super::*;
use cpui::{Rect, Sizing};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(super) struct Table {
    rows: Vec<Vec<String>>,
    values: Option<Vec<f64>>,
    key: u64,
}

fn markdown(rows: &[Vec<String>]) -> String {
    fn cell(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('|', "\\|")
            .replace("\r\n", "\n")
            .replace(['\r', '\n'], "<br>")
    }
    let mut lines = rows.iter().map(|row| {
        format!(
            "| {} |",
            row.iter()
                .map(|text| cell(text))
                .collect::<Vec<_>>()
                .join(" | ")
        )
    });
    let mut output = lines.next().unwrap_or_default();
    if let Some(header) = rows.first() {
        output.push_str(&format!("\n| {} |", vec!["---"; header.len()].join(" | ")));
    }
    for row in lines {
        output.push('\n');
        output.push_str(&row);
    }
    output.push('\n');
    output
}

fn csv(rows: &[Vec<String>]) -> String {
    fn cell(text: &str) -> String {
        if text.chars().any(|ch| matches!(ch, ',' | '"' | '\r' | '\n')) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text.to_owned()
        }
    }
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|text| cell(text))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn quantity(text: &str) -> Option<(f64, &str)> {
    let s = text.trim();
    let end = s
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '+' | '-'))
        .unwrap_or(s.len());
    let (raw, unit) = s.split_at(end);
    let unit = unit.trim();
    if !matches!(
        unit,
        "" | "%"
            | "ms"
            | "s"
            | "秒"
            | "分钟"
            | "小时"
            | "次"
            | "个"
            | "KB"
            | "MB"
            | "GB"
            | "元"
            | "人"
            | "条"
    ) {
        return None;
    }
    let value = raw.parse::<f64>().ok()?;
    value.is_finite().then_some((value, unit))
}

impl Table {
    pub(super) fn match_count(&self, query: &str) -> usize {
        if query.trim().is_empty() {
            return 0;
        }
        self.rows
            .iter()
            .flatten()
            .map(|cell| crate::thread::find::find_ranges(cell, query).len())
            .sum()
    }

    pub(super) fn begin_row(&mut self) -> bool {
        if self.rows.len() >= 128 {
            return false;
        }
        self.rows.push(vec![]);
        true
    }
    pub(super) fn cell(&mut self, runs: &mut Vec<(Kind, String)>) -> bool {
        let Some(row) = self.rows.last_mut() else {
            return false;
        };
        if row.len() >= 32 {
            return false;
        }
        row.push(runs.drain(..).map(|(_, text)| text).collect());
        true
    }
    pub(super) fn finish(&mut self) {
        let mut hash = DefaultHasher::new();
        self.rows.hash(&mut hash);
        self.key = hash.finish();
        if self.rows.len() < 3 || self.rows.iter().any(|row| row.len() != 2) {
            return;
        }
        let Some((_, unit)) = quantity(&self.rows[1][1]) else {
            return;
        };
        self.values = self.rows[1..]
            .iter()
            .map(|row| {
                let (value, suffix) = quantity(&row[1])?;
                (unit == suffix && !row[0].is_empty()).then_some(value)
            })
            .collect();
    }

    pub(super) fn show(&self, ui: &mut Ui<'_>) {
        let Some(header) = self.rows.first().filter(|h| !h.is_empty()) else {
            return;
        };
        let t = ui.theme();
        let key = ("table-view", self.key);
        let mut chart = self.values.is_some() && ui.local(key, || false);
        let mut expand = None;
        let mut open_detail = false;
        let mut download = false;
        ui.column()
            .w_fill()
            .border(1, t.border)
            .rounded(10)
            .gap(0)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .px(10)
                    .py(4)
                    .gap(6)
                    .items_center()
                    .bg(t.muted)
                    .children(|ui| {
                        ui.icon(I::Table).size(14);
                        ui.text(format!("{} 行 · {} 列", self.rows.len() - 1, header.len()))
                            .muted()
                            .text_sm()
                            .w_fill();
                        if self.values.is_some()
                            && ui
                                .button(if chart { "表格" } else { "图表" })
                                .small()
                                .ghost()
                                .clicked()
                        {
                            chart = !chart;
                        }
                        if icon(ui, "复制表格", I::Copy) {
                            let tsv = self
                                .rows
                                .iter()
                                .map(|row| row.join("\t"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.copy_text(&tsv);
                        }
                        if icon(ui, "下载 CSV", I::Download) {
                            download = true;
                        }
                        let button = ui
                            .button("放大查看表格")
                            .small()
                            .ghost()
                            .icon(I::Expand)
                            .icon_only()
                            .tooltip("放大查看表格")
                            .response();
                        open_detail = button.clicked();
                        expand = Some(button.id());
                    });
                if chart && let Some(values) = &self.values {
                    self.bars(ui, values);
                    return;
                }
                self.rows(ui, header, false);
            });
        if self.values.is_some() {
            ui.local_mut(key, || false, |state| *state = chart);
        }
        let Some(anchor) = expand else {
            return;
        };
        let detail_key = ("table-detail", anchor);
        let export_key = ("table-export", anchor);
        if open_detail {
            ui.open_dialog(detail_key);
        }
        if let Some([path]) = ui.file_dialog_result(export_key) {
            // Markdown parsing bounds the source, so this explicit export stays small.
            match std::fs::write(path, csv(&self.rows)) {
                Ok(()) => {
                    ui.toast("CSV 已保存").success();
                }
                Err(error) => {
                    ui.toast("CSV 保存失败")
                        .description(error.to_string())
                        .danger();
                }
            }
        }
        ui.dialog(detail_key).title("表格").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(format!("{} 行 · {} 列", self.rows.len() - 1, header.len()))
                    .muted()
                    .text_sm()
                    .w_fill();
                if ui
                    .button("复制为 Markdown")
                    .small()
                    .ghost()
                    .icon(I::Copy)
                    .clicked()
                {
                    ui.copy_text(markdown(&self.rows));
                }
                if ui
                    .button("下载 CSV")
                    .small()
                    .ghost()
                    .icon(I::Download)
                    .clicked()
                {
                    download = true;
                }
            });
            ui.scroll().both_axes().w_fill().h(460).children(|ui| {
                ui.column()
                    .w((header.len() as f32 * 160.).max(460.))
                    .children(|ui| self.rows(ui, header, true));
            });
        });
        if download {
            ui.show_file_dialog(
                export_key,
                cpui::FileDialog::save_file().file_name("aster-table.csv"),
            );
        }
    }

    fn rows(&self, ui: &mut Ui<'_>, header: &[String], force_grid: bool) {
        let t = ui.theme();
        let stacked = !force_grid && ui.available_width() < header.len() as f32 * 94.;
        for (i, row) in self.rows.iter().enumerate() {
            if stacked && i == 0 && self.rows.len() > 1 {
                continue;
            }
            let bg = if i == 0 {
                t.muted
            } else if i % 2 == 0 {
                t.surface.mix(t.muted, 0.45)
            } else {
                t.surface
            };
            if stacked {
                ui.column().w_fill().bg(bg).p(9).gap(5).children(|ui| {
                    for (name, cell) in header.iter().zip(row) {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(name).w(90).muted().text_sm();
                            ui.text(cell).w_fill().selectable().text_sm();
                        });
                    }
                });
            } else {
                ui.grid_cols(header.len() as u32)
                    .w_fill()
                    .bg(bg)
                    .gap(10)
                    .px(10)
                    .py(7)
                    .children(|ui| {
                        for cell in row {
                            let text = ui.text(cell).w_fill().selectable().text_sm();
                            if i == 0 {
                                text.font_semibold();
                            }
                        }
                    });
            }
        }
    }

    fn bars(&self, ui: &mut Ui<'_>, values: &[f64]) {
        let t = ui.theme();
        let max = values.iter().copied().fold(0., f64::max);
        let min = values.iter().copied().fold(0., f64::min);
        let scale = max.max(-min).max(f64::MIN_POSITIVE);
        let span = (max / scale - min / scale).max(f64::MIN_POSITIVE);
        let zero = (-min / scale / span) as f32;
        ui.column().w_fill().p(12).gap(9).children(|ui| {
            ui.text(self.rows[0].join(" · "))
                .font_semibold()
                .text_sm()
                .w_fill();
            for (row, value) in self.rows[1..].iter().zip(values) {
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.text(&row[0]).w_fill().text_sm().selectable();
                    ui.text(&row[1]).text_sm().font_medium().selectable();
                });
                let end = ((value / scale - min / scale) / span) as f32;
                let color = if *value < 0. { t.danger } else { t.accent };
                ui.canvas(Sizing::FILL, 8)
                    .aria_label(format!("{} {}", row[0], row[1]))
                    .paint(move |p| {
                        let (w, h) = p.size();
                        p.rounded(Rect::new(0., 0., w, h), 4., t.muted);
                        if end != zero {
                            p.rounded(
                                Rect::new(w * zero.min(end), 0., w * (end - zero).abs(), h),
                                4.,
                                color,
                            );
                        }
                    });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sample(Document);
    impl cpui::App for Sample {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.scroll().fill().children(|ui| self.0.show(ui));
        }
    }

    #[test]
    fn cells_keep_inline_content_and_only_chart_comparable_units() {
        for (second, chart) in [
            ("8 ms", true),
            ("-8ms", true),
            ("8 s", false),
            ("NaN", false),
            ("8.0.0", false),
        ] {
            let doc = Document::parse(&format!(
                "前文\n\n|阶段|用时|\n|---|---|\n|**检测**|2 ms|\n|运行|{second}|\n\n后文"
            ));
            assert_eq!(doc.parts.len(), 3);
            let table = doc.parts[1].table.as_ref().unwrap();
            assert_eq!(table.rows[1], ["检测", "2 ms"]);
            assert_eq!(table.values.is_some(), chart);
        }
    }
    #[test]
    fn markdown_and_csv_round_trip_special_cells() {
        let rows = vec![
            vec!["名称".into(), "备注".into()],
            vec!["甲,一".into(), "说\"明\"\n第二行".into()],
            vec!["含|竖\\线".into(), "正常".into()],
        ];
        let markdown = markdown(&rows);
        assert!(markdown.starts_with("| 名称 | 备注 |\n| --- | --- |\n"));
        assert!(markdown.contains("说\"明\"<br>第二行"));
        assert!(markdown.contains("含\\|竖\\\\线"));
        let exported = csv(&rows);
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(exported.as_bytes());
        let decoded = reader
            .records()
            .map(|row| row.map(|row| row.iter().map(str::to_owned).collect::<Vec<_>>()))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(decoded, rows);
    }

    #[test]
    fn detail_copies_markdown_and_closes_with_escape() {
        use cpui_test::{Harness, Role, Setup};
        let doc = Document::parse("|名称|状态|\n|---|---|\n|检查|就绪|");
        let mut window = Harness::with(Setup::new().size(560, 700), Sample(doc));
        window.click(Role::Button, "放大查看表格");
        assert!(window.find(Role::Button, "下载 CSV").is_some());
        let output = window.click(Role::Button, "复制为 Markdown");
        assert_eq!(
            output.clipboard.as_deref(),
            Some("| 名称 | 状态 |\n| --- | --- |\n| 检查 | 就绪 |\n")
        );
        window.key(cpui::Key::Escape);
        assert!(window.find(Role::Button, "复制为 Markdown").is_none());
        assert!(window.find(Role::Button, "放大查看表格").is_some());
    }

    #[test]
    fn csv_export_writes_the_selected_path() {
        use cpui_test::{Harness, Role, Setup};
        let doc = Document::parse("|名称|状态|\n|---|---|\n|检查|就绪|");
        let mut window = Harness::with(Setup::new().size(560, 700), Sample(doc));
        let output = window.click(Role::Button, "下载 CSV");
        let (id, _) = output.file_dialog.expect("native save dialog");
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("result.csv");
        window.ctx.input.file_dialog = Some((id, vec![path.clone()]));
        window.frame();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "名称,状态\n检查,就绪\n"
        );
    }

    #[test]
    fn chart_toggle_renders_in_a_scrolling_message() {
        use cpui_test::{Harness, Role, Setup};
        let doc = Document::parse("|阶段|用时|\n|---|---|\n|测试|7 ms|\n|编译|18 ms|");
        let mut window = Harness::with(Setup::new().size(550, 480), Sample(doc));
        window.click(Role::Button, "图表");
        window.frame();
        assert!(window.find(Role::Label, "阶段 · 用时").is_some());
        window.click(Role::Button, "表格");
        window.frame();
        assert!(window.find(Role::Label, "编译").is_some());
    }

    #[test]
    fn bounds_large_tables() {
        let doc = Document::parse(&format!("|a|b|\n|---|---|\n{}", "|a|10|\n".repeat(500)));
        assert!(doc.clipped);
        assert_eq!(doc.parts[0].table.as_ref().unwrap().rows.len(), 128);
    }

    #[test]
    fn match_count_counts_cell_occurrences_case_insensitively() {
        let t = Table {
            rows: vec![
                vec!["Alpha beta".into(), "ALPHA".into()],
                vec!["none".into(), "al".into()],
            ],
            values: None,
            key: 1,
        };
        assert_eq!(t.match_count("alpha"), 2);
        assert_eq!(t.match_count("  "), 0);
    }
}
