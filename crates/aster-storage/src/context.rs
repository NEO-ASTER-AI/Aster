use super::*;
use crate::memory::Scopes;
use aster_context::CheckedFile;
use aster_protocol::{Attachment, MAX_MEMORIES, Memory, MemoryRef};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashMap;

pub struct TurnContext {
    pub files: Vec<CheckedFile>,
    pub notes: Vec<Memory>,
}

fn attachment(row: &Row<'_>) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        name: row.get("name")?,
        mime: row.get("mime")?,
        bytes: row.get::<_, u32>("bytes")? as usize,
        sha256: row.get("sha256")?,
    })
}

pub(super) fn hydrate(db: &Connection, sid: &str, items: &mut [Task]) -> Result<()> {
    let mut tasks: HashMap<_, _> = items.iter_mut().map(|t| (t.id.clone(), t)).collect();
    let mut query = db.prepare_cached(
        "SELECT g.task,g.id,g.text,g.state FROM tasks t JOIN steering g ON t.id=g.task
         WHERE t.session=? ORDER BY g.task,g.seq",
    )?;
    let mut rows = query.query([sid])?;
    while let Some(row) = rows.next()? {
        if let Some(task) = tasks.get_mut(row.get_ref(0)?.as_str()?) {
            task.steering.push(aster_protocol::Steering {
                id: row.get(1)?,
                text: row.get(2)?,
                state: row.get(3)?,
            });
        }
    }
    let mut query=db.prepare_cached("SELECT f.task,f.name,f.sha256,b.mime,length(b.data) AS bytes FROM tasks t
       JOIN task_files f ON t.id=f.task JOIN attachment_blobs b ON f.sha256=b.sha256 WHERE t.session=? ORDER BY f.task,f.position")?;
    let mut rows = query.query([sid])?;
    while let Some(row) = rows.next()? {
        if let Some(task) = tasks.get_mut(row.get_ref(0)?.as_str()?) {
            task.files.push(attachment(row)?);
        }
    }
    let mut query = db.prepare_cached(
        "SELECT m.task,m.id,m.revision FROM tasks t JOIN task_memories m ON t.id=m.task
          WHERE t.session=? ORDER BY m.task,m.position",
    )?;
    let mut rows = query.query([sid])?;
    while let Some(row) = rows.next()? {
        if let Some(task) = tasks.get_mut(row.get_ref(0)?.as_str()?) {
            task.memories.push(MemoryRef {
                id: row.get(1)?,
                revision: row.get(2)?,
            });
        }
    }
    Ok(())
}

fn file(row: &Row<'_>) -> rusqlite::Result<CheckedFile> {
    Ok(CheckedFile {
        info: attachment(row)?,
        data: row.get("data")?,
    })
}

fn verify(file: &CheckedFile) -> Result<()> {
    ensure!(
        aster_context::digest(&file.data) == file.info.sha256,
        "attachment integrity failure"
    );
    Ok(())
}

const DATA: &str = "SELECT f.name,f.sha256,b.mime,length(b.data) AS bytes,b.data FROM task_files f
    JOIN attachment_blobs b ON f.sha256=b.sha256 WHERE f.task=?1";

pub(super) fn submit(
    db: &Transaction,
    scopes: Scopes<'_>,
    id: String,
    prompt: String,
    files: Vec<CheckedFile>,
    memories: Vec<MemoryRef>,
    options: aster_protocol::TurnOptions,
) -> Result<Reply> {
    let sid = scopes.session.context("session is required")?;
    ensure!(
        Uuid::parse_str(&id)?.to_string() == id
            && !prompt.trim().is_empty()
            && prompt.len() <= 65536
            && memories.len() <= MAX_MEMORIES,
        "invalid prompt, id or note count"
    );
    let session = get_session(db, sid)?;
    if let Some(mut t) = db
        .query_row("SELECT * FROM tasks WHERE id=?", [&id], task)
        .optional()?
    {
        let rewound: i64 = db.query_row("SELECT rewound FROM tasks WHERE id=?", [&id], |row| {
            row.get(0)
        })?;
        ensure!(
            rewound == 0,
            "request id belongs to a hidden conversation branch"
        );
        ensure!(
            t.session == sid && t.prompt == prompt,
            "request id conflict"
        );
        hydrate(db, sid, std::slice::from_mut(&mut t))?;
        ensure!(
            t.files.iter().eq(files.iter().map(|f| &f.info)) && t.memories == memories,
            "request context conflict"
        );
        ensure!(
            stored_options(db, &id)? == options,
            "request turn options conflict"
        );
        return Ok(Reply::Task(t));
    }
    ensure!(!session.archived, "archived");
    // A new conversation branch permanently closes the old redo stack while
    // retaining its task rows, attachment blobs, usage and audit events.
    db.execute(
        "UPDATE tasks SET rewound=2,rewind_order=0 WHERE session=? AND rewound=1",
        [sid],
    )?;
    db.execute(
        "INSERT INTO tasks(id,session,agent,prompt,state) VALUES(?,?,?,?,'queued')",
        params![id, sid, session.agent, prompt],
    )?;
    // Desktop names an untitled draft from the first line of its first prompt (64 chars).
    // Only that provisional title may be replaced by an AI title; any other or renamed title stays.
    let first_line: String = prompt
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(64)
        .collect();
    if !first_line.is_empty() && session.title == first_line {
        db.execute(
            "UPDATE sessions SET title_source='fallback' WHERE id=?1 AND title_source='user' \
             AND origin='user' AND parent IS NULL \
             AND NOT EXISTS(SELECT 1 FROM tasks WHERE session=?1 AND id<>?2)",
            params![sid, id],
        )?;
    }
    let mut t = db.query_row("SELECT * FROM tasks WHERE id=?", [&id], task)?;
    for (position, file) in files.into_iter().enumerate() {
        let info = file.info;
        db.execute("INSERT INTO attachment_blobs(sha256,mime,data) VALUES(?,?,?) ON CONFLICT(sha256) DO NOTHING",
            params![info.sha256,info.mime,file.data])?;
        db.execute(
            "INSERT INTO task_files(task,position,name,sha256) VALUES(?,?,?,?)",
            params![id, position as i64, info.name, info.sha256],
        )?;
        t.files.push(info);
    }
    for (position, reference) in memories.iter().enumerate() {
        let note = scopes.get(db, &reference.id)?;
        ensure!(
            !note.deleted && note.revision == reference.revision,
            "memory changed, review before sending"
        );
        db.execute(
            "INSERT INTO task_memories(task,position,id,revision) VALUES(?,?,?,?)",
            params![id, position as i64, reference.id, reference.revision],
        )?;
    }
    if options.model.is_some()
        || options.reasoning_effort.is_some()
        || options.permission_mode.is_some()
    {
        db.execute(
            "INSERT INTO task_turn_options(task,model,reasoning_effort,permission_mode) VALUES(?,?,?,?)",
            params![
                id,
                options.model,
                options.reasoning_effort,
                options.permission_mode.map(|mode| mode.as_str())
            ],
        )?;
    }
    t.memories = memories;
    emit(db, sid, Some(&id), "MessageCreated", &prompt)?;
    Ok(Reply::Task(t))
}

fn stored_options(db: &Connection, task: &str) -> Result<aster_protocol::TurnOptions> {
    let row = db
        .query_row(
            "SELECT model,reasoning_effort,permission_mode FROM task_turn_options WHERE task=?",
            [task],
            |row| {
                let mode: Option<String> = row.get(2)?;
                Ok(aster_protocol::TurnOptions {
                    model: row.get(0)?,
                    reasoning_effort: row.get(1)?,
                    permission_mode: mode
                        .as_deref()
                        .and_then(aster_protocol::PermissionMode::parse),
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_default())
}

pub(super) fn copy(db: &Transaction, from: &str, to: &str) -> Result<()> {
    db.execute(
        "INSERT INTO task_files SELECT ?,position,name,sha256 FROM task_files WHERE task=?",
        params![to, from],
    )?;
    db.execute(
        "INSERT INTO task_memories SELECT ?,position,id,revision FROM task_memories WHERE task=?",
        params![to, from],
    )?;
    Ok(())
}

impl Store {
    pub async fn context_call(&self, actor: String, call: Call) -> Result<Reply> {
        self.context_call_checked(actor, call, None).await
    }

    pub async fn context_call_checked(
        &self,
        actor: String,
        mut call: Call,
        expected_agent: Option<String>,
    ) -> Result<Reply> {
        static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let files = if let Call::Compose { files, .. } | Call::SubmitWithOptions { files, .. } =
            &mut call
        {
            let files = std::mem::take(files);
            // Keep untrusted image work bounded and outside of the SQLite lock.
            let permit = DECODERS.acquire().await?;
            tokio::task::spawn_blocking(move || {
                let _guard = permit;
                aster_context::check(files)
            })
            .await??
        } else {
            Vec::new()
        };
        let workspaces = self.workspace_snapshot();
        self.transaction(move|db|{
            match call {
                Call::DraftMemory{agent,project,action}=>{
                    let root=workspaces.root_for(&agent,project.as_deref())?;
                    let default_project=root.to_str().context("invalid project directory")?;
                    let project_key=project.as_deref().map(|id| format!("project:{id}"));
                    let scopes=Scopes{
                        session:None,
                        project:project_key.as_deref().unwrap_or(default_project),
                    };
                    scopes.handle(db,&actor,action)
                }
                call=>{
                    let sid=match &call{
                        Call::Memory{session,..}|Call::Compose{session,..}|Call::SubmitWithOptions{session,..}|Call::Attachment{session,..}=>session,
                        _=>bail!("expected context request"),
                    };
                    let s=get_session(db,sid)?;
                    if let Some(expected) = &expected_agent {
                        ensure!(
                            &s.agent == expected,
                            "session agent changed; refresh before sending"
                        );
                    }
                    let project = s.project.as_ref().map(|id| format!("project:{id}"));
                    let root = workspaces.root(&s)?;
                    let default_project = root.to_str().context("invalid project directory")?;
                    let project_scope = project.as_deref().unwrap_or(default_project);
                    let scopes = || -> Result<Scopes<'_>> {
                        Ok(Scopes {
                            session: Some(&s.id),
                            project: project_scope,
                        })
                    };
                    match call {
                        Call::Compose{id,prompt,memories,..}=>submit(db,scopes()?,id,prompt,files,memories,Default::default()),
                        Call::SubmitWithOptions{id,prompt,memories,options,..}=>submit(db,scopes()?,id,prompt,files,memories,options),
                        Call::Memory{action,..}=>scopes()?.handle(db,&actor,action),
                        Call::Attachment{task,index,..}=>{
                            let item=db.query_row(&format!("{DATA} AND f.position=?2 AND EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND session=?3)"),
                                params![task,index,s.id],file)?;
                            verify(&item)?;
                            identity::audit(db,&actor,"attachment_read",&task)?;
                            Ok(Reply::Download{base64:STANDARD.encode(item.data),sha256:item.info.sha256})
                        }
                        _=>bail!("expected context request"),
                    }
                }
            }
        }).await
    }
    pub async fn turn_context(&self, id: String) -> Result<TurnContext> {
        self.transaction(move |db| {
            let mut stmt = db.prepare(&format!("{DATA} ORDER BY f.position"))?;
            let files = stmt
                .query_map([&id], file)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for item in &files {
                verify(item)?;
            }
            Ok(TurnContext {
                files,
                notes: memory::pinned(db, &id)?,
            })
        })
        .await
    }
}
