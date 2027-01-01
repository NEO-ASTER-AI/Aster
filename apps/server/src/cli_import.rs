//! Read-only import of local CLI histories (Claude Code / Codex / Pi JSONL).
use super::Api;
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{
    CliHistoryItem, CliImportItem, CliImportedItem, ExtensionAction as Op, Reply,
};
use aster_runtime::{Agent, Protocol};
use serde_json::Value;
use std::{
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FILES: usize = 5000;

const SOURCES: [(&str, &str); 3] = [
    ("claude", ".claude/projects"),
    ("codex", ".codex/sessions"),
    ("pi", ".pi/agent/sessions"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedTurn {
    pub prompt: String,
    pub output: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedSession {
    pub external_id: String,
    pub cwd: String,
    pub updated: i64,
    pub message_count: u32,
    pub turns: Vec<ParsedTurn>,
    pub header_ok: bool,
}

impl ParsedSession {
    fn first_prompt(&self) -> &str {
        self.turns
            .first()
            .map(|turn| turn.prompt.as_str())
            .unwrap_or("")
    }

    fn last_reply(&self) -> &str {
        self.turns
            .iter()
            .rev()
            .map(|turn| turn.output.as_str())
            .find(|output| !output.trim().is_empty())
            .unwrap_or("")
    }

    fn title(&self) -> String {
        let title = title_from_prompt(self.first_prompt());
        if title.is_empty() {
            "导入的会话".into()
        } else {
            title
        }
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn title_from_prompt(prompt: &str) -> String {
    let flat: String = prompt
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let collapsed = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(collapsed.trim(), 60)
}

/// Parse an RFC3339 timestamp into UTC epoch seconds, accepting `Z` and
/// `±hh:mm` offsets and ignoring fractional seconds.
pub(crate) fn parse_rfc3339(input: &str) -> Option<i64> {
    let s = input.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(range)?;
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<i64>().ok()
    };
    let year = num(0..4)?;
    let month = num(5..7)?;
    let day = num(8..10)?;
    let hour = num(11..13)?;
    let minute = num(14..16)?;
    let second = num(17..19)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(stripped) = rest.strip_prefix('.') {
        let digits = stripped.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        rest = &stripped[digits..];
    }
    let offset = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let b = rest.as_bytes();
            if b.len() != 6 || (b[0] != b'+' && b[0] != b'-') || b[3] != b':' {
                return None;
            }
            let oh: i64 = rest[1..3].parse().ok()?;
            let om: i64 = rest[4..6].parse().ok()?;
            if oh > 23 || om > 59 {
                return None;
            }
            let magnitude = oh * 3600 + om * 60;
            if b[0] == b'+' { magnitude } else { -magnitude }
        }
    };
    let days = aster_storage::schedule::days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second.min(59);
    Some(seconds - offset)
}

fn normalize_epoch(value: i64) -> i64 {
    if value > 1_000_000_000_000 {
        value / 1000
    } else {
        value
    }
}

fn parse_timestamp_value(value: &Value) -> Option<i64> {
    if let Some(text) = value.as_str() {
        if let Some(parsed) = parse_rfc3339(text) {
            return Some(parsed);
        }
        return text.trim().parse::<i64>().ok().map(normalize_epoch);
    }
    if let Some(number) = value.as_i64() {
        return Some(normalize_epoch(number));
    }
    if let Some(number) = value.as_f64() {
        return Some(normalize_epoch(number as i64));
    }
    None
}

fn line_timestamp(obj: &Value) -> Option<i64> {
    obj.get("timestamp")
        .and_then(parse_timestamp_value)
        .or_else(|| {
            obj.get("message")
                .and_then(|m| m.get("timestamp"))
                .and_then(parse_timestamp_value)
        })
        .or_else(|| {
            obj.get("payload")
                .and_then(|p| p.get("timestamp"))
                .and_then(parse_timestamp_value)
        })
}

fn content_text(value: &Value, kinds: &[&str]) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    let Some(blocks) = value.as_array() else {
        return String::new();
    };
    let mut parts: Vec<&str> = Vec::new();
    for block in blocks {
        let Some(kind) = block.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !kinds.contains(&kind) {
            continue;
        }
        if let Some(text) = block.get("text").and_then(Value::as_str)
            && !text.is_empty()
        {
            parts.push(text);
        }
    }
    parts.join("\n")
}

fn is_codex_system_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("<environment_context>") || trimmed.starts_with("<user_instructions>")
}

fn codex_content(value: &Value, kind: &str, skip_system: bool) -> String {
    if let Some(text) = value.as_str() {
        return if skip_system && is_codex_system_text(text) {
            String::new()
        } else {
            text.to_owned()
        };
    }
    let Some(blocks) = value.as_array() else {
        return String::new();
    };
    let mut parts: Vec<&str> = Vec::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) != Some(kind) {
            continue;
        }
        let Some(text) = block.get("text").and_then(Value::as_str) else {
            continue;
        };
        if text.is_empty() || (skip_system && is_codex_system_text(text)) {
            continue;
        }
        parts.push(text);
    }
    parts.join("\n")
}

struct TurnBuilder {
    turns: Vec<ParsedTurn>,
    current: Option<(String, Vec<String>)>,
}

impl TurnBuilder {
    fn new() -> Self {
        Self {
            turns: Vec::new(),
            current: None,
        }
    }

    fn finish(&mut self) {
        if let Some((prompt, outputs)) = self.current.take() {
            self.turns.push(ParsedTurn {
                prompt,
                output: outputs.join("\n"),
            });
        }
    }

    fn user(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        self.finish();
        self.current = Some((text, Vec::new()));
    }

    fn assistant(&mut self, text: String) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let Some((_, outputs)) = self.current.as_mut() else {
            return false;
        };
        outputs.push(text);
        true
    }

    fn into_turns(mut self) -> Vec<ParsedTurn> {
        self.finish();
        self.turns
    }
}

fn parse_claude(text: &str, mtime: i64) -> ParsedSession {
    let mut external_id = String::new();
    let mut cwd = String::new();
    let mut last_ts = None;
    let mut message_count = 0u32;
    let mut builder = TurnBuilder::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if obj.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(id) = obj
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            external_id = id.to_owned();
        }
        if cwd.is_empty()
            && let Some(value) = obj
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        {
            cwd = value.to_owned();
        }
        if let Some(ts) = line_timestamp(&obj) {
            last_ts = Some(ts);
        }
        let content = obj
            .get("message")
            .map(|message| &message["content"])
            .unwrap_or(&Value::Null);
        match obj.get("type").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                let body = content_text(content, &["text"]);
                if body.trim().is_empty() {
                    continue;
                }
                message_count += 1;
                builder.user(body);
            }
            "assistant" => {
                let body = content_text(content, &["text"]);
                if body.trim().is_empty() {
                    continue;
                }
                if builder.assistant(body) {
                    message_count += 1;
                }
            }
            _ => {}
        }
    }
    ParsedSession {
        external_id,
        cwd,
        updated: last_ts.unwrap_or(mtime),
        message_count,
        turns: builder.into_turns(),
        header_ok: true,
    }
}

fn parse_codex(text: &str, mtime: i64) -> ParsedSession {
    let mut external_id = String::new();
    let mut cwd = String::new();
    let mut last_ts = None;
    let mut message_count = 0u32;
    let mut builder = TurnBuilder::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(ts) = line_timestamp(&obj) {
            last_ts = Some(ts);
        }
        match obj.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_meta" => {
                let payload = obj.get("payload").unwrap_or(&Value::Null);
                if let Some(id) = payload
                    .get("session_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .or_else(|| {
                        payload
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                    })
                {
                    external_id = id.to_owned();
                }
                if cwd.is_empty()
                    && let Some(value) = payload
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                {
                    cwd = value.to_owned();
                }
            }
            "response_item" => {
                let payload = obj.get("payload").unwrap_or(&Value::Null);
                if payload.get("type").and_then(Value::as_str) != Some("message") {
                    continue;
                }
                let content = payload.get("content").unwrap_or(&Value::Null);
                match payload.get("role").and_then(Value::as_str).unwrap_or("") {
                    "user" => {
                        let body = codex_content(content, "input_text", true);
                        if body.trim().is_empty() {
                            continue;
                        }
                        message_count += 1;
                        builder.user(body);
                    }
                    "assistant" => {
                        let body = codex_content(content, "output_text", false);
                        if body.trim().is_empty() {
                            continue;
                        }
                        if builder.assistant(body) {
                            message_count += 1;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    ParsedSession {
        external_id,
        cwd,
        updated: last_ts.unwrap_or(mtime),
        message_count,
        turns: builder.into_turns(),
        header_ok: true,
    }
}

fn parse_pi(text: &str, mtime: i64) -> ParsedSession {
    let mut external_id = String::new();
    let mut cwd = String::new();
    let mut last_ts = None;
    let mut header_ok = false;
    let mut message_count = 0u32;
    let mut builder = TurnBuilder::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match obj.get("type").and_then(Value::as_str).unwrap_or("") {
            "session" => {
                header_ok = true;
                if let Some(id) = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    external_id = id.to_owned();
                }
                if cwd.is_empty()
                    && let Some(value) = obj
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                {
                    cwd = value.to_owned();
                }
                if let Some(ts) = line_timestamp(&obj) {
                    last_ts = Some(ts);
                }
            }
            "message" => {
                if let Some(ts) = line_timestamp(&obj) {
                    last_ts = Some(ts);
                }
                let message = obj.get("message").unwrap_or(&Value::Null);
                let content = message.get("content").unwrap_or(&Value::Null);
                match message.get("role").and_then(Value::as_str).unwrap_or("") {
                    "user" => {
                        let body = content_text(content, &["text"]);
                        if body.trim().is_empty() {
                            continue;
                        }
                        message_count += 1;
                        builder.user(body);
                    }
                    "assistant" => {
                        let body = content_text(content, &["text"]);
                        if body.trim().is_empty() {
                            continue;
                        }
                        if builder.assistant(body) {
                            message_count += 1;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    ParsedSession {
        external_id,
        cwd,
        updated: last_ts.unwrap_or(mtime),
        message_count,
        turns: builder.into_turns(),
        header_ok,
    }
}

fn parse_cli_file(path: &Path, source: &str) -> Result<ParsedSession> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("无法读取文件信息：{}", path.display()))?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "不是普通文件"
    );
    ensure!(metadata.len() <= MAX_FILE_BYTES, "文件超过 32MB 上限");
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("无法读取文件：{}", path.display()))?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    match source {
        "claude" => Ok(parse_claude(&text, mtime)),
        "codex" => Ok(parse_codex(&text, mtime)),
        "pi" => Ok(parse_pi(&text, mtime)),
        _ => bail!("不支持的来源：{source}"),
    }
}

fn history_home() -> Option<PathBuf> {
    std::env::var_os("ASTER_CLI_HISTORY_HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

fn source_root(home: &Path, source: &str) -> Option<PathBuf> {
    SOURCES
        .iter()
        .find(|(name, _)| *name == source)
        .map(|(_, relative)| home.join(relative))
}

fn collect_jsonl(
    dir: &Path,
    source: &'static str,
    out: &mut Vec<(&'static str, PathBuf)>,
    visited: &mut usize,
    truncated: &mut bool,
) {
    if *truncated {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if *truncated {
            return;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_jsonl(&path, source, out, visited, truncated);
        } else if file_type.is_file() {
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            if *visited >= MAX_FILES {
                *truncated = true;
                return;
            }
            *visited += 1;
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.len() > MAX_FILE_BYTES {
                continue;
            }
            out.push((source, path));
        }
    }
}

fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

fn path_within_root(cwd: &str, root: &str) -> bool {
    let (Some(cwd_path), Some(root_path)) = (
        (!cwd.trim().is_empty()).then(|| Path::new(cwd)),
        (!root.trim().is_empty()).then(|| Path::new(root)),
    ) else {
        return false;
    };
    let lexical_cwd = lexical_clean(cwd_path);
    let lexical_root = lexical_clean(root_path);
    if lexical_cwd.starts_with(&lexical_root) {
        return true;
    }
    let canonical_root = std::fs::canonicalize(root_path).unwrap_or(lexical_root);
    let canonical_cwd = std::fs::canonicalize(cwd_path).unwrap_or(lexical_cwd);
    canonical_cwd.starts_with(&canonical_root)
}

fn source_native_info(source: &str, parsed: &ParsedSession) -> (bool, String) {
    let has_id = match source {
        "pi" => parsed.header_ok && !parsed.cwd.trim().is_empty(),
        _ => !parsed.external_id.trim().is_empty(),
    };
    if has_id {
        (true, "原生续接依赖目标 Agent 协议与目录匹配".into())
    } else {
        (false, "缺少可用的会话续接标识，只能作为副本导入".into())
    }
}

fn filter_and_page(
    mut items: Vec<CliHistoryItem>,
    query: &str,
    project_root: Option<String>,
    source: Option<String>,
    limit: u32,
    offset: u32,
) -> (Vec<CliHistoryItem>, usize) {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        items.retain(|item| {
            item.title.to_lowercase().contains(&query)
                || item.cwd.to_lowercase().contains(&query)
                || item.first_prompt.to_lowercase().contains(&query)
                || item.last_reply.to_lowercase().contains(&query)
                || item.preview.to_lowercase().contains(&query)
        });
    }
    if let Some(root) = project_root
        .as_deref()
        .map(str::trim)
        .filter(|root| !root.is_empty())
    {
        items.retain(|item| path_within_root(&item.cwd, root));
    }
    if let Some(source) = source
        .as_deref()
        .map(str::trim)
        .filter(|source| !source.is_empty())
    {
        let source = source.to_ascii_lowercase();
        items.retain(|item| item.source == source);
    }
    items.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.path.cmp(&b.path)));
    let total = items.len();
    let limit = limit.clamp(1, 200) as usize;
    let offset = offset as usize;
    let page = items.into_iter().skip(offset).take(limit).collect();
    (page, total)
}

fn scan_home(
    home: &Path,
    query: &str,
    project_root: Option<String>,
    source: Option<String>,
    limit: u32,
    offset: u32,
) -> (Vec<CliHistoryItem>, usize, bool) {
    let source_filter = source
        .as_deref()
        .map(str::trim)
        .filter(|source| !source.is_empty())
        .map(str::to_ascii_lowercase);
    let mut files: Vec<(&'static str, PathBuf)> = Vec::new();
    let mut visited = 0usize;
    let mut truncated = false;
    for (name, relative) in SOURCES {
        if let Some(filter) = &source_filter
            && filter != name
        {
            continue;
        }
        let root = home.join(relative);
        let is_real_dir = std::fs::symlink_metadata(&root)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if is_real_dir {
            collect_jsonl(&root, name, &mut files, &mut visited, &mut truncated);
        }
        if truncated {
            break;
        }
    }
    let mut items = Vec::new();
    for (name, path) in files {
        let Ok(parsed) = parse_cli_file(&path, name) else {
            continue;
        };
        if parsed.turns.is_empty() {
            continue;
        }
        let size_bytes = std::fs::symlink_metadata(&path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let first_prompt = truncate_chars(parsed.first_prompt(), 500);
        let last_reply = truncate_chars(parsed.last_reply(), 500);
        let preview = if last_reply.trim().is_empty() {
            truncate_chars(&first_prompt, 200)
        } else {
            truncate_chars(&last_reply, 200)
        };
        let (native_supported, native_reason) = source_native_info(name, &parsed);
        items.push(CliHistoryItem {
            source: name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            external_id: parsed.external_id.clone(),
            cwd: parsed.cwd.clone(),
            title: parsed.title(),
            updated: parsed.updated,
            message_count: parsed.message_count,
            turns: parsed.turns.len() as u32,
            first_prompt,
            last_reply,
            preview,
            native_supported,
            native_reason,
            size_bytes,
        });
    }
    let (page, total) = filter_and_page(items, query, project_root, source, limit, offset);
    (page, total, truncated)
}

fn validate_import_path(home: &Path, raw: &str, source: &str) -> Result<PathBuf> {
    let root = source_root(home, source).context("不支持的 CLI 历史来源")?;
    let root = std::fs::canonicalize(&root).context("CLI 历史目录不存在")?;
    let raw_path = Path::new(raw);
    let metadata =
        std::fs::symlink_metadata(raw_path).with_context(|| format!("无法读取文件：{raw}"))?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "不是普通文件"
    );
    ensure!(metadata.len() <= MAX_FILE_BYTES, "文件超过 32MB 上限");
    let canonical =
        std::fs::canonicalize(raw_path).with_context(|| format!("无法解析文件路径：{raw}"))?;
    ensure!(
        canonical.starts_with(&root),
        "文件不在允许的 CLI 历史目录内"
    );
    ensure!(
        canonical.extension().and_then(|ext| ext.to_str()) == Some("jsonl"),
        "不是 .jsonl 文件"
    );
    let canonical_meta = std::fs::symlink_metadata(&canonical)?;
    ensure!(
        canonical_meta.is_file() && !canonical_meta.file_type().is_symlink(),
        "不是普通文件"
    );
    Ok(canonical)
}

fn valid_cli_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 1024
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn native_binding(
    source: &str,
    parsed: &ParsedSession,
    agent: &Agent,
    canonical_path: &str,
) -> (Option<(String, String)>, String) {
    let protocol = agent.protocol;
    let protocol_name = protocol.as_str();
    let adapter = agent.key();
    let degrade = |reason: String| (None, format!("{reason}，已作为副本导入"));
    if source == "claude" && protocol == Protocol::Acp {
        return degrade("ACP loadSession 与 CLI 历史 ID 不保证兼容".into());
    }
    if !agent.resume {
        return degrade(format!("目标 Agent（{protocol_name}）未启用 resume"));
    }
    match source {
        "pi" => {
            if protocol != Protocol::PiRpc {
                return degrade(format!("目标 Agent 协议为 {protocol_name}，不是 Pi RPC"));
            }
            if !parsed.header_ok {
                return degrade("Pi 会话文件缺少有效 session 头部".into());
            }
            if parsed.cwd.trim().is_empty() {
                return degrade("Pi 会话缺少工作目录".into());
            }
            let Ok(session_cwd) = std::fs::canonicalize(&parsed.cwd) else {
                return degrade("Pi 会话工作目录不可用".into());
            };
            let Ok(agent_cwd) = std::fs::canonicalize(&agent.cwd) else {
                return degrade("目标 Agent 工作目录不可用".into());
            };
            if session_cwd != agent_cwd {
                return degrade("Pi 会话目录与目标 Agent 目录不一致".into());
            }
            if canonical_path.len() > 1024
                || canonical_path.chars().any(char::is_control)
                || !canonical_path.ends_with(".jsonl")
            {
                return degrade("Pi 会话路径不合法".into());
            }
            (
                Some((adapter, canonical_path.to_owned())),
                "已绑定原生续接（Pi RPC）".into(),
            )
        }
        "codex" => {
            if protocol != Protocol::Codex {
                return degrade(format!("目标 Agent 协议为 {protocol_name}，不是 codex"));
            }
            let id = parsed.external_id.trim();
            if !valid_cli_session_id(id) {
                return degrade("Codex 会话缺少合法的会话 ID".into());
            }
            (
                Some((adapter, id.to_owned())),
                "已绑定原生续接（codex resume）".into(),
            )
        }
        "claude" => {
            if protocol != Protocol::Claude {
                return degrade(format!("目标 Agent 协议为 {protocol_name}，不是 claude"));
            }
            let id = parsed.external_id.trim();
            if !valid_cli_session_id(id) {
                return degrade("Claude 会话缺少合法的会话 ID".into());
            }
            (
                Some((adapter, id.to_owned())),
                "已绑定原生续接（claude --resume）".into(),
            )
        }
        _ => degrade("不支持的来源".into()),
    }
}

async fn import_one(api: &Api, home: &Path, item: CliImportItem) -> Result<CliImportedItem> {
    let source = item.source.trim().to_ascii_lowercase();
    ensure!(
        matches!(source.as_str(), "claude" | "codex" | "pi"),
        "不支持的来源：{}",
        item.source
    );
    ensure!(!item.agent.trim().is_empty(), "缺少目标 Agent");
    let agent = api
        .agents
        .get(&item.agent)
        .with_context(|| format!("目标 Agent 不存在：{}", item.agent))?;
    let home_owned = home.to_path_buf();
    let item_path = item.path.clone();
    let source_for_parse = source.clone();
    let (canonical, parsed) = tokio::task::spawn_blocking(move || -> Result<_> {
        let canonical = validate_import_path(&home_owned, &item_path, &source_for_parse)?;
        let parsed = parse_cli_file(&canonical, &source_for_parse)?;
        Ok((canonical, parsed))
    })
    .await
    .map_err(|error| anyhow::anyhow!(error))??;
    ensure!(!parsed.turns.is_empty(), "文件没有可导入的对话轮次");
    let canonical_path = canonical.to_string_lossy().into_owned();
    let (binding, fallback_note) = if item.native {
        native_binding(&source, &parsed, &agent, &canonical_path)
    } else {
        (None, "已作为副本导入，不绑定原生续接。".into())
    };
    let had_native = binding.is_some();
    let mut stored = item;
    stored.source = source.clone();
    stored.path = canonical_path.clone();
    if stored
        .title
        .as_deref()
        .is_none_or(|title| title.trim().is_empty())
    {
        stored.title = Some(parsed.title());
    }
    let external_id = if source == "pi" {
        canonical_path
    } else {
        parsed.external_id.clone()
    };
    let turns: Vec<(String, String)> = parsed
        .turns
        .iter()
        .map(|turn| (turn.prompt.clone(), turn.output.clone()))
        .collect();
    let (session, native_bound, storage_note) = api
        .db
        .import_cli_session(stored, external_id, parsed.updated, turns, binding)
        .await?;
    let note = if had_native || native_bound {
        storage_note
    } else {
        fallback_note
    };
    Ok(CliImportedItem {
        session,
        native_bound,
        note,
    })
}

pub async fn handle(api: &Api, _actor: String, op: Op) -> Result<Reply> {
    match op {
        Op::ScanCliHistory {
            query,
            project_root,
            source,
            limit,
            offset,
        } => {
            let Some(home) = history_home() else {
                return Ok(Reply::CliHistory {
                    items: Vec::new(),
                    total: 0,
                    truncated: false,
                });
            };
            let (items, total, truncated) = tokio::task::spawn_blocking(move || {
                scan_home(&home, &query, project_root, source, limit, offset)
            })
            .await
            .map_err(|error| anyhow::anyhow!(error))?;
            Ok(Reply::CliHistory {
                items,
                total,
                truncated,
            })
        }
        Op::ImportCliHistory { items } => {
            ensure!(!items.is_empty(), "没有选择要导入的会话");
            let Some(home) = history_home() else {
                bail!("无法确定本机 CLI 历史目录");
            };
            let mut imported = Vec::new();
            let mut errors = Vec::new();
            for item in items {
                let path_label = item.path.clone();
                match import_one(api, &home, item).await {
                    Ok(done) => imported.push(done),
                    Err(error) => errors.push(format!("{path_label}: {error}")),
                }
            }
            Ok(Reply::CliImportResult { imported, errors })
        }
        _ => bail!("unsupported CLI history action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn item(source: &str, path: &str, cwd: &str, title: &str, updated: i64) -> CliHistoryItem {
        CliHistoryItem {
            source: source.into(),
            path: path.into(),
            external_id: "id".into(),
            cwd: cwd.into(),
            title: title.into(),
            updated,
            message_count: 2,
            turns: 1,
            first_prompt: format!("{title} prompt"),
            last_reply: format!("{title} reply"),
            preview: format!("{title} preview"),
            native_supported: true,
            native_reason: "reason".into(),
            size_bytes: 10,
        }
    }

    fn agent(protocol: Protocol, cwd: &Path, resume: bool) -> Agent {
        Agent {
            program: PathBuf::from("/bin/echo"),
            args: Vec::new(),
            cwd: cwd.to_path_buf(),
            timeout_secs: 5,
            protocol,
            model: String::new(),
            provider: String::new(),
            env: BTreeMap::new(),
            resume,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        }
    }

    #[test]
    fn rfc3339_offsets_are_applied_exactly() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("1970-01-01T08:00:00+08:00"), Some(0));
        assert_eq!(parse_rfc3339("1969-12-31T19:00:00-05:00"), Some(0));
        assert_eq!(
            parse_rfc3339("2024-03-01T12:30:45.123Z"),
            Some(1_709_296_245)
        );
        assert_eq!(parse_rfc3339("not-a-time"), None);
        assert_eq!(parse_rfc3339("2024-13-01T00:00:00Z"), None);
    }

    #[test]
    fn codex_parser_skips_environment_context_and_pairs_turns() {
        let text = concat!(
            "{\"type\":\"session_meta\",\"payload\":{\"session_id\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"/work/project\",\"timestamp\":\"2024-01-01T10:00:00Z\"}}\n",
            "{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5\"}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2024-01-01T10:00:01Z\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"<environment_context>\\n cwd: /work\\n</environment_context>\"},{\"type\":\"input_text\",\"text\":\"first ask\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2024-01-01T10:00:02Z\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"first answer\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2024-01-01T10:00:03Z\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"<user_instructions>\\nkeep\\n</user_instructions>\"},{\"type\":\"input_text\",\"text\":\"second ask\"}]}}\n",
            "{\"type\":\"response_item\",\"timestamp\":\"2024-01-01T10:00:04Z\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"second answer\"}]}}\n",
        );
        let parsed = parse_codex(text, 42);
        assert_eq!(parsed.external_id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(parsed.cwd, "/work/project");
        assert_eq!(parsed.turns.len(), 2);
        assert_eq!(parsed.turns[0].prompt, "first ask");
        assert_eq!(parsed.turns[0].output, "first answer");
        assert_eq!(parsed.turns[1].prompt, "second ask");
        assert_eq!(parsed.turns[1].output, "second answer");
        assert_eq!(parsed.message_count, 4);
        assert_eq!(
            parsed.updated,
            parse_rfc3339("2024-01-01T10:00:04Z").unwrap()
        );
    }

    #[test]
    fn pi_parser_reads_header_and_array_content() {
        let text = concat!(
            "{\"type\":\"session\",\"id\":\"pi-1\",\"cwd\":\"/work/project\",\"timestamp\":\"2024-02-01T08:00:00+08:00\"}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"pi ask\"}]}}\n",
            "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"pi \"},{\"type\":\"text\",\"text\":\"answer\"}]}}\n",
        );
        let parsed = parse_pi(text, 99);
        assert!(parsed.header_ok);
        assert_eq!(parsed.external_id, "pi-1");
        assert_eq!(parsed.cwd, "/work/project");
        assert_eq!(parsed.turns.len(), 1);
        assert_eq!(parsed.turns[0].prompt, "pi ask");
        assert_eq!(parsed.turns[0].output, "pi \nanswer");
        assert_eq!(
            parsed.updated,
            parse_rfc3339("2024-02-01T00:00:00Z").unwrap()
        );
    }

    #[test]
    fn claude_parser_skips_sidechain_and_tool_result_only_turns() {
        let text = concat!(
            "{\"type\":\"user\",\"sessionId\":\"11111111-2222-3333-4444-555555555555\",\"cwd\":\"/work/project\",\"timestamp\":\"2024-03-01T00:00:00Z\",\"message\":{\"content\":\"claude ask\"}}\n",
            "{\"type\":\"user\",\"isSidechain\":true,\"sessionId\":\"other\",\"message\":{\"content\":\"sidechain ask\"}}\n",
            "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"content\":\"ignored\"}]}}\n",
            "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"claude answer\"},{\"type\":\"tool_use\",\"name\":\"x\"}]}}\n",
        );
        let parsed = parse_claude(text, 7);
        assert_eq!(parsed.external_id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(parsed.turns.len(), 1);
        assert_eq!(parsed.turns[0].prompt, "claude ask");
        assert_eq!(parsed.turns[0].output, "claude answer");
        assert_eq!(parsed.message_count, 2);
    }

    #[test]
    fn search_project_filter_and_pagination_keep_total() {
        let items = vec![
            item(
                "claude",
                "/h/.claude/projects/a.jsonl",
                "/work/proj/one",
                "Alpha",
                10,
            ),
            item(
                "codex",
                "/h/.codex/sessions/b.jsonl",
                "/work/proj/two",
                "Beta",
                30,
            ),
            item(
                "pi",
                "/h/.pi/agent/sessions/c.jsonl",
                "/work/other",
                "Gamma",
                20,
            ),
        ];
        let (page, total) = filter_and_page(items.clone(), "alpha", None, None, 10, 0);
        assert_eq!(total, 1);
        assert_eq!(page[0].title, "Alpha");

        let (page, total) =
            filter_and_page(items.clone(), "", Some("/work/proj".into()), None, 1, 0);
        assert_eq!(total, 2);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].title, "Beta");

        let (page, total) =
            filter_and_page(items.clone(), "", Some("/work/proj".into()), None, 1, 1);
        assert_eq!(total, 2);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].title, "Alpha");

        let (page, total) = filter_and_page(items, "", None, Some("pi".into()), 10, 0);
        assert_eq!(total, 1);
        assert_eq!(page[0].source, "pi");
    }

    #[test]
    fn native_binding_checks_protocol_cwd_and_ids() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, "{}\n").unwrap();
        let canonical = std::fs::canonicalize(&path)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let parsed = ParsedSession {
            external_id: "11111111-2222-3333-4444-555555555555".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            updated: 0,
            message_count: 2,
            turns: vec![],
            header_ok: true,
        };
        let pi = agent(Protocol::PiRpc, dir.path(), true);
        let (binding, _) = native_binding("pi", &parsed, &pi, &canonical);
        assert_eq!(binding, Some((pi.key(), canonical.clone())));

        let wrong_cwd = agent(Protocol::PiRpc, other.path(), true);
        let (binding, note) = native_binding("pi", &parsed, &wrong_cwd, &canonical);
        assert!(binding.is_none());
        assert!(note.contains("目录不一致"));
        assert!(note.contains("副本"));

        let acp = agent(Protocol::Acp, dir.path(), true);
        let (binding, note) = native_binding("claude", &parsed, &acp, &canonical);
        assert!(binding.is_none());
        assert!(note.contains("ACP loadSession"));

        let codex = agent(Protocol::Codex, dir.path(), true);
        let (binding, _) = native_binding("codex", &parsed, &codex, &canonical);
        assert_eq!(
            binding,
            Some((codex.key(), "11111111-2222-3333-4444-555555555555".into()))
        );

        let mut bad = parsed.clone();
        bad.external_id = "-bad id".into();
        let (binding, note) = native_binding("codex", &bad, &codex, &canonical);
        assert!(binding.is_none());
        assert!(note.contains("会话 ID"));
    }
}
