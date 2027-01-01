//! Persistent, declarative skills and fixed-input bot routines.
use super::*;
use aster_protocol::{ExtensionAction as Op, Package, PackageSource, Routine, RoutineRun, Skill};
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
fn builtins() -> Vec<Skill> {
    vec![
        Skill {
            name: "code-review".into(),
            version: 1,
            description: "检查代码变更的正确性、回归风险和测试覆盖".into(),
            instructions: "请审查以下代码或变更。优先报告可复现的问题，按严重程度排序，并引用文件和行号。说明可能影响与建议测试。输入：\n{{input}}".into(),
        },
        Skill {
            name: "project-brief".into(),
            version: 1,
            description: "把项目状态和下一步整理成简明简报".into(),
            instructions: "请根据给定材料生成项目简报，包含目标、当前状态、风险、决策和下一步。不要臆测缺失信息。材料：\n{{input}}".into(),
        },
        Skill {
            name: "change-summary".into(),
            version: 1,
            description: "整理提交或代码差异，生成面向团队的变更摘要".into(),
            instructions: "请整理以下提交、差异或任务结果。概括用户可见变化、重要实现点和验证情况；若没有验证证据，明确写出。材料：\n{{input}}".into(),
        },
    ]
}
fn category(skill: &Skill) -> &'static str {
    match skill.name.as_str() {
        "code-review" => "开发",
        "project-brief" => "项目管理",
        "change-summary" => "写作",
        _ => "Server 目录",
    }
}
/// Cap task output and errors so a routine's run list stays a small reply.
fn clamp_chars(value: String, limit: usize) -> String {
    match value.char_indices().nth(limit) {
        Some((end, _)) => value[..end].to_owned(),
        None => value,
    }
}
fn routine_runs(db: &Transaction, id: &str) -> Result<Reply> {
    let routine_session: String =
        db.query_row("SELECT session FROM routines WHERE id=?", [id], |r| {
            r.get(0)
        })?;
    let mut stmt = db.prepare(
        "SELECT r.request_id,r.task,r.source,r.created,t.session,t.state,t.output,t.error,         CASE WHEN t.state IN ('queued','running','cancelling') OR t.id IS NULL THEN NULL          ELSE max(0, coalesce((SELECT max(e.created) FROM events e WHERE e.task=t.id), r.created) - r.created) END          FROM routine_runs r LEFT JOIN tasks t ON t.id=r.task WHERE r.routine=? ORDER BY r.created DESC,r.rowid DESC LIMIT 50",
    )?;
    let items = stmt
        .query_map([id], |r| {
            let session: Option<String> = r.get(4)?;
            let state: Option<String> = r.get(5)?;
            let output: Option<String> = r.get(6)?;
            let error: Option<String> = r.get(7)?;
            Ok(RoutineRun {
                request_id: r.get(0)?,
                task: r.get(1)?,
                session: session.unwrap_or_else(|| routine_session.clone()),
                source: r.get(2)?,
                created: r.get(3)?,
                state: state.unwrap_or_else(|| "unknown".into()),
                output: clamp_chars(output.unwrap_or_default(), 300),
                error: error.map(|value| clamp_chars(value, 1000)),
                duration_secs: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Reply::RoutineRuns(items))
}
pub(crate) fn routines(db: &Transaction) -> Result<Reply> {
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
                schedule: r
                    .get::<_, Option<String>>("schedule")?
                    .and_then(|raw| serde_json::from_str(&raw).ok()),
                bot: r.get("bot")?,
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
    let (session, prompt, bot): (String, String, Option<String>) = db.query_row(
        "SELECT session,prompt,bot FROM routines WHERE id=? AND enabled",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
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
    let (task_session, task) = if let Some(bot_id) = bot.as_deref() {
        crate::bots::trigger_for_routine(db, bot_id, &session, &prompt)?
    } else {
        let task = Uuid::new_v4().to_string();
        dispatch(
            db,
            Call::Submit {
                session: session.clone(),
                id: task.clone(),
                prompt,
            },
        )?;
        (session.clone(), task)
    };
    let session = task_session;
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
pub(crate) fn tick(db: &Transaction) -> Result<()> {
    let mut stmt = db.prepare("SELECT r.id, r.schedule, EXISTS(SELECT 1 FROM routine_runs u JOIN tasks t ON t.id=u.task WHERE u.routine=r.id AND t.state IN ('running','queued','cancelling')) FROM routines r WHERE enabled=1 AND next<=unixepoch() ORDER BY next LIMIT 64")?;
    let due = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
    for (id, schedule_raw, busy) in due {
        db.execute_batch("SAVEPOINT routine_tick_one")?;
        match tick_one(db, &id, schedule_raw.as_deref(), busy, now) {
            Ok(()) => {
                db.execute_batch("RELEASE routine_tick_one")?;
            }
            Err(error) => {
                db.execute_batch("ROLLBACK TO routine_tick_one; RELEASE routine_tick_one")?;
                eprintln!("aster routine {id} trigger failed (rolled back to savepoint): {error}");
            }
        }
    }
    Ok(())
}

fn tick_one(
    db: &Transaction,
    id: &str,
    schedule_raw: Option<&str>,
    busy: bool,
    now: i64,
) -> Result<()> {
    match schedule_raw
        .and_then(|raw| serde_json::from_str::<aster_protocol::ScheduleSpec>(raw).ok())
    {
        Some(aster_protocol::ScheduleSpec::Once { .. }) => {
            if !busy {
                trigger(db, id, &Uuid::new_v4().to_string(), "timer")?;
                db.execute("UPDATE routines SET next=NULL,enabled=0 WHERE id=?", [&id])?;
            } else {
                // Never drop a one-shot schedule behind an unfinished run: retry shortly.
                db.execute(
                    "UPDATE routines SET next=? WHERE id=?",
                    params![now + 15, id],
                )?;
            }
        }
        Some(spec) => {
            let next = crate::schedule::next_after(&spec, now, db)?;
            db.execute("UPDATE routines SET next=? WHERE id=?", params![next, id])?;
            if !busy {
                trigger(db, id, &Uuid::new_v4().to_string(), "timer")?;
            }
        }
        None => {
            db.execute(
                "UPDATE routines SET next=next+((unixepoch()-next)/seconds+1)*seconds WHERE id=?",
                [&id],
            )?;
            if !busy {
                trigger(db, id, &Uuid::new_v4().to_string(), "timer")?;
            }
        }
    }
    Ok(())
}

fn handle(db: &Transaction, actor: &str, op: Op, skills: &[Skill]) -> Result<Reply> {
    match &op {
        Op::SaveRoutine { .. } | Op::PreviewSchedule { .. } => {
            return crate::routine_schedule::handle(db, actor, &op);
        }
        Op::SearchCount {
            query,
            archived,
            project,
        } => {
            return crate::search_count::handle(db, query, *archived, project.clone());
        }
        _ => {}
    }
    match op {
        Op::Catalog => {
            let mut packages = BTreeMap::new();
            for s in builtins() {
                packages.insert(
                    s.name.clone(),
                    Package {
                        skill: s.clone(),
                        installed: None,
                        digest: digest(&s)?,
                        source: PackageSource::BuiltIn,
                        category: category(&s).into(),
                        installed_matches_catalog: true,
                    },
                );
            }
            for s in skills {
                packages.insert(
                    s.name.clone(),
                    Package {
                        skill: s.clone(),
                        installed: None,
                        digest: digest(s)?,
                        source: PackageSource::Server,
                        category: category(s).into(),
                        installed_matches_catalog: true,
                    },
                );
            }
            let mut stmt = db.prepare("SELECT manifest,source FROM skills")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let skill: Skill = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                let installed_source: String = row.get(1)?;
                let version = skill.version;
                let installed_digest = digest(&skill)?;
                let p = packages.entry(skill.name.clone()).or_insert(Package {
                    digest: installed_digest.clone(),
                    category: "本机导入".into(),
                    skill,
                    installed: None,
                    source: PackageSource::Installed,
                    installed_matches_catalog: true,
                });
                p.installed_matches_catalog = if version == p.skill.version {
                    installed_digest == p.digest
                        && installed_source
                            == if p.source == PackageSource::Installed {
                                "local"
                            } else {
                                "server"
                            }
                } else {
                    version < p.skill.version
                        && installed_source
                            == if p.source == PackageSource::Installed {
                                "local"
                            } else {
                                "server"
                            }
                };
                p.installed = Some(version);
            }
            let mut packages: Vec<_> = packages.into_values().collect();
            packages.sort_by_key(|p| (p.source != PackageSource::Server, p.skill.name.clone()));
            Ok(Reply::Catalog(packages))
        }
        Op::Install {
            name,
            digest: expected,
        } => {
            let all = builtins();
            let s = skills
                .iter()
                .chain(all.iter())
                .find(|s| s.name == name)
                .context("unknown skill")?;
            ensure!(
                db.query_row("SELECT source FROM skills WHERE name=?", [&name], |row| row
                    .get::<_, String>(0))
                    .optional()?
                    .is_none_or(|source| source == "server"),
                "a local skill with this name is installed"
            );
            ensure!(digest(s)? == expected, "package changed");
            ensure!(db.execute("INSERT INTO skills(name,version,manifest,source) VALUES(?,?,?,'server') ON CONFLICT(name) DO UPDATE SET version=excluded.version,manifest=excluded.manifest,source='server' WHERE excluded.version>skills.version AND skills.source='server'",params![name,s.version,serde_json::to_string(s)?])?==1,"version must increase");
            identity::audit(db, actor, "install", &name)?;
            handle(db, actor, Op::Catalog, skills)
        }
        Op::ImportLocalSkill {
            skill,
            digest: expected,
        } => {
            validate_catalog(std::slice::from_ref(&skill))?;
            ensure!(
                !skill.name.is_empty()
                    && skill.name.len() <= 64
                    && skill.name.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    && !skill.name.starts_with('-')
                    && !skill.name.ends_with('-')
                    && !skill.name.contains("--"),
                "invalid local skill name"
            );
            ensure!(
                digest(&skill)? == expected,
                "skill changed before installation"
            );
            ensure!(
                !builtins().iter().any(|item| item.name == skill.name)
                    && !skills.iter().any(|item| item.name == skill.name),
                "skill name conflicts with a Server package"
            );
            let current_source: Option<String> = db
                .query_row(
                    "SELECT source FROM skills WHERE name=?",
                    [&skill.name],
                    |row| row.get(0),
                )
                .optional()?;
            ensure!(
                current_source
                    .as_deref()
                    .is_none_or(|source| source == "local"),
                "cannot replace a Server package with a local skill"
            );
            ensure!(
                db.execute(
                    "INSERT INTO skills(name,version,manifest,source) VALUES(?,?,?,'local') ON CONFLICT(name) DO UPDATE SET version=excluded.version,manifest=excluded.manifest WHERE excluded.version>skills.version AND skills.source='local'",
                    params![skill.name, skill.version, serde_json::to_string(&skill)?],
                )? == 1,
                "local skill version must increase"
            );
            identity::audit(db, actor, "import_local_skill", &skill.name)?;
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
        Op::UpdateRoutine {
            id,
            name,
            session,
            prompt,
            seconds,
        } => {
            validate_title(&name)?;
            ensure!(
                !prompt.trim().is_empty() && prompt.len() <= 65536,
                "invalid routine"
            );
            ensure!(
                seconds == 0 || (60..=31536000).contains(&seconds),
                "invalid interval"
            );
            ensure!(
                !get_session(db, &session)?.archived,
                "invalid routine session"
            );
            let old_session: String =
                db.query_row("SELECT session FROM routines WHERE id=?", [&id], |r| {
                    r.get(0)
                })?;
            db.execute("UPDATE routines SET name=?,session=?,prompt=?,seconds=?,next=CASE WHEN enabled=1 THEN unixepoch()+nullif(?,0) END WHERE id=?", params![name,session,prompt,seconds,seconds,id])?;
            identity::audit(db, actor, "routine_updated", &id)?;
            emit(db, &old_session, None, "RoutineChanged", &id)?;
            if old_session != session {
                emit(db, &session, None, "RoutineChanged", &id)?;
            }
            routines(db)
        }
        Op::UseSkill {
            name,
            session,
            input,
            request_id,
        } => {
            // Project-level skill allowlist: enforced at execution boundary, not just stored in UI config.
            if let Some(project_id) = db
                .query_row("SELECT project FROM sessions WHERE id=?", [&session], |r| {
                    r.get::<_, Option<String>>(0)
                })
                .optional()?
                .flatten()
            {
                let pcfg = crate::project_config::load_project_config_sync(db, &project_id);
                if pcfg.skills_restricted {
                    ensure!(
                        pcfg.skill_names.iter().any(|allowed| allowed == &name),
                        "该项目仅允许使用项目技能列表中的技能（{name} 未在项目技能列表内）"
                    );
                }
            }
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
        Op::RoutineRuns { id } => routine_runs(db, &id),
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
            let schedule_raw =
                db.query_row("SELECT schedule FROM routines WHERE id=?", [&id], |r| {
                    r.get::<_, Option<String>>(0)
                })?;
            if enabled
                && let Some(spec) = schedule_raw
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<aster_protocol::ScheduleSpec>(raw).ok())
            {
                let now: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                if let aster_protocol::ScheduleSpec::Once { at } = &spec {
                    ensure!(*at > now, "一次性执行时间已过，请先编辑时间后再启用");
                }
                let next = crate::schedule::next_after(&spec, now, db)?;
                ensure!(next.is_some(), "该调度规则在未来没有可执行的触发时间");
                let sid: String = db.query_row(
                    "UPDATE routines SET enabled=1,next=?1 WHERE id=?2 RETURNING session",
                    params![next, id],
                    |r| r.get(0),
                )?;
                ensure!(!get_session(db, &sid)?.archived, "archived");
                identity::audit(db, actor, "routine_enabled", &id)?;
                emit(db, &sid, None, "RoutineChanged", &id)?;
                return routines(db);
            }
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
            if let Err(error) = self.transaction(tick).await {
                eprintln!("aster routine scheduler tick failed, retrying next interval: {error}");
            }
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
    async fn builtins_are_installable_from_a_labeled_catalog_and_removable() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let catalog = store
            .extension("admin".into(), Op::Catalog, Arc::new(vec![]))
            .await
            .unwrap();
        let Reply::Catalog(packages) = catalog else {
            panic!()
        };
        let item = packages
            .iter()
            .find(|p| p.skill.name == "code-review")
            .unwrap();
        assert_eq!(item.source, PackageSource::BuiltIn);
        assert_eq!(item.category, "开发");
        store
            .extension(
                "admin".into(),
                Op::Install {
                    name: item.skill.name.clone(),
                    digest: item.digest.clone(),
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap();
        let Reply::Catalog(installed) = store
            .extension("admin".into(), Op::Catalog, Arc::new(vec![]))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            installed
                .iter()
                .find(|p| p.skill.name == "code-review")
                .unwrap()
                .installed,
            Some(1)
        );
        store
            .extension(
                "admin".into(),
                Op::Uninstall {
                    name: "code-review".into(),
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn server_catalog_manifest_wins_and_same_version_digest_conflict_is_visible() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let installed = Skill {
            name: "review".into(),
            version: 3,
            description: "old description".into(),
            instructions: "old instructions".into(),
        };
        let manifest = serde_json::to_string(&installed).unwrap();
        let installed_name = installed.name.clone();
        let installed_version = installed.version;
        store
            .transaction(move |db| {
                db.execute(
                    "INSERT INTO skills(name,version,manifest) VALUES(?,?,?)",
                    params![installed_name, installed_version, manifest],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let configured = Skill {
            name: "review".into(),
            version: 3,
            description: "configured description".into(),
            instructions: "configured instructions".into(),
        };
        let Reply::Catalog(items) = store
            .extension("admin".into(), Op::Catalog, Arc::new(vec![configured]))
            .await
            .unwrap()
        else {
            panic!()
        };
        let package = items
            .iter()
            .find(|item| item.skill.name == "review")
            .unwrap();
        assert_eq!(package.source, PackageSource::Server);
        assert_eq!(package.skill.instructions, "configured instructions");
        assert_eq!(package.installed, Some(3));
        assert!(!package.installed_matches_catalog);
    }

    #[tokio::test]
    async fn local_skill_import_is_admin_catalogued_and_cannot_replace_server_packages() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let skill = Skill {
            name: "local-helper".into(),
            version: 1,
            description: "A local skill".into(),
            instructions: "Use this input: {{input}}".into(),
        };
        let expected = digest(&skill).unwrap();
        let configured = Skill {
            name: "host-helper".into(),
            version: 1,
            description: "Managed by Server".into(),
            instructions: "server instructions".into(),
        };
        let result = store
            .extension(
                "admin".into(),
                Op::ImportLocalSkill {
                    skill: skill.clone(),
                    digest: expected.clone(),
                },
                Arc::new(vec![configured.clone()]),
            )
            .await
            .unwrap();
        let Reply::Catalog(packages) = result else {
            panic!()
        };
        let imported = packages
            .iter()
            .find(|package| package.skill.name == "local-helper")
            .unwrap();
        assert_eq!(imported.source, PackageSource::Installed);
        assert_eq!(imported.installed, Some(1));

        assert!(
            store
                .extension(
                    "admin".into(),
                    Op::ImportLocalSkill {
                        skill: skill.clone(),
                        digest: "stale".into(),
                    },
                    Arc::new(vec![]),
                )
                .await
                .is_err()
        );
        let host_skill = Skill {
            name: "host-helper".into(),
            version: 1,
            description: "Managed by Server".into(),
            instructions: "server instructions".into(),
        };
        assert!(
            store
                .extension(
                    "admin".into(),
                    Op::ImportLocalSkill {
                        digest: digest(&host_skill).unwrap(),
                        skill: host_skill,
                    },
                    Arc::new(vec![configured.clone()]),
                )
                .await
                .is_err()
        );
        let builtin_skill = Skill {
            name: "code-review".into(),
            version: 1,
            description: "A user-created collision".into(),
            instructions: "review".into(),
        };
        assert!(
            store
                .extension(
                    "admin".into(),
                    Op::ImportLocalSkill {
                        digest: digest(&builtin_skill).unwrap(),
                        skill: builtin_skill,
                    },
                    Arc::new(vec![]),
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn routine_edit_updates_payload_and_resets_next_tick() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let session = store
            .transaction(|db| Ok(create(db, "test".into(), "agent".into(), None, None)?.id))
            .await
            .unwrap();
        let Reply::Routines(items) = store
            .extension(
                "admin".into(),
                Op::Create {
                    name: "check".into(),
                    session: session.clone(),
                    prompt: "old prompt".into(),
                    seconds: 900,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let id = items[0].id.clone();
        let Reply::Routines(items) = store
            .extension(
                "admin".into(),
                Op::UpdateRoutine {
                    id: id.clone(),
                    name: "updated".into(),
                    session,
                    prompt: "new prompt".into(),
                    seconds: 3600,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let updated = items.iter().find(|item| item.id == id).unwrap();
        assert_eq!(updated.name, "updated");
        assert_eq!(updated.prompt, "new prompt");
        assert_eq!(updated.seconds, 3600);
        assert!(updated.next.is_some_and(|next| next > 0));
    }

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

    #[tokio::test]
    async fn routine_runs_are_newest_first_clamped_and_validated() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("db")).unwrap();
        let session = store
            .transaction(|db| Ok(create(db, "test".into(), "agent".into(), None, None)?.id))
            .await
            .unwrap();
        let Reply::Routines(items) = store
            .extension(
                "admin".into(),
                Op::Create {
                    name: "check".into(),
                    session: session.clone(),
                    prompt: "prompt".into(),
                    seconds: 60,
                },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let id = items[0].id.clone();
        let Reply::RoutineRuns(empty) = store
            .extension(
                "admin".into(),
                Op::RoutineRuns { id: id.clone() },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(empty.is_empty());
        assert!(
            store
                .extension(
                    "admin".into(),
                    Op::RoutineRuns {
                        id: "missing-routine".into(),
                    },
                    Arc::new(vec![]),
                )
                .await
                .is_err()
        );

        let r1 = "00000000-0000-4000-8000-000000000001";
        let r2 = "00000000-0000-4000-8000-000000000002";
        let r3 = "00000000-0000-4000-8000-000000000003";
        let long_output = "😀".repeat(400);
        let expected_output: String = long_output.chars().take(300).collect();
        let long_error = "错".repeat(1200);
        let expected_error: String = long_error.chars().take(1000).collect();
        let run_id = id.clone();
        let (t1, t2, t3, task_session) = store
            .transaction(move |db| {
                let task_session = create(db, "task".into(), "agent".into(), None, None)?.id;
                let t1 = trigger(db, &run_id, r1, "manual")?;
                assert_eq!(trigger(db, &run_id, r1, "manual")?, t1);
                let duplicate: i64 = db.query_row(
                    "SELECT count(*) FROM routine_runs WHERE routine=? AND request_id=?",
                    params![run_id, r1],
                    |r| r.get(0),
                )?;
                assert_eq!(duplicate, 1);
                let t2 = trigger(db, &run_id, r2, "hook")?;
                let t3 = trigger(db, &run_id, r3, "timer")?;
                db.execute(
                    "UPDATE routine_runs SET created=100 WHERE request_id=?",
                    [r1],
                )?;
                db.execute(
                    "UPDATE routine_runs SET created=300 WHERE request_id=?",
                    [r2],
                )?;
                db.execute(
                    "UPDATE routine_runs SET created=200 WHERE request_id=?",
                    [r3],
                )?;
                db.execute(
                    "UPDATE tasks SET state='completed',output=? WHERE id=?",
                    params![long_output, t1],
                )?;
                db.execute(
                    "UPDATE tasks SET state='failed',output='partial',error=?,session=? WHERE id=?",
                    params![long_error, task_session, t2],
                )?;
                db.execute(
                    "UPDATE tasks SET state='cancelled',output='stopped' WHERE id=?",
                    [&t3],
                )?;
                Ok((t1, t2, t3, task_session))
            })
            .await
            .unwrap();
        let Reply::RoutineRuns(runs) = store
            .extension(
                "admin".into(),
                Op::RoutineRuns { id: id.clone() },
                Arc::new(vec![]),
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(runs.len(), 3);
        assert_eq!(
            runs.iter()
                .map(|run| run.request_id.as_str())
                .collect::<Vec<_>>(),
            vec![r2, r3, r1]
        );
        let newest = runs.iter().find(|run| run.request_id == r2).unwrap();
        assert_eq!(newest.task, t2);
        assert_eq!(newest.session, task_session);
        assert_eq!(newest.source, "hook");
        assert_eq!(newest.created, 300);
        assert_eq!(newest.state, "failed");
        assert_eq!(newest.output, "partial");
        assert_eq!(newest.error.as_deref(), Some(expected_error.as_str()));
        let manual = runs.iter().find(|run| run.request_id == r1).unwrap();
        assert_eq!(manual.task, t1);
        assert_eq!(manual.session, session);
        assert_eq!(manual.source, "manual");
        assert_eq!(manual.created, 100);
        assert_eq!(manual.state, "completed");
        assert_eq!(manual.output, expected_output);
        assert_eq!(manual.output.chars().count(), 300);
        assert!(manual.error.is_none());
        let timer = runs.iter().find(|run| run.request_id == r3).unwrap();
        assert_eq!(timer.task, t3);
        assert_eq!(timer.source, "timer");
        assert_eq!(timer.state, "cancelled");
        assert_eq!(timer.output, "stopped");
    }
}
