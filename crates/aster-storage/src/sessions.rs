use super::*;
use aster_protocol::{
    BranchKind, Card, Hit, Notice, RewindState, TurnOptions, Usage, UsageDay, UsageReport,
};

pub(super) fn idle(db: &Transaction, sid: &str) -> Result<()> {
    idle_except(db, sid, None)
}

pub(super) fn idle_except(db: &Transaction, sid: &str, approval: Option<&str>) -> Result<()> {
    let busy:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE session=?1 AND state IN('queued','running','cancelling'))
        OR EXISTS(SELECT 1 FROM workflow_runs WHERE session=?1 AND state IN('ready','running','approval','question'))
        OR EXISTS(SELECT 1 FROM approvals WHERE session=?1 AND state IN('pending','approved') AND id IS NOT ?2)",params![sid, approval],|r|r.get(0))?;
    ensure!(!busy, "finish pending tasks and requests first");
    Ok(())
}
pub(super) fn link(
    db: &Transaction,
    parent: &str,
    child: &str,
    origin: &str,
    copy: bool,
) -> Result<()> {
    link_through(db, parent, child, origin, copy, None)
}

fn link_through(
    db: &Transaction,
    parent: &str,
    child: &str,
    origin: &str,
    copy: bool,
    through: Option<i64>,
) -> Result<()> {
    db.execute(
        "UPDATE sessions SET parent=?,origin=? WHERE id=?",
        params![parent, origin, child],
    )?;
    if copy {
        let mut query = db.prepare(
        "SELECT prompt,output,id,agent FROM tasks WHERE session=?1 AND rewound=0 AND state='completed' AND seq<=?2 ORDER BY seq",
        )?;
        let mut rows = query.query(params![parent, through.unwrap_or(i64::MAX)])?;
        while let Some(row) = rows.next()? {
            let id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO tasks(id,session,agent,prompt,output,state) VALUES(?,?,?,?,?,'completed')",
                params![id, child, row.get_ref(3)?, row.get_ref(0)?, row.get_ref(1)?],
            )?;
            let source = row.get_ref(2)?.as_str()?;
            context::copy(db, source, &id)?;
            db.execute(
                "INSERT INTO task_progress(task,snapshot) SELECT ?,snapshot FROM task_progress WHERE task=?",
                params![id, source],
            )?;
            steering::copy_accepted(db, source, &id)?;
        }
    }
    emit(db, parent, None, "SessionLinked", child)?;
    Ok(())
}

pub(super) fn fork(
    db: &Transaction,
    session: String,
    title: String,
    task: Option<String>,
) -> Result<Reply> {
    let original = get_session(db, &session)?;
    // Resolve the boundary in the same transaction as the copy. A stale or foreign
    // turn must never silently fall back to copying the whole conversation.
    let through = task
        .map(|id| {
            db.query_row(
        "SELECT seq FROM tasks WHERE session=?1 AND id=?2 AND state='completed' AND rewound=0",
        params![session,id], |row| row.get::<_,i64>(0)
    )
        })
        .transpose()?;
    let copy = create(
        db,
        title,
        original.agent,
        original.project,
        checkouts::get(db, &session)?,
    )?;
    link_through(db, &session, &copy.id, "fork", true, through)?;
    emit(db, &copy.id, None, "SessionForked", &session)?;
    Ok(Reply::Session(copy))
}

fn board(db: &Transaction) -> Result<Reply> {
    let mut query=db.prepare("SELECT s.*,
        (SELECT count(*) FROM artifacts WHERE session=s.id) artifacts,
        (SELECT count(*) FROM workflow_runs WHERE session=s.id AND state IN ('ready','running','approval','question')) active_workflows,
        NOT EXISTS(SELECT 1 FROM tasks WHERE session=s.id AND state IN ('queued','running','cancelling'))
          AND NOT EXISTS(SELECT 1 FROM workflow_runs WHERE session=s.id AND state IN ('ready','running','approval','question'))
          AND NOT EXISTS(SELECT 1 FROM approvals WHERE session=s.id AND state IN ('pending','approved')) idle,
        (SELECT count(*) FROM workflow_runs WHERE session=s.id AND state='question')
          + (SELECT count(*) FROM task_questions q JOIN tasks t ON t.id=q.task WHERE t.session=s.id AND q.state='pending') questions,
        (SELECT id FROM workflow_runs WHERE session=s.id AND state='question' ORDER BY updated DESC,rowid DESC LIMIT 1) question_run,
        (SELECT count(*) FROM tasks WHERE session=s.id AND rewound=0) turns,
        (SELECT count(*) FROM tasks WHERE session=s.id AND rewound=0 AND state='queued') queued,
        (SELECT count(*) FROM approvals WHERE session=s.id AND state='pending')
          + (SELECT count(*) FROM tasks WHERE session=s.id AND rewound=0 AND approval IS NOT NULL AND decision IS NULL) pending,
        coalesce((SELECT state FROM tasks WHERE session=s.id AND rewound=0 AND state IN ('running','cancelling')),
          (SELECT state FROM tasks WHERE session=s.id AND rewound=0 ORDER BY seq DESC LIMIT 1),'idle') current,
        (SELECT id FROM tasks WHERE session=s.id AND rewound=0 AND state IN ('running','cancelling') ORDER BY seq DESC LIMIT 1) current_task,
        coalesce((SELECT substr(prompt,1,180) FROM tasks WHERE session=s.id AND rewound=0 ORDER BY seq DESC LIMIT 1),'') preview,
        coalesce((SELECT created FROM events WHERE session=s.id ORDER BY seq DESC LIMIT 1),0) updated,
        (SELECT max(seq) FROM events WHERE session=s.id) latest
        FROM sessions s WHERE s.deleted=0 ORDER BY s.pinned_seq DESC,latest DESC")?;
    let cards = query
        .query_map([], |r| {
            Ok(Card {
                session: session(r)?,
                pinned: r.get::<_, i64>("pinned_seq")? > 0,
                questions: r.get("questions")?,
                question_run: r.get("question_run")?,
                artifacts: r.get("artifacts")?,
                active_workflows: r.get("active_workflows")?,
                idle: r.get("idle")?,
                parent: r.get("parent")?,
                origin: r.get("origin")?,
                state: r.get("current")?,
                current_task: r.get("current_task")?,
                turns: r.get("turns")?,
                pending: r.get("pending")?,
                queued: r.get("queued")?,
                preview: r.get("preview")?,
                paused: r.get("paused")?,
                updated: r.get("updated")?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Reply::Board(cards))
}

fn search_snippet(value: &str, words: &[String]) -> Option<String> {
    let normalized = value.to_lowercase();
    let start = normalized.find(&words[0])?;
    if !words[1..].iter().all(|word| normalized.contains(word)) {
        return None;
    }
    // A lowercase expansion (e.g. İ → i + combining dot) can change the
    // number of characters. Count the original characters before the match.
    let offset = if value.is_ascii() {
        start
    } else {
        let mut bytes = 0;
        value
            .chars()
            .take_while(|c| {
                bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
                bytes <= start
            })
            .count()
    };
    Some(
        value
            .chars()
            .skip(offset.saturating_sub(50))
            .take(200)
            .collect(),
    )
}

pub(crate) fn search_hits(
    db: &Transaction,
    query: String,
    archived: bool,
    sid: Option<String>,
    project: Option<String>,
    limit: usize,
) -> Result<Vec<Hit>> {
    ensure!(query.len() <= 512, "invalid search");
    let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    ensure!(!words.is_empty() && words.len() <= 12, "invalid search");
    let mut stmt = db.prepare(
        "SELECT s.*,t.id hit,t.prompt,t.output,
        (SELECT group_concat(g.text,char(10)) FROM steering g WHERE g.task=t.id) AS steering
        FROM tasks t JOIN sessions s ON t.session=s.id
        WHERE t.rewound=0 AND s.deleted=0 AND (?1 OR s.archived=0) AND (?2 IS NULL OR s.id=?2)
          AND (?3 IS NULL OR s.project=?3)
        ORDER BY t.seq DESC",
    )?;
    let mut rows = stmt.query(params![archived, sid, project])?;
    let mut seen = std::collections::HashSet::new();
    let mut hits = Vec::new();
    while let Some(row) = rows.next()? {
        if sid.is_none() && seen.contains(row.get_ref("id")?.as_str()?) {
            continue;
        }
        for field in ["prompt", "steering", "output"] {
            let value = row.get_ref(field)?.as_str_or_null()?.unwrap_or_default();
            if let Some(snippet) = search_snippet(value, &words) {
                let session = session(row)?;
                if sid.is_none() {
                    seen.insert(session.id.clone());
                }
                hits.push(Hit {
                    session,
                    task: row.get("hit")?,
                    source: field.into(),
                    snippet,
                });
                break;
            }
        }
        if hits.len() == limit {
            return Ok(hits);
        }
    }
    // Match titles only after looking through older turns. A matching title
    // on the latest turn must not hide the precise message in that session.
    if sid.is_none() {
        let mut titles = db.prepare(
            "SELECT * FROM sessions WHERE deleted=0 AND (?1 OR archived=0)
             AND (?2 IS NULL OR project=?2) ORDER BY rowid DESC",
        )?;
        let mut rows = titles.query(params![archived, project])?;
        while let Some(row) = rows.next()? {
            if !seen.contains(row.get_ref("id")?.as_str()?)
                && let Some(snippet) = search_snippet(row.get_ref("title")?.as_str()?, &words)
            {
                hits.push(Hit {
                    session: session(row)?,
                    task: None,
                    source: "title".into(),
                    snippet,
                });
                if hits.len() == limit {
                    break;
                }
            }
        }
    }
    Ok(hits)
}

fn set_side_agent(
    db: &Transaction,
    session: String,
    agent: String,
    expected_agent: String,
) -> Result<Reply> {
    let (current, origin, parent, archived, deleted): (String, String, Option<String>, bool, bool) =
        db.query_row(
            "SELECT agent,origin,parent,archived,deleted FROM sessions WHERE id=?",
            [&session],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .context("unknown session")?;
    ensure!(!deleted, "session is deleted");
    ensure!(!archived, "archived");
    ensure!(
        origin == "side" && parent.as_deref().is_some_and(|p| !p.is_empty()),
        "only an existing side chat can switch agents"
    );
    ensure!(
        expected_agent == current,
        "side chat agent changed; refresh before switching"
    );
    if agent == current {
        return Ok(Reply::Session(get_session(db, &session)?));
    }
    ensure!(
        !agent.trim().is_empty() && agent.len() <= 128 && !agent.chars().any(char::is_control),
        "invalid agent"
    );
    idle(db, &session)?;
    let changed = db.execute(
        "UPDATE sessions SET agent=? WHERE id=? AND agent=? AND origin='side'
         AND parent IS NOT NULL AND parent<>'' AND archived=0 AND deleted=0",
        params![agent, session, expected_agent],
    )?;
    ensure!(
        changed == 1,
        "side chat agent changed; refresh before switching"
    );
    // Provider threads encode the old agent and context; never resume them for
    // the new agent, including rows left from an earlier agent.
    db.execute("DELETE FROM native_sessions WHERE session=?", [&session])?;
    emit(db, &session, None, "SessionUpdated", "agent")?;
    Ok(Reply::Session(get_session(db, &session)?))
}

fn rewind_state(db: &Transaction, sid: &str) -> Result<RewindState> {
    let latest = db
        .query_row(
            "SELECT id FROM tasks WHERE session=? AND rewound=0 ORDER BY seq DESC LIMIT 1",
            [sid],
            |row| row.get(0),
        )
        .optional()?;
    let mut redo = db
        .query_row(
            "SELECT * FROM tasks WHERE session=? AND rewound=1 ORDER BY rewind_order DESC,seq DESC LIMIT 1",
            [sid],
            task,
        )
        .optional()?;
    if let Some(task) = &mut redo {
        context::hydrate(db, sid, std::slice::from_mut(task))?;
    }
    let depth: i64 = db.query_row(
        "SELECT count(*) FROM tasks WHERE session=? AND rewound=1",
        [sid],
        |row| row.get(0),
    )?;
    Ok(RewindState {
        session: sid.to_owned(),
        latest,
        redo,
        depth: depth.try_into()?,
    })
}

fn finished_turn(state: &str) -> bool {
    matches!(state, "completed" | "failed" | "cancelled" | "interrupted")
}

fn rewind_turn(db: &Transaction, session: &str, id: &str) -> Result<()> {
    let state: String = db.query_row(
        "SELECT state FROM tasks WHERE id=? AND session=? AND rewound=0",
        params![id, session],
        |row| row.get(0),
    )?;
    ensure!(finished_turn(&state), "only a finished turn can be rewound");
    let changed = db.execute(
        "UPDATE tasks SET rewound=1,rewind_order=(SELECT coalesce(max(rewind_order),0)+1 FROM tasks WHERE session=?1 AND rewound=1)
         WHERE id=?2 AND session=?1 AND rewound=0",
        params![session, id],
    )?;
    ensure!(changed == 1, "conversation changed; refresh history");
    emit(db, session, Some(id), "TurnRewound", "")?;
    Ok(())
}

pub(super) fn rewind(
    db: &Transaction,
    session: String,
    expected: String,
    approval: Option<&str>,
) -> Result<Reply> {
    ensure!(!get_session(db, &session)?.archived, "archived");
    idle_except(db, &session, approval)?;
    let latest: Option<String> = db
        .query_row(
            "SELECT id FROM tasks WHERE session=? AND rewound=0 ORDER BY seq DESC LIMIT 1",
            [&session],
            |row| row.get(0),
        )
        .optional()?;
    ensure!(
        latest.as_deref() == Some(&expected),
        "conversation changed; refresh history"
    );
    rewind_turn(db, &session, &expected)?;
    // Provider threads encode the old context and cannot be rolled back safely.
    db.execute("DELETE FROM native_sessions WHERE session=?", [&session])?;
    Ok(Reply::Rewound(rewind_state(db, &session)?))
}

pub(super) fn rewind_turns(db: &Transaction, session: String, target: String) -> Result<Reply> {
    ensure!(!get_session(db, &session)?.archived, "archived");
    idle(db, &session)?;
    let turn: Option<(i64, String)> = db
        .query_row(
            "SELECT seq,state FROM tasks WHERE id=? AND session=? AND rewound=0",
            params![target, session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (seq, state) = turn.context("turn is no longer in the conversation")?;
    ensure!(finished_turn(&state), "only a finished turn can be rewound");
    let ids = db
        .prepare("SELECT id FROM tasks WHERE session=? AND rewound=0 AND seq>=? ORDER BY seq DESC")?
        .query_map(params![session, seq], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        rewind_turn(db, &session, &id)?;
    }
    // Provider threads encode the old context and cannot be rolled back safely.
    db.execute("DELETE FROM native_sessions WHERE session=?", [&session])?;
    Ok(Reply::Rewound(rewind_state(db, &session)?))
}

pub(super) fn redo(
    db: &Transaction,
    session: String,
    expected: String,
    approval: Option<&str>,
) -> Result<Reply> {
    ensure!(!get_session(db, &session)?.archived, "archived");
    idle_except(db, &session, approval)?;
    let top: Option<String> = db
        .query_row(
            "SELECT id FROM tasks WHERE session=? AND rewound=1 ORDER BY rewind_order DESC,seq DESC LIMIT 1",
            [&session],
            |row| row.get(0),
        )
        .optional()?;
    ensure!(
        top.as_deref() == Some(&expected),
        "rewind stack changed; refresh history"
    );
    let changed = db.execute(
        "UPDATE tasks SET rewound=0,rewind_order=0 WHERE id=? AND session=? AND rewound=1",
        params![expected, session],
    )?;
    ensure!(changed == 1, "rewind stack changed; refresh history");
    emit(db, &session, Some(&expected), "TurnRestored", "")?;
    Ok(Reply::Rewound(rewind_state(db, &session)?))
}

pub(super) fn redo_turns(db: &Transaction, session: String, expected: String) -> Result<Reply> {
    ensure!(!get_session(db, &session)?.archived, "archived");
    idle(db, &session)?;
    let top: Option<String> = db
        .query_row(
            "SELECT id FROM tasks WHERE session=? AND rewound=1 ORDER BY rewind_order DESC,seq DESC LIMIT 1",
            [&session],
            |row| row.get(0),
        )
        .optional()?;
    ensure!(
        top.as_deref() == Some(&expected),
        "rewind stack changed; refresh history"
    );
    let changed = db.execute(
        "UPDATE tasks SET rewound=0,rewind_order=0 WHERE session=? AND rewound=1",
        [&session],
    )?;
    ensure!(changed > 0, "rewind stack changed; refresh history");
    emit(db, &session, Some(&expected), "TurnRestored", "")?;
    Ok(Reply::Rewound(rewind_state(db, &session)?))
}

/// Irreversibly deletes a session subtree and every related database row.
/// Child sessions are removed before their parents so the self-referencing
/// `sessions.parent` FK and all task/session NO ACTION FKs hold at statement end.
/// Must run inside one transaction so any error rolls the entire wipe back.
fn purge_session(db: &Transaction, root: String) -> Result<Reply> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
        [&root],
        |row| row.get(0),
    )?;
    ensure!(exists, "session not found");

    // Breadth-first layers from root down, deduplicated so cycles cannot loop.
    let mut seen = std::collections::BTreeSet::from([root.clone()]);
    let mut levels = vec![vec![root.clone()]];
    for _depth in 0..32 {
        let frontier = levels.last().cloned().unwrap_or_default();
        let mut next = Vec::new();
        for parent_id in frontier {
            let children: Vec<String> = {
                let mut stmt = db.prepare("SELECT id FROM sessions WHERE parent = ?1")?;
                let rows = stmt.query_map([&parent_id], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for child in children {
                if seen.insert(child.clone()) {
                    next.push(child);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        levels.push(next);
    }
    let ids: Vec<String> = levels.into_iter().rev().flatten().collect();
    ensure!(ids.len() <= 512, "too many child sessions to purge at once");
    // Guard everything before touching a single row.
    for sid in &ids {
        idle(db, sid)?;
    }

    // Ordered children-before-parents per session; `?1` is one numbered parameter.
    const DELETE_STEPS: &[&str] = &[
        "DELETE FROM bot_runs WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM model_requests WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM comments WHERE artifact IN (SELECT id FROM artifacts WHERE session = ?1) OR notice_seq IN (SELECT seq FROM events WHERE session = ?1)",
        "DELETE FROM shares WHERE artifact IN (SELECT id FROM artifacts WHERE session = ?1)",
        "DELETE FROM artifact_versions WHERE artifact IN (SELECT id FROM artifacts WHERE session = ?1)",
        "DELETE FROM artifacts WHERE session = ?1",
        "DELETE FROM routine_runs WHERE routine IN (SELECT id FROM routines WHERE session = ?1) OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM routines WHERE session = ?1",
        "UPDATE routines SET last_task = NULL WHERE last_task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM native_sessions WHERE session = ?1 OR last_task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM workflow_steps WHERE run IN (SELECT id FROM workflow_runs WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1))",
        "DELETE FROM workflow_runs WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM tool_results WHERE approval IN (SELECT id FROM approvals WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1))",
        "DELETE FROM approvals WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM steering WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM task_questions WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM usage WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM notice_overrides WHERE seq IN (SELECT seq FROM events WHERE session = ?1)",
        "DELETE FROM notice_snoozes WHERE seq IN (SELECT seq FROM events WHERE session = ?1)",
        "DELETE FROM events WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM task_files WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM task_memories WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM task_progress WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM task_turn_options WHERE task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM file_changes WHERE session = ?1 OR task IN (SELECT id FROM tasks WHERE session = ?1)",
        "DELETE FROM tasks WHERE session = ?1",
        "DELETE FROM bot_sessions WHERE session = ?1",
        "DELETE FROM sessions WHERE id = ?1",
    ];
    for sid in &ids {
        for sql in DELETE_STEPS {
            db.execute(sql, rusqlite::params![sid])?;
        }
    }

    super::identity::audit(db, "local", "session_purged", &root)?;
    // Sessions rows are gone, so a session-scoped event would violate FK/CHECK.
    // A NULL-session AgentControlChanged row advances max(events.seq) and wakes
    // every long-poll subscriber so clients immediately reload the view.
    db.execute(
        "INSERT INTO events(session,kind,text) VALUES(NULL,'AgentControlChanged',?1)",
        [serde_json::json!({ "purgedSession": root, "sessions": ids.len() }).to_string()],
    )?;
    Ok(Reply::Ok)
}

pub(super) fn handle(db: &Transaction, call: Call) -> Result<Reply> {
    match call {
        Call::SetSideAgent {
            session,
            agent,
            expected_agent,
        } => set_side_agent(db, session, agent, expected_agent),
        Call::Rewind { session, task } => rewind(db, session, task, None),
        Call::RewindTurns { session, task } => rewind_turns(db, session, task),
        Call::Redo { session, task } => redo(db, session, task, None),
        Call::RedoTurns { session, task } => redo_turns(db, session, task),
        Call::Rewound { session } => {
            get_session(db, &session)?;
            Ok(Reply::Rewound(rewind_state(db, &session)?))
        }
        Call::ListFileChanges { session, task } => {
            get_session(db, &session)?;
            crate::file_changes::handle(db, session, task)
        }
        Call::Board => board(db),
        Call::Pin { session, pinned } => {
            ensure!(!get_session(db, &session)?.archived, "archived");
            let current: bool = db.query_row(
                "SELECT pinned_seq>0 FROM sessions WHERE id=?",
                [&session],
                |r| r.get(0),
            )?;
            if current != pinned {
                emit(
                    db,
                    &session,
                    None,
                    "SessionUpdated",
                    if pinned { "pinned" } else { "unpinned" },
                )?;
                let seq = if pinned { db.last_insert_rowid() } else { 0 };
                db.execute(
                    "UPDATE sessions SET pinned_seq=? WHERE id=?",
                    params![seq, session],
                )?;
            }
            Ok(Reply::Ok)
        }
        Call::Search {
            query,
            archived,
            session,
            project,
        } => {
            let limit = if session.is_some() { 500 } else { 100 };
            Ok(Reply::Hits(search_hits(
                db, query, archived, session, project, limit,
            )?))
        }
        Call::Branch {
            session,
            agent,
            title,
            kind,
            prompt,
        } => {
            let parent = get_session(db, &session)?;
            ensure!(!parent.archived, "parent is archived");
            let child = create(
                db,
                title,
                agent,
                parent.project,
                checkouts::get(db, &session)?,
            )?;
            let (origin, copy) = match kind {
                BranchKind::Subagent => ("subagent", false),
                BranchKind::Side => ("side", true),
                BranchKind::Handoff => ("handoff", true),
            };
            link(db, &session, &child.id, origin, copy)?;
            if let Some(prompt) = prompt {
                dispatch(
                    db,
                    Call::Submit {
                        session: child.id.clone(),
                        id: Uuid::new_v4().to_string(),
                        prompt,
                    },
                )?;
            }
            Ok(Reply::Session(child))
        }
        Call::PauseQueue { session, paused } => {
            ensure!(!get_session(db, &session)?.archived, "archived");
            db.execute(
                "UPDATE sessions SET paused=? WHERE id=?",
                params![paused, session],
            )?;
            emit(
                db,
                &session,
                None,
                "QueueUpdated",
                if paused { "paused" } else { "resumed" },
            )?;
            Ok(Reply::Ok)
        }
        Call::EditQueued { id, prompt } => {
            ensure!(
                !prompt.trim().is_empty() && prompt.len() <= 65536,
                "invalid prompt"
            );
            let sid: String = db.query_row(
                "UPDATE tasks SET prompt=? WHERE id=? AND state='queued' AND rewound=0 RETURNING session",
                params![prompt, id],
                |r| r.get(0),
            )?;
            emit(db, &sid, Some(&id), "QueueUpdated", "edited")?;
            Ok(Reply::Ok)
        }
        Call::Prioritize { id, interrupt } => {
            let sid:String=db.query_row("UPDATE tasks SET priority=(SELECT coalesce(max(priority),0)+1 FROM tasks WHERE state='queued' AND rewound=0)
                WHERE id=? AND state='queued' AND rewound=0 RETURNING session",[&id],|r|r.get(0))?;
            if interrupt {
                if let Some(running) = db
                    .query_row(
                        "SELECT id FROM tasks WHERE session=? AND state='running'",
                        [&sid],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    dispatch(db, Call::Cancel { id: running })?;
                }
                db.execute("UPDATE sessions SET paused=0 WHERE id=?", [&sid])?;
            }
            emit(
                db,
                &sid,
                Some(&id),
                "QueueUpdated",
                if interrupt { "send_now" } else { "first" },
            )?;
            Ok(Reply::Ok)
        }
        Call::Delete { session } => {
            idle(db, &session)?;
            ensure!(
                get_session(db, &session)?.archived,
                "archive before deletion"
            );
            db.execute(
                "UPDATE sessions SET deleted=1,pinned_seq=0 WHERE id=?",
                [&session],
            )?;
            emit(db, &session, None, "SessionDeleted", "")?;
            Ok(Reply::Ok)
        }
        Call::Purge { session } => purge_session(db, session),
        Call::Trash => {
            let mut q = db.prepare("SELECT * FROM sessions WHERE deleted=1 ORDER BY rowid DESC")?;
            Ok(Reply::Sessions(
                q.query_map([], session)?.collect::<rusqlite::Result<_>>()?,
            ))
        }
        Call::Restore { session } => {
            ensure!(
                db.execute(
                    "UPDATE sessions SET deleted=0,archived=0 WHERE id=? AND deleted=1",
                    [&session]
                )? == 1,
                "not in trash"
            );
            emit(db, &session, None, "SessionUpdated", "restored")?;
            Ok(Reply::Session(get_session(db, &session)?))
        }
        Call::Usage { session, since } => Ok(Reply::Usage(groups(
            db,
            session.as_deref(),
            since,
            i64::MAX,
        )?)),
        Call::UsageReport { session, days } => report(db, session, days),
        _ => bail!("invalid session operation"),
    }
}

fn groups(db: &Transaction, session: Option<&str>, since: i64, before: i64) -> Result<Vec<Usage>> {
    ensure!(since >= 0, "invalid time");
    let mut q=db.prepare("SELECT coalesce(t.agent,s.agent),u.provider,u.model,count(*),sum(u.input),sum(u.cached),sum(u.output),
        CASE WHEN count(cost)=count(*) THEN sum(cost) END FROM usage u JOIN tasks t ON u.task=t.id
        JOIN sessions s ON t.session=s.id WHERE u.created>=?1 AND u.created<?2 AND (?3 IS NULL OR t.session=?3)
        GROUP BY coalesce(t.agent,s.agent),u.provider,u.model ORDER BY sum(u.input)+sum(u.output) DESC,coalesce(t.agent,s.agent),u.provider,u.model")?;
    Ok(q.query_map(params![since, before, session], |r| {
        Ok(Usage {
            agent: r.get(0)?,
            provider: r.get(1)?,
            model: r.get(2)?,
            turns: r.get(3)?,
            input: r.get(4)?,
            cached: r.get(5)?,
            output: r.get(6)?,
            cost_usd: r.get(7)?,
        })
    })?
    .collect::<rusqlite::Result<_>>()?)
}

fn report(db: &Transaction, session: Option<String>, days: u16) -> Result<Reply> {
    ensure!((1..=366).contains(&days), "choose 1 to 366 UTC days");
    if let Some(id) = &session {
        get_session(db, id)?;
    }
    // Compute the time boundary once so both projections stay consistent at midnight.
    let before: i64 = db.query_row("SELECT unixepoch('now','start of day','+1 day')", [], |r| {
        r.get(0)
    })?;
    let since = before - i64::from(days) * 86400;
    let rows = groups(db, session.as_deref(), since, before)?;
    let mut query = db.prepare(
        "WITH RECURSIVE days(day) AS (
        SELECT ?1 UNION ALL SELECT day+86400 FROM days WHERE day+86400 < ?2
    ), sums AS (
        SELECT u.created/86400*86400 AS day,count(*) n,sum(u.input) i,sum(u.cached) c,sum(u.output) o,
               CASE WHEN count(cost)=count(*) THEN sum(cost) END price
        FROM usage u JOIN tasks t ON t.id=u.task
        WHERE u.created>=?1 AND u.created<?2 AND (?3 IS NULL OR t.session=?3) GROUP BY day
    )
    SELECT date(days.day,'unixepoch'),coalesce(n,0),coalesce(i,0),coalesce(c,0),coalesce(o,0),price
    FROM days LEFT JOIN sums USING(day) ORDER BY days.day",
    )?;
    let timeline = query
        .query_map(params![since, before, session], |r| {
            Ok(UsageDay {
                date: r.get(0)?,
                turns: r.get(1)?,
                input: r.get(2)?,
                cached: r.get(3)?,
                output: r.get(4)?,
                cost_usd: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Reply::UsageReport(UsageReport {
        session,
        days,
        rows,
        timeline,
    }))
}

const NOTICE_KINDS: &str =
    "('PermissionRequested','AgentQuestion','TaskCompleted','TaskFailed','TaskInterrupted','FileWriteFailed',
 'FileWriteCompleted','WorkflowCompleted','WorkflowQuestion','WorkflowFailed','ArtifactCommented')";
const MAX_SNOOZE_SECONDS: i64 = 30 * 86400;

fn notice_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Notice> {
    Ok(Notice {
        seq: row.get(0)?,
        session: row.get(1)?,
        title: row.get(2)?,
        kind: row.get(3)?,
        created: row.get(4)?,
        seen: row.get(5)?,
        reference: row.get(6)?,
        version: row.get(7)?,
        waiting: row.get(8)?,
        snooze_until: row.get(9)?,
    })
}

// Inbox and LaterList share this projection so seen, reference, version and
// waiting keep the same meaning wherever a notice is returned.
fn notice_query(condition: &str, order: &str) -> String {
    format!(
        "SELECT e.seq,e.session,s.title,e.kind,e.created,
                    coalesce(o.seen,e.seq<=coalesce(c.last_seq,0)),
                    CASE
                        WHEN e.kind='AgentQuestion' THEN e.text
                        WHEN e.kind='PermissionRequested' THEN json_extract(e.text,'$.id')
                        WHEN e.kind IN ('WorkflowCompleted','WorkflowQuestion','WorkflowFailed','ArtifactCommented') THEN e.text
                    END,
                    (SELECT version FROM comments WHERE notice_seq=e.seq),
                    CASE
                        WHEN e.kind='AgentQuestion' THEN EXISTS(SELECT 1 FROM task_questions q JOIN tasks t ON t.id=q.task WHERE q.id=e.text AND q.state='pending' AND t.state='running')
                        WHEN e.kind='PermissionRequested' THEN (
                            EXISTS(SELECT 1 FROM approvals a WHERE a.id=json_extract(e.text,'$.id') AND a.state='pending')
                            OR EXISTS(SELECT 1 FROM tasks t WHERE t.approval=json_extract(e.text,'$.id') AND t.state='running' AND t.decision IS NULL)
                        )
                        WHEN e.kind='WorkflowQuestion' THEN (
                            EXISTS(SELECT 1 FROM workflow_runs w WHERE w.id=e.text AND w.state='question')
                            AND NOT EXISTS(SELECT 1 FROM events n WHERE n.session=e.session
                                AND n.kind='WorkflowQuestion' AND n.text=e.text AND n.seq>e.seq)
                        )
                        ELSE 0
                    END,
                    CASE WHEN n.until>?2 THEN n.until END
                    FROM events e JOIN sessions s ON e.session=s.id
                    LEFT JOIN read_cursors c ON c.actor=?1
                    LEFT JOIN notice_overrides o ON o.actor=?1 AND o.seq=e.seq
                    LEFT JOIN notice_snoozes n ON n.actor=?1 AND n.seq=e.seq
                    WHERE s.deleted=0 AND e.kind IN {NOTICE_KINDS} AND {condition}
                    ORDER BY {order} LIMIT 100"
    )
}

/// A session's first turn, offered once for an agent-written title while its title is still
/// the provisional first-line fallback.
pub struct TitleCandidate {
    pub session: String,
    pub agent: String,
    pub task: String,
    pub prompt: String,
    pub output: String,
    pub model: Option<String>,
}

impl Store {
    pub async fn title_candidates(&self) -> Result<Vec<TitleCandidate>> {
        self.transaction(move |db| {
            let mut stmt = db.prepare(
                "SELECT s.id,s.agent,t.id,t.prompt,t.output,tto.model FROM sessions s \
                 JOIN tasks t ON t.id=(SELECT id FROM tasks WHERE session=s.id AND rewound=0 ORDER BY seq LIMIT 1) \
                 LEFT JOIN task_turn_options tto ON tto.task=t.id \
                 WHERE s.title_source='fallback' AND s.archived=0 AND s.deleted=0 AND t.state='completed' \
                 ORDER BY t.seq LIMIT 16",
            )?;
            Ok(stmt
                .query_map([], |row| {
                    Ok(TitleCandidate {
                        session: row.get(0)?,
                        agent: row.get(1)?,
                        task: row.get(2)?,
                        prompt: row.get(3)?,
                        output: row.get(4)?,
                        model: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Writes an AI title only while the title is still an unrenamed provisional fallback.
    pub async fn apply_auto_title(&self, session: String, title: String) -> Result<bool> {
        self.transaction(move |db| {
            validate_title(&title)?;
            let changed = db.execute(
                "UPDATE sessions SET title=?1,title_source='written' \
                 WHERE id=?2 AND title_source='fallback' AND archived=0 AND deleted=0",
                params![title, session],
            )?;
            if changed > 0 {
                emit(db, &session, None, "SessionUpdated", &title)?;
            }
            Ok(changed > 0)
        })
        .await
    }

    pub async fn turn_options(&self, task: String) -> Result<TurnOptions> {
        self.transaction(move |db| {
            Ok(db
                .query_row(
                    "SELECT model,reasoning_effort,permission_mode FROM task_turn_options WHERE task=?",
                    [&task],
                    |row| {
                        let mode: Option<String> = row.get(2)?;
                        Ok(TurnOptions {
                            model: row.get(0)?,
                            reasoning_effort: row.get(1)?,
                            permission_mode: mode
                                .as_deref()
                                .and_then(aster_protocol::PermissionMode::parse),
                        })
                    },
                )
                .optional()?
                .unwrap_or_default())
        })
        .await
    }

    pub async fn inbox(&self, actor: String, call: Call) -> Result<Reply> {
        self.transaction(move |db| match call {
            Call::Inbox => {
                let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                db.execute(
                    "DELETE FROM notice_snoozes WHERE actor=? AND until<=?",
                    params![actor, now],
                )?;
                let mut query = db.prepare(&notice_query(
                    "(n.until IS NULL OR n.until<=?2)",
                    "e.seq DESC",
                ))?;
                Ok(Reply::Inbox(
                    query
                        .query_map(params![actor, now], notice_row)?
                        .collect::<rusqlite::Result<_>>()?,
                ))
            }
            Call::LaterList => {
                let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                db.execute(
                    "DELETE FROM notice_snoozes WHERE actor=? AND until<=?",
                    params![actor, now],
                )?;
                let mut query = db.prepare(&notice_query("n.until>?2", "n.until ASC,e.seq DESC"))?;
                Ok(Reply::Snoozed(
                    query
                        .query_map(params![actor, now], notice_row)?
                        .collect::<rusqlite::Result<_>>()?,
                ))
            }
            Call::Later { seq, until } => {
                ensure!(db.prepare(&format!("SELECT 1 FROM events e JOIN sessions s ON e.session=s.id
                    WHERE s.deleted=0 AND e.seq=? AND e.kind IN {NOTICE_KINDS}"))?.exists([seq])?,"unknown notice");
                match until {
                    Some(until) => {
                        let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                        ensure!(
                            until > now && until <= now + MAX_SNOOZE_SECONDS,
                            "invalid snooze time"
                        );
                        db.execute(
                            "INSERT INTO notice_snoozes(actor,seq,until,created) VALUES(?,?,?,?)
                             ON CONFLICT(actor,seq) DO UPDATE SET until=excluded.until,created=excluded.created",
                            params![actor, seq, until, now],
                        )?;
                    }
                    None => {
                        db.execute(
                            "DELETE FROM notice_snoozes WHERE actor=? AND seq=?",
                            params![actor, seq],
                        )?;
                    }
                }
                Ok(Reply::Ok)
            }
            Call::SetNotice {seq,seen} => {
                ensure!(db.prepare(&format!("SELECT 1 FROM events e JOIN sessions s ON e.session=s.id
                    WHERE s.deleted=0 AND e.seq=? AND e.kind IN {NOTICE_KINDS}"))?.exists([seq])?,"unknown notice");
                let through:i64=db.query_row("SELECT coalesce((SELECT last_seq FROM read_cursors WHERE actor=?),0)",
                    [&actor], |r|r.get(0))?;
                if (seq<=through)==seen {
                    db.execute("DELETE FROM notice_overrides WHERE actor=? AND seq=?",params![actor,seq])?;
                } else {
                    db.execute("INSERT INTO notice_overrides VALUES(?,?,?) ON CONFLICT(actor,seq) DO UPDATE SET seen=excluded.seen",
                        params![actor,seq,seen])?;
                }
                Ok(Reply::Ok)
            }
            Call::MarkRead { through } => {
                let last:i64=db.query_row("SELECT coalesce(max(seq),0) FROM events",[],|r|r.get(0))?;
                ensure!((0..=last).contains(&through),"invalid cursor");
                db.execute("INSERT INTO read_cursors VALUES(?,?) ON CONFLICT(actor) DO UPDATE SET last_seq=max(last_seq,excluded.last_seq)",params![actor,through])?;
                db.execute("DELETE FROM notice_overrides WHERE actor=? AND seq<=?",params![actor,through])?;
                Ok(Reply::Ok)
            }
            _=>bail!("invalid inbox operation"),
        }).await
    }
    pub async fn record_usage(&self, task: &Task, usage: Usage) -> Result<()> {
        let task = task.clone();
        let tid = task.id.clone();
        let sid = task.session.clone();
        self.transaction(move|db|{
            ensure!([usage.input,usage.output,usage.cached].iter().all(|n|(0..=100_000_000_000).contains(n))
                && usage.cost_usd.is_none_or(|n|n.is_finite() && n>=0.),"invalid usage data");
            db.execute("INSERT OR REPLACE INTO usage(task,provider,model,input,cached,output,cost) VALUES(?,?,?,?,?,?,?)",
                params![tid,usage.provider,usage.model,usage.input,usage.cached,usage.output,usage.cost_usd])?;
            crate::model_requests::record_turn_usage(db, &task, &usage)?;
            emit(db,&sid,Some(&tid),"UsageUpdated",&serde_json::to_string(&usage)?)?;
            Ok(())
        }).await
    }
    pub async fn native_session(&self, sid: String, adapter: String) -> Result<Option<String>> {
        self.transaction(move|db|Ok(db.query_row(
            "DELETE FROM native_sessions WHERE session=? AND adapter=? AND EXISTS(SELECT 1 FROM tasks WHERE id=last_task AND state='completed') RETURNING external_id",
            params![sid,adapter],|r|r.get(0)).optional()?)).await
    }
    pub async fn remember_session(
        &self,
        t: &Task,
        adapter: String,
        external: String,
    ) -> Result<()> {
        let task = t.id.clone();
        let sid = t.session.clone();
        self.transaction(move |db| {
            ensure!(
                !external.is_empty() && external.len() <= 1024,
                "invalid remote session"
            );
            db.execute(
                "INSERT OR REPLACE INTO native_sessions SELECT ?,?,?,?4
                 WHERE EXISTS(SELECT 1 FROM tasks WHERE id=?4 AND state='running')",
                params![sid, adapter, external, task],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests;
