use super::*;
use aster_protocol::{Memory, MemoryAction, MemoryRef, MemoryScope};

pub(super) struct Scopes<'a> {
    pub session: Option<&'a str>,
    pub project: &'a str,
}

fn memory(row: &Row<'_>) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: row.get("id")?,
        revision: row.get("revision")?,
        scope: match row.get::<_, String>("scope")?.as_str() {
            "host" => MemoryScope::Host,
            "project" => MemoryScope::Project,
            "session" => MemoryScope::Session,
            _ => return Err(rusqlite::Error::InvalidQuery),
        },
        title: row.get("title")?,
        text: row.get("text")?,
        deleted: row.get("deleted")?,
        updated: row.get("updated")?,
    })
}

const VISIBLE: &str = "SELECT v.*,m.scope FROM memories m JOIN memory_versions v
 ON m.id=v.id AND m.latest=v.revision
 WHERE ((m.scope='host' AND m.owner='') OR (m.scope='session' AND m.owner=?1)
 OR (m.scope='project' AND m.owner=?2))";

impl Scopes<'_> {
    pub fn get(&self, db: &Transaction, id: &str) -> Result<Memory> {
        Ok(db.query_row(
            &format!("{VISIBLE} AND m.id=?3"),
            params![self.session, self.project, id],
            memory,
        )?)
    }
    fn require_scope(&self, scope: MemoryScope) -> Result<()> {
        ensure!(
            scope != MemoryScope::Session || self.session.is_some(),
            "session memory is unavailable before the session is created"
        );
        Ok(())
    }
    fn key(&self, scope: MemoryScope) -> Result<(&'static str, &str)> {
        Ok(match scope {
            MemoryScope::Session => (
                "session",
                self.session
                    .ok_or_else(|| anyhow::anyhow!("session memory is unavailable"))?,
            ),
            MemoryScope::Project => ("project", self.project),
            MemoryScope::Host => ("host", ""),
        })
    }
    fn current(
        &self,
        db: &Transaction,
        scope: MemoryScope,
        expected: &MemoryRef,
    ) -> Result<Memory> {
        self.require_scope(scope)?;
        let note = self.get(db, &expected.id)?;
        ensure!(
            note.scope == scope && note.revision == expected.revision,
            "scope or revision conflict"
        );
        Ok(note)
    }
    pub fn handle(&self, db: &Transaction, actor: &str, action: MemoryAction) -> Result<Reply> {
        use MemoryAction::*;
        let (scope, id, revision, title, text, deleted, audit) = match action {
            List { query, deleted } => {
                ensure!(query.len() <= 512, "search too long");
                let query = query.to_lowercase();
                let words: Vec<_> = query.split_whitespace().collect();
                let mut stmt = db.prepare(&format!(
                    "{VISIBLE} AND v.deleted=?3 ORDER BY v.updated DESC,v.rowid DESC"
                ))?;
                let mut rows = stmt.query(params![self.session, self.project, deleted])?;
                let mut notes = Vec::new();
                while let Some(row) = rows.next()? {
                    let note = memory(row)?;
                    let haystack = format!("{}\n{}", note.title, note.text).to_lowercase();
                    if words.iter().all(|word| haystack.contains(word)) {
                        notes.push(note);
                        if notes.len() >= 200 {
                            break;
                        }
                    }
                }
                return Ok(Reply::Memories(notes));
            }
            Get { id } => return Ok(Reply::Memory(self.get(db, &id)?)),
            Save {
                scope,
                previous,
                title,
                text,
            } => {
                self.require_scope(scope)?;
                aster_context::validate_memory(&title, &text)?;
                let (id, revision) = match previous {
                    Some(reference) => {
                        let old = self.current(db, scope, &reference)?;
                        ensure!(!old.deleted, "restore the note before editing");
                        (old.id, old.revision + 1)
                    }
                    None => {
                        let id = Uuid::new_v4().to_string();
                        let (scope, key) = self.key(scope)?;
                        db.execute(
                            "INSERT INTO memories(id,scope,owner,latest) VALUES(?,?,?,1)",
                            params![id, scope, key],
                        )?;
                        (id, 1)
                    }
                };
                (scope, id, revision, title, text, false, "memory_save")
            }
            Remove { scope, previous } => {
                let old = self.current(db, scope, &previous)?;
                ensure!(!old.deleted, "already removed");
                (
                    scope,
                    old.id,
                    old.revision + 1,
                    old.title,
                    old.text,
                    true,
                    "memory_remove",
                )
            }
            Undo { scope, previous } => {
                let old = self.current(db, scope, &previous)?;
                let (title, text, deleted) = db.query_row(
                    "SELECT title,text,deleted FROM memory_versions WHERE id=? AND revision=?",
                    params![old.id, old.revision - 1],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
                (
                    scope,
                    old.id,
                    old.revision + 1,
                    title,
                    text,
                    deleted,
                    "memory_undo",
                )
            }
        };
        db.execute(
            "INSERT INTO memory_versions(id,revision,title,text,deleted) VALUES(?,?,?,?,?)",
            params![id, revision, title, text, deleted],
        )?;
        db.execute(
            "UPDATE memories SET latest=? WHERE id=?",
            params![revision, id],
        )?;
        identity::audit(db, actor, audit, &id)?;
        if let Some(session) = self.session {
            emit(db, session, None, "MemoryChanged", self.key(scope)?.0)?;
        }
        Ok(Reply::Memory(self.get(db, &id)?))
    }
}

pub(super) fn pinned(db: &Transaction, task: &str) -> Result<Vec<Memory>> {
    let mut stmt = db.prepare(
        "SELECT v.*,m.scope FROM task_memories t
        JOIN memory_versions v ON t.id=v.id AND t.revision=v.revision
        JOIN memories m ON m.id=v.id WHERE t.task=? ORDER BY t.position",
    )?;
    Ok(stmt
        .query_map([task], memory)?
        .collect::<rusqlite::Result<_>>()?)
}
