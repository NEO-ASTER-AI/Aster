use crate::{Store, emit};
use anyhow::{Context, Result, ensure};
use aster_protocol::{FileChange, FileChangeDirection};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

const RETAIN_PER_SESSION: i64 = 32;

#[derive(Debug, Clone)]
pub struct StoredFileChange {
    pub id: String,
    pub session: String,
    pub task: Option<String>,
    pub root: String,
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub side: u8,
    pub created: i64,
}

/// The retained rows alone cannot tell whether the start of a turn expired.
/// Count the original, task-bound events in the same read transaction.
pub struct TurnSnapshot {
    pub records: Vec<StoredFileChange>,
    pub recorded: usize,
    pub revision: i64,
}

fn turn_revision(
    db: &rusqlite::Transaction<'_>,
    session: &str,
    task: &str,
    approval: Option<&str>,
) -> Result<i64> {
    ensure!(
        !crate::get_session(db, session)?.archived,
        "archived session"
    );
    crate::sessions::idle_except(db, session, approval)?;
    ensure!(
        db.prepare(
            "SELECT 1 FROM tasks WHERE id=? AND session=?
                    AND state IN('completed','failed','interrupted','cancelled')"
        )?
        .exists(params![task, session])?,
        "a completed turn in this session is required"
    );
    if let Some(id) = approval {
        ensure!(
            db.prepare(
                "SELECT 1 FROM approvals WHERE id=? AND session=?
                        AND kind IN ('turn_restore','turn_checkpoint') AND state='approved' AND decision=1"
            )?
            .exists(params![id, session])?,
            "turn restore was not approved"
        );
    }
    Ok(db.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE session=?
         AND kind IN('FileChangeRecorded','FileChangeRestored')",
        [session],
        |row| row.get(0),
    )?)
}

fn digest(data: Option<&[u8]>) -> Option<String> {
    data.map(|data| format!("{:x}", Sha256::digest(data)))
}

fn public(change: &StoredFileChange) -> FileChange {
    FileChange {
        id: change.id.clone(),
        task: change.task.clone(),
        path: change.path.clone(),
        before_sha256: digest(change.before.as_deref()),
        after_sha256: digest(change.after.as_deref()),
        side: change.side,
        created: change.created,
    }
}

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredFileChange> {
    Ok(StoredFileChange {
        id: row.get("id")?,
        session: row.get("session")?,
        task: row.get("task")?,
        root: row.get("root")?,
        path: row.get("path")?,
        before: row.get("before")?,
        after: row.get("after")?,
        side: row.get("side")?,
        created: row.get("created")?,
    })
}

impl Store {
    pub async fn turn_snapshot(
        &self,
        session: String,
        task: String,
        approval: Option<String>,
    ) -> Result<TurnSnapshot> {
        self.transaction(move |db| {
            let revision = turn_revision(db, &session, &task, approval.as_deref())?;
            let recorded = db.query_row(
                "SELECT count(*) FROM events WHERE session=? AND task=? AND kind='FileChangeRecorded'",
                params![session, task],
                |row| row.get::<_, i64>(0),
            )?.try_into()?;
            let records = db
                .prepare("SELECT * FROM file_changes WHERE session=? AND task=? ORDER BY rowid")?
                .query_map(params![session, task], row)?
                .collect::<rusqlite::Result<_>>()?;
            Ok(TurnSnapshot { records, recorded, revision })
        }).await
    }

    /// Apply staged files only after verifying that the reviewed generation is
    /// still current. The returned filesystem guard compensates on SQL failure.
    pub async fn restore_turn<T: Send + 'static>(
        &self,
        session: String,
        task: String,
        approval: String,
        revision: i64,
        direction: FileChangeDirection,
        apply: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.transaction(move |db| {
            ensure!(
                revision == turn_revision(db, &session, &task, Some(&approval))?,
                "turn snapshot changed"
            );
            // Scope comes from the approved request. Moving the history inside
            // this transaction keeps a failed file installation from consuming
            // the redo stack or invalidating a native agent thread.
            let combined: bool = db.query_row(
                "SELECT kind='turn_checkpoint' FROM approvals WHERE id=?",
                [&approval],
                |r| r.get(0),
            )?;
            if combined {
                let move_turn = match direction {
                    FileChangeDirection::Undo => crate::sessions::rewind,
                    FileChangeDirection::Redo => crate::sessions::redo,
                };
                move_turn(db, session.clone(), task.clone(), Some(&approval))?;
            }
            let side = u8::from(direction == FileChangeDirection::Redo);
            let paths = db
                .prepare(
                    "UPDATE file_changes SET side=?1 WHERE session=?2 AND task=?3
                          AND side<>?1 RETURNING path",
                )?
                .query_map(params![side, session, task], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
            ensure!(!paths.is_empty(), "no changes to restore");
            for path in paths {
                emit(db, &session, None, "FileChangeRestored", &path)?;
                emit(db, &session, None, "FileChanged", &path)?;
            }
            apply()
        })
        .await
    }

    pub async fn record_file_change(
        &self,
        session: String,
        task: Option<String>,
        root: String,
        path: String,
        before: Option<Vec<u8>>,
        after: Option<Vec<u8>>,
    ) -> Result<()> {
        if before == after {
            return Ok(());
        }
        ensure!(
            before.as_ref().is_none_or(|data| data.len() <= 1_048_576)
                && after.as_ref().is_none_or(|data| data.len() <= 1_048_576),
            "file change exceeds snapshot limit"
        );
        let id = uuid::Uuid::new_v4().to_string();
        self.transaction(move |db| {
            if let Some(task) = &task {
                let owner: String = db.query_row("SELECT session FROM tasks WHERE id=?", [task], |row| row.get(0))?;
                ensure!(owner == session, "file change task belongs to another session");
            }
            let created = db.query_row("SELECT unixepoch()", [], |row| row.get::<_, i64>(0))?;
            db.execute(
                "INSERT INTO file_changes(id,session,task,root,path,before,after,side,created)
                 VALUES(?,?,?,?,?,?,?,1,?)",
                params![id, session, task, root, path, before, after, created],
            )?;
            db.execute(
                "DELETE FROM file_changes WHERE session=? AND id NOT IN
                 (SELECT id FROM file_changes WHERE session=? ORDER BY created DESC,rowid DESC LIMIT ?)",
                params![session, session, RETAIN_PER_SESSION],
            )?;
            emit(db, &session, task.as_deref(), "FileChangeRecorded", &path)?;
            Ok(())
        })
        .await
    }

    pub async fn file_change(&self, id: String) -> Result<StoredFileChange> {
        self.transaction(move |db| {
            db.query_row("SELECT * FROM file_changes WHERE id=?", [id], row)
                .optional()?
                .context("file change not found")
        })
        .await
    }

    pub async fn set_file_change_side(
        &self,
        id: String,
        session: String,
        expected: u8,
        side: u8,
    ) -> Result<()> {
        ensure!(
            expected != side && expected <= 1 && side <= 1,
            "invalid file change side"
        );
        self.transaction(move |db| {
            let path: String = db.query_row(
                "UPDATE file_changes SET side=? WHERE id=? AND session=? AND side=? RETURNING path",
                params![side, id, session, expected],
                |row| row.get(0),
            )?;
            emit(db, &session, None, "FileChangeRestored", &path)
        })
        .await
    }
}

pub(super) fn handle(
    db: &rusqlite::Transaction<'_>,
    session: String,
    task: Option<String>,
) -> Result<aster_protocol::Reply> {
    let mut statement = db.prepare(
        "SELECT * FROM file_changes WHERE session=? AND (? IS NULL OR task=?)
         ORDER BY created DESC,rowid DESC LIMIT ?",
    )?;
    let rows = statement.query_map(
        params![
            session,
            task.as_deref(),
            task.as_deref(),
            RETAIN_PER_SESSION
        ],
        row,
    )?;
    let changes = rows
        .map(|item| item.map(|change| public(&change)))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(aster_protocol::Reply::FileChanges(changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Call, Reply};
    use rusqlite::Connection;

    async fn session(store: &Store) -> Result<String> {
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "file changes".into(),
                agent: "tool".into(),
                project: None,
            })
            .await?
        else {
            panic!()
        };
        Ok(session.id)
    }

    #[tokio::test]
    async fn snapshots_are_private_bounded_and_side_changes_are_compare_and_swap() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("db"))?;
        let session = session(&store).await?;
        for index in 0..33 {
            store
                .record_file_change(
                    session.clone(),
                    None,
                    "/workspace".into(),
                    format!("file-{index}.txt"),
                    None,
                    Some(format!("private-{index}").into_bytes()),
                )
                .await?;
        }
        let Reply::FileChanges(changes) = store
            .call(Call::ListFileChanges {
                session,
                task: None,
            })
            .await?
        else {
            panic!()
        };
        assert_eq!(changes.len(), RETAIN_PER_SESSION as usize);
        assert!(changes.iter().all(|change| change.side == 1));
        let id = changes[0].id.clone();
        let stored = store.file_change(id.clone()).await?;
        assert_eq!(stored.after.as_deref(), Some(b"private-32".as_slice()));
        assert_eq!(stored.before, None);
        store
            .set_file_change_side(id.clone(), stored.session.clone(), 1, 0)
            .await?;
        assert!(
            store
                .set_file_change_side(id, stored.session, 1, 0)
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn v17_databases_upgrade_to_current_schema_without_losing_registered_projects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Connection::open(&path)?;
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
        ] {
            db.execute_batch(migration)?;
        }
        drop(db);
        let _store = Store::open(&path)?;
        let db = Connection::open(path)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        assert_eq!(version, crate::SCHEMA_VERSION);
        let registered: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='registered_projects')",
            [],
            |row| row.get(0),
        )?;
        assert!(registered);
        Ok(())
    }
}
