use anyhow::{Result, bail, ensure};
use aster_protocol::{Call, Event, Reply, Session, Task};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use std::{
    fs::File,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(Clone)]
pub struct Store {
    inner: Arc<Mutex<(Connection, File)>>,
    changes: watch::Sender<i64>,
}

fn session(row: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        title: row.get("title")?,
        agent: row.get("agent")?,
        archived: row.get("archived")?,
    })
}
fn task(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get("id")?,
        session: row.get("session")?,
        prompt: row.get("prompt")?,
        output: row.get("output")?,
        state: row.get("state")?,
        error: row.get("error")?,
        approval: row.get("approval")?,
        approval_details: None,
    })
}
fn get_session(db: &Connection, id: &str) -> Result<Session> {
    Ok(db.query_row("SELECT * FROM sessions WHERE id=?", [id], session)?)
}
fn history(db: &Connection, id: &str) -> Result<Vec<Task>> {
    let mut stmt = db.prepare("SELECT * FROM tasks WHERE session=? ORDER BY seq")?;
    let mut items = stmt
        .query_map([id], task)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for item in items.iter_mut().filter(|t| t.approval.is_some()) {
        item.approval_details = Some(db.query_row(
            "SELECT json_extract(text,'$.details') FROM events
            WHERE session=? AND task=? AND kind='PermissionRequested'
            ORDER BY seq DESC LIMIT 1",
            params![id, item.id],
            |r| r.get(0),
        )?);
    }
    Ok(items)
}
fn emit(db: &Transaction, sid: &str, id: Option<&str>, kind: &str, text: &str) -> Result<()> {
    db.execute(
        "INSERT INTO events(session,task,kind,text) VALUES(?,?,?,?)",
        params![sid, id, kind, text],
    )?;
    Ok(())
}
fn validate_title(title: &str) -> Result<()> {
    ensure!(
        !title.trim().is_empty() && title.len() <= 512,
        "invalid title"
    );
    Ok(())
}
fn create(db: &Transaction, title: String, agent: String) -> Result<Session> {
    validate_title(&title)?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO sessions(id,title,agent) VALUES(?,?,?)",
        params![id, title, agent],
    )?;
    emit(db, &id, None, "SessionCreated", &title)?;
    get_session(db, &id)
}
fn finish(db: &Transaction, id: &str, state: &str, error: Option<&str>) -> Result<()> {
    let (sid, old): (String, String) =
        db.query_row("SELECT session,state FROM tasks WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let state = if old == "cancelling" {
        "cancelled"
    } else {
        state
    };
    let error = if state == "cancelled" { None } else { error };
    db.execute(
        "UPDATE tasks SET state=?,error=?,approval=NULL,decision=NULL WHERE id=?",
        params![state, error, id],
    )?;
    if old != "queued" {
        emit(db, &sid, Some(id), "AgentStopped", state)?;
    }
    let kind = match state {
        "completed" => "TaskCompleted",
        "cancelled" => "TaskCancelled",
        "interrupted" => "TaskInterrupted",
        _ => "TaskFailed",
    };
    emit(db, &sid, Some(id), kind, error.unwrap_or_default())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut lock_path = path.as_os_str().to_owned();
        lock_path.push(".lock");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path)?;
        lock.try_lock()?;
        let mut db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        let tx = db.transaction()?;
        match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
            0 => tx.execute_batch(include_str!("schema.sql"))?,
            1 => (),
            _ => bail!("unsupported database version"),
        }
        let interrupted = tx
            .prepare("SELECT id FROM tasks WHERE state IN ('running','cancelling')")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in interrupted {
            finish(
                &tx,
                &id,
                "interrupted",
                Some("server restarted; check external side effects"),
            )?;
        }
        tx.commit()?;
        Ok(Self {
            inner: Arc::new(Mutex::new((db, lock))),
            changes: watch::channel(0).0,
        })
    }
    pub fn subscribe(&self) -> watch::Receiver<i64> {
        self.changes.subscribe()
    }
    async fn transaction<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Transaction) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = store
                .inner
                .lock()
                .map_err(|_| anyhow::anyhow!("storage lock poisoned"))?;
            let tx = guard.0.transaction()?;
            let result = f(&tx)?;
            let seq: i64 =
                tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
            tx.commit()?;
            store.changes.send_if_modified(|value| {
                let changed = *value != seq;
                *value = seq;
                changed
            });
            Ok(result)
        })
        .await?
    }
    pub async fn call(&self, call: Call) -> Result<Reply> {
        self.transaction(move |db| dispatch(db, call)).await
    }

    pub async fn workspace(&self, session: String) -> Result<Session> {
        self.transaction(move |db| {
            let value = get_session(db, &session)?;
            ensure!(!value.archived, "archived session");
            Ok(value)
        })
        .await
    }

    pub async fn terminal_event(
        &self,
        session: String,
        kind: &'static str,
        text: String,
    ) -> Result<()> {
        self.transaction(move |db| emit(db, &session, None, kind, &text))
            .await
    }

    pub async fn claim(&self) -> Result<Option<(Session, Task, Vec<Task>)>> {
        self.transaction(|db| {
            let next = db
                .query_row(
                    "SELECT * FROM tasks q
                WHERE q.state='queued' AND NOT EXISTS (
                    SELECT 1 FROM tasks a WHERE a.session=q.session
                    AND a.state IN ('running','cancelling')
                ) ORDER BY seq LIMIT 1",
                    [],
                    task,
                )
                .optional()?;
            let Some(mut t) = next else { return Ok(None) };
            let session = get_session(db, &t.session)?;
            db.execute("UPDATE tasks SET state='running' WHERE id=?", [&t.id])?;
            t.state = "running".into();
            let past = history(db, &t.session)?
                .into_iter()
                .filter(|t| t.state == "completed")
                .collect();
            Ok(Some((session, t, past)))
        })
        .await
    }
    pub async fn event(&self, t: &Task, kind: &'static str, text: String) -> Result<()> {
        let id = t.id.clone();
        let sid = t.session.clone();
        self.transaction(move |db| {
            if kind == "MessageDelta" {
                db.execute(
                    "UPDATE tasks SET output=output || ? WHERE id=?",
                    params![text, id],
                )?;
            }
            emit(db, &sid, Some(&id), kind, &text)
        })
        .await
    }
    pub async fn cancelled(&self, id: String) -> Result<bool> {
        self.transaction(move |db| {
            Ok(db.query_row(
                "SELECT state='cancelling' FROM tasks WHERE id=?",
                [id],
                |r| r.get(0),
            )?)
        })
        .await
    }
    pub async fn approve(&self, t: &Task, details: String) -> Result<bool> {
        let tid = t.id.clone();
        let sid = t.session.clone();
        let id = Uuid::new_v4().to_string();
        let mut changes = self.subscribe();
        self.transaction(move |db| {
            db.execute(
                "UPDATE tasks SET approval=?,decision=NULL WHERE id=?",
                params![id, tid],
            )?;
            let payload = serde_json::json!({"id":id,"details":details});
            emit(
                db,
                &sid,
                Some(&tid),
                "PermissionRequested",
                &payload.to_string(),
            )
        })
        .await?;
        loop {
            let tid = t.id.clone();
            let decision = self
                .transaction(move |db| {
                    let answer: Option<bool> =
                        db.query_row("SELECT decision FROM tasks WHERE id=?", [&tid], |r| {
                            r.get(0)
                        })?;
                    if answer.is_some() {
                        db.execute(
                            "UPDATE tasks SET approval=NULL,decision=NULL WHERE id=?",
                            [tid],
                        )?;
                    }
                    Ok(answer)
                })
                .await?;
            if let Some(answer) = decision {
                return Ok(answer);
            }
            changes.changed().await?;
        }
    }
    pub async fn complete(&self, id: String, error: Option<String>) -> Result<()> {
        self.transaction(move |db| {
            finish(
                db,
                &id,
                if error.is_some() {
                    "failed"
                } else {
                    "completed"
                },
                error.as_deref(),
            )
        })
        .await
    }
}

fn dispatch(db: &Transaction, call: Call) -> Result<Reply> {
    match call {
        Call::Status | Call::Workspace { .. } => bail!("requires runtime"),
        Call::Sessions => {
            let mut stmt = db.prepare("SELECT * FROM sessions ORDER BY rowid DESC")?;
            Ok(Reply::Sessions(
                stmt.query_map([], session)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        Call::Create { title, agent } => Ok(Reply::Session(create(db, title, agent)?)),
        Call::Rename { session, title } => {
            validate_title(&title)?;
            db.execute(
                "UPDATE sessions SET title=? WHERE id=?",
                params![title, session],
            )?;
            emit(db, &session, None, "SessionUpdated", &title)?;
            Ok(Reply::Session(get_session(db, &session)?))
        }
        Call::Archive { session, archived } => {
            db.execute(
                "UPDATE sessions SET archived=? WHERE id=?",
                params![archived, session],
            )?;
            emit(
                db,
                &session,
                None,
                "SessionUpdated",
                if archived { "archived" } else { "restored" },
            )?;
            Ok(Reply::Session(get_session(db, &session)?))
        }
        Call::Fork { session, title } => {
            let original = get_session(db, &session)?;
            let copy = create(db, title, original.agent)?;
            for t in history(db, &session)?
                .into_iter()
                .filter(|t| t.state == "completed")
            {
                let id = Uuid::new_v4().to_string();
                db.execute(
                    "INSERT INTO tasks(id,session,prompt,output,state)
                    VALUES(?,?,?,?,'completed')",
                    params![id, copy.id, t.prompt, t.output],
                )?;
            }
            emit(db, &copy.id, None, "SessionForked", &session)?;
            Ok(Reply::Session(copy))
        }
        Call::History { session } => {
            get_session(db, &session)?;
            Ok(Reply::History(history(db, &session)?))
        }
        Call::Submit {
            session,
            id,
            prompt,
        } => {
            ensure!(
                Uuid::parse_str(&id)?.to_string() == id
                    && !prompt.trim().is_empty()
                    && prompt.len() <= 65536,
                "invalid prompt or id"
            );
            if let Some(t) = db
                .query_row("SELECT * FROM tasks WHERE id=?", [&id], task)
                .optional()?
            {
                ensure!(
                    t.session == session && t.prompt == prompt,
                    "request id conflict"
                );
                return Ok(Reply::Task(t));
            }
            ensure!(!get_session(db, &session)?.archived, "archived");
            db.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES(?,?,?,'queued')",
                params![id, session, prompt],
            )?;
            emit(db, &session, Some(&id), "MessageCreated", &prompt)?;
            Ok(Reply::Task(db.query_row(
                "SELECT * FROM tasks WHERE id=?",
                [&id],
                task,
            )?))
        }
        Call::Cancel { id } => {
            let t = db.query_row("SELECT * FROM tasks WHERE id=?", [&id], task)?;
            match t.state.as_str() {
                "queued" => finish(db, &id, "cancelled", None)?,
                "running" => {
                    db.execute("UPDATE tasks SET state='cancelling' WHERE id=?", [&id])?;
                    emit(db, &t.session, Some(&id), "CancellationRequested", "")?;
                }
                _ => (),
            }
            Ok(Reply::Ok)
        }
        Call::Decide { id, allow } => {
            let (sid, tid): (String, String) = db.query_row(
                "UPDATE tasks SET decision=?
                WHERE approval=? AND state='running' AND decision IS NULL RETURNING session,id",
                params![allow, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            emit(
                db,
                &sid,
                Some(&tid),
                "PermissionResolved",
                &format!("{id}:{allow}"),
            )?;
            Ok(Reply::Ok)
        }
        Call::Events { session, after, .. } => {
            ensure!(after >= 0, "negative cursor");
            let filter = if session.is_some() {
                "AND session=?2"
            } else {
                ""
            };
            let mut stmt = db.prepare(&format!(
                "SELECT seq,session,task,kind,text FROM events
                WHERE seq>?1 {filter} ORDER BY seq LIMIT 128"
            ))?;
            stmt.raw_bind_parameter(1, after)?;
            if let Some(sid) = session {
                stmt.raw_bind_parameter(2, sid)?;
            }
            let mut rows = stmt.raw_query();
            let mut items = Vec::new();
            while let Some(r) = rows.next()? {
                items.push(Event {
                    seq: r.get(0)?,
                    session: r.get(1)?,
                    task: r.get(2)?,
                    kind: r.get(3)?,
                    text: r.get(4)?,
                });
            }
            Ok(Reply::Events(items))
        }
    }
}
