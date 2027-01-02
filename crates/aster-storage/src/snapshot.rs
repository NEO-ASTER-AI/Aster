//! Online SQLite copies with offline, fail-closed recovery into a new location.
use super::*;
use rusqlite::{
    OpenFlags,
    backup::{Backup, StepResult},
};
use std::time::{Duration, Instant};

fn verify(db: &Connection) -> Result<()> {
    let schema: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    ensure!(
        matches!(schema, 6..=SCHEMA_VERSION),
        "expected Aster database version 6 through {SCHEMA_VERSION}, found {schema}"
    );
    let tables:i64=db.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions','tasks','events','approvals','native_sessions','devices','invitations','shares','workflows','workflow_runs','artifacts','audit','routines','skills','tool_results','registered_projects','file_changes','project_access','notice_snoozes','mcp_servers','remote_packages','project_configs','model_requests','bots','bot_sessions','bot_memories','bot_runs','bot_webhooks')",[],|row|row.get(0))?;
    ensure!(
        tables
            == if schema >= 24 {
                28
            } else if schema >= 23 {
                20
            } else if schema >= 21 {
                19
            } else if schema >= 19 {
                18
            } else if schema >= 18 {
                17
            } else if schema >= 17 {
                16
            } else {
                15
            },
        "missing Aster tables"
    );
    if schema >= 27 {
        db.prepare("SELECT own_workspace FROM bot_sessions LIMIT 0")?;
    }
    if schema >= 28 {
        db.prepare("SELECT title_source FROM sessions LIMIT 0")?;
    }
    if schema >= 15 {
        db.prepare("SELECT rewound,rewind_order FROM tasks LIMIT 0")?;
    }
    if schema >= 16 {
        db.prepare("SELECT task,model,reasoning_effort FROM task_turn_options LIMIT 0")?;
    }
    if schema >= 17 {
        db.prepare("SELECT id,title,agents FROM registered_projects LIMIT 0")?;
    }
    if schema >= 18 {
        db.prepare(
            "SELECT id,session,task,root,path,before,after,side,created FROM file_changes LIMIT 0",
        )?;
    }
    if schema >= 19 {
        db.prepare("SELECT project,read_files,write_files,git_read,git_write,terminal FROM project_access LIMIT 0")?;
    }
    if schema >= 20 {
        db.prepare("SELECT source FROM skills LIMIT 0")?;
    }
    if schema >= 21 {
        db.prepare("SELECT actor,seq,until,created FROM notice_snoozes LIMIT 0")?;
    }
    if schema >= 22 {
        db.prepare("SELECT agent FROM tasks LIMIT 0")?;
        ensure!(
            !db.prepare("SELECT 1 FROM tasks WHERE agent IS NULL LIMIT 1")?
                .exists([])?,
            "missing task agent attribution"
        );
    }
    if schema >= 23 {
        db.prepare("SELECT name,spec,created FROM mcp_servers LIMIT 0")?;
    }
    if schema >= 24 {
        db.prepare("SELECT schedule,bot FROM routines LIMIT 0")?;
        db.prepare("SELECT approval_required,approved_revision,approved_hash,approved_by,approved_at FROM workflows LIMIT 0")?;
        db.prepare(
            "SELECT name,version,manifest,digest,origin_url,fetched FROM remote_packages LIMIT 0",
        )?;
        db.prepare("SELECT project,body,updated FROM project_configs LIMIT 0")?;
        db.prepare("SELECT id,session,task,granularity,provider,model,status,http_status,duration_ms,input,cached,output,reasoning,system_prompt,messages_json,tools_json,error,created FROM model_requests LIMIT 0")?;
        db.prepare("SELECT id,name,alias,role_md,avatar,agent,model,workspace,status,settings,created,updated FROM bots LIMIT 0")?;
        db.prepare("SELECT bot,session,kind,created FROM bot_sessions LIMIT 0")?;
        db.prepare("SELECT id,bot,key,body,previous,revision,updated FROM bot_memories LIMIT 0")?;
        db.prepare("SELECT id,bot,session,task,source,prompt,created FROM bot_runs LIMIT 0")?;
        db.prepare("SELECT bot,hash,last_hook FROM bot_webhooks LIMIT 0")?;
    }
    if schema >= 25 {
        db.prepare("SELECT permission_mode FROM task_turn_options LIMIT 0")?;
    }
    if schema >= 14 {
        db.prepare("SELECT checkout FROM sessions LIMIT 0")?;
    }
    if schema >= 13 {
        db.prepare("SELECT id,root FROM project_roots LIMIT 0")?;
        db.prepare("SELECT project FROM sessions LIMIT 0")?;
    }
    if schema >= 12 {
        let mut query = db.prepare("SELECT snapshot FROM task_progress")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let _: aster_protocol::Progress = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
        }
    }
    if schema >= 11 {
        db.prepare("SELECT id,task,form,state FROM task_questions LIMIT 0")?;
        ensure!(
            db.prepare(
                "SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='close_questions'"
            )?
            .exists([])?,
            "missing question cleanup"
        );
    }
    if schema >= 10 {
        db.prepare("SELECT task,text,state FROM steering LIMIT 0")?;
        db.prepare("SELECT steerable FROM tasks LIMIT 0")?;
        ensure!(
            db.prepare(
                "SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='close_steering'"
            )?
            .exists([])?,
            "missing steering cleanup"
        );
    }
    if schema >= 9 {
        db.prepare("SELECT agent,enabled,concurrency,revision FROM agent_controls LIMIT 0")?;
    }
    if schema >= 8 {
        db.prepare("SELECT actor,seq,seen FROM notice_overrides LIMIT 0")?;
        db.prepare("SELECT notice_seq FROM comments LIMIT 0")?;
        db.prepare("SELECT pinned_seq FROM sessions LIMIT 0")?;
    }
    if schema >= 7 {
        let extra:i64=db.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('attachment_blobs','task_files','memories','memory_versions','task_memories')",[],|row|row.get(0))?;
        ensure!(extra == 5, "missing context tables");
        let mut blobs = db.prepare("SELECT sha256,data FROM attachment_blobs")?;
        let mut rows = blobs.query([])?;
        while let Some(row) = rows.next()? {
            ensure!(
                aster_context::digest(row.get_ref(1)?.as_blob()?) == row.get_ref(0)?.as_str()?,
                "invalid attachment checksum"
            );
        }
    }
    let status: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    ensure!(status == "ok", "SQLite integrity check failed");
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "broken foreign keys"
    );
    Ok(())
}

fn offline(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute_batch("
        UPDATE devices SET state='revoked',code_hash=NULL,expires=0;
        DELETE FROM invitations;
        UPDATE shares SET revoked=1;
        UPDATE routines SET enabled=0,next=NULL,hook_hash=NULL;
        DELETE FROM native_sessions;
        UPDATE sessions SET paused=1 WHERE id IN (SELECT session FROM tasks WHERE state='queued');
        UPDATE workflow_runs SET paused=1 WHERE state IN ('ready','running','approval','question');
        UPDATE approvals SET state='pending',decision=NULL WHERE kind='workflow' AND state='approved';
        UPDATE approvals SET state='interrupted',decision=NULL WHERE kind!='workflow' AND state IN ('pending','approved');
    ")?;
    let active = tx
        .prepare("SELECT id FROM tasks WHERE state IN ('running','cancelling')")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in active {
        finish(
            &tx,
            &id,
            "interrupted",
            Some("restored from snapshot; check external side effects"),
        )?;
    }
    identity::audit(&tx, "local", "snapshot_restored", "")?;
    tx.commit()?;
    Ok(())
}

/// Both operations require an unused destination in a trusted, private directory.
pub fn copy_database(source: &Path, destination: &Path, restore: bool) -> Result<()> {
    ensure!(source.is_file(), "missing database");
    for suffix in ["", "-wal", "-shm", "-journal", ".lock"] {
        let mut path = destination.as_os_str().to_os_string();
        path.push(suffix);
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => bail!("destination or SQLite sidecar already exists"),
        }
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
    let db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut copy = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    copy.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
    )?;
    {
        let backup = Backup::new(&db, &mut copy)?;
        let begin = Instant::now();
        loop {
            match backup.step(512)? {
                StepResult::Done => break,
                StepResult::More => std::thread::yield_now(),
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
            ensure!(
                begin.elapsed() < Duration::from_secs(600),
                "snapshot timed out"
            );
        }
    }
    let mode: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    ensure!(mode == "delete", "snapshot still needs sidecars");
    verify(&copy)?;
    if restore {
        offline(&mut copy)?;
        verify(&copy)?;
    }
    copy.close().map_err(|(_, e)| e)?;
    File::options().write(true).open(&path)?.sync_all()?;
    path.persist_noclobber(destination)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn restore_legacy_and_check_content_integrity() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join("legacy");
        let dest = tmp.path().join("restore");
        let old = Connection::open(&legacy).unwrap();
        for sql in [
            include_str!("schema.sql"),
            include_str!("migration-v2.sql"),
            include_str!("migration-v3.sql"),
            include_str!("migration-v4.sql"),
            include_str!("migration-v5.sql"),
            include_str!("migration-v6.sql"),
        ] {
            old.execute_batch(sql).unwrap();
        }
        old.execute(
            "INSERT INTO sessions(id,title,agent) VALUES('old','before','text')",
            [],
        )
        .unwrap();
        drop(old);
        copy_database(&legacy, &dest, true).unwrap();
        let store = Store::open(&dest).unwrap();
        let Reply::Sessions(s) = store.call(Call::Sessions).await.unwrap() else {
            panic!()
        };
        assert_eq!(s[0].title, "before");
        store
            .transaction(|tx| {
                tx.execute(
                    "INSERT INTO attachment_blobs VALUES('incorrect','text/plain',X'41')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(copy_database(&dest, &tmp.path().join("bad"), false).is_err());
    }

    #[tokio::test]
    async fn online_backup_preserves_original_and_quarantines_restore() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("online.db");
        let image = dir.path().join("snapshot.db");
        let restore = dir.path().join("restored.db");
        let store = Store::open(&db).unwrap();
        store.transaction(|tx|{
            let s=create(tx,"prior".into(),"text".into(),None,None)?;
            for input in ["first","second"]{
                dispatch(tx,Call::Submit{session:s.id.clone(),id:Uuid::new_v4().to_string(),prompt:input.into()})?;
            }
            tx.execute("INSERT INTO devices(id,name,fingerprint,state,expires) VALUES('test','phone','fingerprint','active',0)",[])?;
            tx.execute("INSERT INTO routines(id,name,session,prompt,seconds,hook_hash) VALUES('r','r',?,'hello',60,'hash')",[s.id])?;
            Ok(())
        }).await.unwrap();
        store.claim().await.unwrap().unwrap();
        copy_database(&db, &image, false).unwrap();
        assert!(copy_database(&db, &image, false).is_err());
        assert!(copy_database(&image, &db, true).is_err());
        copy_database(&image, &restore, true).unwrap();
        let recovered = Store::open(&restore).unwrap();
        assert!(recovered.claim().await.unwrap().is_none());
        let check = |tx: &Transaction<'_>| -> Result<(String, String, bool)> {
            Ok(tx.query_row("SELECT (SELECT state FROM tasks ORDER BY seq LIMIT 1),(SELECT state FROM devices LIMIT 1),(SELECT enabled FROM routines LIMIT 1)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
        };
        assert_eq!(
            store.transaction(check).await.unwrap(),
            ("running".into(), "active".into(), true)
        );
        assert_eq!(
            recovered.transaction(check).await.unwrap(),
            ("interrupted".into(), "revoked".into(), false)
        );
        let damaged = dir.path().join("bad");
        std::fs::write(&damaged, "broken").unwrap();
        let missing = dir.path().join("missing");
        assert!(copy_database(&damaged, &missing, true).is_err());
        assert!(!missing.exists());
    }

    #[tokio::test]
    async fn v22_snapshot_rejects_task_without_agent_attribution() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("v22.db");
        let store = Store::open(&db).unwrap();
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "task".into(),
                agent: "text".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        store
            .call(Call::Submit {
                session: session.id,
                id: Uuid::new_v4().to_string(),
                prompt: "hello".into(),
            })
            .await
            .unwrap();
        drop(store);
        Connection::open(&db)
            .unwrap()
            .execute("UPDATE tasks SET agent=NULL", [])
            .unwrap();
        let dest = dir.path().join("copy.db");
        assert!(
            copy_database(&db, &dest, false).is_err(),
            "snapshot verify must reject NULL tasks.agent"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn v21_snapshot_restore_migrates_task_agent_attribution() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("v21.db");
        let db = Connection::open(&legacy).unwrap();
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
        ] {
            db.execute_batch(migration).unwrap();
        }
        db.execute_batch(
            "INSERT INTO sessions(id,title,agent) VALUES('s','Legacy','old');
             INSERT INTO tasks(id,session,prompt,state) VALUES('t','s','legacy','completed');",
        )
        .unwrap();
        drop(db);
        let dest = dir.path().join("restored.db");
        copy_database(&legacy, &dest, true).unwrap();
        let restored = Store::open(&dest).unwrap();
        let agent: String = restored
            .transaction(|tx| {
                Ok(tx.query_row("SELECT agent FROM tasks WHERE id='t'", [], |r| r.get(0))?)
            })
            .await
            .unwrap();
        assert_eq!(agent, "old");
    }

    #[tokio::test]
    async fn v23_snapshot_checks_mcp_servers_table_and_columns() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("v23.db");
        let store = Store::open(&db).unwrap();
        store
            .put_mcp_server("remote".into(), "{}".into())
            .await
            .unwrap();
        copy_database(&db, &dir.path().join("ok.db"), false).unwrap();
        store
            .transaction(|tx| {
                tx.execute_batch("ALTER TABLE mcp_servers RENAME COLUMN created TO created_at")?;
                Ok(())
            })
            .await
            .unwrap();
        let missing_column = dir.path().join("missing-column.db");
        assert!(copy_database(&db, &missing_column, false).is_err());
        assert!(!missing_column.exists());
        store
            .transaction(|tx| {
                tx.execute_batch("ALTER TABLE mcp_servers RENAME TO mcp_servers_old")?;
                Ok(())
            })
            .await
            .unwrap();
        let missing_table = dir.path().join("missing-table.db");
        assert!(copy_database(&db, &missing_table, false).is_err());
        assert!(!missing_table.exists());
    }
}
