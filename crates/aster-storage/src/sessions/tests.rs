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
        permission_mode: Some(aster_protocol::PermissionMode::AcceptEdits),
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
        permission_mode: Some(aster_protocol::PermissionMode::Plan),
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

    let mode_only = TurnOptions {
        model: None,
        reasoning_effort: None,
        permission_mode: Some(aster_protocol::PermissionMode::Plan),
    };
    let mode_id = uuid::Uuid::new_v4().to_string();
    assert!(matches!(
        db.context_call(
            "operator".into(),
            Call::SubmitWithOptions {
                session: session.id.clone(),
                id: mode_id.clone(),
                prompt: "mode only".into(),
                files: Vec::new(),
                memories: Vec::new(),
                options: mode_only.clone(),
            },
        )
        .await?,
        Reply::Task(_)
    ));
    assert_eq!(db.turn_options(mode_id).await?, mode_only);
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

async fn side_store(
    database: &std::path::Path,
    defaults: &[(&str, &std::path::Path)],
) -> Result<Store> {
    let defaults = defaults
        .iter()
        .map(|(agent, root)| ((*agent).to_owned(), root.to_path_buf()))
        .collect();
    Store::open(database)?
        .with_projects(defaults, std::collections::BTreeMap::new())
        .await
}

async fn side_child(db: &Store, parent: &str, agent: &str) -> Result<String> {
    let Reply::Session(child) = db
        .call(Call::Branch {
            session: parent.to_owned(),
            agent: agent.to_owned(),
            title: "side".into(),
            kind: aster_protocol::BranchKind::Side,
            prompt: None,
        })
        .await?
    else {
        panic!()
    };
    Ok(child.id)
}

#[tokio::test]
async fn side_agent_rebind_keeps_history_and_native_cleanup_atomic() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("root");
    std::fs::create_dir(&root)?;
    let db = side_store(
        &folder.path().join("db"),
        &[("old", &root), ("new", &root), ("third", &root)],
    )
    .await?;
    assert!(!aster_protocol::Role::Viewer.permits(&Call::SetSideAgent {
        session: "s".into(),
        agent: "new".into(),
        expected_agent: "old".into(),
    }));
    assert!(aster_protocol::Role::Operator.permits(&Call::SetSideAgent {
        session: "s".into(),
        agent: "new".into(),
        expected_agent: "old".into(),
    }));
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    let Reply::Session(fork) = db
        .call(Call::Fork {
            session: main.id.clone(),
            title: "fork".into(),
        })
        .await?
    else {
        panic!()
    };
    let mut others = vec![fork.id.clone()];
    for kind in [
        aster_protocol::BranchKind::Handoff,
        aster_protocol::BranchKind::Subagent,
    ] {
        let Reply::Session(child) = db
            .call(Call::Branch {
                session: main.id.clone(),
                agent: "old".into(),
                title: "other".into(),
                kind,
                prompt: None,
            })
            .await?
        else {
            panic!()
        };
        others.push(child.id);
    }
    for invalid in [
        main.id.clone(),
        others[0].clone(),
        others[1].clone(),
        others[2].clone(),
    ] {
        assert!(
            db.call(Call::SetSideAgent {
                session: invalid,
                agent: "new".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err()
        );
    }
    db.call(Call::Archive {
        session: side.clone(),
        archived: true,
    })
    .await?;
    assert!(
        db.call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_err()
    );
    db.call(Call::Archive {
        session: side.clone(),
        archived: false,
    })
    .await?;
    assert!(
        db.call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "wrong".into(),
        })
        .await
        .is_err()
    );
    let old_task = uuid::Uuid::new_v4().to_string();
    db.transaction({
        let side = side.clone();
        let old_task = old_task.clone();
        move |tx| {
            tx.execute(
                "INSERT INTO tasks(id,session,agent,prompt,state) VALUES(?,?,?,'old prompt','completed')",
                params![old_task, side, "old"],
            )?;
            tx.execute(
                "INSERT INTO native_sessions(session,adapter,external_id,last_task) VALUES(?,?,?,?)",
                params![side, "old-adapter", "external-old", old_task],
            )?;
            tx.execute(
                "INSERT INTO usage(task,provider,model,input,cached,output,cost) VALUES(?,?,?,?,?,?,?)",
                params![old_task, "p", "old-model", 10, 2, 3, 0.5],
            )?;
            Ok(())
        }
    })
    .await?;
    let before_events: i64 = db
        .transaction(|tx| Ok(tx.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?))
        .await?;
    // Simulate a failure after the session UPDATE: the whole switch must roll back.
    db.transaction({
        let side = side.clone();
        move |tx| {
            tx.execute_batch(&format!(
                "CREATE TRIGGER fail_native BEFORE DELETE ON native_sessions FOR EACH ROW WHEN OLD.session='{side}' BEGIN SELECT RAISE(ABORT,'injected'); END;"
            ))?;
            Ok(())
        }
    })
    .await?;
    assert!(
        db.call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_err()
    );
    let after_failure: (String, i64, i64, i64) = db
        .transaction({
            let side = side.clone();
            let old_task = old_task.clone();
            move |tx| {
                let agent: String =
                    tx.query_row("SELECT agent FROM sessions WHERE id=?", [&side], |r| {
                        r.get(0)
                    })?;
                let native: i64 = tx.query_row(
                    "SELECT count(*) FROM native_sessions WHERE session=?",
                    [&side],
                    |r| r.get(0),
                )?;
                let events: i64 = tx.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
                let task_agent: String =
                    tx.query_row("SELECT agent FROM tasks WHERE id=?", [&old_task], |r| {
                        r.get(0)
                    })?;
                let _ = task_agent;
                Ok((agent, native, events, 0))
            }
        })
        .await?;
    assert_eq!(after_failure.0, "old");
    assert_eq!(after_failure.1, 1);
    assert_eq!(after_failure.2, before_events);
    db.transaction(|tx| {
        tx.execute_batch("DROP TRIGGER fail_native;")?;
        Ok(())
    })
    .await?;

    let Reply::Session(switched) = db
        .call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(switched.id, side);
    assert_eq!(switched.agent, "new");
    assert!(switched.project.is_none());
    let state: (i64, String, Option<String>, i64) = db
        .transaction({
            let side = side.clone();
            move |tx| {
                Ok(tx.query_row(
                    "SELECT (SELECT count(*) FROM native_sessions WHERE session=?1),
                            (SELECT origin FROM sessions WHERE id=?1),
                            (SELECT parent FROM sessions WHERE id=?1),
                            (SELECT count(*) FROM events WHERE session=?1 AND kind='SessionUpdated' AND text='agent')",
                    [&side],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            }
        })
        .await?;
    assert_eq!(state, (0, "side".into(), Some(main.id.clone()), 1));
    let task_agent: String = db
        .transaction({
            let old_task = old_task.clone();
            move |tx| {
                Ok(
                    tx.query_row("SELECT agent FROM tasks WHERE id=?", [&old_task], |r| {
                        r.get(0)
                    })?,
                )
            }
        })
        .await?;
    assert_eq!(task_agent, "old");
    let Reply::Usage(rows) = db
        .call(Call::Usage {
            session: Some(side.clone()),
            since: 0,
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].agent, "old");
    assert_eq!(rows[0].turns, 1);

    let new_id = uuid::Uuid::new_v4().to_string();
    db.call(Call::Submit {
        session: side.clone(),
        id: new_id.clone(),
        prompt: "new turn".into(),
    })
    .await?;
    let new_agent: String = db
        .transaction({
            let new_id = new_id.clone();
            move |tx| {
                Ok(
                    tx.query_row("SELECT agent FROM tasks WHERE id=?", [&new_id], |r| {
                        r.get(0)
                    })?,
                )
            }
        })
        .await?;
    assert_eq!(new_agent, "new");
    db.transaction({
        let new_id = new_id.clone();
        move |tx| {
            tx.execute(
                "INSERT INTO usage(task,provider,model,input,cached,output,cost) VALUES(?,?,?,?,?,?,?)",
                params![new_id, "p", "new-model", 5, 1, 2, 0.25],
            )?;
            Ok(())
        }
    })
    .await?;
    let Reply::Usage(rows) = db
        .call(Call::Usage {
            session: Some(side.clone()),
            since: 0,
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|r| r.agent == "old" && r.model == "old-model")
    );
    assert!(
        rows.iter()
            .any(|r| r.agent == "new" && r.model == "new-model")
    );

    // Same-agent switch is an idempotent no-op and does not remove provider state.
    db.transaction({
        let side = side.clone();
        let new_id = new_id.clone();
        move |tx| {
            tx.execute(
                "INSERT INTO native_sessions(session,adapter,external_id,last_task) VALUES(?,?,?,?)",
                params![side, "new-adapter", "external-new", new_id],
            )?;
            Ok(())
        }
    })
    .await?;
    let Reply::Session(same) = db
        .call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "new".into(),
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(same.agent, "new");
    let kept: i64 = db
        .transaction({
            let side = side.clone();
            move |tx| {
                Ok(tx.query_row(
                    "SELECT count(*) FROM native_sessions WHERE session=?",
                    [&side],
                    |r| r.get(0),
                )?)
            }
        })
        .await?;
    assert_eq!(kept, 1);

    // Two concurrent switches with the same expected agent: exactly one wins.
    let Reply::Session(race) = db
        .call(Call::Branch {
            session: main.id.clone(),
            agent: "old".into(),
            title: "race".into(),
            kind: aster_protocol::BranchKind::Side,
            prompt: None,
        })
        .await?
    else {
        panic!()
    };
    let (a, b) = tokio::join!(
        db.call(Call::SetSideAgent {
            session: race.id.clone(),
            agent: "new".into(),
            expected_agent: "old".into(),
        }),
        db.call(Call::SetSideAgent {
            session: race.id.clone(),
            agent: "third".into(),
            expected_agent: "old".into(),
        })
    );
    assert_ne!(a.is_ok(), b.is_ok());
    Ok(())
}

#[tokio::test]
async fn side_agent_rebind_rejects_every_busy_state() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("root");
    std::fs::create_dir(&root)?;
    let db = side_store(&folder.path().join("db"), &[("old", &root), ("new", &root)]).await?;
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    async fn reject_side_switch(db: &Store, side: &str, label: &str) {
        assert!(
            db.call(Call::SetSideAgent {
                session: side.to_owned(),
                agent: "new".into(),
                expected_agent: "old".into(),
            })
            .await
            .is_err(),
            "{label} should block switching"
        );
    }
    for state in ["queued", "running", "cancelling"] {
        db.transaction({
            let side = side.clone();
            let state = state.to_owned();
            move |tx| {
                tx.execute(
                    "INSERT INTO tasks(id,session,agent,prompt,state) VALUES('busy',?,?,'p',?)",
                    params![side, "old", state],
                )?;
                Ok(())
            }
        })
        .await?;
        reject_side_switch(&db, &side, state).await;
        db.transaction(|tx| {
            tx.execute("DELETE FROM tasks WHERE id='busy'", [])?;
            Ok(())
        })
        .await?;
    }
    for state in ["pending", "approved"] {
        db.transaction({
            let side = side.clone();
            let state = state.to_owned();
            move |tx| {
                tx.execute(
                    "INSERT INTO approvals(id,session,kind,details,state) VALUES('a',?,'file_write','{}',?)",
                    params![side, state],
                )?;
                Ok(())
            }
        })
        .await?;
        reject_side_switch(&db, &side, state).await;
        db.transaction(|tx| {
            tx.execute("DELETE FROM approvals WHERE id='a'", [])?;
            Ok(())
        })
        .await?;
    }
    for state in ["ready", "running", "approval", "question"] {
        db.transaction({
            let side = side.clone();
            let state = state.to_owned();
            move |tx| {
                tx.execute(
                    "INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,node) VALUES('w','f',?,'n','{}','i','o',?,'x')",
                    params![side, state],
                )?;
                Ok(())
            }
        })
        .await?;
        reject_side_switch(&db, &side, state).await;
        db.transaction(|tx| {
            tx.execute("DELETE FROM workflow_runs WHERE id='w'", [])?;
            Ok(())
        })
        .await?;
    }
    // Deleted sessions are rejected too.
    db.transaction({
        let side = side.clone();
        move |tx| {
            tx.execute("UPDATE sessions SET deleted=1 WHERE id=?", [&side])?;
            Ok(())
        }
    })
    .await?;
    reject_side_switch(&db, &side, "deleted").await;
    db.transaction({
        let side = side.clone();
        move |tx| {
            tx.execute("UPDATE sessions SET deleted=0 WHERE id=?", [&side])?;
            Ok(())
        }
    })
    .await?;
    assert!(matches!(
        db.call(Call::SetSideAgent {
            session: side,
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await?,
        Reply::Session(s) if s.agent == "new"
    ));
    Ok(())
}

#[tokio::test]
async fn side_agent_rebind_enforces_project_allowlist_and_default_root() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let first = folder.path().join("first");
    let second = folder.path().join("second");
    let project = folder.path().join("project");
    std::fs::create_dir(&first)?;
    std::fs::create_dir(&second)?;
    std::fs::create_dir(&project)?;
    let db = side_store(
        &folder.path().join("db"),
        &[("old", &first), ("new", &second)],
    )
    .await?;
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    assert!(
        db.call(Call::SetSideAgent {
            session: side.clone(),
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_err(),
        "changing default cwd must be rejected"
    );
    let unchanged: String = db
        .transaction({
            let side = side.clone();
            move |tx| {
                Ok(
                    tx.query_row("SELECT agent FROM sessions WHERE id=?", [&side], |r| {
                        r.get(0)
                    })?,
                )
            }
        })
        .await?;
    assert_eq!(unchanged, "old");

    db.register_project(
        "north".into(),
        "North".into(),
        project.clone(),
        vec!["old".into()],
    )
    .await?;
    let Reply::Session(project_main) = db
        .call(Call::Create {
            title: "project main".into(),
            agent: "old".into(),
            project: Some("north".into()),
        })
        .await?
    else {
        panic!()
    };
    let project_side = side_child(&db, &project_main.id, "old").await?;
    assert!(
        db.call(Call::SetSideAgent {
            session: project_side,
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await
        .is_err(),
        "agent outside project allowlist must be rejected"
    );

    let db2 = side_store(
        &folder.path().join("same.db"),
        &[("old", &first), ("new", &first)],
    )
    .await?;
    let Reply::Session(main2) = db2
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side2 = side_child(&db2, &main2.id, "old").await?;
    assert!(matches!(
        db2.call(Call::SetSideAgent {
            session: side2,
            agent: "new".into(),
            expected_agent: "old".into(),
        })
        .await?,
        Reply::Session(s) if s.agent == "new"
    ));
    Ok(())
}

#[tokio::test]
async fn v21_tasks_upgrade_to_v22_with_agent_attribution() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("v21.db");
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
        include_str!("../migration-v21.sql"),
    ] {
        db.execute_batch(migration)?;
    }
    db.execute_batch(
        "INSERT INTO sessions(id,title,agent) VALUES('s','Legacy','old');
         INSERT INTO tasks(id,session,prompt,state) VALUES('t','s','legacy','completed');
         INSERT INTO usage(task,provider,model,input,cached,output,cost) VALUES('t','p','m',1,0,1,0.1);",
    )?;
    drop(db);
    let store = Store::open(&path)?;
    let Reply::Usage(rows) = store
        .call(Call::Usage {
            session: Some("s".into()),
            since: 0,
        })
        .await?
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].agent, "old");
    store
        .transaction(|tx| {
            assert_eq!(
                tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                crate::SCHEMA_VERSION
            );
            let agent: String =
                tx.query_row("SELECT agent FROM tasks WHERE id='t'", [], |r| r.get(0))?;
            assert_eq!(agent, "old");
            Ok(())
        })
        .await?;
    Ok(())
}

#[tokio::test]
async fn submit_with_options_checks_expected_agent_inside_transaction() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("root");
    std::fs::create_dir(&root)?;
    let db = side_store(&folder.path().join("db"), &[("old", &root), ("new", &root)]).await?;
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    let call = Call::SubmitWithOptions {
        session: side.clone(),
        id: uuid::Uuid::new_v4().to_string(),
        prompt: "stale options".into(),
        files: Vec::new(),
        memories: Vec::new(),
        options: TurnOptions {
            model: Some("old-model".into()),
            reasoning_effort: Some("high".into()),
            permission_mode: None,
        },
    };
    assert!(
        db.context_call_checked("operator".into(), call.clone(), Some("new".into()))
            .await
            .is_err(),
        "a stale validated agent must reject the insert atomically"
    );
    let count: i64 = db
        .transaction({
            let side = side.clone();
            move |tx| {
                Ok(
                    tx.query_row("SELECT count(*) FROM tasks WHERE session=?", [&side], |r| {
                        r.get(0)
                    })?,
                )
            }
        })
        .await?;
    assert_eq!(count, 0);
    let Reply::Task(task) = db
        .context_call_checked("operator".into(), call, Some("old".into()))
        .await?
    else {
        panic!()
    };
    assert_eq!(task.session, side);
    Ok(())
}

#[tokio::test]
async fn side_agent_rebind_persists_binding_and_native_cleanup_across_restart() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("root");
    std::fs::create_dir(&root)?;
    let path = folder.path().join("db");
    let db = side_store(&path, &[("old", &root), ("new", &root)]).await?;
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    let task = uuid::Uuid::new_v4().to_string();
    db.transaction({
        let side = side.clone();
        let task = task.clone();
        move |tx| {
            tx.execute(
                "INSERT INTO tasks(id,session,agent,prompt,state) VALUES(?,?,?,'history','completed')",
                params![task, side, "old"],
            )?;
            tx.execute(
                "INSERT INTO native_sessions(session,adapter,external_id,last_task) VALUES(?,?,?,?)",
                params![side, "adapter", "external", task],
            )?;
            Ok(())
        }
    })
    .await?;
    db.call(Call::SetSideAgent {
        session: side.clone(),
        agent: "new".into(),
        expected_agent: "old".into(),
    })
    .await?;
    drop(db);
    let reopened = side_store(&path, &[("old", &root), ("new", &root)]).await?;
    let (agent, native, history_agent): (String, i64, String) = reopened
        .transaction({
            let side = side.clone();
            let task = task.clone();
            move |tx| {
                Ok(tx.query_row(
                    "SELECT (SELECT agent FROM sessions WHERE id=?1),
                            (SELECT count(*) FROM native_sessions WHERE session=?1),
                            (SELECT agent FROM tasks WHERE id=?2)",
                    params![side, task],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?)
            }
        })
        .await?;
    assert_eq!(agent, "new");
    assert_eq!(native, 0);
    assert_eq!(history_agent, "old");
    Ok(())
}

#[tokio::test]
async fn side_fork_handoff_and_side_copy_keep_source_task_agent() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().join("root");
    std::fs::create_dir(&root)?;
    let db = side_store(&folder.path().join("db"), &[("old", &root), ("new", &root)]).await?;
    let Reply::Session(main) = db
        .call(Call::Create {
            title: "main".into(),
            agent: "old".into(),
            project: None,
        })
        .await?
    else {
        panic!()
    };
    let side = side_child(&db, &main.id, "old").await?;
    let source_task = uuid::Uuid::new_v4().to_string();
    db.transaction({
        let side = side.clone();
        let source_task = source_task.clone();
        move |tx| {
            tx.execute(
                "INSERT INTO tasks(id,session,agent,prompt,state) VALUES(?,?,?,'old turn','completed')",
                params![source_task, side, "old"],
            )?;
            Ok(())
        }
    })
    .await?;
    db.call(Call::SetSideAgent {
        session: side.clone(),
        agent: "new".into(),
        expected_agent: "old".into(),
    })
    .await?;
    let Reply::Session(forked) = db
        .call(Call::Fork {
            session: side.clone(),
            title: "fork".into(),
        })
        .await?
    else {
        panic!()
    };
    let mut children = vec![forked.id];
    for kind in [
        aster_protocol::BranchKind::Handoff,
        aster_protocol::BranchKind::Side,
    ] {
        let Reply::Session(child) = db
            .call(Call::Branch {
                session: side.clone(),
                agent: "new".into(),
                title: "copy".into(),
                kind,
                prompt: None,
            })
            .await?
        else {
            panic!()
        };
        children.push(child.id);
    }
    for child in children {
        let agents: Vec<String> = db
            .transaction({
                let child = child.clone();
                move |tx| {
                    let mut q =
                        tx.prepare("SELECT agent FROM tasks WHERE session=? ORDER BY seq")?;
                    Ok(q.query_map([&child], |r| r.get(0))?
                        .collect::<rusqlite::Result<Vec<String>>>()?)
                }
            })
            .await?;
        assert_eq!(agents, vec!["old".to_owned()], "child {child}");
        let Reply::History(items) = db
            .call(Call::History {
                session: child.clone(),
            })
            .await?
        else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].prompt, "old turn");
    }
    Ok(())
}

#[tokio::test]
async fn fork_at_copies_only_completed_visible_prefix_of_its_own_session() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let parent = db.transaction(|tx| {
        let parent = create(tx,"main".into(),"agent".into(),None,None)?;
        let other = create(tx,"other".into(),"agent".into(),None,None)?;
        for (id, state, rewound) in [("first","completed",false),("old","completed",true),("error","failed",false),("target","completed",false),("later","completed",false),("foreign","completed",false)] {
            tx.execute("INSERT INTO tasks(id,session,agent,prompt,output,state,rewound) VALUES(?1,?2,'agent',?1,?1,?3,?4)",params![id, if id=="foreign" {&other.id} else {&parent.id},state,rewound])?;
        }
        Ok(parent.id)
    }).await?;
    let branch = |task: &str| Call::ForkAt {
        session: parent.clone(),
        task: task.into(),
        title: "copy".into(),
    };
    assert!(!aster_protocol::Role::Viewer.permits(&branch("target")));
    assert!(aster_protocol::Role::Operator.permits(&branch("target")));
    for invalid in ["missing", "old", "error", "foreign"] {
        assert!(db.call(branch(invalid)).await.is_err());
    }
    let Reply::Session(child) = db.call(branch("target")).await? else {
        panic!()
    };
    let Reply::History(turns) = db.call(Call::History { session: child.id }).await? else {
        panic!()
    };
    assert_eq!(
        turns.iter().map(|t| t.prompt.as_str()).collect::<Vec<_>>(),
        ["first", "target"]
    );
    assert!(turns.iter().all(|t| t.id != t.prompt));
    let Reply::History(source) = db.call(Call::History { session: parent }).await? else {
        panic!()
    };
    assert_eq!(source.last().unwrap().prompt, "later");
    Ok(())
}

#[tokio::test]
async fn search_prefers_the_latest_matching_message_over_a_title_and_respects_scope() -> Result<()>
{
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let target = db
        .transaction(|tx| {
            let session = create(tx, "Alpha 查询".into(), "tool".into(), None, None)?;
            let only = create(tx, "标题查询 Alpha".into(), "tool".into(), None, None)?;
            let archive = create(tx, "归档查询 Alpha".into(), "tool".into(), None, None)?;
            tx.execute("UPDATE sessions SET archived=1 WHERE id=?", [&archive.id])?;
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,output,state) VALUES
                 ('old',?1,'查询 alpha','done','completed'),
                 ('exact',?1,'another question',?2,'completed'),
                 ('steered',?1,'more','details','completed'),
                 ('latest',?1,'title is not enough','not a match','completed'),
                 ('split',?3,'alpha','查询','completed'),
                 ('hidden',?4,'查询 alpha','done','completed')",
                params![session.id, format!("{}查询 ALPHA", "İ".repeat(250)), only.id, archive.id],
            )?;
            tx.execute(
                "INSERT INTO steering(id,task,text,state) VALUES('nudge','steered','target 备注','injected')",
                [],
            )?;
            Ok(session.id)
        })
        .await?;
    let search = |query: &str, archived, session| Call::Search {
        query: query.into(),
        archived,
        session,
        project: None,
    };
    let Reply::Hits(hits) = db.call(search("Alpha 查询", false, None)).await? else {
        panic!()
    };
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].task.as_deref(), Some("exact"));
    assert_eq!(hits[0].source, "output");
    assert!(hits[0].snippet.contains("查询 ALPHA"));
    assert_eq!(hits[1].source, "title");
    assert!(hits[1].task.is_none());
    let Reply::Hits(hits) = db.call(search("查询 ALPHA", true, None)).await? else {
        panic!()
    };
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].task.as_deref(), Some("hidden"));
    let Reply::Hits(hits) = db.call(search("查询 ALPHA", false, Some(target))).await? else {
        panic!()
    };
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[1].task.as_deref(), Some("old"));
    let Reply::Hits(hits) = db.call(search("target 备注", false, None)).await? else {
        panic!()
    };
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source, "steering");
    assert_eq!(hits[0].task.as_deref(), Some("steered"));
    Ok(())
}

async fn rewind_turn_rows(db: &Store) -> Result<Vec<(String, i64, i64)>> {
    db.transaction(|tx| {
        let mut stmt = tx.prepare("SELECT id,rewound,rewind_order FROM tasks ORDER BY seq")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .await
}

#[tokio::test]
async fn rewind_turns_hides_target_and_later_turns_then_restores_in_order() -> Result<()> {
    assert!(!aster_protocol::Role::Viewer.permits(&Call::RewindTurns {
        session: "s".into(),
        task: "t".into(),
    }));
    assert!(aster_protocol::Role::Operator.permits(&Call::RewindTurns {
        session: "s".into(),
        task: "t".into(),
    }));
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let session = db
        .transaction(|tx| {
            let session = create(tx, "reedit target".into(), "tool".into(), None, None)?;
            tx.execute_batch(
                "INSERT INTO tasks(id,session,prompt,output,state) VALUES
                 ('first',(SELECT id FROM sessions WHERE title='reedit target'),'first prompt','first output','completed'),
                 ('second',(SELECT id FROM sessions WHERE title='reedit target'),'second prompt','second output','failed'),
                 ('third',(SELECT id FROM sessions WHERE title='reedit target'),'third prompt','third output','cancelled'),
                 ('fourth',(SELECT id FROM sessions WHERE title='reedit target'),'fourth prompt','fourth output','interrupted');
                 INSERT INTO native_sessions VALUES((SELECT id FROM sessions WHERE title='reedit target'),'tool','external','fourth');",
            )?;
            Ok(session.id)
        })
        .await?;
    let Reply::Rewound(state) = db
        .call(Call::RewindTurns {
            session: session.clone(),
            task: "second".into(),
        })
        .await?
    else {
        panic!("expected rewind state")
    };
    assert_eq!(state.latest.as_deref(), Some("first"));
    assert_eq!(state.depth, 3);
    let redo = state.redo.as_ref().expect("target turn is on top");
    assert_eq!(redo.id, "second");
    assert_eq!(redo.prompt, "second prompt");
    assert_eq!(
        rewind_turn_rows(&db).await?,
        vec![
            ("first".into(), 0, 0),
            ("second".into(), 1, 3),
            ("third".into(), 1, 2),
            ("fourth".into(), 1, 1),
        ]
    );
    let checked_session = session.clone();
    let native = db
        .transaction(move |tx| {
            Ok(tx
                .prepare("SELECT 1 FROM native_sessions WHERE session=?")?
                .exists([&checked_session])?)
        })
        .await?;
    assert!(!native, "provider continuation must be invalidated");
    for (task, next, depth) in [
        ("second", Some("third"), 2),
        ("third", Some("fourth"), 1),
        ("fourth", None, 0),
    ] {
        let Reply::Rewound(state) = db
            .call(Call::Redo {
                session: session.clone(),
                task: task.into(),
            })
            .await?
        else {
            panic!("expected rewind state")
        };
        assert_eq!(state.latest.as_deref(), Some(task));
        assert_eq!(state.redo.as_ref().map(|task| task.id.as_str()), next);
        assert_eq!(state.depth, depth);
    }
    assert_eq!(
        rewind_turn_rows(&db).await?,
        vec![
            ("first".into(), 0, 0),
            ("second".into(), 0, 0),
            ("third".into(), 0, 0),
            ("fourth".into(), 0, 0),
        ]
    );
    let Reply::History(turns) = db.call(Call::History { session }).await? else {
        panic!()
    };
    assert_eq!(
        turns
            .iter()
            .map(|turn| turn.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third", "fourth"]
    );
    Ok(())
}

#[tokio::test]
async fn redo_turns_restores_entire_stack_atomically_and_checks_top() -> Result<()> {
    assert!(!aster_protocol::Role::Viewer.permits(&Call::RedoTurns {
        session: "s".into(),
        task: "t".into(),
    }));
    assert!(aster_protocol::Role::Operator.permits(&Call::RedoTurns {
        session: "s".into(),
        task: "t".into(),
    }));
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let session = db
        .transaction(|tx| {
            let session = create(tx, "redo all".into(), "tool".into(), None, None)?;
            tx.execute_batch(
                "INSERT INTO tasks(id,session,prompt,output,state) VALUES
                 ('first',(SELECT id FROM sessions WHERE title='redo all'),'first prompt','first output','completed'),
                 ('second',(SELECT id FROM sessions WHERE title='redo all'),'second prompt','second output','completed'),
                 ('third',(SELECT id FROM sessions WHERE title='redo all'),'third prompt','third output','completed'),
                 ('fourth',(SELECT id FROM sessions WHERE title='redo all'),'fourth prompt','fourth output','completed');",
            )?;
            Ok(session.id)
        })
        .await?;
    db.call(Call::RewindTurns {
        session: session.clone(),
        task: "second".into(),
    })
    .await?;
    // A further rewind from an already-rewound session joins the same stack.
    let Reply::Rewound(state) = db
        .call(Call::RewindTurns {
            session: session.clone(),
            task: "first".into(),
        })
        .await?
    else {
        panic!("expected rewind state")
    };
    assert_eq!(state.depth, 4);
    assert_eq!(state.redo.as_ref().map(|t| t.id.as_str()), Some("first"));
    assert_eq!(state.latest, None);

    // A stale top expectation is rejected without touching the stack.
    assert!(
        db.call(Call::RedoTurns {
            session: session.clone(),
            task: "second".into(),
        })
        .await
        .is_err()
    );
    assert_eq!(rewind_turn_rows(&db).await?[0].1, 1);

    // Two concurrent put-backs race on the same top: exactly one wins and restores all.
    let (a, b) = tokio::join!(
        db.call(Call::RedoTurns {
            session: session.clone(),
            task: "first".into(),
        }),
        db.call(Call::RedoTurns {
            session: session.clone(),
            task: "first".into(),
        }),
    );
    assert_ne!(a.is_ok(), b.is_ok(), "one put-back wins");
    let state = match a.or(b)? {
        Reply::Rewound(state) => state,
        _ => panic!("expected rewind state"),
    };
    assert_eq!(state.depth, 0);
    assert!(state.redo.is_none());
    assert_eq!(state.latest.as_deref(), Some("fourth"));
    assert_eq!(
        rewind_turn_rows(&db).await?,
        vec![
            ("first".into(), 0, 0),
            ("second".into(), 0, 0),
            ("third".into(), 0, 0),
            ("fourth".into(), 0, 0),
        ]
    );

    // A busy session cannot put back, and rejection leaves the stack untouched.
    db.call(Call::RewindTurns {
        session: session.clone(),
        task: "third".into(),
    })
    .await?;
    db.transaction(|tx| {
        tx.execute(
            "INSERT INTO tasks(id,session,prompt,state) VALUES('busy',(SELECT id FROM sessions WHERE title='redo all'),'busy','running')",
            [],
        )?;
        Ok(())
    })
    .await?;
    assert!(
        db.call(Call::RedoTurns {
            session: session.clone(),
            task: "third".into(),
        })
        .await
        .is_err()
    );
    let rows = rewind_turn_rows(&db).await?;
    assert!(rows.iter().any(|row| row.0 == "third" && row.1 == 1));
    Ok(())
}

#[tokio::test]
async fn rewind_turns_rejects_foreign_rewound_busy_and_archived_without_mutating_tasks()
-> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("db"))?;
    let (main, other, running, approval, archived) = db
        .transaction(|tx| {
            let main = create(tx, "main".into(), "tool".into(), None, None)?;
            let other = create(tx, "other".into(), "tool".into(), None, None)?;
            let running = create(tx, "running".into(), "tool".into(), None, None)?;
            let approval = create(tx, "approval".into(), "tool".into(), None, None)?;
            let archived = create(tx, "archived".into(), "tool".into(), None, None)?;
            for (prefix, session) in [
                ("m", &main),
                ("o", &other),
                ("r", &running),
                ("a", &approval),
                ("h", &archived),
            ] {
                for (index, suffix) in ["first", "second", "third", "fourth"]
                    .into_iter()
                    .enumerate()
                {
                    let id = format!("{prefix}-{suffix}");
                    tx.execute(
                        "INSERT INTO tasks(id,session,prompt,output,state) VALUES(?,?,?,?,'completed')",
                        params![
                            id,
                            &session.id,
                            format!("{prefix} prompt {index}"),
                            format!("{prefix} output {index}")
                        ],
                    )?;
                }
            }
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state) VALUES('r-active',?,'running prompt','running')",
                [&running.id],
            )?;
            tx.execute(
                "INSERT INTO approvals(id,session,kind,details,state) VALUES('approval-1',?,'file_write','{}','pending')",
                [&approval.id],
            )?;
            tx.execute("UPDATE sessions SET archived=1 WHERE id=?", [&archived.id])?;
            Ok((main.id, other.id, running.id, approval.id, archived.id))
        })
        .await?;
    let before = rewind_turn_rows(&db).await?;
    for (session, task) in [
        (main.clone(), "o-second"),
        (other.clone(), "m-second"),
        (running.clone(), "r-second"),
        (approval.clone(), "a-second"),
        (archived.clone(), "h-second"),
    ] {
        assert!(
            db.call(Call::RewindTurns {
                session,
                task: task.into(),
            })
            .await
            .is_err(),
            "{task} must be rejected"
        );
        assert_eq!(rewind_turn_rows(&db).await?, before);
    }
    let Reply::Rewound(_) = db
        .call(Call::RewindTurns {
            session: main.clone(),
            task: "m-second".into(),
        })
        .await?
    else {
        panic!("expected rewind state")
    };
    let after = rewind_turn_rows(&db).await?;
    assert!(
        db.call(Call::RewindTurns {
            session: main,
            task: "m-second".into(),
        })
        .await
        .is_err(),
        "already rewound turns are rejected"
    );
    assert_eq!(rewind_turn_rows(&db).await?, after);
    Ok(())
}

#[tokio::test]
async fn purge_wipes_subtree_and_all_related_rows_atomically() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("purge.db");
    let db = Store::open(&path)?;

    const TABLES: &[&str] = &[
        "bot_runs",
        "model_requests",
        "comments",
        "shares",
        "artifact_versions",
        "artifacts",
        "routine_runs",
        "routines",
        "native_sessions",
        "workflow_steps",
        "workflow_runs",
        "tool_results",
        "approvals",
        "steering",
        "task_questions",
        "usage",
        "events",
        "task_files",
        "task_progress",
        "task_turn_options",
        "file_changes",
        "tasks",
        "bot_sessions",
        "sessions",
    ];

    fn seed(
        tx: &Transaction,
        sid: &str,
        parent: Option<&str>,
        tag: &str,
        archived: bool,
    ) -> Result<(String, String)> {
        let ta = format!("task-a-{tag}");
        let tb = format!("task-b-{tag}");
        let art = format!("art-{tag}");
        let appr = format!("appr-{tag}");
        let run = format!("run-{tag}");
        match parent {
            Some(pid) => tx.execute(
                "INSERT INTO sessions(id,title,agent,parent,archived) VALUES(?1,?2,'pi',?3,?4)",
                rusqlite::params![sid, format!("s-{tag}"), pid, archived as i64],
            )?,
            None => tx.execute(
                "INSERT INTO sessions(id,title,agent,archived) VALUES(?1,?2,'pi',?3)",
                rusqlite::params![sid, format!("s-{tag}"), archived as i64],
            )?,
        };
        for (tid, prompt) in [(&ta, "pa"), (&tb, "pb")] {
            tx.execute(
                "INSERT INTO tasks(id,session,prompt,state,approval,agent) VALUES(?1,?2,?3,'completed',?4,'pi')",
                rusqlite::params![tid, sid, prompt, appr],
            )?;
        }
        tx.execute(
            "INSERT INTO bots(id,name,alias,role_md,agent,workspace) VALUES(?1,?2,?3,'r','pi','/tmp')",
            rusqlite::params![format!("bot-{tag}"), format!("n-{tag}"), format!("a-{tag}")],
        )?;
        tx.execute(
            "INSERT INTO bot_sessions(bot,session) VALUES(?1,?2)",
            rusqlite::params![format!("bot-{tag}"), sid],
        )?;
        tx.execute(
            "INSERT INTO bot_runs(id,bot,session,task,source,prompt) VALUES(?1,?2,?3,?4,'manual','p')",
            rusqlite::params![format!("brun-{tag}"), format!("bot-{tag}"), sid, tb],
        )?;
        tx.execute(
            "INSERT INTO model_requests(id,session,task,granularity) VALUES(?1,?2,?3,'turn')",
            rusqlite::params![format!("mr-{tag}"), sid, ta],
        )?;
        tx.execute(
            "INSERT INTO artifacts(id,session,head) VALUES(?1,?2,1)",
            rusqlite::params![art, sid],
        )?;
        tx.execute(
            "INSERT INTO artifact_versions(artifact,version,title,format,content,size) VALUES(?1,1,'t','text','c',1)",
            [&art],
        )?;
        tx.execute(
            "INSERT INTO approvals(id,session,task,kind,details,state) VALUES(?1,?2,?3,'bash','{}','completed')",
            rusqlite::params![appr, sid, ta],
        )?;
        let ev_seq: i64 = {
            tx.execute(
                "INSERT INTO events(session,task,kind,text) VALUES(?1,?2,'MessageDelta','hello')",
                rusqlite::params![sid, ta],
            )?;
            tx.query_row("SELECT last_insert_rowid()", [], |r| r.get(0))?
        };
        // A second session-less task event so task FK on events is also exercised.
        tx.execute(
            "INSERT INTO events(session,task,kind,text) VALUES(?1,?2,'TaskCompleted','done')",
            rusqlite::params![sid, tb],
        )?;
        tx.execute(
            "INSERT INTO comments(id,artifact,version,author,anchor,body,notice_seq) VALUES(?1,?2,1,'me','a','body',?3)",
            rusqlite::params![format!("cm-{tag}"), art, ev_seq],
        )?;
        tx.execute(
            "INSERT INTO shares(id,artifact,version,key_hash,expires) VALUES(?1,?2,1,?3,9999999999)",
            rusqlite::params![format!("sh-{tag}"), art, format!("hash-{tag}")],
        )?;
        tx.execute(
            "INSERT INTO notice_overrides(actor,seq,seen) VALUES('desktop',?1,1)",
            [ev_seq],
        )?;
        tx.execute(
            "INSERT INTO notice_snoozes(actor,seq,until) VALUES('desktop',?1,9999999999)",
            [ev_seq],
        )?;
        tx.execute(
            "INSERT INTO routines(id,name,session,prompt,seconds,enabled,last_task) VALUES(?1,'r',?2,'p',60,0,?3)",
            rusqlite::params![format!("routine-{tag}"), sid, tb],
        )?;
        tx.execute(
            "INSERT INTO routine_runs(routine,request_id,task,source) VALUES(?1,?2,?3,'manual')",
            rusqlite::params![format!("routine-{tag}"), format!("req-{tag}"), tb],
        )?;
        tx.execute(
            "INSERT INTO native_sessions(session,adapter,external_id,last_task) VALUES(?1,'pi',?2,?3)",
            rusqlite::params![sid, format!("ext-{tag}"), tb],
        )?;
        tx.execute(
            "INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,task,approval) VALUES(?1,'flow-1',?2,'w','{}','i','o','completed',?3,?4)",
            rusqlite::params![run, sid, ta, appr],
        )?;
        tx.execute(
            "INSERT INTO workflow_steps(run,node,state) VALUES(?1,'n1','completed')",
            [&run],
        )?;
        tx.execute(
            "INSERT INTO tool_results(approval,body) VALUES(?1,'{}')",
            [&appr],
        )?;
        tx.execute(
            "INSERT INTO steering(id,task,text,state) VALUES(?1,?2,'s','unsent')",
            rusqlite::params![format!("st-{tag}"), ta],
        )?;
        tx.execute(
            "INSERT INTO task_questions(id,task,form,state) VALUES(?1,?2,'{}','cancelled')",
            rusqlite::params![format!("q-{tag}"), ta],
        )?;
        tx.execute(
            "INSERT INTO usage(task,provider,model,input,cached,output) VALUES(?1,'p','m',1,0,1)",
            [&ta],
        )?;
        let blob_bytes = format!("blob-bytes-{tag}");
        let blob_sha = aster_context::digest(blob_bytes.as_bytes());
        tx.execute(
            "INSERT INTO attachment_blobs(sha256,mime,data) VALUES(?1,'text/plain',?2)",
            rusqlite::params![blob_sha, blob_bytes.as_bytes()],
        )?;
        tx.execute(
            "INSERT INTO task_files(task,position,name,sha256) VALUES(?1,0,'f.txt',?2)",
            rusqlite::params![ta, blob_sha],
        )?;
        tx.execute(
            "INSERT INTO task_progress(task,snapshot) VALUES(?1,'{\"plan\":[],\"tools\":[],\"more_steps\":false,\"more_tools\":false}')",
            [&ta],
        )?;
        tx.execute(
            "INSERT INTO task_turn_options(task,model) VALUES(?1,'m')",
            [&ta],
        )?;
        tx.execute(
            "INSERT INTO file_changes(id,session,task,root,path,after,created) VALUES(?1,?2,?3,'/r','a.txt',x'61',1)",
            rusqlite::params![format!("fc-{tag}"), sid, ta],
        )?;
        Ok((ta, tb))
    }

    db.transaction(|tx| {
        seed(tx, "root", None, "root", false)?;
        seed(tx, "child", Some("root"), "child", false)?;
        seed(tx, "grand", Some("child"), "grand", false)?;
        seed(tx, "other", None, "other", false)?;
        let violations: i64 =
            tx.query_row("SELECT count(*) FROM pragma_foreign_key_check()", [], |r| {
                r.get(0)
            })?;
        ensure!(
            violations == 0,
            "seed data must be FK-clean, got {violations}"
        );
        Ok(())
    })
    .await?;

    let before: std::collections::BTreeMap<&'static str, i64> = db
        .transaction(|tx| {
            let mut map = std::collections::BTreeMap::new();
            for &t in TABLES {
                let sql = format!("SELECT count(*) FROM {t}");
                let n: i64 = tx.query_row(&sql, [], |r| r.get(0))?;
                ensure!(
                    n > 0 && n % 4 == 0,
                    "{t} count {n} should be 4x symmetric seed"
                );
                map.insert(t, n);
            }
            Ok(map)
        })
        .await?;

    let max_seq_before: i64 = db
        .transaction(|tx| {
            tx.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .await?;

    db.call(Call::Purge {
        session: "root".into(),
    })
    .await?;

    db.transaction(move |tx| {
        let violations: i64 = tx.query_row("SELECT count(*) FROM pragma_foreign_key_check()", [], |r| r.get(0))?;
        ensure!(violations == 0, "post-purge FK violations: {violations}");
        for (t, before_n) in &before {
            let sql = format!("SELECT count(*) FROM {t}");
            let after: i64 = tx.query_row(&sql, [], |r| r.get(0))?;
            let expected = if *t == "events" { before_n / 4 + 1 } else { before_n / 4 };
            ensure!(after == expected, "table {t}: expected {expected} remaining rows, got {after}");
        }
        for sid in ["root", "child", "grand"] {
            let left: i64 = tx.query_row("SELECT count(*) FROM sessions WHERE id=?1", [sid], |r| r.get(0))?;
            ensure!(left == 0, "session {sid} not wiped");
            let tleft: i64 = tx.query_row("SELECT count(*) FROM tasks WHERE session=?1", [sid], |r| r.get(0))?;
            ensure!(tleft == 0, "tasks of {sid} not wiped");
        }
        let audits: i64 = tx.query_row("SELECT count(*) FROM audit WHERE action='session_purged'", [], |r| r.get(0))?;
        ensure!(audits == 1, "audit row for purge missing");
        let wake: i64 = tx.query_row(
            "SELECT count(*) FROM events WHERE session IS NULL AND kind='AgentControlChanged' AND seq > ?1",
            [max_seq_before],
            |r| r.get(0),
        )?;
        ensure!(wake == 1, "wake event with new cursor seq missing");
        Ok(())
    })
    .await?;

    // Busy session rejects purge and rolls back with zero deletions.
    db.transaction(|tx| {
        tx.execute(
            "UPDATE tasks SET state='running' WHERE id='task-a-other'",
            [],
        )?;
        Ok(())
    })
    .await?;
    assert!(
        db.call(Call::Purge {
            session: "other".into(),
        })
        .await
        .is_err()
    );
    db.transaction(|tx| {
        let violations: i64 =
            tx.query_row("SELECT count(*) FROM pragma_foreign_key_check()", [], |r| {
                r.get(0)
            })?;
        ensure!(violations == 0, "rollback left FK violations");
        let n: i64 = tx.query_row("SELECT count(*) FROM sessions WHERE id='other'", [], |r| {
            r.get(0)
        })?;
        ensure!(n == 1, "failed purge must not delete session");
        Ok(())
    })
    .await?;

    // Missing session also fails cleanly.
    assert!(
        db.call(Call::Purge {
            session: "missing".into(),
        })
        .await
        .is_err()
    );

    drop(db);
    let reopened = Store::open(&path)?;
    let ok_sessions = reopened.call(Call::Sessions).await?;
    assert!(
        matches!(ok_sessions, Reply::Sessions(items) if items.len() == 1 && items[0].id == "other")
    );
    drop(reopened);
    let backup = folder.path().join("backup.db");
    crate::snapshot::copy_database(&path, &backup, false)?;
    crate::snapshot::copy_database(&path, &folder.path().join("restore.db"), true)?;

    Ok(())
}

#[tokio::test]
async fn auto_title_only_replaces_unrenamed_provisional_titles() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let db = Store::open(&folder.path().join("aster.db"))?;
    let make = |title: &str| {
        let title = title.to_owned();
        let db = db.clone();
        async move {
            let Reply::Session(session) = db
                .call(Call::Create {
                    title,
                    agent: "pi".into(),
                    project: None,
                })
                .await?
            else {
                bail!("expected session")
            };
            Ok::<_, anyhow::Error>(session.id)
        }
    };

    let auto = make("修复登录循环").await?;
    let long_first_line = "长".repeat(70);
    let long_prompt = format!("{long_first_line}\n补充说明");
    let auto_long = make(&long_first_line.chars().take(64).collect::<String>()).await?;
    let named = make("我指定的名字").await?;

    for (sid, prompt) in [
        (&auto, "修复登录循环\n请检查所有重定向分支"),
        (&auto_long, long_prompt.as_str()),
        (&named, "请帮我排查线上报错"),
    ] {
        db.call(Call::Submit {
            session: sid.clone(),
            id: Uuid::new_v4().to_string(),
            prompt: prompt.into(),
        })
        .await?;
    }
    assert!(
        db.title_candidates().await?.is_empty(),
        "running turns are not titled yet"
    );

    for sid in [&auto, &auto_long, &named] {
        let Reply::History(items) = db
            .call(Call::History {
                session: sid.clone(),
            })
            .await?
        else {
            bail!("expected history")
        };
        db.complete(items[0].id.clone(), None).await?;
    }

    let candidates = db.title_candidates().await?;
    assert_eq!(
        candidates
            .iter()
            .map(|c| c.session.as_str())
            .collect::<Vec<_>>(),
        vec![auto.as_str(), auto_long.as_str()]
    );
    assert_eq!(candidates[0].agent, "pi");

    assert!(
        db.apply_auto_title(auto.clone(), "排查登录重定向循环".into())
            .await?
    );
    assert!(!db.apply_auto_title(auto.clone(), "再次改写".into()).await?);
    assert_eq!(db.title_candidates().await?.len(), 1);

    // A rename while title generation is in flight wins over the late result.
    db.call(Call::Rename {
        session: auto_long.clone(),
        title: "手动命名优先".into(),
    })
    .await?;
    assert!(
        !db.apply_auto_title(auto_long.clone(), "迟到的标题".into())
            .await?
    );
    assert!(db.title_candidates().await?.is_empty());

    let Reply::Session(named_session) = db
        .call(Call::Rename {
            session: named.clone(),
            title: "另一个名字".into(),
        })
        .await?
    else {
        bail!("expected session")
    };
    assert_eq!(named_session.title, "另一个名字");
    drop(db);

    let reopened = Store::open(&folder.path().join("aster.db"))?;
    let Reply::Sessions(sessions) = reopened.call(Call::Sessions).await? else {
        bail!("sessions")
    };
    let titles: std::collections::HashMap<_, _> =
        sessions.into_iter().map(|s| (s.id, s.title)).collect();
    assert_eq!(
        titles.get(&auto).map(String::as_str),
        Some("排查登录重定向循环")
    );
    assert_eq!(
        titles.get(&auto_long).map(String::as_str),
        Some("手动命名优先")
    );
    Ok(())
}
