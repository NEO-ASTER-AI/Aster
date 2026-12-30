//! Agent-wide admission, cancellation, audit and queue changes share the
//! transaction boundary of the session scheduler.
use super::*;
use aster_protocol::{AgentAction, AgentInfo, AgentState};
use std::collections::BTreeMap;

fn read_controls(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentState> {
    Ok(AgentState {
        enabled: row.get(0)?,
        concurrency: row.get(1)?,
        revision: row.get(2)?,
        ..AgentState::default()
    })
}

fn initial() -> AgentState {
    AgentState {
        enabled: true,
        ..AgentState::default()
    }
}

// Query each aggregate once, even when the host has many profiles. All
// counts and the event cursor refer to the same database snapshot.
fn populate(db: &Connection, agents: &mut [AgentInfo], workers: u16) -> Result<()> {
    let mut states = BTreeMap::new();
    for spec in agents {
        states.insert(spec.name.as_str(), spec.runtime.insert(initial()));
    }
    let mut controls =
        db.prepare("SELECT enabled,concurrency,revision,agent FROM agent_controls")?;
    let mut rows = controls.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(state) = states.get_mut(row.get_ref(3)?.as_str()?) {
            **state = read_controls(row)?;
        }
    }
    for state in states.values_mut() {
        state.workers = workers;
    }
    let mut sessions = db.prepare(
        "SELECT agent,count(*) FROM sessions WHERE deleted=0 AND archived=0 GROUP BY agent",
    )?;
    let mut rows = sessions.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(state) = states.get_mut(row.get_ref(0)?.as_str()?) {
            state.sessions = row.get(1)?;
        }
    }
    let mut queued = db.prepare(
        "SELECT s.agent,count(*) FROM tasks t JOIN sessions s ON t.session=s.id
         WHERE t.state='queued' GROUP BY s.agent",
    )?;
    let mut rows = queued.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(state) = states.get_mut(row.get_ref(0)?.as_str()?) {
            state.queued = row.get(1)?;
        }
    }
    let mut tasks = db.prepare(
        "SELECT s.agent,t.id,t.state='cancelling',(t.approval IS NOT NULL AND t.decision IS NULL) +
            (SELECT count(*) FROM approvals a WHERE a.task=t.id AND a.state='pending')
         FROM tasks t JOIN sessions s ON t.session=s.id
         WHERE t.state IN ('running','cancelling') ORDER BY t.id",
    )?;
    let mut rows = tasks.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(state) = states.get_mut(row.get_ref(0)?.as_str()?) {
            state.active.push(row.get(1)?);
            state.cancelling += row.get::<_, i64>(2)?;
            state.approvals += row.get::<_, i64>(3)?;
        }
    }
    Ok(())
}

fn interrupt(db: &Transaction, agent: &str, confirmed: &[String]) -> Result<()> {
    ensure!(confirmed.len() <= 64, "too many active turns");
    let mut expected = confirmed.to_vec();
    expected.sort();
    let current = db
        .prepare(
            "SELECT t.id FROM tasks t JOIN sessions s ON s.id=t.session
         WHERE s.agent=? AND t.state IN ('running','cancelling') ORDER BY t.id",
        )?
        .query_map([agent], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(current == expected, "active task list changed");
    for id in current {
        dispatch(db, Call::Cancel { id })?;
    }
    Ok(())
}

fn apply(
    db: &Transaction,
    agent: &str,
    state: &mut AgentState,
    action: AgentAction,
    workers: u16,
) -> Result<&'static str> {
    Ok(match action {
        AgentAction::Drain => {
            state.enabled = false;
            "agent_drain"
        }
        AgentAction::Resume => {
            state.enabled = true;
            "agent_resume"
        }
        AgentAction::Limit { concurrency } => {
            ensure!(
                concurrency.is_none_or(|n| (1..=workers).contains(&n)),
                "invalid agent concurrency"
            );
            state.concurrency = concurrency;
            "agent_limit"
        }
        AgentAction::Stop { active } => {
            interrupt(db, agent, &active)?;
            state.enabled = false;
            "agent_stop"
        }
        AgentAction::Restart { active } => {
            interrupt(db, agent, &active)?;
            db.execute(
                "DELETE FROM native_sessions WHERE session IN
                    (SELECT id FROM sessions WHERE agent=?)",
                [agent],
            )?;
            state.enabled = true;
            "agent_restart"
        }
    })
}

impl Store {
    pub async fn agent_snapshot(
        &self,
        mut agents: Vec<AgentInfo>,
        workers: u16,
    ) -> Result<(i64, Vec<AgentInfo>)> {
        self.transaction(move |db| {
            let cursor =
                db.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
            populate(db, &mut agents, workers)?;
            Ok((cursor, agents))
        })
        .await
    }

    pub async fn control_agent(
        &self,
        actor: String,
        agent: String,
        revision: i64,
        action: AgentAction,
        workers: u16,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            let mut state = db.query_row(
                "SELECT enabled,concurrency,revision FROM agent_controls WHERE agent=?",
                [&agent], read_controls,
            ).optional()?.unwrap_or_else(initial);
            ensure!(state.revision == revision, "agent controls changed");
            let name = apply(db, &agent, &mut state, action, workers)?;
            db.execute(
                "INSERT INTO agent_controls(agent,enabled,concurrency,revision) VALUES(?,?,?,1)
                 ON CONFLICT(agent) DO UPDATE SET enabled=excluded.enabled,concurrency=excluded.concurrency,
                 revision=agent_controls.revision+1",
                params![agent,state.enabled,state.concurrency],
            )?;
            identity::audit(db, &actor, name, &agent)?;
            let detail = serde_json::json!({
                "agent": agent,
                "revision":revision+1,
                "enabled":state.enabled,
                "concurrency":state.concurrency
            });
            db.execute(
                "INSERT INTO events(session,kind,text) VALUES(NULL,'AgentControlChanged',?)",
                [detail.to_string()],
            )?;
            Ok(Reply::Ok)
        }).await
    }
}

#[cfg(test)]
mod tests;
