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
