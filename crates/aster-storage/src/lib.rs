mod agents;
mod approvals;
mod checkouts;
pub use checkouts::{Checkout, GitCheckout};
pub(crate) mod bots;
pub(crate) mod cli_history;
mod context;
mod dev_tools;
mod mcp;
pub(crate) mod model_requests;
pub(crate) mod project_config;
pub(crate) mod remote_catalog;
pub(crate) mod routine_schedule;
pub mod schedule;
pub(crate) mod search_count;
pub use mcp::McpServerRow;
mod memory;
pub use context::TurnContext;
mod snapshot;
pub use snapshot::copy_database;
mod artifacts;
mod extensions;
pub use extensions::validate_catalog;
mod file_changes;
pub use file_changes::{StoredFileChange, TurnSnapshot};
mod identity;
mod progress;
mod project_access;
mod projects;
pub use projects::ProjectConfig;
mod questions;
mod sessions;
pub use sessions::TitleCandidate;
mod steering;
mod workflows;
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Approval, Call, Device, Event, Reply, Session, Task};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use uuid::Uuid;

pub const SCHEMA_VERSION: i64 = 28;

/// Opaque per-task bearer token for the local agent tool gateway. Only its
/// SHA-256 digest is ever stored or compared.
pub fn random_agent_token() -> String {
    format!(
        "aster_agent_{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Mutex<(Connection, File)>>,
    changes: watch::Sender<i64>,
    access: watch::Sender<i64>,
    steering: watch::Sender<()>,
    workspaces: Arc<std::sync::RwLock<projects::Workspaces>>,
    project_registry: Arc<tokio::sync::Mutex<()>>,
}

fn session(row: &Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        title: row.get("title")?,
        agent: row.get("agent")?,
        archived: row.get("archived")?,
        project: row.get("project")?,
        worktree: checkouts::decode(row)?.map(Checkout::name),
    })
}
fn task(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        steerable: row.get::<_, bool>("steerable")? && row.get::<_, String>("state")? == "running",
        steering: Vec::new(),
        questions: Vec::new(),
        progress: Default::default(),
        id: row.get("id")?,
        session: row.get("session")?,
        prompt: row.get("prompt")?,
        output: row.get("output")?,
        state: row.get("state")?,
        error: row.get("error")?,
        approval: row.get("approval")?,
        approval_details: None,
        decision: row.get("decision")?,
        files: Vec::new(),
        memories: Vec::new(),
    })
}
fn approval(row: &Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: row.get("id")?,
        session: row.get("session")?,
        kind: row.get("kind")?,
        details: row.get("details")?,
        state: row.get("state")?,
        decision: row.get("decision")?,
    })
}
fn device(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        role: identity::role(row)?,
        kind: row.get("kind")?,
        id: row.get("id")?,
        name: row.get("name")?,
        fingerprint: row.get("fingerprint")?,
        state: row.get("state")?,
        expires: row.get("expires")?,
    })
}
fn get_session(db: &Connection, id: &str) -> Result<Session> {
    Ok(db.query_row(
        "SELECT * FROM sessions WHERE id=? AND deleted=0",
        [id],
        session,
    )?)
}
fn history(db: &Connection, id: &str) -> Result<Vec<Task>> {
    let mut stmt = db.prepare("SELECT * FROM tasks WHERE session=? AND rewound=0 ORDER BY seq")?;
    let mut items = stmt
        .query_map([id], task)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some(active) = items.iter_mut().find(|t| t.steerable) {
        active.steerable = active.approval.is_none()
            && !db
                .prepare("SELECT 1 FROM approvals WHERE task=? AND state='pending'")?
                .exists([&active.id])?;
    }
    for item in items.iter_mut().filter(|t| t.approval.is_some()) {
        item.approval_details = Some(db.query_row(
            "SELECT json_extract(text,'$.details') FROM events
            WHERE session=? AND task=? AND kind='PermissionRequested'
            AND json_extract(text,'$.id')=? ORDER BY seq DESC LIMIT 1",
            params![id, item.id, item.approval],
            |r| r.get(0),
        )?);
    }
    context::hydrate(db, id, &mut items)?;
    questions::hydrate(db, id, &mut items)?;
    progress::hydrate(db, id, &mut items)?;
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
fn create(
    db: &Transaction,
    title: String,
    agent: String,
    project: Option<String>,
    checkout: Option<Checkout>,
) -> Result<Session> {
    validate_title(&title)?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO sessions(id,title,agent,project,checkout) VALUES(?,?,?,?,?)",
        params![
            id,
            title,
            agent,
            project,
            checkout
                .map(|value| serde_json::to_string(&value))
                .transpose()?
        ],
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
    db.execute(
        "UPDATE approvals SET state='interrupted',decision=NULL
         WHERE task=? AND state IN ('pending','approved')",
        [id],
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
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
        )?;
        let tx = db.transaction()?;
        let version = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
        match version {
            0 => tx.execute_batch(include_str!("schema.sql"))?,
            1..=SCHEMA_VERSION => (),
            _ => bail!("unsupported database version"),
        }
        if version < 2 {
            tx.execute_batch(include_str!("migration-v2.sql"))?;
        }
        if version < 3 {
            tx.execute_batch(include_str!("migration-v3.sql"))?;
        }
        if version < 4 {
            tx.execute_batch(include_str!("migration-v4.sql"))?;
        }
        if version < 5 {
            tx.execute_batch(include_str!("migration-v5.sql"))?;
        }
        if version < 6 {
            tx.execute_batch(include_str!("migration-v6.sql"))?;
        }
        if version < 7 {
            tx.execute_batch(include_str!("migration-v7.sql"))?;
        }
        if version < 8 {
            tx.execute_batch(include_str!("migration-v8.sql"))?;
        }
        if version < 9 {
            tx.execute_batch(include_str!("migration-v9.sql"))?;
            ensure!(
                !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
                "invalid migration"
            );
        }
        if version < 10 {
            tx.execute_batch(include_str!("migration-v10.sql"))?;
        }
        if version < 11 {
            tx.execute_batch(include_str!("migration-v11.sql"))?;
        }
        if version < 12 {
            tx.execute_batch(include_str!("migration-v12.sql"))?;
            progress::migrate(&tx)?;
        }
        if version < 13 {
            tx.execute_batch(include_str!("migration-v13.sql"))?;
        }
        if version < 14 {
            tx.execute_batch(include_str!("migration-v14.sql"))?;
        }
        if version < 15 {
            tx.execute_batch(include_str!("migration-v15.sql"))?;
        }
        if version < 16 {
            tx.execute_batch(include_str!("migration-v16.sql"))?;
        }
        if version < 17 {
            tx.execute_batch(include_str!("migration-v17.sql"))?;
        }
        if version < 18 {
            tx.execute_batch(include_str!("migration-v18.sql"))?;
        }
        if version < 19 {
            tx.execute_batch(include_str!("migration-v19.sql"))?;
        }
        if version < 20 {
            tx.execute_batch(include_str!("migration-v20.sql"))?;
        }
        if version < 21 {
            tx.execute_batch(include_str!("migration-v21.sql"))?;
        }
        if version < 22 {
            tx.execute_batch(include_str!("migration-v22.sql"))?;
        }
        if version < 23 {
            tx.execute_batch(include_str!("migration-v23.sql"))?;
        }
        if version < 24 {
            tx.execute_batch(include_str!("migration-v24.sql"))?;
        }
        if version < 25 {
            tx.execute_batch(include_str!("migration-v25.sql"))?;
        }
        if version < 26 {
            tx.execute_batch(include_str!("migration-v26.sql"))?;
        }
        if version < 27 {
            tx.execute_batch(include_str!("migration-v27.sql"))?;
        }
        if version < 28 {
            tx.execute_batch(include_str!("migration-v28.sql"))?;
        }
        tx.execute(
            "UPDATE approvals SET state='interrupted',decision=NULL WHERE kind!='workflow' AND state IN ('pending','approved')",
            [],
        )?;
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
        questions::setup(&db)?;
        Ok(Self {
            inner: Arc::new(Mutex::new((db, lock))),
            changes: watch::channel(0).0,
            access: watch::channel(0).0,
            steering: watch::channel(()).0,
            workspaces: Arc::new(std::sync::RwLock::new(projects::Workspaces::default())),
            project_registry: Arc::new(tokio::sync::Mutex::new(())),
        })
    }
    pub async fn cursor(&self) -> Result<i64> {
        self.transaction(|db| {
            Ok(db.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?)
        })
        .await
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
            let revision: i64 =
                tx.query_row("SELECT coalesce(max(seq),0) FROM audit", [], |r| r.get(0))?;
            tx.commit()?;
            store.access.send_if_modified(|value| {
                let changed = *value != revision;
                *value = revision;
                changed
            });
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
        if let Call::Steer {
            session,
            task,
            id,
            text,
        } = call
        {
            return self.submit_steering(session, task, id, text).await;
        }
        let workspaces = self.workspace_snapshot();
        self.transaction(move |db| {
            workspaces.validate(db, &call)?;
            dispatch(db, call)
        })
        .await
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
                    "WITH busy AS MATERIALIZED (
                    SELECT s.agent,count(*) AS total,sum(a.state='cancelling') AS stopping
                    FROM tasks a JOIN sessions s ON s.id=a.session
                    WHERE a.state IN ('running','cancelling') GROUP BY s.agent
                )
                SELECT q.* FROM tasks q JOIN sessions s ON s.id=q.session
                LEFT JOIN agent_controls c ON c.agent=s.agent
                LEFT JOIN busy b ON b.agent=s.agent
                WHERE q.state='queued' AND q.rewound=0 AND s.paused=0 AND s.deleted=0
                AND coalesce(c.enabled,1)=1 AND coalesce(b.stopping,0)=0
                AND (c.concurrency IS NULL OR coalesce(b.total,0)<c.concurrency)
                AND NOT EXISTS (
                    SELECT 1 FROM tasks a WHERE a.session=q.session
                    AND a.state IN ('running','cancelling')
                ) ORDER BY q.priority DESC,q.seq LIMIT 1",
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
            if progress::is_activity(kind) {
                let now = db.query_row("SELECT unixepoch()", [], |row| row.get(0))?;
                if let Some(clean) = progress::apply(db, &id, kind, &text, now)? {
                    emit(db, &sid, Some(&id), kind, &clean)?;
                }
                Ok(())
            } else {
                emit(db, &sid, Some(&id), kind, &text)
            }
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
    pub async fn create_approval(
        &self,
        session: String,
        kind: String,
        details: String,
        task: Option<String>,
    ) -> Result<Approval> {
        self.transaction(move |db| {
            ensure!(!get_session(db,&session)?.archived,"archived session");
            if let Some(owner) = &task {
                ensure!(db.prepare("SELECT 1 FROM tasks WHERE id=? AND session=? AND state='running'")?
                    .exists(params![owner, session])?, "task no longer running");
            }
            let pending: i64 = db.query_row(
                "SELECT count(*) FROM approvals WHERE session=? AND state IN ('pending','approved')",
                [&session],
                |r| r.get(0),
            )?;
            ensure!(pending < 32, "too many pending file approvals");
            let id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO approvals(id,session,kind,details,task,state) VALUES(?,?,?,?,?,'pending')",
                params![id, session, kind, details, task],
            )?;
            emit(db, &session, task.as_deref(), "PermissionRequested", &serde_json::json!({"id":id,"details":details,"kind":kind}).to_string())?;
            db.query_row("SELECT * FROM approvals WHERE id=?", [id], approval)
                .map_err(Into::into)
        })
        .await
    }
    pub async fn wait_approval(&self, id: String) -> Result<bool> {
        let mut changes = self.subscribe();
        loop {
            let decision = self
                .transaction({
                    let id = id.clone();
                    move |db| {
                        Ok(db
                            .query_row(
                                "SELECT decision FROM approvals WHERE id=? AND state IN ('approved','rejected')",
                                [id],
                                |r| r.get::<_, bool>(0),
                            )
                            .optional()?)
                    }
                })
                .await?;
            if let Some(decision) = decision {
                return Ok(decision);
            }
            changes.changed().await?;
        }
    }
    pub async fn task_state(&self, id: String) -> Result<Option<String>> {
        self.transaction(move |db| {
            Ok(db
                .query_row("SELECT state FROM tasks WHERE id=?", [id], |r| r.get(0))
                .optional()?)
        })
        .await
    }
    async fn approval_answer(&self, id: String) -> Result<Option<Option<bool>>> {
        self.transaction(move |db| {
            let row: Option<(String, Option<bool>)> = db
                .query_row(
                    "SELECT state,decision FROM approvals WHERE id=?",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<bool>>(1)?)),
                )
                .optional()?;
            Ok(match row {
                Some((state, decision)) => match state.as_str() {
                    "approved" => Some(Some(decision.unwrap_or(false))),
                    "rejected" => Some(Some(false)),
                    "interrupted" | "completed" | "failed" => Some(None),
                    _ => None,
                },
                None => Some(None),
            })
        })
        .await
    }
    /// Wait for an approval decision with a deadline. `Some(true)` means
    /// approved, `Some(false)` rejected, and `None` interrupted, missing or
    /// timed out. A still-pending approval is marked interrupted on timeout.
    pub async fn wait_approval_result(
        &self,
        id: String,
        timeout: std::time::Duration,
    ) -> Result<Option<bool>> {
        let mut changes = self.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(answer) = self.approval_answer(id.clone()).await? {
                return Ok(answer);
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, changes.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) | Err(_) => break,
            }
        }
        self.interrupt_approval(id.clone()).await?;
        Ok(self.approval_answer(id).await?.unwrap_or(None))
    }
    pub async fn interrupt_approval(&self, id: String) -> Result<()> {
        self.transaction(move |db| {
            db.execute(
                "UPDATE approvals SET state='interrupted',decision=NULL WHERE id=? AND state='pending'",
                [&id],
            )?;
            Ok(())
        })
        .await
    }
    /// Finish an approval whose kind has no file/git/command event mapping.
    pub async fn finish_approval_plain(&self, id: String, error: Option<String>) -> Result<()> {
        self.transaction(move |db| {
            db.execute(
                "UPDATE approvals SET state=? WHERE id=? AND state='approved'",
                params![
                    if error.is_some() {
                        "failed"
                    } else {
                        "completed"
                    },
                    &id
                ],
            )?;
            Ok(())
        })
        .await
    }
    pub async fn finish_approval(&self, id: String, error: Option<String>) -> Result<()> {
        self.transaction(move |db| {
            let (session, operation, owner): (String, String, Option<String>) = db.query_row(
                "UPDATE approvals SET state=? WHERE id=? AND state='approved'
                 RETURNING session,kind,task",
                params![
                    if error.is_some() {
                        "failed"
                    } else {
                        "completed"
                    },
                    &id
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let kind = match (operation.as_str(), error.is_some()) {
                ("git", false) => "GitChanged",
                ("git", true) => "GitFailed",
                ("command", false) => "CommandCompleted",
                ("command", true) => "CommandFailed",
                (_, true) => "FileWriteFailed",
                (_, false) => "FileWriteCompleted",
            };
            // A turn restore emits each affected path in its snapshot transaction.
            if kind == "FileWriteCompleted"
                && !matches!(operation.as_str(), "turn_restore" | "turn_checkpoint")
            {
                let path: String = db.query_row(
                    "SELECT coalesce(json_extract(details,'$.path'),'') FROM approvals WHERE id=?",
                    [&id],
                    |r| r.get(0),
                )?;
                emit(db, &session, owner.as_deref(), "FileChanged", &path)?;
            }
            emit(
                db,
                &session,
                owner.as_deref(),
                kind,
                &error.unwrap_or_default(),
            )
        })
        .await
    }
    pub async fn pair_start(&self, name: String, fingerprint: String) -> Result<(Device, String)> {
        self.transaction(move |db| {
            ensure!(
                !name.trim().is_empty() && name.len() <= 128,
                "invalid device name"
            );
            ensure!(
                fingerprint.len() == 64 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid certificate fingerprint"
            );
            let id = Uuid::new_v4().to_string();
            let code=identity::code();
            let hash = format!("{:x}", Sha256::digest(format!("{id}:{code}")));
            db.execute(
                "INSERT INTO devices(id,name,fingerprint,state,code_hash,expires)
                 VALUES(?,?,?,'pending',?,unixepoch()+300)
                 ON CONFLICT(fingerprint) DO UPDATE SET id=excluded.id,name=excluded.name,role='operator',
                 state='pending',code_hash=excluded.code_hash,attempts=0,expires=excluded.expires WHERE kind='certificate'",
                params![id, name, fingerprint, hash],
            )?;
            identity::audit(db,"admin","certificate_request",&id)?;
            let device = db.query_row("SELECT * FROM devices WHERE id=?", [id], device)?;
            Ok((device, code))
        })
        .await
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
        Call::Status
        | Call::DevTools { .. }
        | Call::ControlAgent { .. }
        | Call::Steer { .. }
        | Call::AnswerQuestion { .. }
        | Call::DecideAcp { .. }
        | Call::Compose { .. }
        | Call::SubmitWithOptions { .. }
        | Call::TurnChoices { .. }
        | Call::RateLimits { .. }
        | Call::Attachment { .. }
        | Call::Memory { .. }
        | Call::DraftMemory { .. }
        | Call::Extension { .. }
        | Call::Bot { .. }
        | Call::Workflow { .. }
        | Call::Artifact { .. }
        | Call::Workspace { .. }
        | Call::ProjectWorkspace { .. }
        | Call::WorktreeOptions { .. }
        | Call::CreateInWorktree { .. }
        | Call::FindProject { .. }
        | Call::Repo { .. }
        | Call::RegisterProject { .. }
        | Call::UpdateProject { .. }
        | Call::RemoveProject { .. }
        | Call::PairStart { .. } => {
            bail!("requires runtime")
        }
        Call::Board
        | Call::Pin { .. }
        | Call::SetNotice { .. }
        | Call::UsageReport { .. }
        | Call::Search { .. }
        | Call::Rewind { .. }
        | Call::RewindTurns { .. }
        | Call::Redo { .. }
        | Call::RedoTurns { .. }
        | Call::Rewound { .. }
        | Call::ListFileChanges { .. }
        | Call::PauseQueue { .. }
        | Call::Prioritize { .. }
        | Call::EditQueued { .. }
        | Call::Branch { .. }
        | Call::SetSideAgent { .. }
        | Call::Trash
        | Call::Delete { .. }
        | Call::Purge { .. }
        | Call::Restore { .. }
        | Call::Usage { .. }
        | Call::Inbox
        | Call::Later { .. }
        | Call::LaterList
        | Call::MarkRead { .. } => sessions::handle(db, call),
        Call::ProjectAccess { .. } | Call::SetProjectAccess { .. } => {
            project_access::handle(db, call)
        }
        Call::Sessions => {
            let mut stmt =
                db.prepare("SELECT * FROM sessions WHERE deleted=0 ORDER BY rowid DESC")?;
            Ok(Reply::Sessions(
                stmt.query_map([], session)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        Call::Create {
            title,
            agent,
            project,
        } => Ok(Reply::Session(create(db, title, agent, project, None)?)),
        Call::Rename { session, title } => {
            get_session(db, &session)?;
            validate_title(&title)?;
            db.execute(
                "UPDATE sessions SET title=?,title_source='user' WHERE id=?",
                params![title, session],
            )?;
            emit(db, &session, None, "SessionUpdated", &title)?;
            Ok(Reply::Session(get_session(db, &session)?))
        }
        Call::Archive { session, archived } => {
            get_session(db, &session)?;
            if archived {
                sessions::idle(db, &session)?;
                db.execute(
                    "UPDATE routines SET enabled=0,next=NULL,hook_hash=NULL WHERE session=?",
                    [&session],
                )?;
            }
            db.execute(
                "UPDATE sessions SET archived=?1,pinned_seq=CASE WHEN ?1 THEN 0 ELSE pinned_seq END WHERE id=?2",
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
        Call::Fork { session, title } => sessions::fork(db, session, title, None),
        Call::ForkAt {
            session,
            title,
            task,
        } => sessions::fork(db, session, title, Some(task)),
        Call::History { session } => {
            get_session(db, &session)?;
            Ok(Reply::History(history(db, &session)?))
        }
        Call::Submit {
            session,
            id,
            prompt,
        } => context::submit(
            db,
            memory::Scopes {
                session: Some(&session),
                project: "",
            },
            id,
            prompt,
            Vec::new(),
            Vec::new(),
            Default::default(),
        ),
        Call::Cancel { id } => {
            let t = db.query_row("SELECT * FROM tasks WHERE id=?", [&id], task)?;
            match t.state.as_str() {
                "queued" => finish(db, &id, "cancelled", None)?,
                "running" => {
                    db.execute("UPDATE tasks SET state='cancelling',approval=NULL,decision=NULL WHERE id=?", [&id])?;
                    db.execute(
                        "UPDATE approvals SET state='interrupted' WHERE task=? AND state='pending'",
                        [&id],
                    )?;
                    emit(db, &t.session, Some(&id), "CancellationRequested", "")?;
                }
                _ => (),
            }
            Ok(Reply::Ok)
        }
        Call::Decide { id, allow } => {
            if approvals::resolve_agent(db, &id, allow, None)? {
                return Ok(Reply::Ok);
            }
            let sid: String = db.query_row(
                "UPDATE approvals SET decision=?,state=? WHERE id=? AND state='pending'
                 RETURNING session",
                params![allow, if allow { "approved" } else { "rejected" }, id],
                |r| r.get(0),
            )?;
            emit(
                db,
                &sid,
                None,
                "PermissionResolved",
                &format!("{id}:{allow}"),
            )?;
            Ok(Reply::Ok)
        }
        Call::Approvals { session } => {
            get_session(db, &session)?;
            let mut stmt = db.prepare(
                "SELECT * FROM approvals WHERE session=? ORDER BY state='pending' DESC,created DESC,rowid DESC LIMIT 50",
            )?;
            Ok(Reply::Approvals(
                stmt.query_map([session], approval)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        Call::Invite { .. }
        | Call::AuthorizeDevice { .. }
        | Call::DeviceRole { .. }
        | Call::Audit
        | Call::RotateToken => identity::dispatch(db, call),
        Call::Devices => {
            db.execute(
                "UPDATE devices SET state='expired',code_hash=NULL
                 WHERE state='pending' AND expires<=unixepoch()",
                [],
            )?;
            let mut stmt = db.prepare("SELECT * FROM devices ORDER BY created DESC,id DESC")?;
            Ok(Reply::Devices(
                stmt.query_map([], device)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        Call::PairConfirm { id, code } => {
            ensure!(
                code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
                "invalid pairing code"
            );
            let hash = format!("{:x}", Sha256::digest(format!("{id}:{code}")));
            let current = db
                .query_row("SELECT * FROM devices WHERE id=?", [&id], device)
                .optional()?
                .context("unknown pairing request")?;
            ensure!(
                current.kind == "certificate"
                    && current.state == "pending"
                    && current.expires
                        > db.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?,
                "pairing request expired"
            );
            let expected: Option<String> =
                db.query_row("SELECT code_hash FROM devices WHERE id=?", [&id], |r| {
                    r.get(0)
                })?;
            if expected.as_deref() != Some(&hash) {
                db.execute(
                    "UPDATE devices SET attempts=attempts+1,
                     state=CASE WHEN attempts>=4 THEN 'expired' ELSE state END,
                     code_hash=CASE WHEN attempts>=4 THEN NULL ELSE code_hash END
                     WHERE id=? AND state='pending'",
                    [&id],
                )?;
                return Ok(Reply::Device(db.query_row(
                    "SELECT * FROM devices WHERE id=?",
                    [&id],
                    device,
                )?));
            }
            identity::audit(db, "admin", "certificate_approved", &id)?;
            db.execute(
                "UPDATE devices SET state='active',code_hash=NULL,attempts=0,expires=0 WHERE id=? AND state='pending'",
                [&id],
            )?;
            Ok(Reply::Device(db.query_row(
                "SELECT * FROM devices WHERE id=?",
                [id],
                device,
            )?))
        }
        Call::PairRevoke { id } => {
            identity::audit(db, "admin", "revoked", &id)?;
            db.execute(
                "UPDATE devices SET state='revoked',code_hash=NULL WHERE id=? AND state!='revoked'",
                [&id],
            )?;
            Ok(Reply::Device(db.query_row(
                "SELECT * FROM devices WHERE id=?",
                [id],
                device,
            )?))
        }
        Call::Events { session, after, .. } => {
            ensure!(after >= 0, "negative cursor");
            let filter = if session.is_some() {
                "AND session=?2"
            } else {
                ""
            };
            let mut stmt = db.prepare(&format!(
                "SELECT seq,coalesce(session,''),task,kind,text FROM events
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_approval_result_reports_decision_interrupt_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "approvals".into(),
                agent: "test".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let gate = store
            .create_approval(session.id.clone(), "artifact".into(), "{}".into(), None)
            .await
            .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(
            store
                .wait_approval_result(gate.id.clone(), std::time::Duration::from_millis(60))
                .await
                .unwrap(),
            None
        );
        assert!(started.elapsed() >= std::time::Duration::from_millis(50));
        let Reply::Approvals(items) = store
            .call(Call::Approvals {
                session: session.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(items[0].state, "interrupted");

        for allow in [true, false] {
            let gate = store
                .create_approval(session.id.clone(), "memory".into(), "{}".into(), None)
                .await
                .unwrap();
            let waiter = {
                let store = store.clone();
                let id = gate.id.clone();
                tokio::spawn(async move {
                    store
                        .wait_approval_result(id, std::time::Duration::from_secs(5))
                        .await
                })
            };
            store
                .call(Call::Decide {
                    id: gate.id.clone(),
                    allow,
                })
                .await
                .unwrap();
            assert_eq!(waiter.await.unwrap().unwrap(), Some(allow));
            store
                .finish_approval_plain(gate.id.clone(), None)
                .await
                .unwrap();
            let Reply::Approvals(items) = store
                .call(Call::Approvals {
                    session: session.id.clone(),
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(items[0].state, if allow { "completed" } else { "rejected" });
        }

        let gate = store
            .create_approval(session.id.clone(), "artifact".into(), "{}".into(), None)
            .await
            .unwrap();
        store.interrupt_approval(gate.id.clone()).await.unwrap();
        assert_eq!(
            store
                .wait_approval_result(gate.id, std::time::Duration::from_secs(5))
                .await
                .unwrap(),
            None
        );
        assert_eq!(random_agent_token().len(), 12 + 64);
        assert_ne!(random_agent_token(), random_agent_token());
    }

    #[tokio::test]
    async fn migrates_v1_and_interrupts_unfinished_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("aster.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch(include_str!("schema.sql"))
            .unwrap();
        let store = Store::open(&path).unwrap();
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "migration".into(),
                agent: "test".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        store
            .create_approval(session.id.clone(), "file_write".into(), "{}".into(), None)
            .await
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let Reply::Approvals(items) = store
            .call(Call::Approvals {
                session: session.id,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, "interrupted");
        assert_eq!(items[0].decision, None);
    }
}

#[cfg(test)]
mod migration_v25_tests {
    use super::*;

    #[test]
    fn v25_preserves_turn_options_and_allows_mode_only_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v24.db");
        let db = Connection::open(&path).unwrap();
        for migration in [
            include_str!("schema.sql"),
            include_str!("migration-v2.sql"),
            include_str!("migration-v3.sql"),
            include_str!("migration-v4.sql"),
            include_str!("migration-v5.sql"),
            include_str!("migration-v6.sql"),
            include_str!("migration-v7.sql"),
            include_str!("migration-v8.sql"),
            include_str!("migration-v9.sql"),
            include_str!("migration-v10.sql"),
            include_str!("migration-v11.sql"),
            include_str!("migration-v12.sql"),
            include_str!("migration-v13.sql"),
            include_str!("migration-v14.sql"),
            include_str!("migration-v15.sql"),
            include_str!("migration-v16.sql"),
            include_str!("migration-v17.sql"),
            include_str!("migration-v18.sql"),
            include_str!("migration-v19.sql"),
            include_str!("migration-v20.sql"),
            include_str!("migration-v21.sql"),
            include_str!("migration-v22.sql"),
            include_str!("migration-v23.sql"),
            include_str!("migration-v24.sql"),
        ] {
            db.execute_batch(migration).unwrap();
        }
        db.execute_batch(
            "INSERT INTO sessions(id,title,agent) VALUES('s','s','cli');
             INSERT INTO tasks(id,session,agent,prompt,state) VALUES
               ('legacy-task','s','cli','p','completed'),
               ('plan-task','s','cli','p','completed'),
               ('bad-task','s','cli','p','completed'),
               ('empty-options','s','cli','p','completed');",
        )
        .unwrap();
        db.execute(
            "INSERT INTO task_turn_options(task,model,reasoning_effort) VALUES('legacy-task','m1','high')",
            [],
        )
        .unwrap();
        drop(db);

        let _store = Store::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 28);
        let legacy: (Option<String>, Option<String>, Option<String>) = db
            .query_row(
                "SELECT model,reasoning_effort,permission_mode FROM task_turn_options WHERE task='legacy-task'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(legacy, (Some("m1".into()), Some("high".into()), None));
        db.execute(
            "INSERT INTO task_turn_options(task,permission_mode) VALUES('plan-task','plan')",
            [],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO task_turn_options(task,permission_mode) VALUES('bad-task','bogus')",
                [],
            )
            .is_err()
        );
        assert!(
            db.execute(
                "INSERT INTO task_turn_options(task) VALUES('empty-options')",
                [],
            )
            .is_err()
        );
    }
}
