//! Provider payloads are untrusted. Both live events and migrated history pass
//! through the same allowlist before they reach a client or a task snapshot.
use super::*;
use aster_protocol::{ActivityState as State, PlanStep, Progress, ToolActivity};
use serde_json::Value;
use std::collections::HashMap;

const PLAN_LIMIT: usize = 64;
const TOOL_LIMIT: usize = 32;
const LINE_LIMIT: usize = 280;

pub(super) fn is_activity(kind: &str) -> bool {
    matches!(
        kind,
        "PlanUpdated" | "ToolCallStarted" | "ToolCallUpdated" | "ToolCallCompleted"
    )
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
    // A tool title, argument or command can expose arbitrary workspace data.
    // Only retain known tool types and Claude's built-in tool identifiers.
    let label = value["kind"].as_str().or(value["type"].as_str());
    let name = if label.is_none() && value.get("sessionUpdate").is_none() {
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
    let kind = match label.or(name).unwrap_or_default() {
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
    (kind, name.map(str::to_owned))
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
            id,
            kind: kind.into(),
            name,
            state: next,
            started: (event == "ToolCallStarted").then_some(now),
            updated: now,
        });
        progress.tools.last()?
    };
    serde_json::to_string(row).ok()
}

fn fold(progress: &mut Progress, id: &str, kind: &str, value: &Value, now: i64) -> Option<String> {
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
