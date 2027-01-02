//! Provider payloads are untrusted. Both live events and migrated history pass
//! through the same allowlist before they reach a client or a task snapshot.
use super::*;
use aster_protocol::{ActivityState as State, PlanStep, Progress, ProgressItem, ToolActivity};
use serde_json::{Value, json};
use std::collections::HashMap;

const PLAN_LIMIT: usize = 64;
const TOOL_LIMIT: usize = 32;
const LINE_LIMIT: usize = 280;
/// Bounds for the persisted per-turn thinking/tool timeline. Full raw records
/// remain in each harness's own session files.
const ITEM_LIMIT: usize = 200;
const ITEMS_BYTES_LIMIT: usize = 512 * 1024;
const INPUT_LIMIT: usize = 16 * 1024;
const OUTPUT_LIMIT: usize = 32 * 1024;
const THINK_LIMIT: usize = 64 * 1024;
const TOOL_NAME_LIMIT: usize = 96;

pub(super) fn is_activity(kind: &str) -> bool {
    matches!(
        kind,
        "PlanUpdated"
            | "ToolCallStarted"
            | "ToolCallUpdated"
            | "ToolCallCompleted"
            | "ThinkingDelta"
            | "TurnText"
    )
}

fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    text[..text.floor_char_boundary(max_bytes.min(text.len()))].to_owned()
}

fn clean_block(raw: &str, max_bytes: usize) -> String {
    let filtered: String = raw
        .chars()
        .filter(|c| {
            (!c.is_control() || matches!(*c, '\n' | '\t' | '\r'))
                && !matches!(*c,
                    '\u{061c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'| '\u{2066}'..='\u{2069}'|'\u{feff}')
        })
        .collect();
    let filtered = filtered.replace("\r\n", "\n");
    truncate_bytes(&filtered, max_bytes)
}

fn clean_single(raw: &str, max_bytes: usize) -> String {
    let single = clean_block(raw, max_bytes);
    let collapsed = single.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_bytes(&collapsed, max_bytes)
}

fn state(value: &Value, fallback: State) -> State {
    match value["status"].as_str() {
        Some("pending" | "queued") => State::Pending,
        Some("in_progress" | "inProgress" | "running") => State::Running,
        Some("completed" | "success") => State::Completed,
        Some("failed" | "error") => State::Failed,
        Some("cancelled" | "canceled" | "interrupted") => State::Cancelled,
        Some("declined" | "denied") => State::Declined,
        Some(_) => State::Unconfirmed,
        None => match value["completed"].as_bool() {
            Some(true) => State::Completed,
            Some(false) => State::Pending,
            None => fallback,
        },
    }
}

fn plan_step(value: &Value) -> Option<PlanStep> {
    let raw = ["step", "content", "text"]
        .into_iter()
        .find_map(|key| value[key].as_str())?;
    let safe: String = raw.chars().filter(|c| !matches!(*c,
        '\u{061c}'|'\u{200b}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}') && (!c.is_control() || c.is_whitespace())).collect();
    let single = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.is_empty() {
        return None;
    }
    // Scan before truncation, including credentials crossing the line boundary.
    let text = if aster_context::check_credentials(&single).is_err() {
        "[redacted]".into()
    } else {
        let mut chars = single.chars();
        let mut line: String = chars.by_ref().take(LINE_LIMIT).collect();
        if chars.next().is_some() {
            line.push('…');
        }
        line
    };
    let priority = value["priority"]
        .as_str()
        .filter(|p| matches!(*p, "high" | "medium" | "low"))
        .map(str::to_owned);
    Some(PlanStep {
        text,
        priority,
        state: state(value, State::Unconfirmed),
    })
}

fn category(value: &Value) -> (&'static str, Option<String>) {
    let label = value["kind"].as_str().or(value["type"].as_str());
    let known_name = if label.is_none() && value.get("sessionUpdate").is_none() {
        value["name"].as_str().filter(|name| {
            matches!(
                *name,
                "Read"
                    | "Bash"
                    | "Edit"
                    | "Write"
                    | "MultiEdit"
                    | "NotebookEdit"
                    | "Grep"
                    | "Glob"
                    | "WebSearch"
                    | "WebFetch"
                    | "Task"
                    | "Agent"
                    | "TodoWrite"
            )
        })
    } else {
        None
    };
    let kind = match label.or(known_name).unwrap_or_default() {
        "read" | "imageView" | "Read" => "read",
        "execute" | "commandExecution" | "command_execution" | "Bash" => "exec",
        "edit" | "move" | "delete" | "fileChange" | "file_change" | "Edit" | "Write"
        | "MultiEdit" | "NotebookEdit" => "edit",
        "search" | "webSearch" | "web_search" | "Grep" | "Glob" | "WebSearch" => "search",
        "fetch" | "WebFetch" => "fetch",
        "mcpToolCall" | "mcp_tool_call" => "mcp",
        "collabAgentToolCall" | "Agent" | "Task" => "agent",
        "TodoWrite" => "plan",
        _ => "other",
    };
    let name = ["name", "toolName", "title"]
        .into_iter()
        .filter_map(|key| value[key].as_str())
        .map(|raw| clean_single(raw, TOOL_NAME_LIMIT))
        .find(|name| !name.is_empty())
        .or_else(|| known_name.map(str::to_owned));
    (kind, name)
}

fn tool_input(value: &Value) -> Option<String> {
    let raw = ["input", "args", "rawInput"]
        .into_iter()
        .map(|key| &value[key])
        .find(|v| !v.is_null())?;
    let text = match raw {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).ok()?,
    };
    let cleaned = clean_block(&text, INPUT_LIMIT);
    (!cleaned.trim().is_empty()).then_some(cleaned)
}

fn extract_text(value: &Value, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| extract_text(item, depth + 1))
                .filter(|s| !s.is_empty())
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                return Some(text.to_owned());
            }
            if let Some(content) = map.get("content").filter(|v| !v.is_null())
                && let Some(text) = extract_text(content, depth + 1)
            {
                return Some(text);
            }
            if map.is_empty() {
                None
            } else {
                serde_json::to_string_pretty(value).ok()
            }
        }
        _ => None,
    }
}

fn tool_output(value: &Value, event: &str) -> Option<String> {
    let keys: &[&str] = match event {
        "ToolCallStarted" => &["output"],
        "ToolCallUpdated" => &["partialResult", "output", "rawOutput", "content"],
        _ => &["result", "output", "rawOutput", "content"],
    };
    for key in keys {
        let raw = &value[*key];
        if raw.is_null() {
            continue;
        }
        if let Some(text) = extract_text(raw, 0) {
            let cleaned = clean_block(&text, OUTPUT_LIMIT);
            if !cleaned.trim().is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

fn items_bytes(items: &[ProgressItem]) -> usize {
    items
        .iter()
        .map(|item| match item {
            ProgressItem::Thinking { text, .. } | ProgressItem::Text { text, .. } => {
                text.len() + 24
            }
            ProgressItem::Tool {
                name,
                input,
                output,
                ..
            } => {
                name.as_deref().map_or(0, str::len)
                    + input.as_deref().map_or(0, str::len)
                    + output.as_deref().map_or(0, str::len)
                    + 96
            }
        })
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn upsert_tool_item(
    progress: &mut Progress,
    id: &str,
    kind: String,
    name: Option<String>,
    state: State,
    started: Option<i64>,
    updated: i64,
    event: &str,
    value: &Value,
) {
    let input = tool_input(value);
    let output = tool_output(value, event);
    let existing = progress
        .items
        .iter()
        .rposition(|item| matches!(item, ProgressItem::Tool { id: item_id, .. } if item_id == id));
    if let Some(pos) = existing {
        if let ProgressItem::Tool {
            kind: row_kind,
            name: row_name,
            input: row_input,
            output: row_output,
            state: row_state,
            started: row_started,
            updated: row_updated,
            elapsed_ms: row_elapsed,
            ..
        } = &mut progress.items[pos]
        {
            *row_kind = kind;
            if name.is_some() {
                *row_name = name;
            }
            if input.is_some() {
                *row_input = input;
            }
            if output.is_some() {
                *row_output = output;
            }
            *row_state = state;
            *row_started = started;
            *row_updated = updated;
            if let Some(ms) = value["elapsed_ms"].as_u64() {
                *row_elapsed = Some(ms);
            }
        }
        return;
    }
    let mut budget = ITEMS_BYTES_LIMIT.saturating_sub(items_bytes(&progress.items));
    if progress.items.len() >= ITEM_LIMIT || budget == 0 {
        progress.more_items = true;
        return;
    }
    let input = input.map(|text| {
        let piece = truncate_bytes(&text, budget.min(INPUT_LIMIT));
        budget = budget.saturating_sub(piece.len() + 24);
        piece
    });
    let output = output.map(|text| truncate_bytes(&text, budget.min(OUTPUT_LIMIT)));
    progress.items.push(ProgressItem::Tool {
        id: id.to_owned(),
        kind,
        name,
        input,
        output,
        state,
        started,
        updated,
        elapsed_ms: value["elapsed_ms"].as_u64(),
    });
}

fn thinking_delta(progress: &mut Progress, value: &Value) -> Option<String> {
    let raw = value["delta"]
        .as_str()
        .or_else(|| value.as_str())
        .unwrap_or("");
    if raw.is_empty() {
        // A thinking_end with no new suffix still freezes the block duration.
        let ms = value["elapsed_ms"].as_u64()?;
        if let Some(ProgressItem::Thinking { elapsed_ms, .. }) = progress.items.last_mut() {
            *elapsed_ms = Some(ms);
            return Some(json!({ "ms": ms }).to_string());
        }
        return None;
    }
    let cleaned = clean_block(raw, THINK_LIMIT);
    if cleaned.is_empty() {
        return None;
    }
    let elapsed_ms = value["elapsed_ms"].as_u64();
    let total_budget = ITEMS_BYTES_LIMIT.saturating_sub(items_bytes(&progress.items));
    if let Some(ProgressItem::Thinking {
        text,
        elapsed_ms: row_ms,
    }) = progress.items.last_mut()
    {
        let budget = THINK_LIMIT.saturating_sub(text.len()).min(total_budget);
        let piece = truncate_bytes(&cleaned, budget);
        if piece.is_empty() {
            progress.more_items = true;
            return None;
        }
        text.push_str(&piece);
        if elapsed_ms.is_some() {
            *row_ms = elapsed_ms;
        }
        return Some(json!({ "delta": piece }).to_string());
    }
    if progress.items.len() >= ITEM_LIMIT || total_budget == 0 {
        progress.more_items = true;
        return None;
    }
    let piece = truncate_bytes(&cleaned, total_budget.min(THINK_LIMIT));
    if piece.is_empty() {
        progress.more_items = true;
        return None;
    }
    progress.items.push(ProgressItem::Thinking {
        text: piece.clone(),
        elapsed_ms,
    });
    Some(json!({ "delta": piece }).to_string())
}

fn turn_text(progress: &mut Progress, value: &Value) -> Option<String> {
    let msg_id = value["msg_id"].as_u64().unwrap_or(0);
    if value["op"].as_str() == Some("commit") {
        let before = progress.items.len();
        progress
            .items
            .retain(|item| !matches!(item, ProgressItem::Text { msg_id: id, .. } if *id == msg_id));
        return (progress.items.len() != before)
            .then(|| json!({ "committed": msg_id }).to_string());
    }
    let raw = value["delta"].as_str()?;
    if raw.is_empty() {
        return None;
    }
    let cleaned = clean_block(raw, THINK_LIMIT);
    let total_budget = ITEMS_BYTES_LIMIT.saturating_sub(items_bytes(&progress.items));
    if let Some(ProgressItem::Text {
        msg_id: last_id,
        text,
    }) = progress.items.last_mut()
        && *last_id == msg_id
    {
        let budget = THINK_LIMIT.saturating_sub(text.len()).min(total_budget);
        let piece = truncate_bytes(&cleaned, budget);
        if piece.is_empty() {
            progress.more_items = true;
            return None;
        }
        text.push_str(&piece);
        return Some(json!({ "delta": piece }).to_string());
    }
    if progress.items.len() >= ITEM_LIMIT || total_budget == 0 {
        progress.more_items = true;
        return None;
    }
    let piece = truncate_bytes(&cleaned, total_budget.min(THINK_LIMIT));
    if piece.is_empty() {
        progress.more_items = true;
        return None;
    }
    progress.items.push(ProgressItem::Text {
        text: piece.clone(),
        msg_id,
    });
    Some(json!({ "delta": piece }).to_string())
}

fn tool(
    progress: &mut Progress,
    task: &str,
    event: &str,
    value: &Value,
    now: i64,
) -> Option<String> {
    let source = value["toolCallId"]
        .as_str()
        .or(value["id"].as_str())
        .filter(|s| !s.trim().is_empty())?;
    let id = format!(
        "{:x}",
        Sha256::new()
            .chain_update(task)
            .chain_update([0])
            .chain_update(source)
            .finalize()
    );
    let (kind, name) = category(value);
    let fallback = match event {
        "ToolCallStarted" => State::Running,
        "ToolCallCompleted" => State::Completed,
        _ => State::Unconfirmed,
    };
    let next = state(value, fallback);
    let row = if let Some(row) = progress.tools.iter_mut().find(|t| t.id == id) {
        // A late start may supply missing metadata, never reopen a finished call.
        if row.kind == "other" {
            row.kind = kind.into();
        }
        if row.name.is_none() {
            row.name = name;
        }
        if row.state.active() || row.state == State::Unconfirmed {
            if !(row.state == State::Running && next == State::Pending) {
                row.state = next;
            }
            row.updated = now;
            if event == "ToolCallStarted" && row.started.is_none() {
                row.started = Some(now);
            }
        }
        row
    } else {
        if progress.tools.len() == TOOL_LIMIT {
            progress.tools.remove(0);
            progress.more_tools = true;
        }
        progress.tools.push(ToolActivity {
            id: id.clone(),
            kind: kind.into(),
            name,
            state: next,
            started: (event == "ToolCallStarted").then_some(now),
            updated: now,
        });
        progress.tools.last()?
    };
    // `events` keeps a compact notification row; the full bounded detail lives
    // in the persisted `task_progress` snapshot hydrated onto `Task.progress`.
    let clean = serde_json::to_string(row).ok()?;
    let (kind, name, state, started, updated) = (
        row.kind.clone(),
        row.name.clone(),
        row.state,
        row.started,
        row.updated,
    );
    upsert_tool_item(
        progress, &id, kind, name, state, started, updated, event, value,
    );
    Some(clean)
}

fn fold(progress: &mut Progress, id: &str, kind: &str, value: &Value, now: i64) -> Option<String> {
    if kind == "ThinkingDelta" {
        return thinking_delta(progress, value);
    }
    if kind == "TurnText" {
        return turn_text(progress, value);
    }
    if kind == "PlanUpdated" {
        let source = value.as_array().or_else(|| value["entries"].as_array())?;
        let plan: Vec<_> = source
            .iter()
            .filter_map(plan_step)
            .take(PLAN_LIMIT + 1)
            .collect();
        if !source.is_empty() && plan.is_empty() {
            return None;
        }
        progress.more_steps = plan.len() > PLAN_LIMIT;
        progress.plan = plan;
        progress.plan.truncate(PLAN_LIMIT);
        serde_json::to_string(&progress.plan).ok()
    } else {
        tool(progress, id, kind, value, now)
    }
}

pub(super) fn apply(
    db: &Transaction,
    id: &str,
    kind: &str,
    text: &str,
    now: i64,
) -> Result<Option<String>> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Ok(None);
    };
    let previous: Option<String> = db
        .query_row(
            "SELECT snapshot FROM task_progress WHERE task=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let mut progress = previous
        .as_deref()
        .map(serde_json::from_str::<Progress>)
        .transpose()?
        .unwrap_or_default();
    let Some(clean) = fold(&mut progress, id, kind, &value, now) else {
        return Ok(None);
    };
    db.execute(
        "INSERT INTO task_progress(task,snapshot) VALUES(?,?)
        ON CONFLICT(task) DO UPDATE SET snapshot=excluded.snapshot",
        params![id, serde_json::to_string(&progress)?],
    )?;
    Ok(Some(clean))
}

pub(super) fn hydrate(db: &Connection, session: &str, items: &mut [Task]) -> Result<()> {
    let index: HashMap<_, _> = items
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i))
        .collect();
    let mut query=db.prepare("SELECT p.task,p.snapshot FROM tasks t JOIN task_progress p ON p.task=t.id WHERE t.session=?")?;
    let mut rows = query.query([session])?;
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str()?;
        if let Some(&i) = index.get(id) {
            let item = &mut items[i];
            item.progress = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            if !matches!(item.state.as_str(), "running" | "cancelling") {
                item.progress.close();
            }
        }
    }
    Ok(())
}

pub(super) fn migrate(db: &Transaction) -> Result<()> {
    // Preserve seq and created, including gaps and notice cursors. Task-less
    // MCP events contain a result reference and use a different wire shape.
    let mut cursor = 0_i64;
    let mut query=db.prepare("SELECT seq,task,kind,text,created FROM events WHERE seq>? AND task IS NOT NULL
        AND kind IN ('PlanUpdated','ToolCallStarted','ToolCallUpdated','ToolCallCompleted') ORDER BY seq LIMIT 16")?;
    loop {
        let page = query
            .query_map([cursor], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if page.is_empty() {
            break;
        }
        for (seq, task, kind, text, created) in page {
            let clean = apply(db, &task, &kind, &text, created)?.unwrap_or_else(|| "null".into());
            db.execute("UPDATE events SET text=? WHERE seq=?", params![clean, seq])?;
            cursor = seq;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
