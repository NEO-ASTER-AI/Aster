//! Five-mode routine creation/update & preview persistence.
use anyhow::{Context, Result, anyhow, bail, ensure};
use aster_protocol::{ExtensionAction, Reply, ScheduleSpec};
use rusqlite::{OptionalExtension, Transaction, params};

pub(crate) fn handle(db: &Transaction, actor: &str, op: &ExtensionAction) -> Result<Reply> {
    match op {
        ExtensionAction::PreviewSchedule { schedule } => {
            let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
            crate::schedule::validate_spec(schedule, now).map_err(|error| anyhow!(error))?;
            let next = crate::schedule::next_occurrences(schedule, now, 3, db)?;
            Ok(Reply::SchedulePreview { next, now })
        }
        ExtensionAction::SaveRoutine {
            id,
            name,
            session,
            prompt,
            schedule,
            bot,
        } => {
            crate::validate_title(name)?;
            ensure!(
                !prompt.trim().is_empty() && prompt.len() <= 65536,
                "invalid routine prompt"
            );
            ensure!(
                !crate::get_session(db, session)?.archived,
                "invalid routine session"
            );
            let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
            crate::schedule::validate_spec(schedule, now).map_err(|error| anyhow!(error))?;
            if let Some(bot_id) = bot.as_deref() {
                ensure!(!bot_id.trim().is_empty(), "invalid routine bot");
                let exists: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM bots WHERE id=?)",
                    [bot_id],
                    |r| r.get(0),
                )?;
                ensure!(exists, "unknown bot");
            }
            let schedule_json = serde_json::to_string(schedule)?;
            let seconds = match schedule {
                ScheduleSpec::Interval { seconds } => *seconds,
                _ => 60,
            };
            let next = crate::schedule::next_after(schedule, now, db)?;
            ensure!(next.is_some(), "该调度规则在未来没有可执行的触发时间");
            match id {
                Some(id) => {
                    let old_session: String = db
                        .query_row("SELECT session FROM routines WHERE id=?", [id], |r| {
                            r.get(0)
                        })
                        .optional()?
                        .with_context(|| format!("unknown routine {id}"))?;
                    db.execute(
                        "UPDATE routines SET name=?,session=?,prompt=?,seconds=?,next=?,schedule=?,bot=? WHERE id=?",
                        params![name, session, prompt, seconds, next, schedule_json, bot, id],
                    )?;
                    crate::identity::audit(db, actor, "routine_updated", id)?;
                    crate::emit(db, &old_session, None, "RoutineChanged", id)?;
                    if old_session != *session {
                        crate::emit(db, session, None, "RoutineChanged", id)?;
                    }
                }
                None => {
                    let id = uuid::Uuid::new_v4().to_string();
                    db.execute(
                        "INSERT INTO routines(id,name,session,prompt,seconds,enabled,next,schedule,bot) VALUES(?,?,?,?,?,1,?,?,?)",
                        params![id, name, session, prompt, seconds, next, schedule_json, bot],
                    )?;
                    crate::identity::audit(db, actor, "routine_created", &id)?;
                    crate::emit(db, session, None, "RoutineChanged", &id)?;
                }
            }
            crate::extensions::routines(db)
        }
        _ => bail!("unsupported routine schedule action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use std::sync::Arc;

    async fn store_with_session() -> (tempfile::TempDir, Store, String) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let session = store
            .transaction(|db| Ok(crate::create(db, "test".into(), "agent".into(), None, None)?.id))
            .await
            .unwrap();
        (root, store, session)
    }

    fn future_once(offset: i64) -> ScheduleSpec {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        ScheduleSpec::Once { at: now + offset }
    }

    fn find<'a>(items: &'a [aster_protocol::Routine], name: &str) -> &'a aster_protocol::Routine {
        items
            .iter()
            .find(|routine| routine.name == name)
            .unwrap_or_else(|| panic!("routine {name} listed"))
    }

    async fn save(
        store: &Store,
        name: &str,
        session: &str,
        schedule: ScheduleSpec,
        bot: Option<String>,
    ) -> Result<Reply> {
        store
            .extension(
                "admin".into(),
                ExtensionAction::SaveRoutine {
                    id: None,
                    name: name.into(),
                    session: session.into(),
                    prompt: "检查进展".into(),
                    schedule,
                    bot,
                },
                Arc::new(vec![]),
            )
            .await
    }

    #[tokio::test]
    async fn five_modes_persist_schedule_seconds_and_bot_columns() {
        let (_root, store, session) = store_with_session().await;
        let bot_id = "bot-1";
        let insert_bot = bot_id.to_owned();
        store
            .transaction(move |db| {
                db.execute(
                    "INSERT INTO bots(id,name,alias,role_md,agent,workspace) VALUES(?,?,?,?,?,?)",
                    params![insert_bot, "助理", "assistant", "职责", "agent", "/tmp/bot"],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let modes = [
            ("一次", future_once(3_600)),
            ("每隔", ScheduleSpec::Interval { seconds: 900 }),
            (
                "每天",
                ScheduleSpec::Daily {
                    time: "09:00".into(),
                },
            ),
            (
                "每周",
                ScheduleSpec::Weekly {
                    days: vec![0, 2],
                    time: "08:00".into(),
                },
            ),
            (
                "Cron",
                ScheduleSpec::Cron {
                    expr: "0 9 * * 1-5".into(),
                },
            ),
        ];
        let mut expected = Vec::new();
        for (index, (name, spec)) in modes.into_iter().enumerate() {
            let bot = (index == 1).then(|| bot_id.to_string());
            save(&store, name, &session, spec.clone(), bot)
                .await
                .unwrap();
            expected.push((name, spec));
        }
        let Reply::Routines(items) = store
            .extension("admin".into(), ExtensionAction::Routines, Arc::new(vec![]))
            .await
            .unwrap()
        else {
            panic!("routines reply")
        };
        assert_eq!(items.len(), 5);
        for (name, spec) in &expected {
            let routine = find(&items, name);
            assert_eq!(routine.schedule.as_ref(), Some(spec));
            assert!(routine.enabled);
            assert!(routine.next.is_some());
            let expected_seconds = match spec {
                ScheduleSpec::Interval { seconds } => *seconds,
                _ => 60,
            };
            assert_eq!(routine.seconds, expected_seconds);
            assert_eq!(routine.bot.as_deref(), (name == &"每隔").then_some(bot_id));
        }
        let interval_next = find(&items, "每隔").next.unwrap();
        let now: i64 = store
            .transaction(|db| Ok(db.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?))
            .await
            .unwrap();
        assert!(interval_next > now);
    }

    #[tokio::test]
    async fn once_tick_runs_once_and_clears_next_and_enabled() {
        let (_root, store, session) = store_with_session().await;
        save(&store, "一次任务", &session, future_once(3_600), None)
            .await
            .unwrap();
        store
            .transaction(|db| {
                db.execute("UPDATE routines SET next=unixepoch()-1", [])?;
                crate::extensions::tick(db)?;
                Ok(())
            })
            .await
            .unwrap();
        let (enabled, next, runs): (bool, Option<i64>, i64) = store
            .transaction(|db| {
                let enabled =
                    db.query_row("SELECT enabled FROM routines", [], |r| r.get::<_, bool>(0))?;
                let next = db.query_row("SELECT next FROM routines", [], |r| r.get(0))?;
                let runs = db.query_row("SELECT count(*) FROM routine_runs", [], |r| r.get(0))?;
                Ok((enabled, next, runs))
            })
            .await
            .unwrap();
        assert!(!enabled);
        assert_eq!(next, None);
        assert_eq!(runs, 1);
        store
            .transaction(|db| {
                crate::extensions::tick(db)?;
                Ok(())
            })
            .await
            .unwrap();
        let runs: i64 = store
            .transaction(|db| {
                Ok(db.query_row("SELECT count(*) FROM routine_runs", [], |r| r.get(0))?)
            })
            .await
            .unwrap();
        assert_eq!(runs, 1);
    }

    #[tokio::test]
    async fn once_tick_defers_while_previous_run_is_busy_instead_of_dropping_it() {
        let (_root, store, session) = store_with_session().await;
        save(&store, "一次忙碌延迟", &session, future_once(3_600), None)
            .await
            .unwrap();
        let rid: String = store
            .transaction(|db| Ok(db.query_row("SELECT id FROM routines", [], |r| r.get(0))?))
            .await
            .unwrap();
        store
            .transaction(move |db| {
                db.execute(
                    "INSERT INTO tasks(id,session,agent,prompt,state) VALUES('busy-task',?1,'test','prev','running')",
                    [&session],
                )?;
                db.execute(
                    "INSERT INTO routine_runs(routine,request_id,task,source) VALUES(?1,'req-busy','busy-task','timer')",
                    [&rid],
                )?;
                db.execute("UPDATE routines SET next=unixepoch()-1", [])?;
                crate::extensions::tick(db)?;
                Ok(())
            })
            .await
            .unwrap();
        let (enabled, deferred_next, runs): (bool, Option<i64>, i64) = store
            .transaction(|db| {
                let enabled: bool =
                    db.query_row("SELECT enabled FROM routines", [], |r| r.get(0))?;
                let next: Option<i64> =
                    db.query_row("SELECT next FROM routines", [], |r| r.get(0))?;
                let count: i64 =
                    db.query_row("SELECT count(*) FROM routine_runs", [], |r| r.get(0))?;
                Ok((enabled, next, count))
            })
            .await
            .unwrap();
        assert!(enabled, "busy once must stay enabled");
        let now: i64 = store
            .transaction(|db| Ok(db.query_row("SELECT unixepoch()", [], |r| r.get(0))?))
            .await
            .unwrap();
        assert!(
            deferred_next.is_some_and(|n| n > now && n <= now + 20),
            "busy once must defer into near future"
        );
        assert_eq!(runs, 1, "busy once must not trigger duplicate task");

        store
            .transaction(|db| {
                db.execute(
                    "UPDATE tasks SET state='completed' WHERE id='busy-task'",
                    [],
                )?;
                db.execute("UPDATE routines SET next=unixepoch()-1", [])?;
                crate::extensions::tick(db)?;
                Ok(())
            })
            .await
            .unwrap();
        let (enabled2, next2, runs2): (bool, Option<i64>, i64) = store
            .transaction(|db| {
                let enabled: bool =
                    db.query_row("SELECT enabled FROM routines", [], |r| r.get(0))?;
                let next: Option<i64> =
                    db.query_row("SELECT next FROM routines", [], |r| r.get(0))?;
                let count: i64 =
                    db.query_row("SELECT count(*) FROM routine_runs", [], |r| r.get(0))?;
                Ok((enabled, next, count))
            })
            .await
            .unwrap();
        assert!(!enabled2);
        assert_eq!(next2, None);
        assert_eq!(runs2, 2);
    }

    #[tokio::test]
    async fn daily_weekly_and_cron_next_strictly_future_and_match_local_wall_clock() {
        let (_root, store, session) = store_with_session().await;
        save(
            &store,
            "每天",
            &session,
            ScheduleSpec::Daily {
                time: "09:30".into(),
            },
            None,
        )
        .await
        .unwrap();
        save(
            &store,
            "每周",
            &session,
            ScheduleSpec::Weekly {
                days: vec![1, 5],
                time: "08:30".into(),
            },
            None,
        )
        .await
        .unwrap();
        save(
            &store,
            "Cron",
            &session,
            ScheduleSpec::Cron {
                expr: "0 9 * * 1-5".into(),
            },
            None,
        )
        .await
        .unwrap();
        let Reply::Routines(items) = store
            .extension("admin".into(), ExtensionAction::Routines, Arc::new(vec![]))
            .await
            .unwrap()
        else {
            panic!("routines reply")
        };
        let now: i64 = store
            .transaction(|db| Ok(db.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))?))
            .await
            .unwrap();
        let daily_next = find(&items, "每天").next.unwrap();
        let weekly_next = find(&items, "每周").next.unwrap();
        let cron_next = find(&items, "Cron").next.unwrap();
        for next in [daily_next, weekly_next, cron_next] {
            assert!(next > now);
        }
        let time: String = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT strftime('%H:%M', ?1, 'unixepoch', 'localtime')",
                    [daily_next],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(time, "09:30");
        let weekly_local: (String, String) = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT strftime('%H:%M', ?1, 'unixepoch', 'localtime'), strftime('%w', ?1, 'unixepoch', 'localtime')",
                    [weekly_next],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(weekly_local.0, "08:30");
        assert!(matches!(weekly_local.1.as_str(), "1" | "5"));
        let cron_local: (String, String) = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT strftime('%H:%M', ?1, 'unixepoch', 'localtime'), strftime('%w', ?1, 'unixepoch', 'localtime')",
                    [cron_next],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(cron_local.0, "09:00");
        assert!(matches!(cron_local.1.as_str(), "1" | "2" | "3" | "4" | "5"));
    }

    #[tokio::test]
    async fn preview_lists_three_increasing_occurrences_and_once_lists_one() {
        let (_root, store, _session) = store_with_session().await;
        let Reply::SchedulePreview { next, now } = store
            .extension(
                "admin".into(),
                ExtensionAction::PreviewSchedule {
                    schedule: ScheduleSpec::Cron {
                        expr: "*/15 * * * *".into(),
                    },
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("preview reply")
        };
        assert_eq!(next.len(), 3);
        assert!(now > 0);
        assert!(next[0] > now);
        assert_eq!(next[1] - next[0], 900);
        assert_eq!(next[2] - next[1], 900);
        let once = future_once(7_200);
        let Reply::SchedulePreview { next, .. } = store
            .extension(
                "admin".into(),
                ExtensionAction::PreviewSchedule {
                    schedule: once.clone(),
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("preview reply")
        };
        let ScheduleSpec::Once { at } = once else {
            unreachable!()
        };
        assert_eq!(next, vec![at]);
        assert!(
            store
                .extension(
                    "admin".into(),
                    ExtensionAction::PreviewSchedule {
                        schedule: ScheduleSpec::Cron {
                            expr: "not a cron".into(),
                        },
                    },
                    Arc::new(vec![]),
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn invalid_schedule_bot_session_and_past_once_are_rejected_without_rows() {
        let (_root, store, session) = store_with_session().await;
        let bad_cron = save(
            &store,
            "坏 Cron",
            &session,
            ScheduleSpec::Cron {
                expr: "0 9 * *".into(),
            },
            None,
        )
        .await;
        assert!(bad_cron.is_err());
        let past_once = save(
            &store,
            "过去",
            &session,
            ScheduleSpec::Once { at: 1_000_000 },
            None,
        )
        .await;
        assert!(past_once.is_err());
        let missing_bot = save(
            &store,
            "无 Bot",
            &session,
            ScheduleSpec::Daily {
                time: "09:00".into(),
            },
            Some("missing-bot".into()),
        )
        .await;
        assert!(missing_bot.is_err());
        let empty_bot = save(
            &store,
            "空 Bot",
            &session,
            ScheduleSpec::Daily {
                time: "09:00".into(),
            },
            Some(String::new()),
        )
        .await;
        assert!(empty_bot.is_err());
        let missing_session = save(
            &store,
            "无会话",
            "missing-session",
            ScheduleSpec::Daily {
                time: "09:00".into(),
            },
            None,
        )
        .await;
        assert!(missing_session.is_err());
        let rows: i64 = store
            .transaction(|db| Ok(db.query_row("SELECT count(*) FROM routines", [], |r| r.get(0))?))
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[tokio::test]
    async fn update_preserves_disabled_flag_and_rewrites_schedule() {
        let (_root, store, session) = store_with_session().await;
        save(
            &store,
            "每天任务",
            &session,
            ScheduleSpec::Daily {
                time: "09:00".into(),
            },
            None,
        )
        .await
        .unwrap();
        let Reply::Routines(items) = store
            .extension("admin".into(), ExtensionAction::Routines, Arc::new(vec![]))
            .await
            .unwrap()
        else {
            panic!("routines reply")
        };
        let id = items[0].id.clone();
        store
            .extension(
                "admin".into(),
                ExtensionAction::Enable {
                    id: id.clone(),
                    enabled: false,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap();
        let new_spec = ScheduleSpec::Cron {
            expr: "30 8 * * 1-5".into(),
        };
        let Reply::Routines(items) = store
            .extension(
                "admin".into(),
                ExtensionAction::SaveRoutine {
                    id: Some(id.clone()),
                    name: "改名任务".into(),
                    session: session.clone(),
                    prompt: "新提示".into(),
                    schedule: new_spec.clone(),
                    bot: None,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("routines reply")
        };
        let updated = items.iter().find(|routine| routine.id == id).unwrap();
        assert_eq!(updated.name, "改名任务");
        assert_eq!(updated.schedule.as_ref(), Some(&new_spec));
        assert!(!updated.enabled);
        assert!(updated.next.is_some());
        assert!(
            store
                .extension(
                    "admin".into(),
                    ExtensionAction::SaveRoutine {
                        id: Some("missing-routine".into()),
                        name: "缺失".into(),
                        session,
                        prompt: "x".into(),
                        schedule: new_spec,
                        bot: None,
                    },
                    Arc::new(vec![]),
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn routine_run_duration_is_reported_once_the_task_finishes() {
        let (_root, store, session) = store_with_session().await;
        save(
            &store,
            "计时任务",
            &session,
            ScheduleSpec::Interval { seconds: 3_600 },
            None,
        )
        .await
        .unwrap();
        let Reply::Routines(items) = store
            .extension("admin".into(), ExtensionAction::Routines, Arc::new(vec![]))
            .await
            .unwrap()
        else {
            panic!("routines reply")
        };
        let id = items[0].id.clone();
        let request_id = uuid::Uuid::new_v4().to_string();
        let Reply::Triggered { task } = store
            .extension(
                "admin".into(),
                ExtensionAction::Trigger {
                    id: id.clone(),
                    request_id,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("triggered reply")
        };
        let Reply::RoutineRuns(runs) = store
            .extension(
                "admin".into(),
                ExtensionAction::RoutineRuns { id: id.clone() },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("runs reply")
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].duration_secs, None);
        let task_id = task.clone();
        let run_routine = id.clone();
        store
            .transaction(move |db| {
                let created: i64 = db.query_row(
                    "SELECT created FROM routine_runs WHERE routine=?",
                    [&run_routine],
                    |r| r.get(0),
                )?;
                db.execute(
                    "INSERT INTO events(session,task,kind,text,created) VALUES(?,?,?,?,?)",
                    params![session, task_id, "AgentFinished", "done", created + 5],
                )?;
                db.execute("UPDATE tasks SET state='completed' WHERE id=?", [&task_id])?;
                Ok(())
            })
            .await
            .unwrap();
        let Reply::RoutineRuns(runs) = store
            .extension(
                "admin".into(),
                ExtensionAction::RoutineRuns { id },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!("runs reply")
        };
        assert_eq!(runs[0].duration_secs, Some(5));
    }

    #[tokio::test]
    async fn enable_recomputes_next_from_schedule_and_rejects_past_once() {
        let (_root, store, session) = store_with_session().await;
        save(
            &store,
            "每日启用",
            &session,
            ScheduleSpec::Daily {
                time: "07:45".into(),
            },
            None,
        )
        .await
        .unwrap();
        let rid: String = store
            .transaction(|db| Ok(db.query_row("SELECT id FROM routines", [], |r| r.get(0))?))
            .await
            .unwrap();
        store
            .extension(
                "admin".into(),
                ExtensionAction::Enable {
                    id: rid.clone(),
                    enabled: false,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap();
        store
            .extension(
                "admin".into(),
                ExtensionAction::Enable {
                    id: rid.clone(),
                    enabled: true,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap();
        let (enabled, next, raw): (bool, Option<i64>, String) = store
            .transaction(move |db| {
                let e: bool =
                    db.query_row("SELECT enabled FROM routines WHERE id=?1", [&rid], |r| {
                        r.get(0)
                    })?;
                let n: Option<i64> =
                    db.query_row("SELECT next FROM routines WHERE id=?1", [&rid], |r| {
                        r.get(0)
                    })?;
                let r: String =
                    db.query_row("SELECT schedule FROM routines WHERE id=?1", [&rid], |r| {
                        r.get(0)
                    })?;
                Ok((e, n, r))
            })
            .await
            .unwrap();
        assert!(enabled);
        let spec: ScheduleSpec = serde_json::from_str(&raw).unwrap();
        let expected = store
            .transaction(move |db| {
                let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                Ok(crate::schedule::next_after(&spec, now, db)?)
            })
            .await
            .unwrap();
        assert_eq!(next, expected);
        assert!(next.is_some());

        // Past Once cannot be re-enabled.
        let past_rid = uuid::Uuid::new_v4().to_string();
        let past_rid_tx = past_rid.clone();
        let session_tx = session.clone();
        store
            .transaction(move |db| {
                db.execute(
                    "INSERT INTO routines(id,name,session,prompt,seconds,enabled,next,schedule) VALUES(?1,'过期一次',?2,'x',60,0,unixepoch(),?3)",
                    params![past_rid_tx, session_tx, serde_json::to_string(&ScheduleSpec::Once { at: 1000 }).unwrap()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(
            store
                .extension(
                    "admin".into(),
                    ExtensionAction::Enable {
                        id: past_rid,
                        enabled: true
                    },
                    Arc::new(vec![])
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn tick_isolates_failing_routine_without_aborting_others() {
        let (_root, store, session) = store_with_session().await;
        save(
            &store,
            "正常任务",
            &session,
            ScheduleSpec::Interval { seconds: 60 },
            None,
        )
        .await
        .unwrap();
        let bad_session = store
            .transaction(|db| {
                Ok(crate::create(db, "坏会话".into(), "agent".into(), None, None)?.id)
            })
            .await
            .unwrap();
        save(
            &store,
            "失败任务",
            &bad_session,
            ScheduleSpec::Interval { seconds: 60 },
            None,
        )
        .await
        .unwrap();
        store
            .transaction(move |db| {
                // Archive target session so Call::Submit rejects this routine.
                db.execute("UPDATE sessions SET archived=1 WHERE id=?1", [&bad_session])?;
                db.execute("UPDATE routines SET next=unixepoch()-1", [])?;
                // Must NOT return Err even though one routine fails to trigger.
                crate::extensions::tick(db)?;
                Ok(())
            })
            .await
            .unwrap();
        let good_runs: i64 = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM routine_runs r JOIN routines u ON u.id=r.routine WHERE u.name='正常任务'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        let bad_runs: i64 = store
            .transaction(|db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM routine_runs r JOIN routines u ON u.id=r.routine WHERE u.name='失败任务'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            good_runs, 1,
            "healthy routine must still run despite sibling failure"
        );
        assert_eq!(
            bad_runs, 0,
            "failed routine must roll back partial rows via savepoint"
        );
    }
}
