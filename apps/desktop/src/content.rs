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
    pub clipped: bool,
}
#[derive(Default)]
struct Part {
    heading: bool,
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
    Link,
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
                    style.push(Kind::Link);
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
        let t = ui.theme();
        for (index, part) in self.parts.iter().enumerate() {
            if let Some(table) = &part.table {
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
                                        .children(|ui| highlighted(ui, source.trim_end()));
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
                        ui.column()
                            .px(13)
                            .py(10)
                            .w_fill()
                            .children(|ui| highlighted(ui, code.trim_end()));
                    });
            } else {
                ui.rich_text::<()>(|r| {
                    for (kind, text) in &part.runs {
                        match kind {
                            Kind::Code => {
                                r.code(text).text_color(t.secondary_foreground);
                            }
                            Kind::Bold => {
                                r.bold(text);
                            }
                            Kind::Italic => {
                                r.italic(text);
                            }
                            Kind::Link => {
                                r.text(text).text_color(t.accent).underline();
                            }
                            _ if part.heading => {
                                r.bold(text);
                            }
                            _ => {
                                r.text(text);
                            }
                        }
                    }
                })
                .selectable()
                .text_size(if part.heading { 17 } else { 14 })
                .line_height(if part.heading { 26 } else { 23 })
                .w_fill();
            }
        }
        if self.clipped {
            ui.text("长回复已折叠，复制可获取完整内容。")
                .text_sm()
                .muted();
        }
    }
}

pub fn highlighted(ui: &mut Ui<'_>, code: &str) {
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
            r.text(&code[at..end]).mono().text_color(color);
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
    if request.kind == "turn_restore" {
        return crate::changes::review(&request.details);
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
