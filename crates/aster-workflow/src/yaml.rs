//! Dependency-free YAML subset parser and serializer for workflow definitions.
//!
//! The implementation is intentionally self-contained: it parses the YAML
//! subset needed for workflow configuration into a small [`Value`] tree and
//! serializes the same tree back to YAML. Round-trips are semantically
//! lossless for [`Workflow`] values; comments are ignored on import and are
//! not preserved on export.

use aster_protocol::{Format, Node, ParallelBranch, Step, Workflow};
use std::collections::HashSet;

/// Minimal dynamic value tree used by the YAML parser/serializer.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

#[derive(Clone, Debug)]
struct LineInfo {
    pos: usize,
    indent: usize,
    text: String,
    number: usize,
}

struct RawLine {
    number: usize,
    raw: String,
}

struct Parser {
    lines: Vec<RawLine>,
    pos: usize,
    depth: usize,
}

fn leading_indent(raw: &str, line: usize) -> Result<(usize, &str), String> {
    let mut indent = 0;
    for ch in raw.chars() {
        match ch {
            ' ' => indent += 1,
            '\t' => return Err(format!("line {line}: tab indentation is not allowed")),
            _ => break,
        }
    }
    Ok((indent, &raw[indent..]))
}

fn is_sequence_start(text: &str) -> bool {
    text == "-" || text.starts_with("- ") || text.starts_with("-\t")
}

fn strip_comment(text: &str) -> &str {
    let mut prev_whitespace = true;
    for (index, ch) in text.char_indices() {
        if ch == '#' && prev_whitespace {
            return &text[..index];
        }
        prev_whitespace = ch.is_whitespace();
    }
    text
}

/// Finds the `:` separating a block mapping key from its value. Colons inside
/// quotes or flow collections and colons not followed by whitespace (such as
/// `http://...`) are not separators.
fn find_mapping_colon(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    while let Some((index, ch)) = chars.next() {
        if let Some(q) = quote {
            if q == '"' && ch == '\\' {
                chars.next();
            } else if q == '\'' && ch == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                } else {
                    quote = None;
                }
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' | '{' => depth += 1,
            ']' | '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => {
                let next = chars.peek().map(|(_, c)| *c);
                if next.is_none() || next.is_some_and(char::is_whitespace) {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn flow_is_complete(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    let mut depth = 0i64;
    let mut quote: Option<char> = None;
    let mut prev_whitespace = true;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if q == '"' && ch == '\\' {
                chars.next();
            } else if q == '\'' && ch == '\'' {
                if matches!(chars.peek(), Some('\'')) {
                    chars.next();
                } else {
                    quote = None;
                }
            } else if ch == q {
                quote = None;
            }
            prev_whitespace = ch.is_whitespace();
            continue;
        }
        if ch == '#' && prev_whitespace {
            for next in chars.by_ref() {
                if next == '\n' {
                    break;
                }
            }
            prev_whitespace = true;
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            _ => {}
        }
        prev_whitespace = ch.is_whitespace();
    }
    depth <= 0 && quote.is_none()
}

impl Parser {
    fn new(text: &str) -> Self {
        let lines = text
            .lines()
            .enumerate()
            .map(|(index, raw)| RawLine {
                number: index + 1,
                raw: raw.to_string(),
            })
            .collect();
        Self {
            lines,
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self, mut pos: usize) -> Result<Option<LineInfo>, String> {
        while pos < self.lines.len() {
            let line = &self.lines[pos];
            let (indent, rest) = leading_indent(&line.raw, line.number)?;
            let text = rest.trim_end().to_string();
            if text.is_empty() || text.starts_with('#') {
                pos += 1;
                continue;
            }
            return Ok(Some(LineInfo {
                pos,
                indent,
                text,
                number: line.number,
            }));
        }
        Ok(None)
    }

    fn parse_block(&mut self, indent: usize) -> Result<Value, String> {
        if self.depth >= 64 {
            return Err("YAML 嵌套深度超过 64 层上限".to_owned());
        }
        self.depth += 1;
        let out = self.parse_block_inner(indent);
        self.depth -= 1;
        out
    }

    fn parse_block_inner(&mut self, indent: usize) -> Result<Value, String> {
        let Some(first) = self.peek(self.pos)? else {
            return Ok(Value::Null);
        };
        if first.indent < indent {
            return Ok(Value::Null);
        }
        if first.indent > indent {
            return Err(format!("line {}: unexpected indentation", first.number));
        }
        if is_sequence_start(&first.text) {
            self.parse_sequence(indent)
        } else if first.text.starts_with('[') || first.text.starts_with('{') {
            self.pos = first.pos + 1;
            self.parse_flow_value(&first.text, first.number)
        } else if find_mapping_colon(&first.text).is_some() {
            self.parse_mapping(indent, None)
        } else if first.text.starts_with('|') || first.text.starts_with('>') {
            self.pos = first.pos + 1;
            self.parse_block_scalar(indent, &first.text, first.number)
        } else {
            self.pos = first.pos + 1;
            parse_scalar(&first.text, first.number)
        }
    }

    fn parse_child_value(&mut self, parent_indent: usize) -> Result<Value, String> {
        let Some(next) = self.peek(self.pos)? else {
            return Ok(Value::Null);
        };
        if next.indent > parent_indent {
            self.parse_block(next.indent)
        } else if next.indent == parent_indent && is_sequence_start(&next.text) {
            self.parse_sequence(parent_indent)
        } else {
            Ok(Value::Null)
        }
    }

    fn parse_mapping(
        &mut self,
        indent: usize,
        first: Option<(String, usize)>,
    ) -> Result<Value, String> {
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        let mut inline_first = first;
        loop {
            let (text, number) = if let Some((text, number)) = inline_first.take() {
                (text, number)
            } else {
                let Some(info) = self.peek(self.pos)? else {
                    break;
                };
                if info.indent < indent {
                    break;
                }
                if info.indent > indent {
                    return Err(format!("line {}: unexpected indentation", info.number));
                }
                if is_sequence_start(&info.text) {
                    return Err(format!(
                        "line {}: unexpected sequence item in mapping",
                        info.number
                    ));
                }
                self.pos = info.pos + 1;
                (info.text, info.number)
            };
            let Some(colon) = find_mapping_colon(&text) else {
                return Err(format!("line {number}: expected ':' in mapping entry"));
            };
            let key = parse_key(text[..colon].trim(), number)?;
            if key.is_empty() {
                return Err(format!("line {number}: empty mapping key"));
            }
            if !seen.insert(key.clone()) {
                return Err(format!("line {number}: duplicate key `{key}`"));
            }
            let rest = text[colon + 1..].trim_start();
            let value = if rest.is_empty() || rest.starts_with('#') {
                self.parse_child_value(indent)?
            } else if rest.starts_with('|') || rest.starts_with('>') {
                self.parse_block_scalar(indent, rest, number)?
            } else if rest.starts_with('[') || rest.starts_with('{') {
                self.parse_flow_value(rest, number)?
            } else {
                parse_scalar(rest, number)?
            };
            entries.push((key, value));
        }
        Ok(Value::Object(entries))
    }

    fn parse_sequence(&mut self, indent: usize) -> Result<Value, String> {
        let mut items = Vec::new();
        while let Some(info) = self.peek(self.pos)? {
            if info.indent < indent {
                break;
            }
            if info.indent > indent {
                return Err(format!("line {}: unexpected indentation", info.number));
            }
            if !is_sequence_start(&info.text) {
                break;
            }
            self.pos = info.pos + 1;
            let after_dash = &info.text[1..];
            if after_dash.starts_with('\t') {
                return Err(format!(
                    "line {}: tab indentation is not allowed",
                    info.number
                ));
            }
            let spaces = after_dash.chars().take_while(|c| *c == ' ').count();
            let rest = after_dash.trim_start();
            let content_column = info.indent + 1 + spaces;
            let value = if rest.is_empty() || rest.starts_with('#') {
                self.parse_child_value(info.indent)?
            } else if rest.starts_with('|') || rest.starts_with('>') {
                self.parse_block_scalar(info.indent, rest, info.number)?
            } else if rest.starts_with('[') || rest.starts_with('{') {
                self.parse_flow_value(rest, info.number)?
            } else if find_mapping_colon(rest).is_some() {
                self.parse_mapping(content_column, Some((rest.to_string(), info.number)))?
            } else {
                parse_scalar(rest, info.number)?
            };
            items.push(value);
        }
        Ok(Value::Array(items))
    }

    fn parse_block_scalar(
        &mut self,
        parent_indent: usize,
        header: &str,
        line_number: usize,
    ) -> Result<Value, String> {
        let literal = header.starts_with('|');
        let rest = strip_comment(&header[1..]).trim();
        let mut chomp = None;
        let mut explicit_indent = None;
        let mut chars = rest.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '-' | '+' => {
                    if chomp.is_some() {
                        return Err(format!(
                            "line {line_number}: invalid block scalar header `{header}`"
                        ));
                    }
                    chomp = Some(ch);
                }
                '0'..='9' => {
                    if explicit_indent.is_some() {
                        return Err(format!(
                            "line {line_number}: invalid block scalar header `{header}`"
                        ));
                    }
                    let mut value = ch.to_digit(10).unwrap_or(0) as usize;
                    while let Some(next) = chars.peek().and_then(|c| c.to_digit(10)) {
                        chars.next();
                        value = value * 10 + next as usize;
                    }
                    if value == 0 {
                        return Err(format!(
                            "line {line_number}: invalid block scalar header `{header}`"
                        ));
                    }
                    explicit_indent = Some(value);
                }
                ' ' => {}
                _ => {
                    return Err(format!(
                        "line {line_number}: invalid block scalar header `{header}`"
                    ));
                }
            }
        }
        let content_indent = if let Some(extra) = explicit_indent {
            parent_indent + extra
        } else {
            let mut probe = self.pos;
            let mut found = None;
            while probe < self.lines.len() {
                let line = &self.lines[probe];
                if line.raw.trim().is_empty() {
                    probe += 1;
                    continue;
                }
                let (indent, _) = leading_indent(&line.raw, line.number)?;
                if indent > parent_indent {
                    found = Some(indent);
                }
                break;
            }
            found.unwrap_or(parent_indent + 1)
        };
        let mut content = Vec::new();
        while self.pos < self.lines.len() {
            let line = &self.lines[self.pos];
            if line.raw.trim().is_empty() {
                content.push(String::new());
                self.pos += 1;
                continue;
            }
            let (indent, _) = leading_indent(&line.raw, line.number)?;
            if indent < content_indent {
                break;
            }
            content.push(line.raw[content_indent..].to_string());
            self.pos += 1;
        }
        let mut end = content.len();
        while end > 0 && content[end - 1].is_empty() {
            end -= 1;
        }
        let trailing_empty = content.len() - end;
        let body_lines = &content[..end];
        let base = if literal {
            body_lines.join("\n")
        } else {
            fold_lines(body_lines)
        };
        let text = match chomp {
            Some('-') => base,
            Some('+') => {
                if body_lines.is_empty() {
                    "\n".repeat(trailing_empty)
                } else {
                    let mut out = base;
                    out.push('\n');
                    for _ in 0..trailing_empty {
                        out.push('\n');
                    }
                    out
                }
            }
            _ => {
                if body_lines.is_empty() {
                    String::new()
                } else {
                    format!("{base}\n")
                }
            }
        };
        Ok(Value::String(text))
    }

    fn parse_flow_value(&mut self, first: &str, line: usize) -> Result<Value, String> {
        let mut buffer = first.to_string();
        while !flow_is_complete(&buffer) {
            if self.pos >= self.lines.len() {
                return Err(format!("line {line}: unterminated flow collection"));
            }
            buffer.push('\n');
            buffer.push_str(&self.lines[self.pos].raw);
            self.pos += 1;
        }
        let mut flow = FlowParser {
            chars: buffer.chars().collect(),
            pos: 0,
            line,
            depth: 0,
        };
        let value = flow.value()?;
        flow.skip_space();
        if flow.peek().is_some() {
            return Err(format!(
                "line {}: unexpected content after flow value",
                flow.line
            ));
        }
        Ok(value)
    }
}

fn fold_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if line.is_empty() {
            out.push('\n');
            continue;
        }
        if index > 0 {
            let previous = &lines[index - 1];
            if !previous.is_empty() {
                if previous.starts_with(' ') || line.starts_with(' ') {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
        }
        out.push_str(line);
    }
    out
}

struct FlowParser {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    depth: usize,
}

impl FlowParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
        }
        Some(ch)
    }

    fn skip_space(&mut self) {
        loop {
            match self.peek() {
                Some(ch) if ch.is_whitespace() => {
                    self.bump();
                }
                Some('#') if self.comment_start() => {
                    while let Some(ch) = self.peek() {
                        if ch == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn comment_start(&self) -> bool {
        if self.pos == 0 {
            return true;
        }
        self.chars
            .get(self.pos - 1)
            .is_some_and(|c| c.is_whitespace())
    }

    fn value(&mut self) -> Result<Value, String> {
        if self.depth >= 64 {
            return Err("YAML 流式嵌套深度超过 64 层上限".to_owned());
        }
        self.depth += 1;
        let out = self.value_inner();
        self.depth -= 1;
        out
    }

    fn value_inner(&mut self) -> Result<Value, String> {
        self.skip_space();
        match self.peek() {
            Some('[') => self.array(),
            Some('{') => self.object(),
            Some('"') => Ok(Value::String(self.double_quoted()?)),
            Some('\'') => Ok(Value::String(self.single_quoted()?)),
            Some(_) => self.plain(false),
            None => Err(format!(
                "line {}: unexpected end of flow collection",
                self.line
            )),
        }
    }

    fn array(&mut self) -> Result<Value, String> {
        self.bump();
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.peek() == Some(']') {
                self.bump();
                return Ok(Value::Array(items));
            }
            if self.peek().is_none() {
                return Err(format!("line {}: unterminated flow sequence", self.line));
            }
            items.push(self.value()?);
            self.skip_space();
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some(']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                _ => {
                    return Err(format!(
                        "line {}: expected ',' or ']' in flow sequence",
                        self.line
                    ));
                }
            }
        }
    }

    fn object(&mut self) -> Result<Value, String> {
        self.bump();
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        loop {
            self.skip_space();
            if self.peek() == Some('}') {
                self.bump();
                return Ok(Value::Object(entries));
            }
            if self.peek().is_none() {
                return Err(format!("line {}: unterminated flow mapping", self.line));
            }
            let key = match self.peek() {
                Some('"') => self.double_quoted()?,
                Some('\'') => self.single_quoted()?,
                _ => self.plain_key()?,
            };
            if key.is_empty() {
                return Err(format!("line {}: empty mapping key", self.line));
            }
            if !seen.insert(key.clone()) {
                return Err(format!("line {}: duplicate key `{key}`", self.line));
            }
            self.skip_space();
            if self.peek() != Some(':') {
                return Err(format!(
                    "line {}: expected ':' after flow mapping key",
                    self.line
                ));
            }
            self.bump();
            self.skip_space();
            let value = match self.peek() {
                Some(',') | Some('}') => Value::Null,
                None => return Err(format!("line {}: unterminated flow mapping", self.line)),
                _ => self.value()?,
            };
            entries.push((key, value));
            self.skip_space();
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some('}') => {
                    self.bump();
                    return Ok(Value::Object(entries));
                }
                _ => {
                    return Err(format!(
                        "line {}: expected ',' or '}}' in flow mapping",
                        self.line
                    ));
                }
            }
        }
    }

    fn plain(&mut self, stop_at_colon: bool) -> Result<Value, String> {
        let start_line = self.line;
        let mut token = String::new();
        while let Some(ch) = self.peek() {
            if matches!(ch, ',' | ']' | '}') {
                break;
            }
            if stop_at_colon && ch == ':' {
                break;
            }
            if ch == '#' && self.comment_start() {
                break;
            }
            if token.is_empty() && matches!(ch, '&' | '*' | '!') {
                return Err(format!(
                    "line {start_line}: YAML anchors, aliases and tags are not supported"
                ));
            }
            token.push(ch);
            self.bump();
        }
        parse_plain_token(token.trim(), start_line)
    }

    fn plain_key(&mut self) -> Result<String, String> {
        let start_line = self.line;
        let mut token = String::new();
        while let Some(ch) = self.peek() {
            if matches!(ch, ':' | ',' | '}' | ']') {
                break;
            }
            if ch == '#' && self.comment_start() {
                break;
            }
            if token.is_empty() && matches!(ch, '&' | '*' | '!') {
                return Err(format!(
                    "line {start_line}: YAML anchors, aliases and tags are not supported"
                ));
            }
            token.push(ch);
            self.bump();
        }
        Ok(token.trim().to_string())
    }

    fn double_quoted(&mut self) -> Result<String, String> {
        let start_line = self.line;
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(format!("line {start_line}: unterminated string"));
            };
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escaped) = self.bump() else {
                        return Err(format!("line {start_line}: unterminated escape"));
                    };
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        '0' => out.push('\0'),
                        'u' => {
                            let code = self.hex4(start_line)?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.bump() != Some('\\') || self.bump() != Some('u') {
                                    return Err(format!(
                                        "line {start_line}: invalid unicode escape"
                                    ));
                                }
                                let low = self.hex4(start_line)?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(format!(
                                        "line {start_line}: invalid unicode escape"
                                    ));
                                }
                                let combined = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                let Some(c) = char::from_u32(combined) else {
                                    return Err(format!(
                                        "line {start_line}: invalid unicode escape"
                                    ));
                                };
                                out.push(c);
                            } else {
                                let Some(c) = char::from_u32(code) else {
                                    return Err(format!(
                                        "line {start_line}: invalid unicode escape"
                                    ));
                                };
                                out.push(c);
                            }
                        }
                        _ => {
                            return Err(format!(
                                "line {start_line}: invalid escape sequence `\\{escaped}`"
                            ));
                        }
                    }
                }
                other => out.push(other),
            }
        }
    }

    fn hex4(&mut self, line: usize) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let Some(ch) = self.bump() else {
                return Err(format!("line {line}: invalid unicode escape"));
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(format!("line {line}: invalid unicode escape"));
            };
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn single_quoted(&mut self) -> Result<String, String> {
        let start_line = self.line;
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(format!("line {start_line}: unterminated string"));
            };
            if ch == '\'' {
                if self.peek() == Some('\'') {
                    self.bump();
                    out.push('\'');
                } else {
                    return Ok(out);
                }
            } else {
                out.push(ch);
            }
        }
    }
}

fn parse_quoted_prefix(text: &str, line: usize) -> Result<(String, usize), String> {
    let mut chars = text.char_indices().peekable();
    let Some((_, first)) = chars.next() else {
        return Err(format!("line {line}: expected quoted scalar"));
    };
    if first == '"' {
        let mut out = String::new();
        loop {
            let Some((index, ch)) = chars.next() else {
                return Err(format!("line {line}: unterminated string"));
            };
            match ch {
                '"' => return Ok((out, index + ch.len_utf8())),
                '\\' => {
                    let Some((_, escaped)) = chars.next() else {
                        return Err(format!("line {line}: unterminated escape"));
                    };
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        '0' => out.push('\0'),
                        'u' => {
                            let mut value = 0u32;
                            for _ in 0..4 {
                                let Some((_, digit_ch)) = chars.next() else {
                                    return Err(format!("line {line}: invalid unicode escape"));
                                };
                                let Some(digit) = digit_ch.to_digit(16) else {
                                    return Err(format!("line {line}: invalid unicode escape"));
                                };
                                value = value * 16 + digit;
                            }
                            let Some(c) = char::from_u32(value) else {
                                return Err(format!("line {line}: invalid unicode escape"));
                            };
                            out.push(c);
                        }
                        other => {
                            return Err(format!(
                                "line {line}: invalid escape sequence `\\{other}`"
                            ));
                        }
                    }
                }
                other => out.push(other),
            }
        }
    } else if first == '\'' {
        let mut out = String::new();
        loop {
            let Some((index, ch)) = chars.next() else {
                return Err(format!("line {line}: unterminated string"));
            };
            if ch == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                    out.push('\'');
                } else {
                    return Ok((out, index + ch.len_utf8()));
                }
            } else {
                out.push(ch);
            }
        }
    } else {
        Err(format!("line {line}: expected quoted scalar"))
    }
}

fn parse_key(text: &str, line: usize) -> Result<String, String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let first = text.chars().next().unwrap_or(' ');
    if first == '"' || first == '\'' {
        let (key, consumed) = parse_quoted_prefix(text, line)?;
        if !text[consumed..].trim().is_empty() {
            return Err(format!("line {line}: unexpected content after quoted key"));
        }
        Ok(key)
    } else if first == '&' || first == '*' || first == '!' {
        Err(format!(
            "line {line}: YAML anchors, aliases and tags are not supported"
        ))
    } else {
        Ok(text.to_string())
    }
}

fn parse_scalar(text: &str, line: usize) -> Result<Value, String> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        let (value, consumed) = parse_quoted_prefix(trimmed, line)?;
        let rest = &trimmed[consumed..];
        let rest_trim = rest.trim();
        if !rest_trim.is_empty() {
            if rest_trim.starts_with('#') && rest.starts_with(char::is_whitespace) {
                return Ok(Value::String(value));
            }
            return Err(format!(
                "line {line}: unexpected content after quoted scalar"
            ));
        }
        return Ok(Value::String(value));
    }
    let stripped = strip_comment(trimmed).trim();
    if stripped.is_empty() {
        return Ok(Value::Null);
    }
    parse_plain_token(stripped, line)
}

fn parse_plain_token(token: &str, line: usize) -> Result<Value, String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    if trimmed.starts_with('&') || trimmed.starts_with('*') || trimmed.starts_with('!') {
        return Err(format!(
            "line {line}: YAML anchors, aliases and tags are not supported"
        ));
    }
    match trimmed {
        "null" | "~" => Ok(Value::Null),
        "true" => Ok(Value::Bool(true)),
        "false" => Ok(Value::Bool(false)),
        _ => {
            if let Some(value) = parse_int(trimmed) {
                Ok(Value::Int(value))
            } else if let Some(value) = parse_float(trimmed) {
                Ok(Value::Float(value))
            } else {
                Ok(Value::String(trimmed.to_string()))
            }
        }
    }
}

fn parse_int(token: &str) -> Option<i64> {
    let unsigned = token.strip_prefix('+').unwrap_or(token);
    let (negative, digits) = match unsigned.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, unsigned),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    text.push_str(digits);
    text.parse::<i64>().ok()
}

fn parse_float(token: &str) -> Option<f64> {
    let unsigned = token.strip_prefix('+').unwrap_or(token);
    let (negative, body) = match unsigned.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, unsigned),
    };
    if body.is_empty() {
        return None;
    }
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(index) => (&body[..index], Some(&body[index + 1..])),
        None => (body, None),
    };
    if !mantissa.contains('.') && exponent.is_none() {
        return None;
    }
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((int_part, frac_part)) => (int_part, Some(frac_part)),
        None => (mantissa, None),
    };
    if int_part.is_empty() && frac_part.is_none() {
        return None;
    }
    if !int_part.chars().all(|c| c.is_ascii_digit())
        || (int_part.len() > 1 && int_part.starts_with('0'))
    {
        return None;
    }
    if let Some(frac) = frac_part
        && (frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    if let Some(exp) = exponent {
        let digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    if int_part.is_empty() {
        text.push('0');
    }
    text.push_str(body);
    text.parse::<f64>().ok()
}

/// Parses a YAML document into a [`Value`].
pub fn parse(text: &str) -> Result<Value, String> {
    if text.len() > 512 * 1024 {
        return Err("YAML 输入超过 512 KiB 上限".to_owned());
    }
    if text.lines().count() > 20_000 {
        return Err("YAML 行数超过 20000 行上限".to_owned());
    }
    let mut parser = Parser::new(text);
    let Some(first) = parser.peek(0)? else {
        return Ok(Value::Null);
    };
    let value = parser.parse_block(first.indent)?;
    if let Some(extra) = parser.peek(parser.pos)? {
        return Err(format!(
            "line {}: unexpected content after document",
            extra.number
        ));
    }
    Ok(value)
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn looks_like_non_string(text: &str) -> bool {
    text == "~"
        || text.eq_ignore_ascii_case("true")
        || text.eq_ignore_ascii_case("false")
        || text.eq_ignore_ascii_case("null")
        || parse_int(text).is_some()
        || parse_float(text).is_some()
        || (text.chars().next().is_some_and(|ch| ch.is_ascii_digit())
            && text
                .chars()
                .all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | 'e' | 'E' | '+' | '-')))
}

fn needs_quote(text: &str) -> bool {
    if text.is_empty() || text != text.trim() {
        return true;
    }
    if text.contains('\n') || text.chars().any(char::is_control) {
        return true;
    }
    let first = text.chars().next().unwrap_or(' ');
    if matches!(
        first,
        '{' | '}'
            | '['
            | ']'
            | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '\''
            | '"'
            | '%'
            | '@'
            | '`'
            | '#'
            | ','
            | '?'
    ) {
        return true;
    }
    if (first == '-' || first == ':')
        && (text.len() == 1 || text[1..].starts_with(char::is_whitespace))
    {
        return true;
    }
    if text.contains(": ") || text.ends_with(':') {
        return true;
    }
    if text.contains(" #") || text.contains("\t#") {
        return true;
    }
    looks_like_non_string(text)
}

fn double_quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn format_string(text: &str) -> String {
    if needs_quote(text) {
        double_quote(text)
    } else {
        text.to_string()
    }
}

fn format_key(key: &str) -> String {
    format_string(key)
}

fn can_block_scalar(text: &str) -> bool {
    text.contains('\n')
        && !text.trim_end_matches('\n').is_empty()
        && !text.chars().any(|ch| ch.is_control() && ch != '\n')
        && !text
            .split('\n')
            .any(|line| !line.is_empty() && line.trim().is_empty())
}

fn block_metadata(text: &str) -> (&'static str, &str, usize) {
    let trail = text.len() - text.trim_end_matches('\n').len();
    let content = &text[..text.len() - trail];
    let explicit = content
        .split('\n')
        .find(|line| !line.is_empty())
        .is_some_and(|line| line.starts_with(' '));
    let header = match (explicit, trail) {
        (false, 0) => "|-",
        (false, 1) => "|",
        (false, _) => "|+",
        (true, 0) => "|2-",
        (true, 1) => "|2",
        (true, _) => "|2+",
    };
    (header, content, trail.saturating_sub(1))
}

fn write_block_scalar(text: &str, parent_indent: usize, out: &mut String) {
    let (header, content, extra_lines) = block_metadata(text);
    out.push(' ');
    out.push_str(header);
    out.push('\n');
    for line in content.split('\n') {
        if line.is_empty() {
            out.push('\n');
        } else {
            push_indent(out, parent_indent + 2);
            out.push_str(line);
            out.push('\n');
        }
    }
    for _ in 0..extra_lines {
        out.push('\n');
    }
}

fn format_float(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e16 {
        format!("{value:.1}")
    } else {
        format!("{value:?}")
    }
}

fn format_inline(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::Int(value) => value.to_string(),
        Value::Float(value) => format_float(*value),
        Value::String(text) => format_string(text),
        Value::Array(items) if items.is_empty() => "[]".to_string(),
        Value::Object(entries) if entries.is_empty() => "{}".to_string(),
        Value::Array(_) | Value::Object(_) => {
            // Non-empty collections are emitted in block form by the writer.
            String::new()
        }
    }
}

fn write_array(items: &[Value], indent: usize, out: &mut String) {
    for item in items {
        match item {
            Value::Object(entries) if !entries.is_empty() => {
                push_indent(out, indent);
                out.push_str("- ");
                write_object(entries, indent + 2, out, true);
            }
            Value::Array(nested) if !nested.is_empty() => {
                push_indent(out, indent);
                out.push_str("-\n");
                write_array(nested, indent + 2, out);
            }
            Value::String(text) if can_block_scalar(text) => {
                push_indent(out, indent);
                out.push('-');
                write_block_scalar(text, indent, out);
            }
            other => {
                push_indent(out, indent);
                out.push_str("- ");
                out.push_str(&format_inline(other));
                out.push('\n');
            }
        }
    }
}

fn write_object(entries: &[(String, Value)], indent: usize, out: &mut String, first_inline: bool) {
    for (index, (key, value)) in entries.iter().enumerate() {
        if !(index == 0 && first_inline) {
            push_indent(out, indent);
        }
        let key_text = format_key(key);
        match value {
            Value::Object(child) if !child.is_empty() => {
                out.push_str(&key_text);
                out.push_str(":\n");
                write_object(child, indent + 2, out, false);
            }
            Value::Array(items) if !items.is_empty() => {
                out.push_str(&key_text);
                out.push_str(":\n");
                write_array(items, indent + 2, out);
            }
            Value::String(text) if can_block_scalar(text) => {
                out.push_str(&key_text);
                out.push(':');
                write_block_scalar(text, indent, out);
            }
            other => {
                out.push_str(&key_text);
                out.push_str(": ");
                out.push_str(&format_inline(other));
                out.push('\n');
            }
        }
    }
}

/// Serializes a [`Value`] tree to YAML text.
pub fn to_yaml(value: &Value) -> String {
    let mut out = String::new();
    match value {
        Value::Object(entries) if !entries.is_empty() => {
            write_object(entries, 0, &mut out, false);
        }
        Value::Array(items) if !items.is_empty() => write_array(items, 0, &mut out),
        Value::String(text) if can_block_scalar(text) => {
            let (header, content, extra_lines) = block_metadata(text);
            out.push_str(header);
            out.push('\n');
            for line in content.split('\n') {
                if line.is_empty() {
                    out.push('\n');
                } else {
                    push_indent(&mut out, 2);
                    out.push_str(line);
                    out.push('\n');
                }
            }
            for _ in 0..extra_lines {
                out.push('\n');
            }
        }
        other => {
            out.push_str(&format_inline(other));
            out.push('\n');
        }
    }
    out
}

fn format_to_str(format: Format) -> &'static str {
    match format {
        Format::Markdown => "markdown",
        Format::Text => "text",
        Format::Html => "html",
        Format::Sheet => "sheet",
        Format::Slides => "slides",
        Format::Canvas => "canvas",
    }
}

fn format_from_str(text: &str) -> Result<Format, String> {
    match text {
        "markdown" => Ok(Format::Markdown),
        "text" => Ok(Format::Text),
        "html" => Ok(Format::Html),
        "sheet" => Ok(Format::Sheet),
        "slides" => Ok(Format::Slides),
        "canvas" => Ok(Format::Canvas),
        other => Err(format!("unknown artifact format `{other}`")),
    }
}

fn workflow_to_value(workflow: &Workflow) -> Value {
    Value::Object(vec![
        ("id".to_string(), Value::String(workflow.id.clone())),
        ("name".to_string(), Value::String(workflow.name.clone())),
        (
            "revision".to_string(),
            Value::Int(i64::from(workflow.revision)),
        ),
        (
            "nodes".to_string(),
            Value::Array(workflow.nodes.iter().map(node_to_value).collect()),
        ),
    ])
}

fn node_to_value(node: &Node) -> Value {
    Value::Object(vec![
        ("key".to_string(), Value::String(node.key.clone())),
        (
            "next".to_string(),
            match &node.next {
                Some(next) => Value::String(next.clone()),
                None => Value::Null,
            },
        ),
        ("step".to_string(), step_to_value(&node.step)),
    ])
}

fn step_to_value(step: &Step) -> Value {
    let mut entries = Vec::new();
    match step {
        Step::Agent { agent, prompt } => {
            entries.push(("type".to_string(), Value::String("agent".to_string())));
            entries.push(("agent".to_string(), Value::String(agent.clone())));
            entries.push(("prompt".to_string(), Value::String(prompt.clone())));
        }
        Step::BoundAgent {
            agent,
            prompt,
            model,
            reasoning_effort,
            host,
        } => {
            entries.push(("type".to_string(), Value::String("bound_agent".to_string())));
            entries.push(("agent".to_string(), Value::String(agent.clone())));
            entries.push(("prompt".to_string(), Value::String(prompt.clone())));
            if let Some(model) = model {
                entries.push(("model".to_string(), Value::String(model.clone())));
            }
            if let Some(effort) = reasoning_effort {
                entries.push((
                    "reasoning_effort".to_string(),
                    Value::String(effort.clone()),
                ));
            }
            if let Some(host) = host {
                entries.push(("host".to_string(), Value::String(host.clone())));
            }
        }
        Step::Parallel { branches } => {
            entries.push(("type".to_string(), Value::String("parallel".to_string())));
            let branches = branches
                .iter()
                .map(|branch| {
                    let mut item = vec![
                        ("agent".to_string(), Value::String(branch.agent.clone())),
                        ("prompt".to_string(), Value::String(branch.prompt.clone())),
                    ];
                    if let Some(session) = &branch.worktree_session {
                        item.push((
                            "worktree_session".to_string(),
                            Value::String(session.clone()),
                        ));
                    }
                    Value::Object(item)
                })
                .collect();
            entries.push(("branches".to_string(), Value::Array(branches)));
        }
        Step::Repeat {
            target,
            rounds,
            until,
        } => {
            entries.push(("type".to_string(), Value::String("repeat".to_string())));
            entries.push(("target".to_string(), Value::String(target.clone())));
            entries.push(("rounds".to_string(), Value::Int(i64::from(*rounds))));
            if let Some(until) = until {
                entries.push(("until".to_string(), Value::String(until.clone())));
            }
        }
        Step::Approval { message, on_deny } => {
            entries.push(("type".to_string(), Value::String("approval".to_string())));
            entries.push(("message".to_string(), Value::String(message.clone())));
            if let Some(on_deny) = on_deny {
                entries.push(("on_deny".to_string(), Value::String(on_deny.clone())));
            }
        }
        Step::Question { question } => {
            entries.push(("type".to_string(), Value::String("question".to_string())));
            entries.push(("question".to_string(), Value::String(question.clone())));
        }
        Step::Condition {
            contains,
            otherwise,
        } => {
            entries.push(("type".to_string(), Value::String("condition".to_string())));
            entries.push(("contains".to_string(), Value::String(contains.clone())));
            entries.push(("otherwise".to_string(), Value::String(otherwise.clone())));
        }
        Step::Artifact { title, format } => {
            entries.push(("type".to_string(), Value::String("artifact".to_string())));
            entries.push(("title".to_string(), Value::String(title.clone())));
            entries.push((
                "format".to_string(),
                Value::String(format_to_str(*format).to_string()),
            ));
        }
    }
    Value::Object(entries)
}

fn as_object<'a>(value: &'a Value, context: &str) -> Result<&'a [(String, Value)], String> {
    match value {
        Value::Object(entries) => Ok(entries),
        _ => Err(format!("{context}: expected a mapping")),
    }
}

fn check_fields(
    entries: &[(String, Value)],
    allowed: &[&str],
    context: &str,
) -> Result<(), String> {
    for (key, _) in entries {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown field `{key}` in {context}"));
        }
    }
    Ok(())
}

fn field<'a>(entries: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    entries.iter().find(|(key, _)| key == name).map(|(_, v)| v)
}

fn required_string(
    entries: &[(String, Value)],
    name: &str,
    context: &str,
) -> Result<String, String> {
    match field(entries, name) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("{context}.{name}: expected string")),
        None => Err(format!("{context}.{name}: missing required field")),
    }
}

fn optional_string(
    entries: &[(String, Value)],
    name: &str,
    context: &str,
) -> Result<Option<String>, String> {
    match field(entries, name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("{context}.{name}: expected string")),
    }
}

fn required_unsigned(
    entries: &[(String, Value)],
    name: &str,
    max: u64,
    context: &str,
) -> Result<u64, String> {
    match field(entries, name) {
        Some(Value::Int(value)) if *value >= 0 && (*value as u64) <= max => Ok(*value as u64),
        Some(_) => Err(format!("{context}.{name}: expected integer in 0..={max}")),
        None => Err(format!("{context}.{name}: missing required field")),
    }
}

fn workflow_from_value(value: &Value) -> Result<Workflow, String> {
    let entries = as_object(value, "workflow")?;
    check_fields(entries, &["id", "name", "revision", "nodes"], "workflow")?;
    let id = required_string(entries, "id", "workflow")?;
    let name = required_string(entries, "name", "workflow")?;
    let revision = match field(entries, "revision") {
        None | Some(Value::Null) => 0,
        Some(Value::Int(value)) if *value >= 0 && *value <= i64::from(u32::MAX) => *value as u32,
        Some(_) => return Err("workflow.revision: expected unsigned integer".to_string()),
    };
    let nodes_value = field(entries, "nodes")
        .ok_or_else(|| "workflow.nodes: missing required field".to_string())?;
    let Value::Array(items) = nodes_value else {
        return Err("workflow.nodes: expected sequence".to_string());
    };
    let mut nodes = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        nodes.push(node_from_value(item, &format!("workflow.nodes[{index}]"))?);
    }
    Ok(Workflow {
        id,
        name,
        revision,
        nodes,
    })
}

fn node_from_value(value: &Value, context: &str) -> Result<Node, String> {
    let entries = as_object(value, context)?;
    check_fields(entries, &["key", "next", "step"], context)?;
    let key = required_string(entries, "key", context)?;
    let next = optional_string(entries, "next", context)?;
    let step_value =
        field(entries, "step").ok_or_else(|| format!("{context}.step: missing required field"))?;
    let step = step_from_value(step_value, &format!("{context}.step"))?;
    Ok(Node { key, next, step })
}

fn step_from_value(value: &Value, context: &str) -> Result<Step, String> {
    let entries = as_object(value, context)?;
    let kind = required_string(entries, "type", context)?;
    match kind.as_str() {
        "agent" => {
            check_fields(entries, &["type", "agent", "prompt"], context)?;
            Ok(Step::Agent {
                agent: required_string(entries, "agent", context)?,
                prompt: required_string(entries, "prompt", context)?,
            })
        }
        "bound_agent" => {
            check_fields(
                entries,
                &[
                    "type",
                    "agent",
                    "prompt",
                    "model",
                    "reasoning_effort",
                    "host",
                ],
                context,
            )?;
            Ok(Step::BoundAgent {
                agent: required_string(entries, "agent", context)?,
                prompt: required_string(entries, "prompt", context)?,
                model: optional_string(entries, "model", context)?,
                reasoning_effort: optional_string(entries, "reasoning_effort", context)?,
                host: optional_string(entries, "host", context)?,
            })
        }
        "parallel" => {
            check_fields(entries, &["type", "branches"], context)?;
            let branches_value = field(entries, "branches")
                .ok_or_else(|| format!("{context}.branches: missing required field"))?;
            let Value::Array(items) = branches_value else {
                return Err(format!("{context}.branches: expected sequence"));
            };
            let mut branches = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let branch_context = format!("{context}.branches[{index}]");
                let branch = as_object(item, &branch_context)?;
                check_fields(
                    branch,
                    &["agent", "prompt", "worktree_session"],
                    &branch_context,
                )?;
                branches.push(ParallelBranch {
                    agent: required_string(branch, "agent", &branch_context)?,
                    prompt: required_string(branch, "prompt", &branch_context)?,
                    worktree_session: optional_string(branch, "worktree_session", &branch_context)?,
                });
            }
            Ok(Step::Parallel { branches })
        }
        "repeat" => {
            check_fields(entries, &["type", "target", "rounds", "until"], context)?;
            let rounds = required_unsigned(entries, "rounds", u64::from(u8::MAX), context)? as u8;
            Ok(Step::Repeat {
                target: required_string(entries, "target", context)?,
                rounds,
                until: optional_string(entries, "until", context)?,
            })
        }
        "approval" => {
            check_fields(entries, &["type", "message", "on_deny"], context)?;
            Ok(Step::Approval {
                message: required_string(entries, "message", context)?,
                on_deny: optional_string(entries, "on_deny", context)?,
            })
        }
        "question" => {
            check_fields(entries, &["type", "question"], context)?;
            Ok(Step::Question {
                question: required_string(entries, "question", context)?,
            })
        }
        "condition" => {
            check_fields(entries, &["type", "contains", "otherwise"], context)?;
            Ok(Step::Condition {
                contains: required_string(entries, "contains", context)?,
                otherwise: required_string(entries, "otherwise", context)?,
            })
        }
        "artifact" => {
            check_fields(entries, &["type", "title", "format"], context)?;
            Ok(Step::Artifact {
                title: required_string(entries, "title", context)?,
                format: format_from_str(&required_string(entries, "format", context)?)?,
            })
        }
        other => Err(format!("{context}: unknown step type `{other}`")),
    }
}

/// Serializes a [`Workflow`] to YAML text.
pub fn workflow_to_yaml(workflow: &Workflow) -> Result<String, String> {
    Ok(to_yaml(&workflow_to_value(workflow)))
}

/// Parses YAML text into a [`Workflow`], rejecting unknown fields.
pub fn workflow_from_yaml(text: &str) -> Result<Workflow, String> {
    let value = parse(text)?;
    workflow_from_value(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Node;
    use uuid::Uuid;

    fn node(key: &str, next: Option<&str>, step: Step) -> Node {
        Node {
            key: key.into(),
            next: next.map(str::to_owned),
            step,
        }
    }

    fn sample_workflow() -> Workflow {
        Workflow {
            id: Uuid::new_v4().to_string(),
            name: "review 评审".into(),
            revision: 3,
            nodes: vec![
                node(
                    "a",
                    Some("b"),
                    Step::Agent {
                        agent: "worker".into(),
                        prompt: "处理 {{input}}".into(),
                    },
                ),
                node(
                    "b",
                    Some("fan"),
                    Step::BoundAgent {
                        agent: "worker".into(),
                        prompt: "绑定模型 {{output}}".into(),
                        model: Some("gpt-5".into()),
                        reasoning_effort: Some("high".into()),
                        host: Some("local".into()),
                    },
                ),
                node(
                    "fan",
                    Some("check"),
                    Step::Parallel {
                        branches: vec![
                            ParallelBranch {
                                agent: "a1".into(),
                                prompt: "分支一".into(),
                                worktree_session: None,
                            },
                            ParallelBranch {
                                agent: "a2".into(),
                                prompt: "分支二: 含冒号".into(),
                                worktree_session: Some(Uuid::new_v4().to_string()),
                            },
                        ],
                    },
                ),
                node(
                    "check",
                    Some("loop"),
                    Step::Condition {
                        contains: "通过".into(),
                        otherwise: "ask".into(),
                    },
                ),
                node(
                    "ask",
                    Some("approve"),
                    Step::Question {
                        question: "是否继续？".into(),
                    },
                ),
                node(
                    "approve",
                    Some("art"),
                    Step::Approval {
                        message: "请审批".into(),
                        on_deny: Some("fail".into()),
                    },
                ),
                node(
                    "art",
                    Some("loop"),
                    Step::Artifact {
                        title: "报告".into(),
                        format: Format::Markdown,
                    },
                ),
                node(
                    "loop",
                    None,
                    Step::Repeat {
                        target: "a".into(),
                        rounds: 3,
                        until: Some("完成".into()),
                    },
                ),
                node(
                    "fail",
                    None,
                    Step::Question {
                        question: "结束".into(),
                    },
                ),
            ],
        }
    }

    #[test]
    fn round_trip_full_workflow() {
        let workflow = sample_workflow();
        let yaml = workflow_to_yaml(&workflow).unwrap();
        let parsed = workflow_from_yaml(&yaml).unwrap();
        assert_eq!(parsed, workflow);
    }

    #[test]
    fn round_trip_chinese_and_multiline_code_prompt() {
        let prompt = "请检查以下代码：\n\n```python\n# 注释\ndef f(x):\n    return x + 1\n```\n\n参考 {{input}} 与 {{output}}。";
        let workflow = Workflow {
            id: Uuid::new_v4().to_string(),
            name: "中文 流程".into(),
            revision: 0,
            nodes: vec![node(
                "only",
                None,
                Step::Agent {
                    agent: "worker".into(),
                    prompt: prompt.into(),
                },
            )],
        };
        let yaml = workflow_to_yaml(&workflow).unwrap();
        let parsed = workflow_from_yaml(&yaml).unwrap();
        assert_eq!(parsed, workflow);
        assert!(yaml.contains("|-"));
    }

    #[test]
    fn round_trip_multiline_with_trailing_newlines() {
        for prompt in [
            "a\nb\n",
            "a\nb\n\n",
            "  indented\nline",
            "\nleading newline",
            "line\n   \nnext",
            "trailing  \nspaces  ",
        ] {
            let workflow = Workflow {
                id: Uuid::new_v4().to_string(),
                name: "多行".into(),
                revision: 1,
                nodes: vec![node(
                    "n",
                    None,
                    Step::Agent {
                        agent: "worker".into(),
                        prompt: prompt.into(),
                    },
                )],
            };
            let yaml = workflow_to_yaml(&workflow).unwrap();
            let parsed = workflow_from_yaml(&yaml).unwrap();
            assert_eq!(parsed, workflow, "prompt {prompt:?} yaml:\n{yaml}");
        }
    }

    #[test]
    fn templates_and_numeric_strings_are_quoted() {
        let workflow = Workflow {
            id: Uuid::new_v4().to_string(),
            name: "09".into(),
            revision: 0,
            nodes: vec![node(
                "n",
                None,
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "{{input}}".into(),
                },
            )],
        };
        let yaml = workflow_to_yaml(&workflow).unwrap();
        assert!(yaml.contains("name: \"09\""));
        assert!(yaml.contains("prompt: \"{{input}}\""));
        let parsed = workflow_from_yaml(&yaml).unwrap();
        assert_eq!(parsed, workflow);
        assert!(matches!(parsed.nodes[0].step, Step::Agent { .. }));
    }

    #[test]
    fn parses_handwritten_kettu_style_yaml() {
        let text = r#"# 顶部注释
id: 11111111-1111-1111-1111-111111111111
name: 手写流程
revision: 2
nodes:
  - key: plan
    next: review
    step:
      type: bound_agent
      agent: worker
      prompt: |-
        # 生成计划
        根据输入 {{input}} 输出计划：
        - 步骤一
        - 步骤二
      model: claude-sonnet
      reasoning_effort: high
      host: local
  - key: review
    next: null
    step:
      type: approval # 行尾注释
      message: "请确认: 是否通过"
      on_deny: null
"#;
        let workflow = workflow_from_yaml(text).unwrap();
        assert_eq!(workflow.name, "手写流程");
        assert_eq!(workflow.revision, 2);
        assert_eq!(workflow.nodes.len(), 2);
        assert_eq!(workflow.nodes[0].next.as_deref(), Some("review"));
        match &workflow.nodes[0].step {
            Step::BoundAgent {
                agent,
                prompt,
                model,
                reasoning_effort,
                host,
            } => {
                assert_eq!(agent, "worker");
                assert_eq!(
                    prompt,
                    "# 生成计划\n根据输入 {{input}} 输出计划：\n- 步骤一\n- 步骤二"
                );
                assert_eq!(model.as_deref(), Some("claude-sonnet"));
                assert_eq!(reasoning_effort.as_deref(), Some("high"));
                assert_eq!(host.as_deref(), Some("local"));
            }
            other => panic!("unexpected step {other:?}"),
        }
        match &workflow.nodes[1].step {
            Step::Approval { message, on_deny } => {
                assert_eq!(message, "请确认: 是否通过");
                assert!(on_deny.is_none());
            }
            other => panic!("unexpected step {other:?}"),
        }
    }

    #[test]
    fn parses_flow_sequence_and_mapping() {
        let value = parse(
            r#"items: [a, "c,d", 3, true, [x, y]]
meta: {name: demo, count: 2, nested: {ok: true}}"#,
        )
        .unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let items = entries
            .iter()
            .find(|(k, _)| k == "items")
            .map(|(_, v)| v)
            .unwrap();
        assert_eq!(
            items,
            &Value::Array(vec![
                Value::String("a".into()),
                Value::String("c,d".into()),
                Value::Int(3),
                Value::Bool(true),
                Value::Array(vec![Value::String("x".into()), Value::String("y".into())]),
            ])
        );
        let meta = entries
            .iter()
            .find(|(k, _)| k == "meta")
            .map(|(_, v)| v)
            .unwrap();
        assert_eq!(
            meta,
            &Value::Object(vec![
                ("name".into(), Value::String("demo".into())),
                ("count".into(), Value::Int(2)),
                (
                    "nested".into(),
                    Value::Object(vec![("ok".into(), Value::Bool(true))])
                ),
            ])
        );
    }

    #[test]
    fn parses_flow_in_workflow_step() {
        let text = r#"
id: 11111111-1111-1111-1111-111111111111
name: flow
revision: 0
nodes:
  - key: a
    next: null
    step: {type: agent, agent: worker, prompt: "do {{input}}"}
"#;
        let workflow = workflow_from_yaml(text).unwrap();
        assert_eq!(
            workflow.nodes[0].step,
            Step::Agent {
                agent: "worker".into(),
                prompt: "do {{input}}".into()
            }
        );
    }

    #[test]
    fn parses_quotes_and_escapes() {
        let value = parse(
            "double: \"line\\nnext\\t\\\"quoted\\\" \\\\\"\nsingle: 'it''s ok'\nplain: abc#def\ncomment: value # trailing\n",
        )
        .unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let get = |name: &str| {
            entries
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        assert_eq!(
            get("double"),
            Value::String("line\nnext\t\"quoted\" \\".into())
        );
        assert_eq!(get("single"), Value::String("it's ok".into()));
        assert_eq!(get("plain"), Value::String("abc#def".into()));
        assert_eq!(get("comment"), Value::String("value".into()));
    }

    #[test]
    fn parses_block_scalars_chomping_and_folding() {
        let text = "literal: |\n  a\n  b\nstrip: |-\n  a\n  b\nkeep: |+\n  a\n\nfolded: >\n  a\n  b\n\n  c\nfold_strip: >-\n  x\n  y\n";
        let value = parse(text).unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let get = |name: &str| match entries.iter().find(|(k, _)| k == name).unwrap() {
            (_, Value::String(text)) => text.clone(),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(get("literal"), "a\nb\n");
        assert_eq!(get("strip"), "a\nb");
        assert_eq!(get("keep"), "a\n\n");
        assert_eq!(get("folded"), "a b\nc\n");
        assert_eq!(get("fold_strip"), "x y");
    }

    #[test]
    fn parses_block_scalar_with_extra_indentation() {
        let text = "code: |-\n  line1\n    nested\n  line3\n";
        let value = parse(text).unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let (_, Value::String(code)) = entries.iter().find(|(k, _)| k == "code").unwrap() else {
            panic!("expected string")
        };
        assert_eq!(code, "line1\n  nested\nline3");
    }

    #[test]
    fn parses_sequence_at_same_indent_as_key() {
        let text =
            "nodes:\n- key: a\n  next: null\n  step:\n    type: question\n    question: hi\n";
        let workflow = workflow_from_yaml(&format!(
            "id: 11111111-1111-1111-1111-111111111111\nname: t\nrevision: 0\n{text}"
        ))
        .unwrap();
        assert_eq!(workflow.nodes.len(), 1);
        assert_eq!(workflow.nodes[0].key, "a");
    }

    #[test]
    fn rejects_tab_indentation_with_line_number() {
        let error = parse("a:\n\tb: 1\n").unwrap_err();
        assert!(error.contains("line 2"), "{error}");
        assert!(error.contains("tab"), "{error}");
    }

    #[test]
    fn rejects_misaligned_indentation_with_line_number() {
        let error = parse("a:\n  b: 1\n   c: 2\n").unwrap_err();
        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn rejects_missing_colon_with_line_number() {
        let error = parse("a: 1\nb\n").unwrap_err();
        assert!(error.contains("line 2"), "{error}");
        assert!(error.contains("':'"), "{error}");
    }

    #[test]
    fn rejects_unknown_fields() {
        let text = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nextra: 1\nnodes:\n  - key: a\n    next: null\n    step:\n      type: question\n      question: q\n";
        let error = workflow_from_yaml(text).unwrap_err();
        assert!(error.contains("unknown field `extra`"), "{error}");

        let text = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nnodes:\n  - key: a\n    next: null\n    step:\n      type: agent\n      agent: w\n      prompt: p\n      bogus: 1\n";
        let error = workflow_from_yaml(text).unwrap_err();
        assert!(error.contains("unknown field `bogus`"), "{error}");

        let text = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nnodes:\n  - key: a\n    next: null\n    step:\n      type: mystery\n";
        let error = workflow_from_yaml(text).unwrap_err();
        assert!(error.contains("unknown step type `mystery`"), "{error}");
    }

    #[test]
    fn parses_asterisk_inside_plain_flow_token() {
        let value = parse("items: [a*b, 2 * 3]").unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let (_, Value::Array(items)) = entries.iter().find(|(k, _)| k == "items").unwrap() else {
            panic!("expected array")
        };
        assert_eq!(items[0], Value::String("a*b".into()));
        assert_eq!(items[1], Value::String("2 * 3".into()));
    }

    #[test]
    fn rejects_anchors_aliases_and_tags() {
        for text in [
            "a: &anchor value\n",
            "a: *alias\n",
            "a: !!str value\n",
            "a: [*alias]\n",
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains("line 1"), "{text}: {error}");
            assert!(
                error.contains("anchors") || error.contains("aliases"),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn unquoted_template_in_flow_is_rejected_and_quoted_works() {
        let bad = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nnodes:\n  - key: a\n    next: null\n    step: {type: agent, agent: worker, prompt: {{input}}}\n";
        assert!(workflow_from_yaml(bad).is_err());
        let good = bad.replace("{{input}}", "\"{{input}}\"");
        let workflow = workflow_from_yaml(&good).unwrap();
        assert_eq!(
            workflow.nodes[0].step,
            Step::Agent {
                agent: "worker".into(),
                prompt: "{{input}}".into()
            }
        );
    }

    #[test]
    fn unquoted_template_in_block_is_rejected() {
        let bad = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nnodes:\n  - key: a\n    next: null\n    step:\n      type: agent\n      agent: worker\n      prompt: {{input}}\n";
        assert!(workflow_from_yaml(bad).is_err());
    }

    #[test]
    fn yes_no_and_on_off_stay_strings() {
        let value =
            parse("a: on\nb: yes\nc: no\nd: off\ne: true\nf: false\ng: 09\nh: 3\n").unwrap();
        let Value::Object(entries) = value else {
            panic!("expected object")
        };
        let get = |name: &str| {
            entries
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        assert_eq!(get("a"), Value::String("on".into()));
        assert_eq!(get("b"), Value::String("yes".into()));
        assert_eq!(get("c"), Value::String("no".into()));
        assert_eq!(get("d"), Value::String("off".into()));
        assert_eq!(get("e"), Value::Bool(true));
        assert_eq!(get("f"), Value::Bool(false));
        assert_eq!(get("g"), Value::String("09".into()));
        assert_eq!(get("h"), Value::Int(3));
    }

    #[test]
    fn round_trip_value_with_empty_collections_and_nulls() {
        let value = Value::Object(vec![
            ("a".into(), Value::Null),
            ("b".into(), Value::Array(vec![])),
            ("c".into(), Value::Object(vec![])),
            ("d".into(), Value::Bool(false)),
            ("e".into(), Value::Int(-12)),
            ("f".into(), Value::Float(1.5)),
            ("g".into(), Value::String("hello world".into())),
            (
                "h".into(),
                Value::Array(vec![
                    Value::Object(vec![("x".into(), Value::Int(1))]),
                    Value::String("y".into()),
                ]),
            ),
        ]);
        let yaml = to_yaml(&value);
        assert_eq!(parse(&yaml).unwrap(), value);
    }

    #[test]
    fn round_trip_every_step_variant_individually() {
        let steps = vec![
            Step::Agent {
                agent: "a".into(),
                prompt: "p".into(),
            },
            Step::BoundAgent {
                agent: "a".into(),
                prompt: "p".into(),
                model: Some("m".into()),
                reasoning_effort: Some("low".into()),
                host: None,
            },
            Step::Parallel {
                branches: vec![
                    ParallelBranch {
                        agent: "a".into(),
                        prompt: "p".into(),
                        worktree_session: None,
                    },
                    ParallelBranch {
                        agent: "b".into(),
                        prompt: "q".into(),
                        worktree_session: None,
                    },
                ],
            },
            Step::Repeat {
                target: "a".into(),
                rounds: 2,
                until: None,
            },
            Step::Approval {
                message: "ok?".into(),
                on_deny: Some("b".into()),
            },
            Step::Question {
                question: "who?".into(),
            },
            Step::Condition {
                contains: "yes".into(),
                otherwise: "b".into(),
            },
            Step::Artifact {
                title: "doc".into(),
                format: Format::Sheet,
            },
        ];
        for step in steps {
            let workflow = Workflow {
                id: Uuid::new_v4().to_string(),
                name: "one".into(),
                revision: 0,
                nodes: vec![node("a", None, step)],
            };
            let yaml = workflow_to_yaml(&workflow).unwrap();
            assert_eq!(workflow_from_yaml(&yaml).unwrap(), workflow, "{yaml}");
        }
    }

    #[test]
    fn rejects_wrong_field_types() {
        let text = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: nope\nnodes: []\n";
        let error = workflow_from_yaml(text).unwrap_err();
        assert!(error.contains("revision"), "{error}");
        let text = "id: 11111111-1111-1111-1111-111111111111\nname: x\nrevision: 0\nnodes:\n  - key: a\n    next: null\n    step:\n      type: repeat\n      target: a\n      rounds: 300\n";
        let error = workflow_from_yaml(text).unwrap_err();
        assert!(error.contains("rounds"), "{error}");
    }

    #[test]
    fn round_trip_root_scalar() {
        for text in ["hello", "line1\nline2", "  indented\nnext"] {
            let value = Value::String(text.to_string());
            let yaml = to_yaml(&value);
            assert_eq!(parse(&yaml).unwrap(), value, "{yaml}");
        }
    }

    #[test]
    fn rejects_duplicate_keys() {
        let error = parse("a: 1\na: 2\n").unwrap_err();
        assert!(error.contains("duplicate key"), "{error}");
        let error = parse("{a: 1, a: 2}").unwrap_err();
        assert!(error.contains("duplicate key"), "{error}");
    }

    #[test]
    fn yaml_rejects_excessive_flow_and_block_nesting_and_oversized_input() {
        let flow_deep = format!("{}1{}", "[".repeat(2000), "]".repeat(2000));
        assert!(
            parse(&flow_deep).is_err(),
            "deep flow nesting must return Err, not overflow stack"
        );

        let mut block_deep = String::new();
        for i in 0..200 {
            block_deep.push_str(&format!("{:width$}k{i}:\n", "", width = i * 2));
        }
        block_deep.push_str(&format!("{}v\n", " ".repeat(400)));
        assert!(
            parse(&block_deep).is_err(),
            "deep block nesting must return Err"
        );

        let huge = format!("k: \"{}\"\n", "a".repeat(600 * 1024));
        assert!(parse(&huge).is_err(), "oversized yaml must be rejected");

        // Normal documents within limits still parse fine.
        assert!(parse("a:\n  b:\n    - 1\n    - 2\n").is_ok());
    }
}
