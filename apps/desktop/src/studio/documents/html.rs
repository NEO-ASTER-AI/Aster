use crate::content::Document;
use cpui::Ui;

pub(crate) struct HtmlPreview {
    blocks: Vec<HtmlBlock>,
    clipped: bool,
}

struct HtmlBlock {
    anchor: String,
    label: String,
    doc: Document,
}

impl HtmlPreview {
    pub(super) fn parse(source: &str) -> Self {
        let limit = source.floor_char_boundary(64 * 1024);
        let mut clipped = source.len() > limit;
        let markdown = to_markdown(&source[..limit]);
        let rendered: Vec<_> = markdown
            .split("\n\n")
            .filter(|block| !block.trim().is_empty())
            .collect();
        clipped |= rendered.len() > 512;
        let blocks = rendered
            .into_iter()
            .take(512)
            .enumerate()
            .map(|(i, block)| HtmlBlock {
                anchor: format!("html:block:{}", i + 1),
                label: format!("区块 {}", i + 1),
                doc: Document::parse(block),
            })
            .collect();
        Self { blocks, clipped }
    }

    pub(super) fn show(&self, ui: &mut Ui<'_>, anchor: &mut String) {
        if self.blocks.is_empty() {
            ui.text("没有可预览的静态文本内容。").muted().w_fill();
        }
        for block in &self.blocks {
            let selected = anchor == &block.anchor;
            let theme = ui.theme();
            let border = if selected { theme.accent } else { theme.border };
            ui.column()
                .w_fill()
                .gap(6)
                .p(8)
                .rounded(8)
                .bg(theme.surface)
                .border(if selected { 2 } else { 1 }, border)
                .children(|ui| {
                    ui.row().w_fill().items_center().children(|ui| {
                        ui.text(&block.label).text_sm().muted().w_fill();
                        if ui
                            .button(if selected {
                                "已选批注位置"
                            } else {
                                "批注此处"
                            })
                            .small()
                            .outline()
                            .clicked()
                        {
                            *anchor = block.anchor.clone();
                        }
                    });
                    block.doc.show(ui);
                });
        }
        if self.clipped {
            ui.text("安全预览只显示前 64 KiB；源码导出保留完整正文。")
                .text_sm()
                .muted();
        }
    }
}

/// Convert a small, non-executing subset of HTML into Markdown for the existing native renderer.
/// Tag attributes are never copied. Script, style, embedded documents, and vector content are
/// discarded with their contents; links are unwrapped and images are omitted.
fn to_markdown(source: &str) -> String {
    let mut out = String::with_capacity(source.len().min(64 * 1024));
    let mut rest = source;
    let mut ignored: Option<String> = None;
    let mut table_rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut in_row = false;
    let mut in_cell = false;
    let mut in_table = false;
    let mut lists: Vec<Option<u32>> = Vec::new();
    while !rest.is_empty() && out.len() < 64 * 1024 {
        if ignored.is_some() {
            if let Some(at) = rest.find('<') {
                rest = &rest[at..];
            } else {
                break;
            }
        }
        if let Some(comment) = rest.strip_prefix("<!--") {
            if let Some(end) = comment.find("-->") {
                rest = &comment[end + 3..];
                continue;
            }
            break;
        }
        if let Some(after_lt) = rest.strip_prefix('<')
            && let Some(end) = tag_end(after_lt)
        {
            let raw = after_lt[..end].trim();
            rest = &after_lt[end + 1..];
            let closing = raw.starts_with('/');
            let body = raw.trim_start_matches('/').trim_start();
            let name_end = body
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .unwrap_or(body.len());
            let name = body[..name_end].to_ascii_lowercase();
            if name.is_empty() {
                continue;
            }
            if let Some(hidden) = &ignored {
                if closing && name == *hidden {
                    ignored = None;
                }
                continue;
            }
            if !closing
                && matches!(
                    name.as_str(),
                    "script"
                        | "style"
                        | "iframe"
                        | "object"
                        | "embed"
                        | "svg"
                        | "math"
                        | "template"
                        | "noscript"
                )
            {
                ignored = Some(name);
                continue;
            }
            if name == "table" {
                if closing {
                    flush_row(
                        &mut table_rows,
                        &mut row,
                        &mut cell,
                        &mut in_row,
                        &mut in_cell,
                    );
                    out.push_str("\n\n");
                    for (i, cells) in table_rows.drain(..).enumerate() {
                        let columns = cells.len().max(1);
                        out.push('|');
                        for value in cells {
                            out.push(' ');
                            out.push_str(value.trim());
                            out.push_str(" |");
                        }
                        out.push('\n');
                        if i == 0 {
                            out.push('|');
                            for _ in 0..columns {
                                out.push_str(" --- |");
                            }
                            out.push('\n');
                        }
                    }
                    in_table = false;
                    out.push('\n');
                } else {
                    in_table = true;
                }
                continue;
            }
            if in_table {
                match name.as_str() {
                    "tr" if !closing => {
                        flush_row(
                            &mut table_rows,
                            &mut row,
                            &mut cell,
                            &mut in_row,
                            &mut in_cell,
                        );
                        in_row = true;
                    }
                    "tr" => flush_row(
                        &mut table_rows,
                        &mut row,
                        &mut cell,
                        &mut in_row,
                        &mut in_cell,
                    ),
                    "td" | "th" if !closing => {
                        in_cell = true;
                        cell.clear();
                    }
                    "td" | "th" => {
                        if in_cell {
                            row.push(std::mem::take(&mut cell));
                        }
                        in_cell = false;
                    }
                    _ => (),
                }
                continue;
            }
            if matches!(name.as_str(), "ul" | "ol") {
                if closing {
                    lists.pop();
                } else if name == "ol" {
                    lists.push(Some(1));
                } else {
                    lists.push(None);
                }
                out.push('\n');
                continue;
            }
            if name == "li" {
                if closing {
                    out.push('\n');
                } else if let Some(Some(n)) = lists.last_mut() {
                    out.push_str(&format!("\n{n}. "));
                    *n = n.saturating_add(1);
                } else {
                    out.push_str("\n- ");
                }
                continue;
            }
            let marker = match (name.as_str(), closing) {
                ("h1", false) => "\n\n# ",
                ("h1", true) => "\n\n",
                ("h2", false) => "\n\n## ",
                ("h2", true) => "\n\n",
                ("h3", false) => "\n\n### ",
                ("h3", true) => "\n\n",
                ("h4", false) => "\n\n#### ",
                ("h4", true) => "\n\n",
                ("h5", false) => "\n\n##### ",
                ("h5", true) => "\n\n",
                ("h6", false) => "\n\n###### ",
                ("h6", true) => "\n\n",
                ("p" | "div" | "section" | "article", _) => "\n\n",
                ("br", false) => "\n",
                ("hr", false) => "\n\n---\n\n",
                ("strong" | "b", false) => "**",
                ("strong" | "b", true) => "**",
                ("em" | "i", false) => "*",
                ("em" | "i", true) => "*",
                ("code", false) => "`",
                ("code", true) => "`",
                ("pre", false) => "\n\n```\n",
                ("pre", true) => "\n```\n\n",
                ("blockquote", false) => "\n\n> ",
                ("blockquote", true) => "\n\n",
                _ => "",
            };
            if in_cell {
                cell.push_str(marker);
            } else {
                out.push_str(marker);
            }
            continue;
        }
        let (take, next) = match rest.char_indices().find(|(_, c)| *c == '<' || *c == '&') {
            Some((at, _)) if at > 0 => (at, &rest[at..]),
            Some((0, '&')) => {
                let entity_len = rest[1..].find(';').filter(|n| *n <= 12).map(|n| n + 2);
                if let Some(n) = entity_len {
                    (n, &rest[n..])
                } else {
                    (1, &rest[1..])
                }
            }
            Some((0, '<')) => {
                out.push_str("&lt;");
                rest = &rest[1..];
                continue;
            }
            _ => (rest.len(), ""),
        };
        let raw = &rest[..take];
        let decoded = decode_entities(raw);
        let safe = escape_markdown(&decoded);
        if in_cell {
            cell.push_str(&safe);
        } else {
            out.push_str(&safe);
        }
        rest = next;
    }
    let len = out.floor_char_boundary(64 * 1024);
    out.truncate(len);
    out
}

fn flush_row(
    rows: &mut Vec<Vec<String>>,
    row: &mut Vec<String>,
    cell: &mut String,
    in_row: &mut bool,
    in_cell: &mut bool,
) {
    if *in_cell {
        row.push(std::mem::take(cell));
    }
    *in_cell = false;
    if *in_row && !row.is_empty() {
        rows.push(std::mem::take(row));
    }
    *in_row = false;
}

fn tag_end(input: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in input.char_indices() {
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if quote.is_none() && c == '>' {
            return Some(i);
        }
    }
    None
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let Some(end) = tail.find(';').filter(|n| *n <= 12) else {
            out.push('&');
            rest = tail;
            continue;
        };
        let entity = &tail[..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
        } else {
            out.push('&');
            out.push_str(entity);
            out.push(';');
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`'
                | '*'
                | '_'
                | '{'
                | '}'
                | '['
                | ']'
                | '('
                | ')'
                | '#'
                | '+'
                | '-'
                | '.'
                | '!'
                | '|'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_static_html_without_preserving_active_resources() {
        let markdown = to_markdown(
            "<h1>Review</h1><p><strong>bold</strong> <em>note</em> &amp; text</p><script>fetch('https://evil')</script><img src='https://evil/x' onerror='run()'><pre><code>let x = 1;</code></pre><ul><li>One</li><li>Two</li></ul><ol><li>First</li><li>Second</li></ol><a href='javascript:run()'>local label</a>",
        );
        assert!(markdown.contains("# Review"));
        assert!(markdown.contains("**bold**"));
        assert!(markdown.contains("*note*"));
        assert!(markdown.contains("& text"));
        assert!(markdown.contains("let x = 1;"));
        assert!(markdown.contains("- One"));
        assert!(markdown.contains("1. First"));
        assert!(markdown.contains("2. Second"));
        assert!(markdown.contains("local label"));
        assert!(!markdown.contains("fetch"), "{markdown:?}");
        assert!(!markdown.contains("https://evil"));
        assert!(!markdown.contains("javascript:"));
        assert!(!markdown.contains("onerror"));
    }

    #[test]
    fn keeps_table_rows_and_decodes_numeric_entities() {
        let markdown = to_markdown(
            "<table><tr><th>Name</th><th>Value</th></tr><tr><td>A</td><td>&#x32;</td></tr></table>",
        );
        assert!(markdown.contains("| Name | Value |"), "{markdown:?}");
        assert!(markdown.contains("---"));
        assert!(markdown.contains("| A | 2 |"));
    }

    #[test]
    fn preview_assigns_stable_block_anchors_and_caps_source() {
        let preview = HtmlPreview::parse("<h1>Title</h1><p>First</p><p>Second</p>");
        assert_eq!(preview.blocks.len(), 3);
        assert_eq!(preview.blocks[0].anchor, "html:block:1");
        assert_eq!(preview.blocks[2].anchor, "html:block:3");
        let clipped = HtmlPreview::parse(&format!("<p>{}</p>", "x".repeat(70_000)));
        assert!(clipped.clipped);
    }
}
