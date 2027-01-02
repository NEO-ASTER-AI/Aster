//! The network worker builds formatted text and review diffs before waking CPUI.
use super::design::{icon, label};
use aster_protocol::Approval;
use cpui::{Color, IconName as I, Ui};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;
use std::cell::Cell;
mod diagram;
mod table;

#[derive(Default)]
pub struct Document {
    parts: Vec<Part>,
    links: Vec<url::Url>,
    pub clipped: bool,
}
#[derive(Default)]
struct Part {
    heading: bool,
    list_item: bool,
    table: Option<table::Table>,
    diagram: Option<diagram::Flowchart>,
    source_open: Cell<bool>,
    code: Option<String>,
    runs: Vec<(Kind, String)>,
}
#[derive(Clone, Copy)]
enum Kind {
    Plain,
    Bold,
    Italic,
    Code,
    Link(usize),
}
impl Document {
    pub fn parse(text: &str) -> Self {
        let mut doc = Self::default();
        let mut part = Part::default();
        let mut style = vec![Kind::Plain];
        let mut list = vec![];
        let mut link = String::new();
        let limit = text.floor_char_boundary(64 * 1024);
        doc.clipped = text.len() > limit;
        let flush = |part: &mut Part, doc: &mut Self| {
            if !part.runs.is_empty() || part.table.is_some() || part.diagram.is_some() {
                doc.parts.push(std::mem::take(part));
            }
        };
        for event in Parser::new_ext(
            &text[..limit],
            Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES,
        ) {
            if doc.parts.len() > 160 || part.runs.len() > 2000 {
                doc.clipped = true;
                break;
            }
            match event {
                Event::Start(Tag::Heading { .. }) => part.heading = true,
                Event::Start(Tag::Strong) => style.push(Kind::Bold),
                Event::Start(Tag::Emphasis) => style.push(Kind::Italic),
                Event::Start(Tag::Link { dest_url, .. }) => {
                    link = dest_url.into_string();
                    if let Some(url) = crate::browser::reply_url(&link) {
                        style.push(Kind::Link(doc.links.len()));
                        doc.links.push(url);
                    } else {
                        style.push(Kind::Plain);
                    }
                }
                Event::End(TagEnd::Link) => {
                    style.pop();
                    part.runs.push((Kind::Plain, format!(" ({link})")));
                }
                Event::End(TagEnd::Strong | TagEnd::Emphasis) => {
                    style.pop();
                }
                Event::Start(Tag::List(start)) => list.push(start),
                Event::End(TagEnd::List(_)) => {
                    list.pop();
                }
                Event::Start(Tag::Item) => {
                    flush(&mut part, &mut doc);
                    part.list_item = true;
                    let marker = if let Some(Some(n)) = list.last_mut() {
                        let s = format!("{n}.  ");
                        *n = n.saturating_add(1);
                        s
                    } else {
                        "•  ".into()
                    };
                    part.runs.push((Kind::Bold, marker));
                }
                Event::Start(Tag::CodeBlock(block)) => {
                    flush(&mut part, &mut doc);
                    part.code = Some(match block {
                        pulldown_cmark::CodeBlockKind::Fenced(lang) => lang.into_string(),
                        _ => String::new(),
                    });
                }
                Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => part
                    .runs
                    .push((*style.last().unwrap_or(&Kind::Plain), s.into_string())),
                Event::Code(s) => part.runs.push((Kind::Code, s.into_string())),
                Event::HardBreak | Event::SoftBreak => part.runs.push((Kind::Plain, "\n".into())),
                Event::Start(Tag::Table(_)) => {
                    flush(&mut part, &mut doc);
                    part.table = Some(table::Table::default());
                }
                Event::Start(Tag::TableHead | Tag::TableRow) => {
                    if let Some(table) = &mut part.table
                        && !table.begin_row()
                    {
                        doc.clipped = true;
                        break;
                    }
                }
                Event::End(TagEnd::TableCell) => {
                    if let Some(table) = &mut part.table
                        && !table.cell(&mut part.runs)
                    {
                        doc.clipped = true;
                        break;
                    }
                }
                Event::End(TagEnd::Table) => {
                    if let Some(table) = &mut part.table {
                        table.finish();
                    }
                    flush(&mut part, &mut doc);
                }
                Event::TaskListMarker(checked) => part
                    .runs
                    .push((Kind::Bold, if checked { "[x]  " } else { "[ ]  " }.into())),
                Event::End(TagEnd::CodeBlock) => {
                    if part.code.as_deref() == Some("mermaid") {
                        let source = part
                            .runs
                            .iter()
                            .map(|(_, text)| text.as_str())
                            .collect::<String>();
                        part.diagram = diagram::parse(&source);
                    }
                    flush(&mut part, &mut doc);
                }
                Event::End(TagEnd::Item | TagEnd::Paragraph | TagEnd::Heading(_)) => {
                    flush(&mut part, &mut doc)
                }
                _ => (),
            }
        }
        flush(&mut part, &mut doc);
        doc
    }
    pub fn show(&self, ui: &mut Ui<'_>) {
        self.render(ui, None, false);
    }

    /// Render the Markdown body with in-session find highlights. `active` is
    /// the zero-based occurrence in rendered order; headings, paragraphs,
    /// lists, quotes, inline code and fenced code blocks highlight matches.
    /// Tables and Mermaid diagrams keep their regular rendering.
    pub fn show_reply(
        &self,
        ui: &mut Ui<'_>,
        query: &str,
        active: Option<usize>,
    ) -> Option<url::Url> {
        self.render(
            ui,
            (!query.trim().is_empty()).then_some((query, active)),
            true,
        )
    }

    fn render(
        &self,
        ui: &mut Ui<'_>,
        find: Option<(&str, Option<usize>)>,
        interactive: bool,
    ) -> Option<url::Url> {
        let mut clicked = None;
        let t = ui.theme();
        let normal_bg = t.warning.alpha(0.30);
        let active_bg = t.accent.alpha(0.45);
        let mut occurrence = 0usize;
        let mut merged_until = 0usize;
        for (index, part) in self.parts.iter().enumerate() {
            if index < merged_until {
                continue;
            }
            if let Some(table) = &part.table {
                if let Some((query, _)) = find {
                    occurrence += table.match_count(query);
                }
                ui.key(("md-table", index), |ui| table.show(ui));
            } else if let Some(diagram) = &part.diagram {
                let source = part
                    .runs
                    .iter()
                    .map(|(_, text)| text.as_str())
                    .collect::<String>();
                ui.column()
                    .w_fill()
                    .bg(t.muted)
                    .border(1, t.border)
                    .rounded(10)
                    .gap(0)
                    .children(|ui| {
                        ui.row()
                            .px(12)
                            .py(5)
                            .w_fill()
                            .items_center()
                            .gap(6)
                            .bg(t.muted)
                            .children(|ui| {
                                ui.icon(I::GitBranch).size(14).text_color(t.accent);
                                label(ui, "Mermaid 流程图");
                                ui.spacer();
                                if ui
                                    .button(if part.source_open.get() {
                                        "隐藏源码"
                                    } else {
                                        "查看源码"
                                    })
                                    .small()
                                    .ghost()
                                    .clicked()
                                {
                                    part.source_open.set(!part.source_open.get());
                                }
                                if icon(ui, "复制 Mermaid 源码", I::Copy) {
                                    ui.copy_text(&source);
                                }
                            });
                        ui.column()
                            .px(10)
                            .py(8)
                            .w_fill()
                            .children(|ui| diagram.show(ui));
                        if part.source_open.get() {
                            ui.column()
                                .px(12)
                                .pt(4)
                                .pb(8)
                                .gap(3)
                                .w_fill()
                                .children(|ui| {
                                    label(ui, "源码");
                                    ui.column()
                                        .px(10)
                                        .py(7)
                                        .w_fill()
                                        .bg(t.background)
                                        .rounded(6)
                                        .children(|ui| {
                                            if find.is_none() {
                                                highlighted(ui, source.trim_end());
                                            } else {
                                                highlighted_with(
                                                    ui,
                                                    source.trim_end(),
                                                    find,
                                                    &mut occurrence,
                                                    normal_bg,
                                                    active_bg,
                                                );
                                            }
                                        });
                                });
                        }
                    });
            } else if let Some(lang) = &part.code {
                let code = part
                    .runs
                    .iter()
                    .map(|(_, s)| s.as_str())
                    .collect::<String>();
                ui.column()
                    .w_fill()
                    .bg(t.muted)
                    .border(1, t.border)
                    .rounded(10)
                    .gap(0)
                    .children(|ui| {
                        ui.row()
                            .px(12)
                            .py(4)
                            .w_fill()
                            .items_center()
                            .gap(6)
                            .bg(t.muted)
                            .children(|ui| {
                                ui.icon(I::Code).size(14).text_color(t.secondary_foreground);
                                label(ui, if lang.is_empty() { "代码" } else { lang });
                                ui.spacer();
                                if icon(ui, "复制代码", I::Copy) {
                                    ui.copy_text(&code);
                                }
                            });
                        ui.column().px(13).py(10).w_fill().children(|ui| {
                            if find.is_none() {
                                highlighted(ui, code.trim_end());
                            } else {
                                highlighted_with(
                                    ui,
                                    code.trim_end(),
                                    find,
                                    &mut occurrence,
                                    normal_bg,
                                    active_bg,
                                );
                            }
                        });
                    });
            } else {
                // CPUI 的文本选择以单个控件为边界；把连续的段落、标题和列表项合并进
                // 一个富文本控件，才能跨段拖选、全选和复制整段回复。代码块、表格和
                // 流程图仍各自成卡片，作为合并边界。
                let mut end = index + 1;
                while end < self.parts.len()
                    && self.parts[end].table.is_none()
                    && self.parts[end].diagram.is_none()
                    && self.parts[end].code.is_none()
                {
                    end += 1;
                }
                merged_until = end;
                let parts = &self.parts[index..end];
                let key = ui
                    .rich_text::<usize>(|r| {
                        for (pos, part) in parts.iter().enumerate() {
                            if pos > 0 {
                                let sep = if parts[pos - 1].list_item && part.list_item {
                                    "\n"
                                } else {
                                    "\n\n"
                                };
                                r.text(sep);
                            }
                            for (kind, text) in &part.runs {
                                let kind = if !interactive && matches!(kind, Kind::Link(_)) {
                                    &Kind::Plain
                                } else {
                                    kind
                                };
                                let Some((query, active)) = find else {
                                    push_run(r, *kind, part.heading, text, None, false, t);
                                    continue;
                                };
                                let ranges = crate::thread::find::find_ranges(text, query);
                                if ranges.is_empty() {
                                    push_run(r, *kind, part.heading, text, None, false, t);
                                    continue;
                                }
                                let mut cursor = 0usize;
                                for (start, end) in ranges {
                                    if start > cursor {
                                        push_run(
                                            r,
                                            *kind,
                                            part.heading,
                                            &text[cursor..start],
                                            None,
                                            false,
                                            t,
                                        );
                                    }
                                    let is_active = active == Some(occurrence);
                                    push_run(
                                        r,
                                        *kind,
                                        part.heading,
                                        &text[start..end],
                                        Some(if is_active { active_bg } else { normal_bg }),
                                        is_active,
                                        t,
                                    );
                                    occurrence += 1;
                                    cursor = end;
                                }
                                if cursor < text.len() {
                                    push_run(
                                        r,
                                        *kind,
                                        part.heading,
                                        &text[cursor..],
                                        None,
                                        false,
                                        t,
                                    );
                                }
                            }
                        }
                    })
                    .selectable()
                    .text_size(14)
                    .line_height(23)
                    .w_fill()
                    .clicked_key();
                clicked = clicked.or(key);
            }
        }
        if self.clipped {
            ui.text("长回复已折叠，复制可获取完整内容。")
                .text_sm()
                .muted();
        }
        clicked.and_then(|index| self.links.get(index).cloned())
    }
}

fn push_run(
    r: &mut cpui::RichTextUi<'_, '_, usize>,
    kind: Kind,
    heading: bool,
    text: &str,
    background: Option<Color>,
    active: bool,
    t: cpui::Theme,
) {
    let run = match kind {
        Kind::Code => r.code(text).text_color(t.secondary_foreground),
        Kind::Bold => r.bold(text),
        Kind::Italic => r.italic(text),
        Kind::Link(index) => r.link(text, index).underline(),
        Kind::Plain if heading => r.bold(text),
        Kind::Plain => r.text(text),
    };
    let run = if let Some(background) = background {
        let run = run.bg(background);
        if active { run.underline() } else { run }
    } else {
        run
    };
    let _ = run;
}

pub fn highlighted(ui: &mut Ui<'_>, code: &str) {
    let mut occurrence = 0usize;
    let t = ui.theme();
    highlighted_with(
        ui,
        code,
        None,
        &mut occurrence,
        t.warning.alpha(0.30),
        t.accent.alpha(0.45),
    );
}

fn highlighted_with(
    ui: &mut Ui<'_>,
    code: &str,
    find: Option<(&str, Option<usize>)>,
    occurrence: &mut usize,
    normal_bg: Color,
    active_bg: Color,
) {
    let t = ui.theme();
    if code.len() > 8192 {
        ui.text(code).mono().selectable().w_fill();
        return;
    }
    ui.rich_text::<()>(|r| {
        let mut iter = code.char_indices().peekable();
        while let Some((at, c)) = iter.next() {
            let mut color = t.foreground;
            let mut end = at + c.len_utf8();
            let mut take = |cond: &dyn Fn(char) -> bool| {
                while iter.peek().is_some_and(|(_, c)| cond(*c)) {
                    let (i, ch) = iter.next().unwrap();
                    end = i + ch.len_utf8();
                }
            };
            if c == '#' || code[at..].starts_with("//") {
                take(&|ch| ch != '\n');
                color = t.muted_foreground;
            } else if matches!(c, '"' | '\'' | '\u{60}') {
                for (i, ch) in iter.by_ref() {
                    end = i + ch.len_utf8();
                    if ch == c || ch == '\n' {
                        break;
                    }
                }
                color = t.success;
            } else if c.is_alphanumeric() || c == '_' {
                take(&|ch| ch.is_alphanumeric() || ch == '_');
                if c.is_ascii_digit() {
                    color = t.warning;
                } else if matches!(
                    &code[at..end],
                    "fn" | "const"
                        | "let"
                        | "mut"
                        | "impl"
                        | "class"
                        | "from"
                        | "import"
                        | "match"
                        | "async"
                        | "def"
                        | "pub"
                        | "use"
                        | "while"
                        | "if"
                        | "else"
                        | "return"
                        | "for"
                        | "in"
                        | "enum"
                        | "struct"
                        | "true"
                        | "false"
                        | "function"
                        | "await"
                        | "var"
                        | "export"
                ) {
                    color = t.accent;
                }
            } else if c.is_whitespace() {
                take(&char::is_whitespace);
            }
            let token = &code[at..end];
            let Some((query, active)) = find else {
                r.text(token).mono().text_color(color);
                continue;
            };
            let ranges = crate::thread::find::find_ranges(token, query);
            if ranges.is_empty() {
                r.text(token).mono().text_color(color);
                continue;
            }
            let mut cursor = 0usize;
            for (start, stop) in ranges {
                if start > cursor {
                    r.text(&token[cursor..start]).mono().text_color(color);
                }
                let is_active = active == Some(*occurrence);
                if is_active {
                    r.text(&token[start..stop])
                        .mono()
                        .text_color(color)
                        .bg(active_bg)
                        .underline();
                } else {
                    r.text(&token[start..stop])
                        .mono()
                        .text_color(color)
                        .bg(normal_bg);
                }
                *occurrence += 1;
                cursor = stop;
            }
            if cursor < token.len() {
                r.text(&token[cursor..]).mono().text_color(color);
            }
        }
    })
    .w_fill()
    .line_height(21)
    .selectable();
}

fn unified_diff_text(before: &str, after: &str) -> String {
    similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(180))
        .diff_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .to_string()
}

pub fn review(request: &Approval) -> String {
    if matches!(request.kind.as_str(), "turn_restore" | "turn_checkpoint") {
        return crate::changes::review(&request.details, request.kind == "turn_checkpoint");
    }
    let Ok(data) = serde_json::from_str::<Value>(&request.details) else {
        return request.details.clone();
    };
    if request.kind == "mcp" {
        let field = |name: &str| data[name].as_str().unwrap_or_default();
        let headers = data["mirrored_headers"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .unwrap_or_default();
        let warning = if headers.is_empty() {
            String::new()
        } else {
            format!("\n部分参数也会写入 HTTP 请求头  {headers}")
        };
        return format!(
            "{}  /  {}\n发送至  {}    ·    MCP {}{warning}\n\n参数\n{}\n\n工具说明（来自服务方）\n{}",
            field("server"),
            field("tool"),
            field("destination"),
            field("protocol"),
            serde_json::to_string_pretty(&data["arguments"]).unwrap_or_default(),
            field("description")
        );
    }
    if request.kind == "workflow" {
        let field = |name: &str| data[name].as_str().unwrap_or_default();
        return format!(
            "{}  ·  {}\n{}\n\n{}",
            field("workflow"),
            field("node"),
            field("message"),
            field("output")
        );
    }
    if request.kind == "artifact" {
        let field = |name: &str| data[name].as_str().unwrap_or_default();
        let action = match field("action") {
            "create" => "新建产物",
            "update" => "更新产物",
            other => other,
        };
        let mut out = format!(
            "{action} · {}\n格式 {} · {} 字节 · sha256 {}",
            field("title"),
            field("format"),
            data["bytes"].as_u64().unwrap_or(0),
            field("sha256").chars().take(12).collect::<String>()
        );
        if !field("id").is_empty() {
            out.push_str(&format!(
                "\n版本基准 {} · ID {}",
                data["expected"].as_u64().unwrap_or(0),
                field("id")
            ));
        }
        if data.get("preview").and_then(Value::as_str).is_some() {
            out.push_str(&format!("\n\n内容预览\n{}", field("preview")));
        }
        if data.get("before").is_some() || data.get("after").is_some() {
            out.push_str("\n\n");
            out.push_str(&unified_diff_text(
                data["before"].as_str().unwrap_or_default(),
                data["after"].as_str().unwrap_or_default(),
            ));
        }
        return out;
    }
    if request.kind == "memory" {
        let field = |name: &str| data[name].as_str().unwrap_or_default();
        let scope = match field("scope") {
            "session" => "会话记忆",
            "project" => "项目记忆",
            other => other,
        };
        return format!(
            "保存记忆提案 · {}\n范围 {} · {} 字节\n\n{}",
            field("title"),
            scope,
            data["bytes"].as_u64().unwrap_or(0),
            field("text_preview")
        );
    }
    let mut out = String::new();
    if let Some(fields) = data.as_object() {
        for (key, value) in fields {
            if !matches!(key.as_str(), "before" | "after" | "diff") {
                out.push_str(&format!(
                    "{key}  {}\n",
                    value
                        .as_str()
                        .map(String::from)
                        .unwrap_or_else(|| value.to_string())
                ));
            }
        }
    }
    if let Some(diff) = data["diff"].as_str() {
        out.push_str(diff);
    }
    if data.get("before").is_some() || data.get("after").is_some() {
        out.push_str(&unified_diff_text(
            data["before"].as_str().unwrap_or_default(),
            data["after"].as_str().unwrap_or_default(),
        ));
    }
    if out.is_empty() {
        request.details.clone()
    } else {
        out
    }
}

#[cfg(test)]
mod diagram_tests {
    use super::*;
    use cpui_test::{Harness, Role, Setup};

    struct DocumentApp(Document);

    impl cpui::App for DocumentApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui);
        }
    }

    #[test]
    fn supported_mermaid_renders_preview_and_keeps_copyable_source() {
        let document =
            Document::parse("```mermaid\nflowchart LR\nA[Start] --> B{Ready?}\nB --> C[Done]\n```");
        assert_eq!(document.parts.len(), 1);
        assert!(document.parts[0].diagram.is_some());
        assert_eq!(document.parts[0].code.as_deref(), Some("mermaid"));
        let mut window = Harness::with(Setup::new().size(900, 620), DocumentApp(document));
        window.frame();
        assert!(window.find(Role::Button, "复制 Mermaid 源码").is_some());
        assert!(window.find(Role::Button, "查看源码").is_some());
        assert!(window.find(Role::Label, "源码").is_none());
        assert!(window.find(Role::Label, "Mermaid 流程图").is_some());
        window.click(Role::Button, "查看源码");
        window.frame();
        assert!(window.find(Role::Label, "源码").is_some());
        window.click(Role::Button, "隐藏源码");
        window.frame();
        assert!(window.find(Role::Label, "源码").is_none());
    }

    #[test]
    fn unsupported_mermaid_remains_a_regular_code_block() {
        let document = Document::parse("```mermaid\nsequenceDiagram\nA->>B: hello\n```");
        assert_eq!(document.parts.len(), 1);
        assert!(document.parts[0].diagram.is_none());
        assert_eq!(document.parts[0].code.as_deref(), Some("mermaid"));
    }
}

pub fn diff_line(ui: &mut Ui<'_>, line: &str) {
    let t = ui.theme();
    let color: Color = if line.starts_with('+') {
        t.success
    } else if line.starts_with('-') {
        t.danger
    } else if line.starts_with("@@") || line.starts_with("diff --") {
        t.accent
    } else {
        t.foreground
    };
    let bg = t
        .surface
        .mix(color, if color == t.foreground { 0. } else { 0.075 });
    ui.row().w_fill().bg(bg).px(8).py(2).children(|ui| {
        ui.text(line)
            .mono()
            .text_size(13)
            .text_color(color)
            .selectable()
            .w_fill();
    });
}

#[cfg(test)]
mod review_tests {
    use super::*;
    use aster_protocol::Approval;

    fn approval(kind: &str, details: Value) -> Approval {
        Approval {
            id: "a1".into(),
            session: "s1".into(),
            kind: kind.into(),
            details: details.to_string(),
            state: "pending".into(),
            decision: None,
        }
    }

    #[test]
    fn gateway_artifact_and_memory_reviews_are_readable_and_bounded() {
        let create = review(&approval(
            "artifact",
            serde_json::json!({
                "action": "create", "title": "发布说明", "format": "markdown",
                "bytes": 128, "sha256": "abcdef0123456789", "preview": "# 标题"
            }),
        ));
        assert!(create.contains("新建产物 · 发布说明"));
        assert!(create.contains("内容预览\n# 标题"));
        assert!(!create.contains("abcdef0123456789abcdef"));

        let update = review(&approval(
            "artifact",
            serde_json::json!({
                "action": "update", "title": "发布说明", "format": "markdown",
                "bytes": 140, "id": "doc-1", "expected": 2,
                "before": "old line\n", "after": "new line\n"
            }),
        ));
        assert!(update.contains("更新产物"));
        assert!(update.contains("old line") && update.contains("new line"));

        let memory = review(&approval(
            "memory",
            serde_json::json!({
                "action": "save", "scope": "project", "title": "构建规范",
                "bytes": 64, "text_preview": "提交前运行测试"
            }),
        ));
        assert!(memory.contains("范围 项目记忆"));
        assert!(memory.contains("提交前运行测试"));
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;
    use cpui_test::{Harness, Setup};

    struct FindApp {
        document: Document,
    }

    impl cpui::App for FindApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.document.show_reply(ui, "alpha", Some(1));
        }
    }

    #[test]
    fn markdown_show_find_renders_highlighted_runs() {
        let document =
            Document::parse("# Alpha\n\n- first alpha\n- **alpha** and `alpha`\n\n```\nalpha\n```");
        let mut window = Harness::with(Setup::new().size(800, 500), FindApp { document });
        window.frame();
        assert!(window.find(cpui_test::Role::Button, "复制代码").is_some());
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use cpui::{Key, Shortcut};
    use cpui_test::{Harness, Role, Setup};

    struct ReplyApp(Document);

    impl cpui::App for ReplyApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show_reply(ui, "", None);
        }
    }

    #[test]
    fn merged_reply_supports_drag_ctrl_a_and_menu_select_all() {
        let document = Document::parse(
            "## 改动说明\n\n我是运行在 pi 编码代理框架里的 AI 助手。\n\n我可以帮你：\n\n- 读写和修改代码文件\n- 运行命令、调试问题\n\n最后总结一句。",
        );
        let mut window = Harness::with(Setup::new().size(1000, 700), ReplyApp(document));
        window.frame();

        let expected = "改动说明\n\n我是运行在 pi 编码代理框架里的 AI 助手。\n\n我可以帮你：\n\n•  读写和修改代码文件\n•  运行命令、调试问题\n\n最后总结一句。";
        let labels = window.all(Role::Label);
        assert_eq!(
            labels.len(),
            1,
            "continuous text blocks should merge into one selectable widget"
        );
        assert_eq!(labels[0].name(), Some(expected));

        let rect = labels[0].rect();
        // 跨标题、段落与列表项的整段拖选
        window.press_at((rect.x + 1.0, rect.y + 5.0));
        window.move_to((rect.right() - 10.0, rect.bottom() - 11.5));
        window.release_at((rect.right() - 10.0, rect.bottom() - 11.5));
        let out = window.shortcut(Shortcut::command('c'));
        assert_eq!(
            out.clipboard.as_deref(),
            Some(expected),
            "drag copy should span all blocks"
        );

        // 反向拖选
        window.press_at((rect.right() - 10.0, rect.bottom() - 11.5));
        window.move_to((rect.x + 1.0, rect.y + 5.0));
        window.release_at((rect.x + 1.0, rect.y + 5.0));
        let out = window.shortcut(Shortcut::command('c'));
        assert_eq!(
            out.clipboard.as_deref(),
            Some(expected),
            "bottom-up drag copy should match"
        );

        // 先选中一部分，再 Ctrl+A 全选当前回复
        window.press_at((rect.x + 2.0, rect.y + 11.5));
        window.move_to((rect.x + 30.0, rect.y + 11.5));
        window.release_at((rect.x + 30.0, rect.y + 11.5));
        window.key(Key::SelectAll);
        let out = window.shortcut(Shortcut::command('c'));
        assert_eq!(
            out.clipboard.as_deref(),
            Some(expected),
            "Ctrl+A after partial selection should select whole reply"
        );

        // 右键菜单 Select All
        window.secondary_click_at((rect.x + 10.0, rect.y + 11.5));
        window.click(Role::MenuItem, "Select All");
        let out = window.shortcut(Shortcut::command('c'));
        assert_eq!(
            out.clipboard.as_deref(),
            Some(expected),
            "context menu Select All should cover whole reply"
        );
    }

    #[test]
    fn code_blocks_stay_separate_and_keep_copy_action() {
        let document = Document::parse("前文段落\n\n```rust\nfn main() {}\n```\n\n后文段落");
        let mut window = Harness::with(Setup::new().size(1000, 700), ReplyApp(document));
        window.frame();

        assert!(window.find(Role::Button, "复制代码").is_some());
        let labels = window.all(Role::Label);
        let names: Vec<_> = labels.iter().filter_map(|l| l.name()).collect();
        assert!(names.contains(&"前文段落"));
        assert!(names.contains(&"后文段落"));
        assert!(names.iter().any(|n| n.contains("fn main()")));
    }
}
