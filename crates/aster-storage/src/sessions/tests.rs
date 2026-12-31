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

#[tokio::test]
async fn draft_memory_scopes_validate_agent_project_without_creating_sessions() -> Result<()> {
    use aster_protocol::{MemoryAction as M, MemoryScope as Scope};
    let folder = tempfile::tempdir()?;
    let default_root = folder.path().join("default");
    let north_root = folder.path().join("north");
    std::fs::create_dir(&default_root)?;
    std::fs::create_dir(&north_root)?;
    let db = Store::open(&folder.path().join("db"))?
        .with_projects(
            std::collections::BTreeMap::from([
                ("tool".into(), default_root),
                ("other".into(), folder.path().join("default")),
            ]),
            std::collections::BTreeMap::from([(
                "north".into(),
                ProjectConfig {
                    title: Some("North".into()),
                    cwd: north_root,
                    agents: vec!["tool".into()],
                },
            )]),
        )
        .await?;
    let draft = |agent: &str, project: Option<&str>, action: M| Call::DraftMemory {
        agent: agent.into(),
        project: project.map(str::to_owned),
        action,
    };
    let save = |scope: Scope, text: &str| M::Save {
        scope,
        previous: None,
        title: "Draft note".into(),
        text: text.into(),
    };
    let list = |project: Option<&str>| {
        draft(
            "tool",
            project,
            M::List {
                query: "draft".into(),
                deleted: false,
            },
        )
    };
    let Reply::Sessions(initial) = db.call(Call::Sessions).await? else {
        panic!()
    };
    assert!(initial.is_empty());
    let Reply::Memory(host) = db
        .context_call(
            "admin".into(),
            draft("tool", None, save(Scope::Host, "host")),
        )
        .await?
    else {
        panic!()
    };
    let Reply::Memory(default_project) = db
        .context_call(
            "admin".into(),
            draft("tool", None, save(Scope::Project, "default")),
        )
        .await?
    else {
        panic!()
    };
    let Reply::Memory(north_project) = db
        .context_call(
            "admin".into(),
            draft("tool", Some("north"), save(Scope::Project, "north")),
        )
        .await?
    else {
        panic!()
    };
    let Reply::Memory(edited) = db
        .context_call(
            "admin".into(),
            draft(
                "tool",
                Some("north"),
                M::Save {
                    scope: Scope::Project,
                    previous: Some(north_project.reference()),
                    title: "Draft note".into(),
                    text: "north v2".into(),
                },
            ),
        )
        .await?
    else {
        panic!()
    };
    assert_eq!(edited.revision, 2);
    let Reply::Memories(default_notes) = db.context_call("admin".into(), list(None)).await? else {
        panic!()
    };
    assert_eq!(default_notes.len(), 2);
    assert!(default_notes.iter().any(|n| n.id == host.id));
    assert!(default_notes.iter().any(|n| n.id == default_project.id));
    let Reply::Memories(north_notes) = db.context_call("admin".into(), list(Some("north"))).await?
    else {
        panic!()
    };
    assert_eq!(north_notes.len(), 2);
    assert!(north_notes.iter().any(|n| n.id == host.id));
    assert!(north_notes.iter().any(|n| n.id == edited.id));
    for invalid in [
        draft(
            "missing",
            None,
            M::List {
                query: String::new(),
                deleted: false,
            },
        ),
        draft(
            "tool",
            Some("missing"),
            M::List {
                query: String::new(),
                deleted: false,
            },
        ),
        draft(
            "other",
            Some("north"),
            M::List {
                query: String::new(),
                deleted: false,
            },
        ),
    ] {
        assert!(db.context_call("admin".into(), invalid).await.is_err());
    }
    let Reply::Sessions(sessions) = db.call(Call::Sessions).await? else {
        panic!()
    };
    assert!(sessions.is_empty(), "draft memory must not create sessions");

    let Reply::Session(session) = db
        .call(Call::Create {
            title: "default".into(),
            agent: "tool".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let Reply::Memory(session_note) = db
        .context_call(
            "admin".into(),
            Call::Memory {
                session: session.id.clone(),
                action: save(Scope::Session, "session"),
            },
        )
        .await?
    else {
        panic!()
    };
    let Reply::Memories(default_notes) = db.context_call("admin".into(), list(None)).await? else {
        panic!()
    };
    assert_eq!(default_notes.len(), 2);
    assert!(!default_notes.iter().any(|n| n.id == session_note.id));
    assert!(
        db.context_call(
            "admin".into(),
            draft(
                "tool",
                None,
                M::Get {
                    id: session_note.id.clone()
                }
            ),
        )
        .await
        .is_err()
    );
    for action in [
        save(Scope::Session, "not allowed"),
        M::Remove {
            scope: Scope::Session,
            previous: session_note.reference(),
        },
        M::Undo {
            scope: Scope::Session,
            previous: session_note.reference(),
        },
    ] {
        assert!(
            db.context_call("admin".into(), draft("tool", None, action))
                .await
                .is_err()
        );
    }
    let Reply::Memory(removed) = db
        .context_call(
            "admin".into(),
            draft(
                "tool",
                Some("north"),
                M::Remove {
                    scope: Scope::Project,
                    previous: edited.reference(),
                },
            ),
        )
        .await?
    else {
        panic!()
    };
    assert!(removed.deleted);
    let Reply::Memory(restored) = db
        .context_call(
            "admin".into(),
            draft(
                "tool",
                Some("north"),
                M::Undo {
                    scope: Scope::Project,
                    previous: removed.reference(),
                },
            ),
        )
        .await?
    else {
        panic!()
    };
    assert!(!restored.deleted);
    let Reply::Memories(visible) = db
        .context_call(
            "admin".into(),
            Call::Memory {
                session: session.id.clone(),
                action: M::List {
                    query: "draft".into(),
                    deleted: false,
                },
            },
        )
        .await?
    else {
        panic!()
    };
    assert_eq!(visible.len(), 3);
    let Reply::Session(north_session) = db
        .call(Call::Create {
            title: "north".into(),
            agent: "tool".into(),
            project: Some("north".into()),
        })
        .await?
    else {
        panic!()
    };
    let Reply::Memories(visible) = db
        .context_call(
            "admin".into(),
            Call::Memory {
                session: north_session.id.clone(),
                action: M::List {
                    query: "draft".into(),
                    deleted: false,
                },
            },
        )
        .await?
    else {
        panic!()
    };
    assert_eq!(visible.len(), 2);
    assert!(visible.iter().any(|n| n.id == host.id));
    assert!(visible.iter().any(|n| n.id == restored.id));
    Ok(())
}

#[tokio::test]
async fn board_projects_current_task_only_for_running_or_cancelling_tasks() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let (queued, running, cancelling, completed, latest_queued) = db
        .transaction(|tx| {
            let queued = create(tx, "Queued".into(), "tool".into(), None, None)?;
            let running = create(tx, "Running".into(), "tool".into(), None, None)?;
            let cancelling = create(tx, "Cancelling".into(), "tool".into(), None, None)?;
            let completed = create(tx, "Completed".into(), "tool".into(), None, None)?;
            let latest_queued = create(tx, "Latest queued".into(), "tool".into(), None, None)?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('queued-task',?,'queued','queued')",
                [&queued.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('running-task',?,'running','running')",
                [&running.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('queued-behind-running',?,'next','queued')",
                [&running.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('cancelling-task',?,'cancelling','cancelling')",
                [&cancelling.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('completed-task',?,'completed','completed')",
                [&completed.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('old-completed',?,'old','completed')",
                [&latest_queued.id],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('next-queued',?,'next','queued')",
                [&latest_queued.id],
            )?;
            Ok((
                queued.id,
                running.id,
                cancelling.id,
                completed.id,
                latest_queued.id,
            ))
        })
        .await?;
    let Reply::Board(cards) = db.call(Call::Board).await? else {
        panic!()
    };
    let card = |id: &str| cards.iter().find(|c| c.session.id == id).unwrap();
    assert_eq!(card(&queued).state, "queued");
    assert_eq!(card(&queued).current_task, None);
    assert_eq!(card(&running).state, "running");
    assert_eq!(card(&running).current_task.as_deref(), Some("running-task"));
    assert_eq!(card(&cancelling).state, "cancelling");
    assert_eq!(
        card(&cancelling).current_task.as_deref(),
        Some("cancelling-task")
    );
    assert_eq!(card(&completed).state, "completed");
    assert_eq!(card(&completed).current_task, None);
    assert_eq!(card(&latest_queued).state, "queued");
    assert_eq!(card(&latest_queued).current_task, None);
    Ok(())
}

#[tokio::test]
async fn inbox_projects_targets_and_waiting_from_current_state() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    db.transaction(|tx| {
        let questions = create(tx, "Questions".into(), "tool".into(), None, None)?;
        tx.execute(
            "INSERT INTO tasks(id,session,prompt,state) VALUES
             ('q-open',?1,'open','running'),('q-done',?1,'done','completed')",
            [&questions.id],
        )?;
        tx.execute_batch(
            "INSERT INTO task_questions(id,task,form,state) VALUES
             ('q-resolved','q-done','{}','accepted'),('q-pending','q-open','{}','pending');",
        )?;
        emit(
            tx,
            &questions.id,
            Some("q-done"),
            "AgentQuestion",
            "q-resolved",
        )?;
        emit(
            tx,
            &questions.id,
            Some("q-open"),
            "AgentQuestion",
            "q-pending",
        )?;
        emit(tx, &questions.id, Some("q-done"), "TaskCompleted", "")?;
        tx.execute(
            "INSERT INTO artifacts(id,session,head) VALUES('doc',?,1)",
            [&questions.id],
        )?;
        tx.execute(
            "INSERT INTO artifact_versions(artifact,version,title,format,content,size)
             VALUES('doc',1,'Design','markdown','body',4)",
            [],
        )?;
        emit(tx, &questions.id, None, "ArtifactCommented", "doc")?;
        let comment_notice: i64 = tx.query_row("SELECT last_insert_rowid()", [], |r| r.get(0))?;
        tx.execute(
            "INSERT INTO comments(id,artifact,version,author,anchor,body,notice_seq)
             VALUES('comment','doc',1,'alice','a','b',?)",
            [comment_notice],
        )?;

        let approvals = create(tx, "Approvals".into(), "tool".into(), None, None)?;
        tx.execute(
            "INSERT INTO approvals(id,session,kind,details,state) VALUES
             ('approval-pending',?,'file_write','{}','pending'),
             ('approval-resolved',?,'file_write','{}','completed')",
            [&approvals.id, &approvals.id],
        )?;
        tx.execute(
            "INSERT INTO tasks(id,session,prompt,state,approval,decision) VALUES
             ('task-open',?1,'open','running','approval-task-open',NULL),
             ('task-old',?1,'old','completed','approval-task-old',NULL)",
            [&approvals.id],
        )?;
        for id in [
            "approval-pending",
            "approval-resolved",
            "approval-task-open",
            "approval-task-old",
        ] {
            emit(
                tx,
                &approvals.id,
                None,
                "PermissionRequested",
                &serde_json::json!({"id":id,"details":"{}"}).to_string(),
            )?;
        }

        let decided = create(tx, "Decided".into(), "tool".into(), None, None)?;
        tx.execute(
            "INSERT INTO tasks(id,session,prompt,state,approval,decision)
             VALUES('task-decided',?,'decide','running','approval-task-decided',1)",
            [&decided.id],
        )?;
        emit(
            tx,
            &decided.id,
            None,
            "PermissionRequested",
            &serde_json::json!({"id":"approval-task-decided","details":"{}"}).to_string(),
        )?;

        let workflows = create(tx, "Workflows".into(), "tool".into(), None, None)?;
        tx.execute(
            "INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,paused)
             VALUES('run-question','flow',?1,'Flow','{}','','','question',1),
                   ('run-done','flow',?1,'Flow','{}','','','completed',0)",
            [&workflows.id],
        )?;
        emit(tx, &workflows.id, None, "WorkflowQuestion", "run-question")?;
        emit(tx, &workflows.id, None, "WorkflowQuestion", "run-question")?;
        emit(tx, &workflows.id, None, "WorkflowQuestion", "run-done")?;
        emit(tx, &workflows.id, None, "WorkflowCompleted", "run-done")?;
        Ok(())
    })
    .await?;

    let Reply::Inbox(notices) = db.inbox("desktop".into(), Call::Inbox).await? else {
        panic!()
    };
    let find = |kind: &str, reference: &str| {
        notices
            .iter()
            .find(|notice| notice.kind == kind && notice.reference.as_deref() == Some(reference))
            .unwrap()
    };
    for (kind, reference, waiting) in [
        ("AgentQuestion", "q-pending", true),
        ("AgentQuestion", "q-resolved", false),
        ("PermissionRequested", "approval-pending", true),
        ("PermissionRequested", "approval-resolved", false),
        ("PermissionRequested", "approval-task-open", true),
        ("PermissionRequested", "approval-task-old", false),
        ("PermissionRequested", "approval-task-decided", false),
        ("WorkflowQuestion", "run-question", true),
        ("WorkflowQuestion", "run-done", false),
        ("WorkflowCompleted", "run-done", false),
        ("ArtifactCommented", "doc", false),
    ] {
        assert_eq!(find(kind, reference).waiting, waiting, "{kind} {reference}");
    }
    let repeated: Vec<_> = notices
        .iter()
        .filter(|notice| {
            notice.kind == "WorkflowQuestion" && notice.reference.as_deref() == Some("run-question")
        })
        .collect();
    assert_eq!(repeated.len(), 2);
    assert!(repeated[0].waiting, "latest WorkflowQuestion is waiting");
    assert!(
        !repeated[1].waiting,
        "older WorkflowQuestion for the same run is not waiting"
    );
    assert_eq!(find("ArtifactCommented", "doc").version, Some(1));
    assert!(
        !notices
            .iter()
            .find(|notice| notice.kind == "TaskCompleted")
            .unwrap()
            .waiting
    );

    db.transaction(|tx| {
        tx.execute(
            "UPDATE task_questions SET state='accepted' WHERE id='q-pending'",
            [],
        )?;
        tx.execute(
            "UPDATE approvals SET state='completed' WHERE id='approval-pending'",
            [],
        )?;
        tx.execute(
            "UPDATE tasks SET state='completed' WHERE id='task-open'",
            [],
        )?;
        tx.execute("UPDATE tasks SET decision=NULL WHERE id='task-decided'", [])?;
        tx.execute(
            "UPDATE workflow_runs SET state='completed' WHERE id='run-question'",
            [],
        )?;
        Ok(())
    })
    .await?;
    let Reply::Inbox(notices) = db.inbox("desktop".into(), Call::Inbox).await? else {
        panic!()
    };
    let find = |kind: &str, reference: &str| {
        notices
            .iter()
            .find(|notice| notice.kind == kind && notice.reference.as_deref() == Some(reference))
            .unwrap()
    };
    for (kind, reference, waiting) in [
        ("AgentQuestion", "q-pending", false),
        ("PermissionRequested", "approval-pending", false),
        ("PermissionRequested", "approval-task-open", false),
        ("PermissionRequested", "approval-task-decided", true),
        ("WorkflowQuestion", "run-question", false),
    ] {
        assert_eq!(find(kind, reference).waiting, waiting, "{kind} {reference}");
    }
    assert!(
        notices
            .iter()
            .filter(|notice| {
                notice.kind == "WorkflowQuestion"
                    && notice.reference.as_deref() == Some("run-question")
            })
            .all(|notice| !notice.waiting)
    );
    Ok(())
}

async fn inbox_notices(db: &Store, actor: &str) -> Result<Vec<aster_protocol::Notice>> {
    let Reply::Inbox(items) = db.inbox(actor.into(), Call::Inbox).await? else {
        bail!("unexpected inbox")
    };
    Ok(items)
}

async fn later_notices(db: &Store, actor: &str) -> Result<Vec<aster_protocol::Notice>> {
    let Reply::Snoozed(items) = db.inbox(actor.into(), Call::LaterList).await? else {
        bail!("unexpected later list")
    };
    Ok(items)
}

async fn unix_now(db: &Store) -> Result<i64> {
    db.transaction(|tx| Ok(tx.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?))
        .await
}

#[tokio::test]
async fn v20_inbox_state_upgrades_to_v21_with_notice_snoozes() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("v20.db");
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA foreign_keys=ON;")?;
    for migration in [
        include_str!("../schema.sql"),
        include_str!("../migration-v2.sql"),
        include_str!("../migration-v3.sql"),
        include_str!("../migration-v4.sql"),
        include_str!("../migration-v5.sql"),
        include_str!("../migration-v6.sql"),
        include_str!("../migration-v7.sql"),
        include_str!("../migration-v8.sql"),
        include_str!("../migration-v9.sql"),
        include_str!("../migration-v10.sql"),
        include_str!("../migration-v11.sql"),
        include_str!("../migration-v12.sql"),
        include_str!("../migration-v13.sql"),
        include_str!("../migration-v14.sql"),
        include_str!("../migration-v15.sql"),
        include_str!("../migration-v16.sql"),
        include_str!("../migration-v17.sql"),
        include_str!("../migration-v18.sql"),
        include_str!("../migration-v19.sql"),
        include_str!("../migration-v20.sql"),
    ] {
        db.execute_batch(migration)?;
    }
    db.execute_batch(
        "INSERT INTO sessions(id,title,agent) VALUES('s','Legacy','tool');
         INSERT INTO events(seq,session,kind,text) VALUES(7,'s','TaskCompleted','');
         INSERT INTO read_cursors(actor,last_seq) VALUES('phone',7);
         INSERT INTO notice_overrides(actor,seq,seen) VALUES('tablet',7,1);",
    )?;
    drop(db);

    let store = Store::open(&path)?;
    store
        .transaction(|tx| {
            assert_eq!(
                tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                crate::SCHEMA_VERSION
            );
            tx.prepare("SELECT actor,seq,until,created FROM notice_snoozes LIMIT 0")?;
            let index: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='notice_snoozes_due')",
                [],
                |r| r.get(0),
            )?;
            assert!(index);
            assert!(!tx.prepare("PRAGMA foreign_key_check")?.exists([])?);
            Ok(())
        })
        .await?;
    let phone = inbox_notices(&store, "phone").await?;
    assert_eq!(phone.len(), 1);
    assert_eq!(phone[0].seq, 7);
    assert!(phone[0].seen);
    let tablet = inbox_notices(&store, "tablet").await?;
    assert_eq!(tablet[0].seq, 7);
    assert!(tablet[0].seen);
    let desktop = inbox_notices(&store, "desktop").await?;
    assert!(!desktop[0].seen);
    let until = unix_now(&store).await? + 600;
    store
        .inbox(
            "phone".into(),
            Call::Later {
                seq: 7,
                until: Some(until),
            },
        )
        .await?;
    assert!(inbox_notices(&store, "phone").await?.is_empty());
    let later = later_notices(&store, "phone").await?;
    assert_eq!(later[0].seq, 7);
    assert!(later[0].seen, "later does not clear read cursors");
    Ok(())
}

#[tokio::test]
async fn later_is_per_actor_persistent_reschedulable_and_idempotently_revocable() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("aster.db");
    let store = Store::open(&path)?;
    let seq = store
        .transaction(|tx| {
            let s = create(tx, "Later".into(), "tool".into(), None, None)?;
            emit(tx, &s.id, None, "TaskCompleted", "")?;
            emit(tx, &s.id, None, "TaskFailed", "boom")?;
            let seqs = tx
                .prepare("SELECT seq FROM events WHERE kind='TaskCompleted'")?
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(seqs[0])
        })
        .await?;
    let now = unix_now(&store).await?;
    let first_until = now + 600;
    let second_until = now + 1_200;
    store
        .inbox(
            "phone".into(),
            Call::Later {
                seq,
                until: Some(first_until),
            },
        )
        .await?;
    assert!(
        inbox_notices(&store, "phone")
            .await?
            .iter()
            .all(|notice| notice.seq != seq)
    );
    assert!(
        inbox_notices(&store, "desktop")
            .await?
            .iter()
            .any(|notice| notice.seq == seq)
    );
    let phone = later_notices(&store, "phone").await?;
    assert_eq!(phone.len(), 1);
    assert_eq!(phone[0].seq, seq);
    assert_eq!(phone[0].snooze_until, Some(first_until));
    assert!(later_notices(&store, "desktop").await?.is_empty());

    store
        .inbox(
            "phone".into(),
            Call::Later {
                seq,
                until: Some(second_until),
            },
        )
        .await?;
    let phone = later_notices(&store, "phone").await?;
    assert_eq!(phone.len(), 1);
    assert_eq!(phone[0].snooze_until, Some(second_until));

    drop(store);
    let store = Store::open(&path)?;
    let phone = later_notices(&store, "phone").await?;
    assert_eq!(phone.len(), 1);
    assert_eq!(phone[0].seq, seq);
    assert_eq!(phone[0].snooze_until, Some(second_until));
    assert!(
        inbox_notices(&store, "phone")
            .await?
            .iter()
            .all(|notice| notice.seq != seq)
    );

    for _ in 0..2 {
        store
            .inbox("phone".into(), Call::Later { seq, until: None })
            .await?;
    }
    assert!(later_notices(&store, "phone").await?.is_empty());
    let restored = inbox_notices(&store, "phone").await?;
    assert!(restored.iter().any(|notice| notice.seq == seq));
    assert!(restored.iter().all(|notice| notice.snooze_until.is_none()));
    Ok(())
}

#[tokio::test]
async fn later_validates_window_and_notice_existence() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("aster.db"))?;
    let seq = store
        .transaction(|tx| {
            let s = create(tx, "Validate".into(), "tool".into(), None, None)?;
            emit(tx, &s.id, None, "TaskCompleted", "")?;
            Ok(tx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?)
        })
        .await?;
    let now = unix_now(&store).await?;
    for until in [now - 1, now, now + MAX_SNOOZE_SECONDS + 60] {
        assert!(
            store
                .inbox(
                    "phone".into(),
                    Call::Later {
                        seq,
                        until: Some(until),
                    },
                )
                .await
                .is_err(),
            "until {until} should be rejected"
        );
    }
    assert!(
        store
            .inbox(
                "phone".into(),
                Call::Later {
                    seq,
                    until: Some(now + MAX_SNOOZE_SECONDS),
                },
            )
            .await
            .is_ok()
    );
    assert!(
        store
            .inbox(
                "phone".into(),
                Call::Later {
                    seq: seq + 1000,
                    until: Some(now + 60),
                },
            )
            .await
            .is_err()
    );
    assert!(
        store
            .inbox(
                "phone".into(),
                Call::Later {
                    seq: seq + 1000,
                    until: None,
                },
            )
            .await
            .is_err()
    );
    assert_eq!(later_notices(&store, "phone").await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn expired_later_restores_notice_projection_without_events() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("aster.db"))?;
    let seq = store
        .transaction(|tx| {
            let s = create(tx, "Questions".into(), "tool".into(), None, None)?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('q-open',?,'open','running')",
                [&s.id],
            )?;
            tx.execute_batch(
                "INSERT INTO task_questions(id,task,form,state) VALUES('q-pending','q-open','{}','pending');",
            )?;
            emit(tx, &s.id, Some("q-open"), "AgentQuestion", "q-pending")?;
            Ok(tx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?)
        })
        .await?;
    let before = inbox_notices(&store, "phone").await?;
    assert_eq!(before.len(), 1);
    let notice = &before[0];
    assert_eq!(notice.seq, seq);
    assert!(!notice.seen);
    assert!(notice.waiting);
    assert_eq!(notice.reference.as_deref(), Some("q-pending"));
    assert_eq!(notice.snooze_until, None);

    store
        .inbox("phone".into(), Call::SetNotice { seq, seen: true })
        .await?;
    let cursor = store.cursor().await?;
    let until = unix_now(&store).await? + 600;
    store
        .inbox(
            "phone".into(),
            Call::Later {
                seq,
                until: Some(until),
            },
        )
        .await?;
    assert!(inbox_notices(&store, "phone").await?.is_empty());
    let snoozed = later_notices(&store, "phone").await?;
    assert_eq!(snoozed.len(), 1);
    assert!(snoozed[0].seen);
    assert!(snoozed[0].waiting);
    assert_eq!(snoozed[0].reference.as_deref(), Some("q-pending"));
    assert_eq!(snoozed[0].snooze_until, Some(until));

    store
        .transaction(move |tx| {
            tx.execute(
                "UPDATE notice_snoozes SET until=unixepoch()-1 WHERE actor='phone' AND seq=?",
                [seq],
            )?;
            Ok(())
        })
        .await?;
    assert!(later_notices(&store, "phone").await?.is_empty());
    let restored = inbox_notices(&store, "phone").await?;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].seq, seq);
    assert!(restored[0].seen);
    assert!(restored[0].waiting);
    assert_eq!(restored[0].reference.as_deref(), Some("q-pending"));
    assert_eq!(restored[0].snooze_until, None);
    assert_eq!(
        store.cursor().await?,
        cursor,
        "later operations emit no events"
    );
    store
        .transaction(move |tx| {
            let remaining: i64 = tx.query_row(
                "SELECT count(*) FROM notice_snoozes WHERE actor='phone' AND seq=?",
                [seq],
                |r| r.get(0),
            )?;
            assert_eq!(remaining, 0);
            Ok(())
        })
        .await?;
    Ok(())
}

#[tokio::test]
async fn snooze_survives_set_notice_mark_read_and_event_cascade() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("aster.db"))?;
    let seq = store
        .transaction(|tx| {
            let s = create(tx, "Marks".into(), "tool".into(), None, None)?;
            emit(tx, &s.id, None, "TaskCompleted", "")?;
            Ok(tx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?)
        })
        .await?;
    let until = unix_now(&store).await? + 600;
    store
        .inbox(
            "phone".into(),
            Call::Later {
                seq,
                until: Some(until),
            },
        )
        .await?;
    store
        .inbox("phone".into(), Call::SetNotice { seq, seen: true })
        .await?;
    store
        .inbox("phone".into(), Call::MarkRead { through: seq })
        .await?;
    let snoozed = later_notices(&store, "phone").await?;
    assert_eq!(snoozed.len(), 1);
    assert_eq!(snoozed[0].seq, seq);
    assert_eq!(snoozed[0].snooze_until, Some(until));
    assert!(inbox_notices(&store, "phone").await?.is_empty());

    store
        .transaction(move |tx| {
            assert_eq!(tx.execute("DELETE FROM events WHERE seq=?", [seq])?, 1);
            let remaining: i64 = tx.query_row(
                "SELECT count(*) FROM notice_snoozes WHERE seq=?",
                [seq],
                |r| r.get(0),
            )?;
            assert_eq!(remaining, 0);
            Ok(())
        })
        .await?;
    assert!(later_notices(&store, "phone").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn snoozes_do_not_take_slots_in_the_inbox_window() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("aster.db"))?;
    let seqs = store
        .transaction(|tx| {
            let s = create(tx, "Window".into(), "tool".into(), None, None)?;
            let mut seqs = Vec::new();
            for _ in 0..105 {
                emit(tx, &s.id, None, "TaskCompleted", "")?;
                seqs.push(tx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?);
            }
            Ok(seqs)
        })
        .await?;
    let now = unix_now(&store).await?;
    let snoozed = &seqs[seqs.len() - 5..];
    for (index, seq) in snoozed.iter().rev().enumerate() {
        store
            .inbox(
                "phone".into(),
                Call::Later {
                    seq: *seq,
                    until: Some(now + 600 + (index as i64) * 60),
                },
            )
            .await?;
    }
    let inbox = inbox_notices(&store, "phone").await?;
    assert_eq!(inbox.len(), 100);
    assert!(inbox.iter().all(|notice| !snoozed.contains(&notice.seq)));
    assert_eq!(inbox.last().unwrap().seq, seqs[0]);
    assert_eq!(inbox.first().unwrap().seq, seqs[seqs.len() - 6]);
    let later = later_notices(&store, "phone").await?;
    assert_eq!(later.len(), 5);
    let mut expected_until = Vec::new();
    for (index, seq) in snoozed.iter().rev().enumerate() {
        expected_until.push((now + 600 + (index as i64) * 60, *seq));
    }
    expected_until.sort_by_key(|(until, _)| *until);
    assert_eq!(
        later
            .iter()
            .map(|notice| (notice.snooze_until.unwrap(), notice.seq))
            .collect::<Vec<_>>(),
        expected_until
    );
    Ok(())
}

#[tokio::test]
async fn later_list_sorts_by_until_and_caps_at_one_hundred() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let store = Store::open(&folder.path().join("aster.db"))?;
    let seqs = store
        .transaction(|tx| {
            let s = create(tx, "Later cap".into(), "tool".into(), None, None)?;
            let mut seqs = Vec::new();
            for _ in 0..105 {
                emit(tx, &s.id, None, "TaskCompleted", "")?;
                seqs.push(tx.query_row("SELECT last_insert_rowid()", [], |r| r.get::<_, i64>(0))?);
            }
            Ok(seqs)
        })
        .await?;
    let now = unix_now(&store).await?;
    for (index, seq) in seqs.iter().enumerate() {
        store
            .inbox(
                "phone".into(),
                Call::Later {
                    seq: *seq,
                    until: Some(now + 3_600 + index as i64),
                },
            )
            .await?;
    }
    let later = later_notices(&store, "phone").await?;
    assert_eq!(later.len(), 100);
    assert!(later.iter().all(|notice| notice.snooze_until.is_some()));
    assert!(
        later
            .windows(2)
            .all(|pair| pair[0].snooze_until <= pair[1].snooze_until)
    );
    assert_eq!(later.first().unwrap().seq, seqs[0]);
    assert_eq!(later.last().unwrap().seq, seqs[99]);
    assert!(inbox_notices(&store, "phone").await?.is_empty());
    Ok(())
}
