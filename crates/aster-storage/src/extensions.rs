//! Persistent, declarative skills and fixed-input bot routines.
use super::*;
use aster_protocol::{ExtensionAction as Op, Package, Routine, Skill};
use std::collections::BTreeMap;

fn digest(manifest: &Skill) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(manifest)?)
    ))
}
pub fn validate_catalog(skills: &[Skill]) -> Result<()> {
    let mut names = std::collections::HashSet::new();
    for s in skills {
        validate_title(&s.name)?;
        ensure!(
            names.insert(&s.name)
                && s.version > 0
                && s.description.len() <= 1024
                && !s.instructions.trim().is_empty()
                && s.instructions.len() <= 32768,
            "invalid or duplicate skill"
        );
    }
    Ok(())
}
fn routines(db: &Transaction) -> Result<Reply> {
    let mut stmt=db.prepare("SELECT r.*,t.state FROM routines r LEFT JOIN tasks t ON t.id=r.last_task ORDER BY r.rowid DESC")?;
    Ok(Reply::Routines(
        stmt.query_map([], |r| {
            Ok(Routine {
                id: r.get("id")?,
                name: r.get("name")?,
                session: r.get("session")?,
                prompt: r.get("prompt")?,
                seconds: r.get("seconds")?,
                enabled: r.get("enabled")?,
                next: r.get("next")?,
                last_task: r.get("last_task")?,
                last_state: r.get("state")?,
                webhook: r.get::<_, Option<String>>("hook_hash")?.is_some(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?,
    ))
}
fn trigger(db: &Transaction, id: &str, request: &str, source: &str) -> Result<String> {
    ensure!(
        Uuid::parse_str(request)?.to_string() == request,
        "invalid request id"
    );
    let (session, prompt): (String, String) = db.query_row(
        "SELECT session,prompt FROM routines WHERE id=? AND enabled",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if let Some(task) = db
        .query_row(
            "SELECT task FROM routine_runs WHERE routine=? AND request_id=?",
            params![id, request],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(task);
    }
    if source == "hook" {
        ensure!(db.execute("UPDATE routines SET last_hook=unixepoch() WHERE id=? AND (last_hook IS NULL OR last_hook<=unixepoch()-60)",[id])?==1,"hook rate limit");
    }
    let task = Uuid::new_v4().to_string();
    dispatch(
        db,
        Call::Submit {
            session: session.clone(),
            id: task.clone(),
            prompt,
        },
    )?;
    db.execute(
        "INSERT INTO routine_runs(routine,request_id,task,source) VALUES(?,?,?,?)",
        params![id, request, task, source],
    )?;
    db.execute(
        "UPDATE routines SET last_task=? WHERE id=?",
        params![task, id],
    )?;
    emit(db, &session, Some(&task), "RoutineTriggered", id)?;
    Ok(task)
}
// Coalesce missed ticks and never accumulate timer jobs behind an unfinished run.
fn tick(db: &Transaction) -> Result<()> {
    let mut stmt=db.prepare("SELECT r.id, EXISTS(SELECT 1 FROM routine_runs u JOIN tasks t ON t.id=u.task WHERE u.routine=r.id AND t.state IN ('running','queued','cancelling')) FROM routines r WHERE enabled=1 AND next<=unixepoch() ORDER BY next LIMIT 64")?;
    let due = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, busy) in due {
        db.execute(
            "UPDATE routines SET next=next+((unixepoch()-next)/seconds+1)*seconds WHERE id=?",
            [&id],
        )?;
        if !busy {
            trigger(db, &id, &Uuid::new_v4().to_string(), "timer")?;
        }
    }
    Ok(())
}

fn handle(db: &Transaction, actor: &str, op: Op, skills: &[Skill]) -> Result<Reply> {
    match op {
        Op::Catalog => {
            let mut packages = BTreeMap::new();
            for s in skills {
                packages.insert(
                    s.name.clone(),
                    Package {
                        skill: s.clone(),
                        installed: None,
                        digest: digest(s)?,
                    },
                );
            }
            let mut stmt = db.prepare("SELECT manifest FROM skills")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let skill: Skill = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                let version = skill.version;
                let p = packages.entry(skill.name.clone()).or_insert(Package {
                    digest: digest(&skill)?,
                    skill,
                    installed: None,
                });
                if p.skill.version <= version {
                    p.skill = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                    p.digest = digest(&p.skill)?;
                }
                p.installed = Some(version);
            }
            Ok(Reply::Catalog(packages.into_values().collect()))
        }
        Op::Install {
            name,
            digest: expected,
        } => {
            let s = skills
                .iter()
                .find(|s| s.name == name)
                .context("unknown skill")?;
            ensure!(digest(s)? == expected, "package changed");
            ensure!(db.execute("INSERT INTO skills(name,version,manifest) VALUES(?,?,?) ON CONFLICT(name) DO UPDATE SET version=excluded.version,manifest=excluded.manifest WHERE excluded.version>skills.version",params![name,s.version,serde_json::to_string(s)?])?==1,"version must increase");
            identity::audit(db, actor, "install", &name)?;
            handle(db, actor, Op::Catalog, skills)
        }
        Op::Uninstall { name } => {
            ensure!(
                db.execute("DELETE FROM skills WHERE name=?", [&name])? == 1,
                "not installed"
            );
            identity::audit(db, actor, "uninstall", &name)?;
            handle(db, actor, Op::Catalog, skills)
        }
        Op::UseSkill {
            name,
            session,
            input,
            request_id,
        } => {
            let raw: String =
                db.query_row("SELECT manifest FROM skills WHERE name=?", [&name], |r| {
                    r.get(0)
                })?;
            let skill: Skill = serde_json::from_str(&raw)?;
            let prompt = aster_workflow::render(&skill.instructions, &input, &input)?;
            dispatch(
                db,
                Call::Submit {
                    session,
                    id: request_id,
                    prompt,
                },
            )
        }
        Op::Routines => routines(db),
        Op::Create {
            name,
            session,
            prompt,
            seconds,
        } => {
            validate_title(&name)?;
            ensure!(
                !prompt.trim().is_empty()
                    && prompt.len() <= 65536
                    && !get_session(db, &session)?.archived,
                "invalid routine"
            );
            ensure!(
                seconds == 0 || (60..=31536000).contains(&seconds),
                "invalid interval"
            );
            let id = Uuid::new_v4().to_string();
            db.execute("INSERT INTO routines(id,name,session,prompt,seconds,next) VALUES(?1,?2,?3,?4,?5,unixepoch()+nullif(?5,0))",params![id,name,session,prompt,seconds])?;
            identity::audit(db, actor, "routine_created", &id)?;
            emit(db, &session, None, "RoutineChanged", &id)?;
            routines(db)
        }
        Op::Enable { id, enabled } => {
            let sid:String=db.query_row("UPDATE routines SET enabled=?1,next=CASE WHEN ?1 THEN unixepoch()+nullif(seconds,0) END WHERE id=?2 RETURNING session",params![enabled,id],|r|r.get(0))?;
            ensure!(!enabled || !get_session(db, &sid)?.archived, "archived");
            identity::audit(
                db,
                actor,
                if enabled {
                    "routine_enabled"
                } else {
                    "routine_disabled"
                },
                &id,
            )?;
            emit(db, &sid, None, "RoutineChanged", &id)?;
            routines(db)
        }
        Op::Remove { id } => {
            let sid: String = db.query_row(
                "DELETE FROM routines WHERE id=? RETURNING session",
                [&id],
                |r| r.get(0),
            )?;
            identity::audit(db, actor, "routine_removed", &id)?;
            emit(db, &sid, None, "RoutineChanged", &id)?;
            routines(db)
        }
        Op::Trigger { id, request_id } => Ok(Reply::Triggered {
            task: trigger(db, &id, &request_id, "manual")?,
        }),
        Op::Webhook { id, enabled } => {
            let key = format!(
                "hook_{}",
                rand::random::<[u8; 32]>()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            let hash = enabled.then(|| format!("{:x}", Sha256::digest(key.as_bytes())));
            let sid: String = db.query_row(
                "UPDATE routines SET hook_hash=?,last_hook=NULL WHERE id=? RETURNING session",
                params![hash, id],
                |r| r.get(0),
            )?;
            identity::audit(
                db,
                actor,
                if enabled {
                    "hook_rotated"
                } else {
                    "hook_revoked"
                },
                &id,
            )?;
            emit(db, &sid, None, "RoutineChanged", &id)?;
            if enabled {
                Ok(Reply::Hook { key })
            } else {
                routines(db)
            }
        }
        Op::Result { approval } => {
            let json: String = db.query_row(
                "SELECT body FROM tool_results WHERE approval=?",
                [approval],
                |r| r.get(0),
            )?;
            Ok(Reply::ToolResult(serde_json::from_str(&json)?))
        }
        _ => bail!("requires MCP client"),
    }
}
impl Store {
    pub async fn extension(&self, actor: String, op: Op, skills: Arc<Vec<Skill>>) -> Result<Reply> {
        self.transaction(move |db| handle(db, &actor, op, &skills))
            .await
    }
    pub async fn webhook(&self, key: &str, request_id: String) -> Result<String> {
        ensure!(key.starts_with("hook_") && key.len() == 69, "invalid key");
        let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
        self.transaction(move |db| {
            let id: String = db.query_row(
                "SELECT id FROM routines WHERE hook_hash=? AND enabled",
                [hash],
                |r| r.get(0),
            )?;
            trigger(db, &id, &request_id, "hook")
        })
        .await
    }
    pub async fn schedule_routines(&self) -> Result<()> {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            self.transaction(tick).await?;
        }
    }
    pub async fn tool_result(&self, id: String, body: serde_json::Value) -> Result<()> {
        self.transaction(move|db|{
            let failed=body["isError"].as_bool().unwrap_or(false);
            let sid:String=db.query_row("UPDATE approvals SET state=? WHERE id=? AND kind='mcp' AND state='approved' RETURNING session",params![if failed{"failed"}else{"completed"},id],|r|r.get(0))?;
            db.execute("INSERT INTO tool_results(approval,body) VALUES(?,?)",params![id,serde_json::to_string(&body)?])?;
            emit(db,&sid,None,"ToolCallCompleted",&id)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn missed_intervals_coalesce_and_busy_jobs_never_overlap() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("db");
        let store = Store::open(&file).unwrap();
        store
            .transaction(|db| {
                let s = create(db, "test".into(), "agent".into(), None, None)?;
                handle(
                    db,
                    "admin",
                    Op::Create {
                        name: "check".into(),
                        session: s.id,
                        prompt: "hello".into(),
                        seconds: 60,
                    },
                    &[],
                )?;
                db.execute("UPDATE routines SET next=unixepoch()-7200", [])?;
                Ok(())
            })
            .await
            .unwrap();
        drop(store);
        let store = Store::open(&file).unwrap();
        store
            .transaction(|db| {
                tick(db)?;
                db.execute("UPDATE routines SET next=unixepoch()-3600", [])?;
                tick(db)?;
                let n: i64 = db.query_row("SELECT count(*) FROM routine_runs", [], |r| r.get(0))?;
                assert_eq!(n, 1);
                assert!(
                    db.query_row("SELECT next>unixepoch() FROM routines", [], |r| r
                        .get::<_, bool>(0))?
                );
                Ok(())
            })
            .await
            .unwrap();
    }
}
