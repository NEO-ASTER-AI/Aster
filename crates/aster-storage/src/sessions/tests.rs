use super::*;

async fn flags(db: &Store, actor: &str) -> Result<Vec<bool>> {
    let Reply::Inbox(items) = db.inbox(actor.into(), Call::Inbox).await? else {
        bail!("unexpected inbox")
    };
    Ok(items.into_iter().map(|i| i.seen).collect())
}

#[tokio::test]
async fn pins_survive_restarts_and_notice_overrides_are_private() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("aster.db");
    let db = Store::open(&path)?;
    let (a, b) = db
        .transaction(|tx| {
            let a = create(tx, "A".into(), "tool".into(), None, None)?;
            let b = create(tx, "B".into(), "tool".into(), None, None)?;
            emit(tx, &a.id, None, "TaskCompleted", "")?;
            emit(tx, &b.id, None, "ArtifactCommented", "")?;
            Ok((a.id, b.id))
        })
        .await?;
    let Reply::Inbox(notices) = db.inbox("phone".into(), Call::Inbox).await? else {
        panic!()
    };
    let latest = notices[0].seq;
    assert_eq!(notices.len(), 2);
    for _ in 0..2 {
        db.inbox(
            "phone".into(),
            Call::SetNotice {
                seq: latest,
                seen: true,
            },
        )
        .await?;
    }
    assert_eq!(flags(&db, "phone").await?, [true, false]);
    assert_eq!(flags(&db, "desktop").await?, [false, false]);
    assert!(
        db.inbox("phone".into(), Call::SetNotice { seq: 1, seen: true })
            .await
            .is_err()
    );
    db.inbox("phone".into(), Call::MarkRead { through: latest })
        .await?;
    db.inbox(
        "phone".into(),
        Call::SetNotice {
            seq: latest,
            seen: false,
        },
    )
    .await?;
    db.inbox(
        "phone".into(),
        Call::MarkRead {
            through: latest - 1,
        },
    )
    .await?;
    let pin = Call::Pin {
        session: a.clone(),
        pinned: true,
    };
    assert!(!aster_protocol::Role::Viewer.permits(&pin));
    db.call(pin.clone()).await?;
    let cursor = db.cursor().await?;
    db.call(pin.clone()).await?;
    assert_eq!(db.cursor().await?, cursor);
    db.call(Call::Rename {
        session: b.clone(),
        title: "Newest".into(),
    })
    .await?;
    drop(db);
    let db = Store::open(&path)?;
    let Reply::Board(cards) = db.call(Call::Board).await? else {
        panic!()
    };
    assert!(cards[0].pinned && !cards[1].pinned);
    assert_eq!(cards[0].session.id, a);
    assert_eq!(flags(&db, "phone").await?, [false, true]);
    assert_eq!(flags(&db, "desktop").await?, [false, false]);
    db.call(Call::Archive {
        session: a.clone(),
        archived: true,
    })
    .await?;
    assert!(db.call(pin).await.is_err());
    db.call(Call::Archive {
        session: a,
        archived: false,
    })
    .await?;
    let Reply::Board(cards) = db.call(Call::Board).await? else {
        panic!()
    };
    assert!(cards.iter().all(|c| !c.pinned));
    Ok(())
}

#[tokio::test]
async fn configured_turn_options_and_attachments_are_saved_with_the_queued_task() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("workspace");
    std::fs::create_dir(&root)?;
    let db = Store::open(&folder.path().join("db"))?
        .with_projects(
            std::collections::BTreeMap::from([("tool".into(), root)]),
            Default::default(),
        )
        .await?;
    let Reply::Session(session) = db
        .call(Call::Create {
            title: "configured task".into(),
            agent: "tool".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let file = aster_context::prepare("note.txt".into(), b"turn data").unwrap();
    let options = TurnOptions {
        model: Some("configured-model".into()),
        reasoning_effort: Some("deep".into()),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let call = Call::SubmitWithOptions {
        session: session.id.clone(),
        id: id.clone(),
        prompt: "use the selected options".into(),
        files: vec![file],
        memories: Vec::new(),
        options: options.clone(),
    };
    let Reply::Task(task) = db.context_call("operator".into(), call.clone()).await? else {
        panic!()
    };
    assert_eq!(task.files.len(), 1);
    assert_eq!(db.turn_options(id.clone()).await?, options);
    assert!(matches!(
        db.context_call("operator".into(), call.clone()).await?,
        Reply::Task(_)
    ));
    let conflicting = TurnOptions {
        model: None,
        reasoning_effort: Some("fast".into()),
    };
    let mut conflicting_call = call.clone();
    let Call::SubmitWithOptions { options, .. } = &mut conflicting_call else {
        unreachable!()
    };
    *options = conflicting;
    assert!(
        db.context_call("operator".into(), conflicting_call)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn utc_report_is_scoped_and_does_not_invent_cost() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let first = db
        .transaction(|tx| {
            let a = create(tx, "A".into(), "tool".into(), None, None)?;
            let b = create(tx, "B".into(), "tool".into(), None, None)?;
            for (i, (id, offset, cost)) in [
                (&a.id, -3, Some(50.0)),
                (&a.id, -2, Some(0.0)),
                (&a.id, 0, Some(0.5)),
                (&b.id, 0, None),
            ]
            .into_iter()
            .enumerate()
            {
                let task = i.to_string();
                tx.execute(
                    "INSERT INTO tasks(id,session,prompt,state) VALUES(?,?,'input','completed')",
                    params![task, id],
                )?;
                tx.execute(
                    "INSERT INTO usage(task,provider,model,input,cached,output,cost,created)
                VALUES(?,'provider','model',10,3,5,?,unixepoch('now','start of day')+86400*?)",
                    params![task, cost, offset],
                )?;
            }
            Ok(a.id)
        })
        .await?;
    for days in [0, 367] {
        assert!(
            db.call(Call::UsageReport {
                session: None,
                days
            })
            .await
            .is_err()
        );
    }
    for (session, turns, cost) in [(None, 3, None), (Some(first), 2, Some(0.5))] {
        let Reply::UsageReport(report) = db.call(Call::UsageReport { session, days: 3 }).await?
        else {
            panic!()
        };
        assert_eq!(report.rows.len(), 1);
        assert_eq!(report.rows[0].cost_usd, cost);
        assert_eq!(report.rows[0].turns, turns);
        let days = report.timeline;
        assert_eq!(days.len(), 3);
        assert_eq!(days[0].cost_usd, Some(0.0));
        assert_eq!(days[1].turns, 0);
        assert_eq!(days[1].cost_usd, None);
        assert_eq!(days[2].cost_usd, cost);
        assert_eq!(days.iter().map(|d| d.input).sum::<i64>(), 10 * turns);
        assert_eq!(days.iter().map(|d| d.cached).sum::<i64>(), 3 * turns);
    }
    Ok(())
}

#[tokio::test]
async fn rewind_redo_is_ordered_atomic_and_keeps_audit_usage_and_attachments() -> Result<()> {
    assert!(!aster_protocol::Role::Viewer.permits(&Call::Rewound {
        session: "s".into(),
    }));
    assert!(aster_protocol::Role::Operator.permits(&Call::Rewound {
        session: "s".into(),
    }));
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("db");
    let db = Store::open(&path)?;
    let session = db
        .transaction(|tx| {
            let session = create(tx, "rewind target".into(), "tool".into(), None, None)?;
            tx.execute_batch(
                "INSERT INTO tasks(id,session,prompt,output,state) VALUES
                 ('first', (SELECT id FROM sessions WHERE title='rewind target'), 'first prompt', 'first output', 'completed'),
                 ('second', (SELECT id FROM sessions WHERE title='rewind target'), 'hidden phrase', 'second output', 'failed');
                 INSERT INTO attachment_blobs VALUES('sha','text/plain',x'616263');
                 INSERT INTO task_files VALUES('second',0,'input.txt','sha');
                 INSERT INTO usage(task,provider,model,input,cached,output,cost) VALUES('second','provider','model',3,1,2,0.25);"
            )?;
            tx.execute(
                "INSERT INTO native_sessions VALUES(?, 'tool', 'external', 'second')",
                [&session.id],
            )?;
            Ok(session.id)
        })
        .await?;

    let Reply::Rewound(state) = db
        .call(Call::Rewound {
            session: session.clone(),
        })
        .await?
    else {
        panic!("expected rewind state")
    };
    assert_eq!(state.latest.as_deref(), Some("second"));
    assert!(state.redo.is_none());
    assert_eq!(state.depth, 0);

    let rewind = |task: &str| Call::Rewind {
        session: session.clone(),
        task: task.into(),
    };
    let redo = |task: &str| Call::Redo {
        session: session.clone(),
        task: task.into(),
    };
    let Reply::Rewound(state) = db.call(rewind("second")).await? else {
        panic!("expected rewind state")
    };
    assert_eq!(state.latest.as_deref(), Some("first"));
    assert_eq!(state.depth, 1);
    let task = state.redo.expect("rewound turn should be restorable");
    assert_eq!(task.id, "second");
    assert_eq!(task.files.len(), 1);
    assert_eq!(task.files[0].name, "input.txt");
    assert!(
        db.call(rewind("second")).await.is_err(),
        "stale rewind must fail"
    );
    assert!(
        db.call(redo("first")).await.is_err(),
        "wrong redo tip must fail"
    );

    let Reply::History(items) = db
        .call(Call::History {
            session: session.clone(),
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["first"]
    );
    let Reply::Hits(hits) = db
        .call(Call::Search {
            query: "hidden phrase".into(),
            archived: true,
            session: Some(session.clone()),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    assert!(hits.is_empty());
    let Reply::Board(cards) = db.call(Call::Board).await? else {
        panic!()
    };
    assert_eq!(
        cards
            .iter()
            .find(|card| card.session.id == session)
            .unwrap()
            .turns,
        1
    );

    let Reply::Rewound(state) = db.call(rewind("first")).await? else {
        panic!()
    };
    assert!(state.latest.is_none());
    assert_eq!(state.depth, 2);
    assert_eq!(state.redo.as_ref().unwrap().id, "first");
    let Reply::Rewound(state) = db.call(redo("first")).await? else {
        panic!()
    };
    assert_eq!(state.latest.as_deref(), Some("first"));
    assert_eq!(state.redo.as_ref().unwrap().id, "second");
    let Reply::Rewound(state) = db.call(rewind("first")).await? else {
        panic!()
    };
    assert!(state.latest.is_none());
    assert_eq!(state.redo.as_ref().unwrap().id, "first");
    let Reply::Rewound(state) = db.call(redo("first")).await? else {
        panic!()
    };
    assert_eq!(state.redo.as_ref().unwrap().id, "second");
    let Reply::Rewound(state) = db.call(redo("second")).await? else {
        panic!()
    };
    assert_eq!(state.depth, 0);
    assert_eq!(state.latest.as_deref(), Some("second"));

    let checked_session = session.clone();
    let (rewound, native, usage, events) = db
        .transaction(move |tx| {
            Ok((
                tx.query_row("SELECT rewound FROM tasks WHERE id='second'", [], |r| {
                    r.get::<_, i64>(0)
                })?,
                tx.prepare("SELECT 1 FROM native_sessions WHERE session=?")?
                    .exists([&checked_session])?,
                tx.query_row("SELECT count(*) FROM usage WHERE task='second'", [], |r| {
                    r.get::<_, i64>(0)
                })?,
                tx.query_row("SELECT count(*) FROM events WHERE task='second'", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            ))
        })
        .await?;
    assert_eq!(rewound, 0);
    assert!(!native, "provider continuation must be invalidated");
    assert_eq!(usage, 1);
    assert!(events >= 2, "rewind and restore audit events are retained");
    drop(db);
    let db = Store::open(&path)?;
    let Reply::History(items) = db.call(Call::History { session }).await? else {
        panic!()
    };
    assert_eq!(items.len(), 2);
    Ok(())
}

#[tokio::test]
async fn new_submission_permanently_discards_redo_and_busy_or_archived_sessions_reject_rewind()
-> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let session = db
        .transaction(|tx| {
            let session = create(tx, "redo branch".into(), "tool".into(), None, None)?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('old',?,'old prompt','interrupted')",
                [&session.id],
            )?;
            Ok(session.id)
        })
        .await?;
    db.call(Call::Rewind {
        session: session.clone(),
        task: "old".into(),
    })
    .await?;
    assert!(
        db.call(Call::Submit {
            session: session.clone(),
            id: "old".into(),
            prompt: "old prompt".into(),
        })
        .await
        .is_err(),
        "a hidden request ID cannot reopen an old branch"
    );
    let new_id = uuid::Uuid::new_v4().to_string();
    db.call(Call::Submit {
        session: session.clone(),
        id: new_id.clone(),
        prompt: "new branch".into(),
    })
    .await?;
    let Reply::Rewound(state) = db
        .call(Call::Rewound {
            session: session.clone(),
        })
        .await?
    else {
        panic!()
    };
    assert!(state.redo.is_none());
    assert_eq!(state.depth, 0);
    let Reply::History(items) = db
        .call(Call::History {
            session: session.clone(),
        })
        .await?
    else {
        panic!()
    };
    assert!(!items.iter().any(|item| item.id == "old"));
    assert!(
        db.call(Call::Redo {
            session: session.clone(),
            task: "old".into(),
        })
        .await
        .is_err()
    );
    let latest = items.last().unwrap().id.clone();
    assert!(
        db.call(Call::Rewind {
            session: session.clone(),
            task: latest,
        })
        .await
        .is_err(),
        "queued turns block rewind"
    );
    db.call(Call::Cancel {
        id: items.last().unwrap().id.clone(),
    })
    .await?;
    db.call(Call::Archive {
        session: session.clone(),
        archived: true,
    })
    .await?;
    assert!(
        db.call(Call::Rewind {
            session,
            task: items.last().unwrap().id.clone(),
        })
        .await
        .is_err(),
        "archived session rejects rewind"
    );
    Ok(())
}
