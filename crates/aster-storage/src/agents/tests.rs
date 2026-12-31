use super::*;

#[tokio::test]
async fn v8_inbox_and_comment_links_survive_host_event_migration() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("old.db");
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    for script in [
        include_str!("../schema.sql"),
        include_str!("../migration-v2.sql"),
        include_str!("../migration-v3.sql"),
        include_str!("../migration-v4.sql"),
        include_str!("../migration-v5.sql"),
        include_str!("../migration-v6.sql"),
        include_str!("../migration-v7.sql"),
        include_str!("../migration-v8.sql"),
    ] {
        db.execute_batch(script)?;
    }
    db.execute_batch(
        "INSERT INTO sessions(id,title,agent) VALUES('s','Project','local');
         INSERT INTO artifacts VALUES('doc','s',2);
         INSERT INTO artifact_versions(artifact,version,title,format,content,size)
            VALUES('doc',2,'Design','markdown','v2',2);
         INSERT INTO events(seq,session,kind,text) VALUES(42,'s','ArtifactCommented','doc');
         INSERT INTO comments(id,artifact,version,author,anchor,body,notice_seq)
            VALUES('c','doc',2,'alice','section','Edit this',42);
         INSERT INTO notice_overrides(actor,seq,seen) VALUES('phone',42,1);
         INSERT INTO events(seq,session,kind,text) VALUES(55,'s','SessionUpdated','Archived');
         DELETE FROM events WHERE seq=55;",
    )?;
    drop(db);

    let store = Store::open(&path)?;
    for (actor, seen) in [("phone", true), ("tablet", false)] {
        let Reply::Inbox(items) = store.inbox(actor.into(), Call::Inbox).await? else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].seq, 42);
        assert_eq!(items[0].seen, seen);
        assert_eq!(items[0].version, Some(2));
        assert_eq!(items[0].reference.as_deref(), Some("doc"));
    }
    store
        .control_agent("admin".into(), "local".into(), 0, AgentAction::Drain, 1)
        .await?;
    assert_eq!(store.cursor().await?, 56);
    store
        .transaction(|tx| {
            assert!(!tx.prepare("PRAGMA foreign_key_check")?.exists([])?);
            assert_eq!(
                tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                crate::SCHEMA_VERSION
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn restart_forgets_only_affected_handles_and_rejects_late_callbacks() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("db"))?;
    store.transaction(|db| {
        db.execute_batch(
            "INSERT INTO sessions(id,title,agent) VALUES('a','A','first'),('b','B','second');
             INSERT INTO tasks(id,session,prompt,state) VALUES('t1','a','A','completed'),('t2','b','B','completed'),
               ('live','a','More','running');
             INSERT INTO native_sessions VALUES('a','cli','external-a','t1'),('b','cli','external-b','t2');"
        )?;
        Ok(())
    }).await?;
    let Reply::History(tasks) = store
        .call(Call::History {
            session: "a".into(),
        })
        .await?
    else {
        panic!()
    };
    let pending = store
        .create_approval(
            "a".into(),
            "file_write".into(),
            "{}".into(),
            Some("live".into()),
        )
        .await?;
    store
        .control_agent(
            "admin".into(),
            "first".into(),
            0,
            AgentAction::Restart {
                active: vec!["live".into()],
            },
            2,
        )
        .await?;
    assert!(
        store
            .call(Call::Decide {
                id: pending.id,
                allow: true
            })
            .await
            .is_err()
    );
    assert!(
        store
            .create_approval(
                "a".into(),
                "file_write".into(),
                "{}".into(),
                Some("live".into())
            )
            .await
            .is_err()
    );
    assert!(store.approve(&tasks[1], "late".into()).await.is_err());
    store
        .remember_session(&tasks[1], "cli".into(), "late".into())
        .await?;
    store.complete("live".into(), None).await?;
    assert!(
        store
            .native_session("a".into(), "cli".into())
            .await?
            .is_none()
    );
    assert_eq!(
        store
            .native_session("b".into(), "cli".into())
            .await?
            .as_deref(),
        Some("external-b")
    );
    store
        .transaction(|db| {
            assert!(!db.prepare("SELECT 1 FROM native_sessions")?.exists([])?);
            Ok(())
        })
        .await
}
