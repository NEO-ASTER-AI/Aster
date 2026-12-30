//! Durable, per-turn instructions for negotiated ACP steering. A command can
//! leave pending once. Only a peer acknowledgement makes it part of context.
use super::*;
use aster_protocol::{Steering, SteeringOutcome};

pub(super) fn copy_accepted(db: &Transaction, source: &str, target: &str) -> Result<()> {
    let mut query =
        db.prepare("SELECT text FROM steering WHERE task=? AND state='injected' ORDER BY seq")?;
    for row in query.query_map([source], |row| row.get::<_, String>(0))? {
        db.execute(
            "INSERT INTO steering(id,task,text,state) VALUES(?,?,?,'injected')",
            params![Uuid::new_v4().to_string(), target, row?],
        )?;
    }
    Ok(())
}

impl Store {
    pub(super) async fn submit_steering(
        &self,
        session: String,
        task: String,
        id: String,
        text: String,
    ) -> Result<Reply> {
        ensure!(
            Uuid::parse_str(&id)?.to_string() == id
                && !text.trim().is_empty()
                && text.len() <= 16384
                && !text.contains('\0'),
            "invalid steering request"
        );
        let signal = self.steering.clone();
        self.transaction(move |db| {
            get_session(db, &session)?;
            let duplicate = db
                .query_row(
                    "SELECT g.task=?1 AND t.session=?2 AND g.text=?3 FROM steering g
                 JOIN tasks t ON t.id=g.task WHERE g.id=?4",
                    params![task, session, text, id],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?;
            if let Some(same) = duplicate {
                ensure!(same, "steering id reused");
                return Ok(Reply::Ok);
            }
            ensure!(
                db.prepare(
                    "SELECT 1 FROM tasks WHERE id=?1 AND session=?2 AND state='running'
                     AND steerable=1 AND approval IS NULL
                     AND NOT EXISTS(SELECT 1 FROM task_questions WHERE task=?1 AND state='pending')
                     AND NOT EXISTS(SELECT 1 FROM approvals WHERE task=?1 AND state='pending')",
                )?
                .exists(params![task, session])?,
                "turn is not accepting instructions"
            );
            let (count, bytes): (i64, i64) = db.query_row(
                "SELECT count(*),coalesce(sum(length(CAST(text AS BLOB))),0)
                 FROM steering WHERE task=?",
                [&task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            ensure!(
                count < 32 && bytes + text.len() as i64 <= 65536,
                "turn steering limit reached"
            );
            db.execute(
                "INSERT INTO steering(id,task,text,state) VALUES(?,?,?,'pending')",
                params![id, task, text],
            )?;
            emit(db, &session, Some(&task), "SteeringRequested", &id)?;
            // The runtime reads under the same lock, so a wake cannot race
            // ahead of commit. A dropped HTTP request cannot lose the wake.
            signal.send_replace(());
            Ok(Reply::Ok)
        })
        .await
    }

    pub async fn open_steering(&self, task: &Task) -> Result<watch::Receiver<()>> {
        let signal = self.steering.subscribe();
        let (sid, id) = (task.session.clone(), task.id.clone());
        self.transaction(move |db| {
            let changed = db.execute(
                "UPDATE tasks SET steerable=1 WHERE id=? AND session=? AND state='running'",
                params![id, sid],
            )?;
            ensure!(changed == 1, "turn no longer running");
            emit(db, &sid, Some(&id), "SteeringAvailable", "")
        })
        .await?;
        Ok(signal)
    }

    pub async fn take_steering(&self, task: &Task) -> Result<Option<Steering>> {
        let (sid, id) = (task.session.clone(), task.id.clone());
        self.transaction(move |db| {
            let next = db
                .query_row(
                    "UPDATE steering SET state='sending' WHERE seq=(
                    SELECT g.seq FROM steering g JOIN tasks t ON t.id=g.task
                    WHERE t.id=?1 AND t.session=?2 AND t.state='running' AND t.steerable=1
                    AND g.state='pending' AND NOT EXISTS(
                       SELECT 1 FROM steering WHERE task=?1 AND state='sending'
                    ) ORDER BY g.seq LIMIT 1
                 ) RETURNING id,text,state",
                    params![id, sid],
                    |r| {
                        Ok(Steering {
                            id: r.get(0)?,
                            text: r.get(1)?,
                            state: r.get(2)?,
                        })
                    },
                )
                .optional()?;
            if let Some(instruction) = &next {
                emit(db, &sid, Some(&id), "SteeringDispatched", &instruction.id)?;
            }
            Ok(next)
        })
        .await
    }

    pub async fn acknowledge_steering(
        &self,
        task: &Task,
        id: String,
        outcome: SteeringOutcome,
    ) -> Result<()> {
        let (sid, tid) = (task.session.clone(), task.id.clone());
        self.transaction(move |db| {
            let changed = db.execute(
                "UPDATE steering SET state=? WHERE id=? AND task=? AND state='sending'",
                params![outcome.name(), id, tid],
            )?;
            ensure!(changed == 1, "unexpected steering response");
            let detail = serde_json::json!({"id":id,"state":outcome.name()});
            emit(
                db,
                &sid,
                Some(&tid),
                "SteeringResolved",
                &detail.to_string(),
            )
        })
        .await
    }
}
