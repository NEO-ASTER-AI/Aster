//! Each transition, its effects and the next durable cursor share a transaction.
mod parallel;
use super::*;
use crate::projects::Workspaces;
use aster_protocol::{
    Artifact, FeatureDetailData, FeatureStepInfo, FlowAction, FlowRun, Format, Node, RunStep,
    RunTarget, Step, TurnOptions, Workflow, WorkflowPolicy,
};
use sha2::{Digest, Sha256};

fn read_run(r: &Row<'_>) -> rusqlite::Result<FlowRun> {
    Ok(FlowRun {
        id: r.get("id")?,
        session: r.get("session")?,
        flow: r.get("flow")?,
        name: r.get("name")?,
        node: r.get("node")?,
        state: r.get("state")?,
        paused: r.get("paused")?,
        task: r.get("task")?,
        approval: r.get("approval")?,
        question: r.get("question")?,
        question_step: None,
        output: r.get("output")?,
        error: r.get("error")?,
        updated: r.get("updated")?,
    })
}
fn run(db: &Transaction, id: &str) -> Result<FlowRun> {
    let mut run = db.query_row("SELECT * FROM workflow_runs WHERE id=?", [id], read_run)?;
    question_step(db, &mut run)?;
    Ok(run)
}

// Legacy answers remain valid on the first visit to a question. On another
// pass a stale answer from a previous round must never advance the cursor.
fn question_step(db: &Transaction, r: &mut FlowRun) -> Result<()> {
    if r.state == "question" {
        r.question_step = db.query_row(
            "SELECT CASE WHEN count(*)>1 THEN max(seq) END FROM workflow_steps WHERE run=? AND node=? AND state='question'",
            params![r.id,r.node],
            |row| row.get(0),
        )?;
    }
    Ok(())
}
fn current(db: &Transaction, id: &str) -> Result<(String, Node)> {
    let (spec, input, key): (String, String, String) = db.query_row(
        "SELECT spec,input,node FROM workflow_runs WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let spec: Workflow = serde_json::from_str(&spec)?;
    Ok((
        input,
        spec.nodes
            .into_iter()
            .find(|node| node.key == key)
            .context("unknown workflow step")?,
    ))
}
fn record(db: &Transaction, r: &FlowRun, state: &str, reference: Option<&str>) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_steps(run,node,state,reference) VALUES(?,?,?,?)",
        params![
            r.id,
            r.node.as_deref().context("run already finished")?,
            state,
            reference
        ],
    )?;
    Ok(())
}
fn advance(
    db: &Transaction,
    r: &FlowRun,
    next: Option<&str>,
    output: &str,
    reference: Option<&str>,
) -> Result<()> {
    record(db, r, "completed", reference)?;
    move_cursor(db, r, next, output)
}

fn move_cursor(db: &Transaction, r: &FlowRun, next: Option<&str>, output: &str) -> Result<()> {
    ensure!(output.len() <= 1024 * 1024, "step output exceeds 1 MiB");
    db.execute("UPDATE workflow_runs SET state=?,node=?,output=?,task=NULL,approval=NULL,question=NULL,updated=unixepoch() WHERE id=?",
        params![if next.is_some(){"ready"}else{"completed"},next,output,r.id])?;
    emit(
        db,
        &r.session,
        None,
        if next.is_some() {
            "WorkflowAdvanced"
        } else {
            "WorkflowCompleted"
        },
        &r.id,
    )
}

fn end(db: &Transaction, r: &FlowRun, error: Option<&str>) -> Result<()> {
    let state = if error.is_some() {
        "failed"
    } else {
        "cancelled"
    };
    if let Some(id) = &r.task {
        dispatch(db, Call::Cancel { id: id.clone() })?;
        for child in parallel::tasks(db, r)? {
            if child.id != *id {
                dispatch(db, Call::Cancel { id: child.id })?;
            }
        }
    }
    if let Some(id) = &r.approval {
        db.execute("UPDATE approvals SET state='interrupted',decision=NULL WHERE id=? AND state IN ('pending','approved')",[id])?;
    }
    record(db, r, state, None)?;
    db.execute("UPDATE workflow_runs SET state=?,paused=0,error=?,question=NULL,updated=unixepoch() WHERE id=?",params![state,error,r.id])?;
    emit(
        db,
        &r.session,
        None,
        if error.is_some() {
            "WorkflowFailed"
        } else {
            "WorkflowCancelled"
        },
        &r.id,
    )
}

fn submit_child(
    db: &Transaction,
    r: &FlowRun,
    parent: &Session,
    title: String,
    agent: String,
    prompt: String,
    checkout: Option<Checkout>,
) -> Result<String> {
    submit_child_with_options(db, r, parent, title, agent, prompt, checkout, None)
}

#[allow(clippy::too_many_arguments)]
fn submit_child_with_options(
    db: &Transaction,
    r: &FlowRun,
    parent: &Session,
    title: String,
    agent: String,
    prompt: String,
    checkout: Option<Checkout>,
    options: Option<TurnOptions>,
) -> Result<String> {
    let child = create(db, title, agent, parent.project.clone(), checkout)?;
    sessions::link(db, &r.session, &child.id, "workflow", false)?;
    let id = Uuid::new_v4().to_string();
    crate::context::submit(
        db,
        crate::memory::Scopes {
            session: Some(&child.id),
            project: "",
        },
        id.clone(),
        prompt,
        Vec::new(),
        Vec::new(),
        options.unwrap_or_default(),
    )?;
    Ok(id)
}

fn current_hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

#[allow(clippy::too_many_arguments)]
fn submit_agent_node(
    db: &Transaction,
    r: &FlowRun,
    node_key: &str,
    agent: String,
    template: &str,
    input: &str,
    options: Option<TurnOptions>,
    workspaces: &Workspaces,
) -> Result<()> {
    let prompt = aster_workflow::render(template, input, &r.output)?;
    let parent = get_session(db, &r.session)?;
    if parent.project.is_some() {
        ensure!(
            workspaces.agents(&parent, &[])?.contains(&agent),
            "agent is unavailable in this project"
        );
    }
    let id = submit_child_with_options(
        db,
        r,
        &parent,
        format!("{} · {}", r.name, node_key),
        agent,
        prompt,
        checkouts::get(db, &r.session)?,
        options,
    )?;
    record(db, r, "running", Some(&id))?;
    mark_running(db, r, &id)
}

fn mark_running(db: &Transaction, r: &FlowRun, id: &str) -> Result<()> {
    db.execute(
        "UPDATE workflow_runs SET state='running',task=?,updated=unixepoch() WHERE id=?",
        params![id, r.id],
    )?;
    emit(db, &r.session, None, "WorkflowRunning", &r.id)
}

fn transition(db: &Transaction, r: &FlowRun, workspaces: &Workspaces) -> Result<()> {
    let (input, node) = current(db, &r.id)?;
    let mut next = node.next.as_deref();
    match r.state.as_str() {
        "running" => {
            if let Step::Parallel { branches } = &node.step {
                return parallel::join(db, r, branches, next);
            }
            let id = r.task.as_deref().context("missing task")?;
            let t = db.query_row("SELECT * FROM tasks WHERE id=?", [id], task)?;
            ensure!(t.state == "completed", "agent task {}", t.state);
            return advance(db, r, next, &t.output, Some(id));
        }
        "approval" => {
            let id = r.approval.as_deref().context("missing approval")?;
            let state: String =
                db.query_row("SELECT state FROM approvals WHERE id=?", [id], |row| {
                    row.get(0)
                })?;
            let Step::Approval { on_deny, .. } = &node.step else {
                bail!("unexpected approval")
            };
            if state == "approved" {
                db.execute("UPDATE approvals SET state='completed' WHERE id=?", [id])?;
            } else {
                ensure!(state == "rejected", "approval interrupted");
                next = Some(on_deny.as_deref().context("approval rejected")?);
                record(db, r, "rejected", Some(id))?;
            }
            return advance(db, r, next, &r.output, Some(id));
        }
        "ready" => (),
        _ => bail!("unexpected state"),
    }
    let node_key = node.key.clone();
    match node.step {
        Step::Agent { agent, prompt } => {
            submit_agent_node(db, r, &node_key, agent, &prompt, &input, None, workspaces)
        }
        Step::BoundAgent {
            agent,
            prompt,
            model,
            reasoning_effort,
            host,
        } => {
            if let Some(host) = host
                .as_deref()
                .map(str::trim)
                .filter(|host| !host.is_empty() && *host != "local" && *host != "本机")
            {
                let current = current_hostname();
                ensure!(
                    host.eq_ignore_ascii_case(&current),
                    "节点固定主机为 {host}，当前执行主机为 {current}，拒绝跨机执行"
                );
            }
            if let Some(model) = &model {
                ensure!(
                    !model.trim().is_empty() && model.len() <= 128,
                    "invalid node model"
                );
            }
            let options = if model.is_some() || reasoning_effort.is_some() {
                Some(TurnOptions {
                    model,
                    reasoning_effort,
                    permission_mode: None,
                })
            } else {
                None
            };
            submit_agent_node(
                db, r, &node_key, agent, &prompt, &input, options, workspaces,
            )
        }
        Step::Parallel { branches } => parallel::launch(db, r, &branches, &input, workspaces),
        Step::Repeat {
            target,
            rounds,
            until,
        } => {
            let used: u8 = db.query_row(
                "SELECT count(*) FROM workflow_steps WHERE run=? AND node=? AND state='repeated'",
                params![r.id, node.key],
                |row| row.get(0),
            )?;
            if used + 1 < rounds && !until.as_ref().is_some_and(|text| r.output.contains(text)) {
                record(db, r, "repeated", Some(&target))?;
                move_cursor(db, r, Some(&target), &r.output)
            } else {
                advance(db, r, next, &r.output, next)
            }
        }
        Step::Approval { message, .. } => {
            let id = Uuid::new_v4().to_string();
            let details=serde_json::json!({"run":r.id,"workflow":r.name,"node":node.key,"message":message,"output":r.output}).to_string();
            db.execute("INSERT INTO approvals(id,session,kind,details,state) VALUES(?,?,'workflow',?,'pending')",params![id,r.session,details])?;
            db.execute("UPDATE workflow_runs SET state='approval',approval=?,updated=unixepoch() WHERE id=?",params![id,r.id])?;
            record(db, r, "approval", Some(&id))?;
            emit(
                db,
                &r.session,
                None,
                "PermissionRequested",
                &serde_json::json!({"id":id,"kind":"workflow","details":details}).to_string(),
            )
        }
        Step::Question { question } => {
            db.execute("UPDATE workflow_runs SET state='question',question=?,updated=unixepoch() WHERE id=?",params![question,r.id])?;
            record(db, r, "question", None)?;
            emit(db, &r.session, None, "WorkflowQuestion", &r.id)
        }
        Step::Condition {
            contains,
            otherwise,
        } => {
            if !r.output.contains(&contains) {
                next = Some(&otherwise)
            }
            advance(db, r, next, &r.output, next)
        }
        Step::Artifact { title, format } => {
            let art = artifacts::save(db, &r.session, None, 0, &title, format, &r.output)?;
            advance(db, r, next, &r.output, Some(&art.id))
        }
    }
}

fn tick(db: &Transaction, workspaces: &Workspaces) -> Result<bool> {
    let next=db.query_row("SELECT w.* FROM workflow_runs w WHERE paused=0 AND (
        state='ready' OR (state='running'
        AND EXISTS (SELECT 1 FROM tasks t WHERE t.id=w.task AND t.state NOT IN ('queued','running','cancelling'))
        AND NOT EXISTS (SELECT 1 FROM workflow_steps b JOIN tasks t ON t.id=b.reference
            WHERE b.run=w.id AND b.node=w.node AND b.state='branch' AND t.state IN ('queued','running','cancelling')))
        OR (state='approval' AND EXISTS (SELECT 1 FROM approvals a WHERE a.id=w.approval AND a.state!='pending')))
        ORDER BY updated,rowid LIMIT 1",[],read_run).optional()?;
    let Some(r) = next else { return Ok(false) };
    db.execute_batch("SAVEPOINT transition")?;
    if let Err(error) = transition(db, &r, workspaces) {
        db.execute_batch("ROLLBACK TO transition")?;
        end(db, &r, Some(&error.to_string()))?;
    }
    db.execute_batch("RELEASE transition")?;
    Ok(true)
}

pub(super) fn save_workflow(
    db: &Transaction,
    mut workflow: Workflow,
    agents: &[String],
) -> Result<Workflow> {
    aster_workflow::validate(&workflow, agents)?;
    let previous = workflow.revision;
    workflow.revision = previous.checked_add(1).context("workflow version limit")?;
    let body = serde_json::to_string(&workflow)?;
    if previous == 0 {
        db.execute(
            "INSERT INTO workflows(id,revision,body) VALUES(?,1,?)",
            params![workflow.id, body],
        )?;
    } else {
        ensure!(
            db.execute(
                "UPDATE workflows SET revision=revision+1,body=?,updated=unixepoch(),\n                 approved_revision=NULL,approved_hash=NULL,approved_by=NULL,approved_at=NULL\n                 WHERE id=? AND revision=?",
                params![body, workflow.id, previous]
            )? == 1,
            "workflow revision conflict"
        );
    }
    Ok(workflow)
}

fn start(
    db: &Transaction,
    id: &str,
    session: &str,
    input: &str,
    request: &str,
    agents: &[String],
    workspaces: &Workspaces,
) -> Result<FlowRun> {
    ensure!(
        Uuid::parse_str(request)?.to_string() == request && input.len() <= 65536,
        "invalid request"
    );
    if let Some((r, old)) = db
        .query_row("SELECT * FROM workflow_runs WHERE id=?", [request], |row| {
            Ok((read_run(row)?, row.get::<_, String>("input")?))
        })
        .optional()?
    {
        ensure!(
            r.session == session && r.flow == id && input == old,
            "run id conflict"
        );
        return run(db, request);
    }
    let parent = get_session(db, session)?;
    ensure!(!parent.archived, "archived session");
    capacity(db, session)?;
    let spec = approved_spec(db, id)?;
    let workflow: Workflow = serde_json::from_str(&spec)?;
    let available = workspaces.agents(&parent, agents)?;
    aster_workflow::validate(&workflow, &available)?;
    db.execute("INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,node) VALUES(?,?,?,?,?,?,?,'ready',?)",
        params![request,id,session,workflow.name,spec,input,input,workflow.nodes[0].key])?;
    emit(db, session, None, "WorkflowStarted", request)?;
    run(db, request)
}

fn capacity(db: &Transaction, session: &str) -> Result<()> {
    let active:i64=db.query_row("SELECT count(*) FROM workflow_runs WHERE session=? AND state IN ('running','ready','approval','question')",[session],|r|r.get(0))?;
    ensure!(active < 16, "too many active workflows");
    Ok(())
}

fn answer(db: &Transaction, id: &str, node: &str, step: Option<i64>, text: &str) -> Result<Reply> {
    let r = run(db, id)?;
    ensure!(
        !r.paused
            && r.state == "question"
            && r.node.as_deref() == Some(node)
            && r.question_step == step,
        "question no longer open"
    );
    ensure!(
        !text.trim().is_empty() && text.len() <= 65536,
        "invalid answer"
    );
    let (_, step) = current(db, id)?;
    record(db, &r, "answered", None)?;
    advance(db, &r, step.next.as_deref(), text, None)?;
    Ok(Reply::Run(run(db, id)?))
}

fn retry(
    db: &Transaction,
    id: &str,
    failed_step: i64,
    agents: &[String],
    workspaces: &Workspaces,
) -> Result<Reply> {
    let r = run(db, id)?;
    let latest: Option<i64> = db.query_row(
        "SELECT max(seq) FROM workflow_steps WHERE run=?",
        [id],
        |row| row.get(0),
    )?;
    ensure!(
        r.state == "failed" && latest == Some(failed_step),
        "stale workflow failure"
    );
    let parent = get_session(db, &r.session)?;
    ensure!(!parent.archived, "archived session");
    capacity(db, &r.session)?;
    let (_, node) = current(db, id)?;
    let available = workspaces.agents(&parent, agents)?;
    match node.step {
        Step::Agent { agent, .. } | Step::BoundAgent { agent, .. } => {
            ensure!(available.contains(&agent), "unregistered agent")
        }
        Step::Parallel { branches } => {
            ensure!(
                branches.iter().all(|b| available.contains(&b.agent)),
                "unregistered parallel agent"
            );
            if r.task.is_some() {
                let children = parallel::tasks(db, &r)?;
                ensure!(
                    children.iter().any(|t| t.state != "completed"),
                    "no failed branch to retry"
                );
            }
        }
        _ => bail!("only failed agent steps may be retried"),
    }
    record(db, &r, "retry", None)?;
    // Keep the failed attempt's first task as the durable anchor for reuse.
    db.execute(
        "UPDATE workflow_runs SET state='ready',error=NULL,updated=unixepoch() WHERE id=?",
        [id],
    )?;
    emit(db, &r.session, None, "WorkflowRetried", id)?;
    Ok(Reply::Run(run(db, id)?))
}

fn run_steps(db: &Transaction, id: &str, snapshot: &Workflow) -> Result<Vec<RunStep>> {
    let mut stmt = db.prepare(
        "SELECT s.*, t.session AS child,t.state AS task_state,c.checkout FROM workflow_steps s
         LEFT JOIN tasks t ON t.id=s.reference LEFT JOIN sessions c ON c.id=t.session
         WHERE s.run=? ORDER BY s.seq",
    )?;
    let mut branch = 0;
    let mut repeats = std::collections::HashMap::<String, u8>::new();
    let steps = stmt
        .query_map([id], |r| {
            let node: String = r.get("node")?;
            let mut state: String = r.get("state")?;
            let target = match snapshot
                .nodes
                .iter()
                .find(|n| n.key == node)
                .map(|n| &n.step)
            {
                Some(Step::Agent { agent, .. }) | Some(Step::BoundAgent { agent, .. }) => {
                    Some(RunTarget::Agent {
                        agent: agent.clone(),
                        session: r.get("child")?,
                    })
                }
                Some(Step::Parallel { branches }) => match state.as_str() {
                    "parallel" => {
                        branch = 0;
                        Some(RunTarget::Parallel)
                    }
                    "branch" | "reused" if branch < branches.len() => {
                        let agent = branches[branch].agent.clone();
                        branch += 1;
                        let reused = state == "reused";
                        state = r
                            .get::<_, Option<String>>("task_state")?
                            .unwrap_or_else(|| state.clone());
                        let worktree = match checkouts::decode(r)? {
                            Some(Checkout::Git(tree)) => Some(tree.name),
                            _ => None,
                        };
                        Some(RunTarget::Branch {
                            index: branch,
                            agent,
                            session: r.get("child")?,
                            worktree,
                            reused,
                        })
                    }
                    _ => Some(RunTarget::Parallel),
                },
                Some(Step::Repeat { target, rounds, .. }) => {
                    let seen = repeats.entry(node.clone()).or_default();
                    let round = *seen + 1;
                    if state == "repeated" {
                        *seen += 1;
                    }
                    Some(RunTarget::Repeat {
                        round,
                        rounds: *rounds,
                        target: target.clone(),
                    })
                }
                Some(Step::Approval { .. }) => Some(RunTarget::Approval),
                Some(Step::Question { .. }) => Some(RunTarget::Question),
                Some(Step::Condition { .. }) => Some(RunTarget::Condition),
                Some(Step::Artifact { title, .. }) => Some(RunTarget::Artifact {
                    title: title.clone(),
                }),
                None => None,
            };
            Ok(RunStep {
                seq: r.get("seq")?,
                node,
                target,
                state,
                reference: r.get("reference")?,
                created: r.get("created")?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(steps)
}

fn policies(db: &Transaction) -> Result<Reply> {
    let mut stmt = db.prepare(
        "SELECT id,revision,approval_required,approved_revision,approved_hash,approved_by,approved_at,body
         FROM workflows ORDER BY id",
    )?;
    let items = stmt
        .query_map([], |r| {
            let id: String = r.get(0)?;
            let revision: u32 = r.get(1)?;
            let approval_required: i64 = r.get(2)?;
            let approved_revision: Option<i64> = r.get(3)?;
            let approved_hash: Option<String> = r.get(4)?;
            let approved_by: Option<String> = r.get(5)?;
            let approved_at: Option<i64> = r.get(6)?;
            let body: String = r.get(7)?;
            Ok(WorkflowPolicy {
                id,
                required: approval_required != 0,
                revision,
                approved_revision: approved_revision.and_then(|value| u32::try_from(value).ok()),
                approved_by,
                approved_at,
                body_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
                approved_hash,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Reply::WorkflowPolicies(items))
}

fn approve_version(db: &Transaction, actor: &str, id: &str, revision: u32) -> Result<Reply> {
    let row: Option<(u32, String)> = db
        .query_row(
            "SELECT revision,body FROM workflows WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (current, body) = row.context("工作流不存在")?;
    ensure!(revision == current, "工作流已更新到新版本，请刷新后再批准");
    let hash = format!("{:x}", Sha256::digest(body.as_bytes()));
    let approved_by = if actor.trim().is_empty() {
        "local"
    } else {
        actor
    };
    db.execute(
        "UPDATE workflows SET approved_revision=?,approved_hash=?,approved_by=?,approved_at=unixepoch() WHERE id=?",
        params![revision, hash, approved_by, id],
    )?;
    identity::audit(db, actor, "workflow_approved", id)?;
    policies(db)
}

fn set_approval_policy(db: &Transaction, actor: &str, id: &str, required: bool) -> Result<Reply> {
    ensure!(
        db.execute(
            "UPDATE workflows SET approval_required=? WHERE id=?",
            params![required, id]
        )? == 1,
        "工作流不存在"
    );
    identity::audit(db, actor, "workflow_policy", id)?;
    policies(db)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        text.chars().take(limit).collect()
    }
}

fn feature_detail(db: &Transaction, id: &str) -> Result<Reply> {
    let flow_run = run(db, id)?;
    let (spec, input): (String, String) = db.query_row(
        "SELECT spec,input FROM workflow_runs WHERE id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let snapshot: Workflow = serde_json::from_str(&spec)?;
    let steps = run_steps(db, id, &snapshot)?;
    let mut infos = Vec::with_capacity(steps.len());
    for step in steps {
        let node_step = snapshot
            .nodes
            .iter()
            .find(|node| node.key == step.node)
            .map(|node| &node.step);
        let mut prompt = None;
        let mut output = None;
        let mut task_state = None;
        let task_id = match node_step {
            Some(Step::Agent { .. }) | Some(Step::BoundAgent { .. }) => step.reference.clone(),
            Some(Step::Parallel { .. }) if matches!(step.state.as_str(), "branch" | "reused") => {
                step.reference.clone()
            }
            _ => None,
        };
        if let Some(task_id) = task_id
            && let Some((task_prompt, task_output, state)) = db
                .query_row(
                    "SELECT prompt,output,state FROM tasks WHERE id=?",
                    [&task_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?
        {
            prompt = Some(task_prompt);
            output = if task_output.is_empty() {
                None
            } else {
                Some(truncate_chars(&task_output, 4000))
            };
            task_state = Some(state);
        }
        if prompt.is_none() {
            prompt = match node_step {
                Some(Step::Agent { prompt, .. }) | Some(Step::BoundAgent { prompt, .. }) => Some(
                    aster_workflow::render(prompt, &input, "").unwrap_or_else(|_| prompt.clone()),
                ),
                Some(Step::Approval { message, .. }) => Some(message.clone()),
                Some(Step::Question { question }) => Some(question.clone()),
                Some(Step::Artifact { title, .. }) => Some(title.clone()),
                _ => None,
            };
        }
        infos.push(FeatureStepInfo {
            step,
            prompt,
            output,
            task_state,
        });
    }
    let mut artifact_stmt = db.prepare(
        "SELECT a.id,a.session,v.version,v.title,v.format,v.size,v.created FROM artifacts a
         JOIN artifact_versions v ON v.artifact=a.id
         WHERE v.version=a.head AND (a.session=?1 OR a.id IN
           (SELECT reference FROM workflow_steps WHERE run=?2 AND reference IS NOT NULL))
         ORDER BY v.created DESC,v.rowid DESC",
    )?;
    let artifacts = artifact_stmt
        .query_map(params![flow_run.session, id], |r| {
            let format_text: String = r.get("format")?;
            let format = serde_json::from_str::<Format>(&format_text)
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            Ok(Artifact {
                id: r.get("id")?,
                session: r.get("session")?,
                title: r.get("title")?,
                format,
                version: r.get("version")?,
                size: u64::from(r.get::<_, u32>("size")?),
                created: r.get("created")?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut approval_stmt = db.prepare(
        "SELECT * FROM approvals WHERE (session=?1 AND state='pending') OR (id=?2 AND state='pending')
         ORDER BY created DESC,rowid DESC",
    )?;
    let pending_approvals = approval_stmt
        .query_map(
            params![
                flow_run.session,
                flow_run.approval.clone().unwrap_or_default()
            ],
            approval,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Reply::FeatureDetail(Box::new(FeatureDetailData {
        run: flow_run,
        input,
        steps: infos,
        artifacts,
        pending_approvals,
    })))
}

fn approved_spec(db: &Transaction, flow_id: &str) -> Result<String> {
    let (body, revision, approval_required, approved_revision, approved_hash): (
        String,
        i64,
        i64,
        Option<i64>,
        Option<String>,
    ) = db
        .query_row(
            "SELECT body,revision,approval_required,approved_revision,approved_hash FROM workflows WHERE id=?",
            [flow_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .with_context(|| format!("unknown workflow {flow_id}"))?;
    if approval_required != 0 {
        let body_hash = format!("{:x}", Sha256::digest(body.as_bytes()));
        ensure!(
            approved_revision == Some(revision)
                && approved_hash.as_deref() == Some(body_hash.as_str()),
            "工作流版本尚未批准，请先批准后再运行"
        );
    }
    Ok(body)
}

fn ensure_rerun_not_past_unapproved_approval(
    db: &Transaction,
    run_id: &str,
    workflow: &Workflow,
    target: &str,
) -> Result<()> {
    let passed: std::collections::BTreeSet<String> = {
        let mut stmt = db.prepare(
            "SELECT DISTINCT node FROM workflow_steps WHERE run=?1 AND state='completed' \
             UNION SELECT DISTINCT ws.node FROM workflow_steps ws JOIN approvals a ON a.id=ws.reference WHERE ws.run=?1 AND a.state='approved'",
        )?;
        let rows = stmt.query_map([run_id], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect()
    };
    let nodes: std::collections::BTreeMap<&str, &aster_protocol::Node> =
        workflow.nodes.iter().map(|n| (n.key.as_str(), n)).collect();
    let start_key = workflow
        .nodes
        .first()
        .context("workflow without nodes")?
        .key
        .as_str();
    let mut visited = std::collections::BTreeSet::from([start_key.to_owned()]);
    let mut queue = std::collections::VecDeque::from([start_key.to_owned()]);
    while let Some(key) = queue.pop_front() {
        let Some(n) = nodes.get(key.as_str()) else {
            continue;
        };
        if matches!(n.step, Step::Approval { .. }) && !passed.contains(key.as_str()) {
            continue; // unapproved Approval step is a barrier
        }
        let mut nexts: Vec<String> = Vec::new();
        if let Some(next) = &n.next {
            nexts.push(next.clone());
        }
        if let Step::Condition { otherwise, .. } = &n.step {
            nexts.push(otherwise.clone());
        }
        for next in nexts {
            if visited.insert(next.clone()) {
                queue.push_back(next);
            }
        }
    }
    ensure!(
        visited.contains(target),
        "目标节点位于未完成的审批步骤之后，不能跳过审批重跑"
    );
    Ok(())
}

fn rerun(
    db: &Transaction,
    id: &str,
    node: &str,
    input: Option<String>,
    agents: &[String],
    workspaces: &Workspaces,
) -> Result<FlowRun> {
    let (spec, flow, session, name, old_input): (String, String, String, String, String) = db
        .query_row(
            "SELECT spec,flow,session,name,input FROM workflow_runs WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .context("unknown workflow run")?;
    let workflow: Workflow = serde_json::from_str(&spec)?;
    ensure!(
        workflow.nodes.iter().any(|item| item.key == node),
        "目标节点不在该运行版本中"
    );
    // Respect current version approval gate and block leaping past unapproved Approval steps.
    approved_spec(db, &flow)?;
    ensure_rerun_not_past_unapproved_approval(db, id, &workflow, node)?;
    let input = match input {
        Some(value) => {
            ensure!(
                !value.trim().is_empty() && value.len() <= 65536,
                "invalid input"
            );
            value
        }
        None => old_input,
    };
    ensure!(input.len() <= 65536, "invalid input");
    let parent = get_session(db, &session)?;
    ensure!(!parent.archived, "archived session");
    capacity(db, &session)?;
    let available = workspaces.agents(&parent, agents)?;
    aster_workflow::validate(&workflow, &available)?;
    let run_id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,node) VALUES(?,?,?,?,?,?,?,'ready',?)",
        params![run_id, flow, session, name, spec, input, input, node],
    )?;
    emit(db, &session, None, "WorkflowStarted", &run_id)?;
    run(db, &run_id)
}

fn handle(
    db: &Transaction,
    action: FlowAction,
    agents: &[String],
    workspaces: &Workspaces,
    actor: &str,
) -> Result<Reply> {
    match action {
        FlowAction::ApproveVersion { id, revision } => approve_version(db, actor, &id, revision),
        FlowAction::SetApprovalPolicy { id, required } => {
            set_approval_policy(db, actor, &id, required)
        }
        FlowAction::Policies => policies(db),
        FlowAction::FeatureDetail { run: id } => feature_detail(db, &id),
        FlowAction::Rerun {
            run: id,
            node,
            input,
        } => Ok(Reply::Run(rerun(
            db, &id, &node, input, agents, workspaces,
        )?)),
        FlowAction::Save { workflow } => {
            let saved = save_workflow(db, workflow, agents)?;
            crate::identity::audit(db, actor, "workflow_saved", &saved.id)?;
            Ok(Reply::Workflow(saved))
        }
        FlowAction::List => {
            let mut stmt =
                db.prepare("SELECT body FROM workflows ORDER BY updated DESC,rowid DESC")?;
            let mut list = Vec::new();
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                list.push(serde_json::from_str(r.get_ref(0)?.as_str()?)?)
            }
            Ok(Reply::Workflows(list))
        }
        FlowAction::Remove { id, revision } => {
            ensure!(
                db.execute(
                    "DELETE FROM workflows WHERE id=? AND revision=?",
                    params![id, revision]
                )? == 1,
                "unknown workflow or stale revision"
            );
            Ok(Reply::Ok)
        }
        FlowAction::Start {
            id,
            session,
            input,
            request_id,
        } => Ok(Reply::Run(start(
            db,
            &id,
            &session,
            &input,
            &request_id,
            agents,
            workspaces,
        )?)),
        FlowAction::Runs { session } => {
            let mut stmt=db.prepare("SELECT id,flow,session,name,state,node,paused,task,approval,question,substr(output,1,256) output,error,updated FROM workflow_runs
                WHERE (?1 IS NULL OR session=?1) ORDER BY updated DESC,rowid DESC LIMIT 100")?;
            let mut items = stmt
                .query_map([session], read_run)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for item in &mut items {
                question_step(db, item)?;
            }
            Ok(Reply::Runs(items))
        }
        FlowAction::Inspect { run: id } => {
            // A workflow can be edited or removed while a run is paused. Only the
            // snapshot that actually executed is authoritative for its timeline.
            let spec: String =
                db.query_row("SELECT spec FROM workflow_runs WHERE id=?", [&id], |r| {
                    r.get(0)
                })?;
            let snapshot: Workflow = serde_json::from_str(&spec)?;
            let steps = run_steps(db, &id, &snapshot)?;
            Ok(Reply::RunDetail {
                run: run(db, &id)?,
                steps,
            })
        }
        FlowAction::Answer {
            run: id,
            node,
            text,
        } => answer(db, &id, &node, None, &text),
        FlowAction::AnswerStep {
            run: id,
            node,
            step,
            text,
        } => answer(db, &id, &node, Some(step), &text),
        FlowAction::Retry {
            run: id,
            failed_step,
        } => retry(db, &id, failed_step, agents, workspaces),
        FlowAction::Pause { run: id, paused } => {
            let changed=db.execute("UPDATE workflow_runs SET paused=?,updated=unixepoch() WHERE id=? AND state IN ('ready','approval','question','running')",params![paused,id])?;
            ensure!(changed == 1, "run already ended");
            let r = run(db, &id)?;
            emit(
                db,
                &r.session,
                None,
                if paused {
                    "WorkflowPaused"
                } else {
                    "WorkflowResumed"
                },
                &id,
            )?;
            Ok(Reply::Run(r))
        }
        FlowAction::Cancel { run: id } => {
            let r = run(db, &id)?;
            if matches!(
                r.state.as_str(),
                "ready" | "running" | "approval" | "question"
            ) {
                end(db, &r, None)?;
            }
            Ok(Reply::Run(run(db, &id)?))
        }
    }
}

impl Store {
    pub async fn workflow(&self, action: FlowAction, agents: Vec<String>) -> Result<Reply> {
        self.workflow_as(String::new(), action, agents).await
    }
    pub async fn workflow_as(
        &self,
        actor: String,
        action: FlowAction,
        agents: Vec<String>,
    ) -> Result<Reply> {
        let workspaces = self.workspace_snapshot();
        self.transaction(move |db| handle(db, action, &agents, &workspaces, &actor))
            .await
    }
    pub async fn drive_flows(&self) -> Result<()> {
        let mut changes = self.subscribe();
        loop {
            loop {
                let workspaces = self.workspace_snapshot();
                if !self.transaction(move |db| tick(db, &workspaces)).await? {
                    break;
                }
            }
            changes.changed().await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Format;

    fn node(key: &str, next: Option<&str>, step: Step) -> Node {
        Node {
            key: key.into(),
            next: next.map(str::to_owned),
            step,
        }
    }

    fn flow(nodes: Vec<Node>) -> Workflow {
        Workflow {
            id: Uuid::new_v4().to_string(),
            name: "测试流程".into(),
            revision: 0,
            nodes,
        }
    }

    async fn setup() -> Result<(tempfile::TempDir, Store, String)> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("test.db"))?;
        let session = db
            .transaction(|tx| create(tx, "test".into(), "worker".into(), None, None))
            .await?;
        Ok((dir, db, session.id))
    }

    async fn save(db: &Store, workflow: Workflow, agents: &[String]) -> Result<Workflow> {
        let Reply::Workflow(saved) = db
            .workflow_as(
                "local".into(),
                FlowAction::Save { workflow },
                agents.to_vec(),
            )
            .await?
        else {
            panic!("expected saved workflow")
        };
        Ok(saved)
    }

    async fn start(
        db: &Store,
        id: &str,
        session: &str,
        input: &str,
        agents: &[String],
    ) -> Result<FlowRun> {
        let Reply::Run(run) = db
            .workflow_as(
                "local".into(),
                FlowAction::Start {
                    id: id.into(),
                    session: session.into(),
                    input: input.into(),
                    request_id: Uuid::new_v4().to_string(),
                },
                agents.to_vec(),
            )
            .await?
        else {
            panic!("expected run")
        };
        Ok(run)
    }

    async fn policies(db: &Store) -> Result<Vec<WorkflowPolicy>> {
        let Reply::WorkflowPolicies(items) = db
            .workflow_as("local".into(), FlowAction::Policies, Vec::new())
            .await?
        else {
            panic!("expected policies")
        };
        Ok(items)
    }

    async fn drive(db: &Store) -> Result<()> {
        let workspaces = db.workspace_snapshot();
        db.transaction(move |tx| {
            while tick(tx, &workspaces)? {}
            Ok(())
        })
        .await
    }

    async fn run_row(db: &Store, id: &str) -> Result<FlowRun> {
        let id = id.to_string();
        db.transaction(move |tx| run(tx, &id)).await
    }

    #[tokio::test]
    async fn default_policy_allows_start_without_approval() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::Agent {
                agent: "worker".into(),
                prompt: "do {{input}}".into(),
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        let policy = &policies(&db).await?[0];
        assert!(!policy.required);
        assert_eq!(policy.approved_revision, None);
        let run = start(&db, &saved.id, &session, "x", &agents).await?;
        assert_eq!(run.state, "ready");
        assert_eq!(run.node.as_deref(), Some("a"));
        Ok(())
    }

    #[tokio::test]
    async fn approval_gate_blocks_unapproved_and_allows_approved() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::Agent {
                agent: "worker".into(),
                prompt: "do".into(),
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        let Reply::WorkflowPolicies(list) = db
            .workflow_as(
                "local".into(),
                FlowAction::SetApprovalPolicy {
                    id: saved.id.clone(),
                    required: true,
                },
                agents.clone(),
            )
            .await?
        else {
            panic!("expected policies")
        };
        assert!(list[0].required);
        assert_eq!(list[0].approved_revision, None);
        let error = start(&db, &saved.id, &session, "x", &agents)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("未批准"), "{error}");
        let id = saved.id.clone();
        let audit_count: i64 = db
            .transaction(move |tx| {
                Ok(tx.query_row(
                    "SELECT count(*) FROM audit WHERE action='workflow_policy' AND target=?",
                    [&id],
                    |r| r.get(0),
                )?)
            })
            .await?;
        assert_eq!(audit_count, 1);
        let Reply::WorkflowPolicies(list) = db
            .workflow_as(
                "local".into(),
                FlowAction::ApproveVersion {
                    id: saved.id.clone(),
                    revision: saved.revision,
                },
                agents.clone(),
            )
            .await?
        else {
            panic!("expected policies")
        };
        let policy = &list[0];
        assert_eq!(policy.approved_revision, Some(saved.revision));
        assert_eq!(policy.approved_by.as_deref(), Some("local"));
        assert!(policy.approved_at.is_some());
        assert_eq!(
            policy.approved_hash.as_deref(),
            Some(policy.body_hash.as_str())
        );
        let id = saved.id.clone();
        let audit_count: i64 = db
            .transaction(move |tx| {
                Ok(tx.query_row(
                    "SELECT count(*) FROM audit WHERE action='workflow_approved' AND target=?",
                    [&id],
                    |r| r.get(0),
                )?)
            })
            .await?;
        assert_eq!(audit_count, 1);
        let run = start(&db, &saved.id, &session, "x", &agents).await?;
        assert_eq!(run.state, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn saving_new_revision_clears_approval_but_keeps_policy() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::Agent {
                agent: "worker".into(),
                prompt: "v1".into(),
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        db.workflow_as(
            "local".into(),
            FlowAction::SetApprovalPolicy {
                id: saved.id.clone(),
                required: true,
            },
            agents.clone(),
        )
        .await?;
        db.workflow_as(
            "local".into(),
            FlowAction::ApproveVersion {
                id: saved.id.clone(),
                revision: saved.revision,
            },
            agents.clone(),
        )
        .await?;
        let mut next = saved.clone();
        if let Step::Agent { prompt, .. } = &mut next.nodes[0].step {
            *prompt = "v2".into();
        }
        let updated = save(&db, next, &agents).await?;
        assert_eq!(updated.revision, saved.revision + 1);
        let policy = &policies(&db).await?[0];
        assert!(policy.required);
        assert_eq!(policy.revision, updated.revision);
        assert_eq!(policy.approved_revision, None);
        assert_eq!(policy.approved_hash, None);
        assert_eq!(policy.approved_by, None);
        assert_eq!(policy.approved_at, None);
        let error = start(&db, &saved.id, &session, "x", &agents)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("未批准"), "{error}");
        let active: i64 = db
            .transaction(|tx| {
                Ok(tx.query_row("SELECT count(*) FROM workflow_runs", [], |r| r.get(0))?)
            })
            .await?;
        assert_eq!(active, 0);
        Ok(())
    }

    #[tokio::test]
    async fn approve_stale_revision_and_missing_workflow_are_rejected() -> Result<()> {
        let (_dir, db, _session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::Agent {
                agent: "worker".into(),
                prompt: "v1".into(),
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        let mut next = saved.clone();
        if let Step::Agent { prompt, .. } = &mut next.nodes[0].step {
            *prompt = "v2".into();
        }
        let updated = save(&db, next, &agents).await?;
        let error = db
            .workflow_as(
                "local".into(),
                FlowAction::ApproveVersion {
                    id: saved.id.clone(),
                    revision: saved.revision,
                },
                agents.clone(),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("刷新后再批准"), "{error}");
        let error = db
            .workflow_as(
                "local".into(),
                FlowAction::ApproveVersion {
                    id: saved.id.clone(),
                    revision: updated.revision,
                },
                agents.clone(),
            )
            .await;
        assert!(error.is_ok());
        let error = db
            .workflow_as(
                "local".into(),
                FlowAction::ApproveVersion {
                    id: Uuid::new_v4().to_string(),
                    revision: 1,
                },
                agents,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("工作流不存在"), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn rerun_from_middle_node_creates_new_run_without_touching_original() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![
            node(
                "a",
                Some("b"),
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "step a {{input}}".into(),
                },
            ),
            node(
                "b",
                None,
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "step b {{input}}".into(),
                },
            ),
        ]);
        let saved = save(&db, workflow, &agents).await?;
        let original = start(&db, &saved.id, &session, "original", &agents).await?;
        drive(&db).await?;
        let running = run_row(&db, &original.id).await?;
        assert_eq!(running.state, "running");
        assert_eq!(running.node.as_deref(), Some("a"));
        let task_a = running.task.clone().unwrap();
        db.transaction(move |tx| {
            tx.execute(
                "UPDATE tasks SET state='completed',output='done a' WHERE id=?",
                [&task_a],
            )?;
            Ok(())
        })
        .await?;
        drive(&db).await?;
        let before = run_row(&db, &original.id).await?;
        assert_eq!(before.state, "running");
        assert_eq!(before.node.as_deref(), Some("b"));
        let Reply::Run(created) = db
            .workflow_as(
                "local".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "b".into(),
                    input: Some("new input".into()),
                },
                agents.clone(),
            )
            .await?
        else {
            panic!("expected run")
        };
        assert_ne!(created.id, original.id);
        assert_eq!(created.flow, saved.id);
        assert_eq!(created.session, session);
        assert_eq!(created.state, "ready");
        assert_eq!(created.node.as_deref(), Some("b"));
        let new_id = created.id.clone();
        let (input, output): (String, String) = db
            .transaction(move |tx| {
                Ok(tx.query_row(
                    "SELECT input,output FROM workflow_runs WHERE id=?",
                    [&new_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .await?;
        assert_eq!(input, "new input");
        assert_eq!(output, "new input");
        let after = run_row(&db, &original.id).await?;
        assert_eq!(after.state, before.state);
        assert_eq!(after.node, before.node);
        assert_eq!(after.output, before.output);
        assert_eq!(after.task, before.task);
        assert_eq!(after.updated, before.updated);
        drive(&db).await?;
        let advanced = run_row(&db, &created.id).await?;
        assert_eq!(advanced.state, "running");
        let task_b = advanced.task.clone().unwrap();
        let prompt: String = db
            .transaction(move |tx| {
                Ok(
                    tx.query_row("SELECT prompt FROM tasks WHERE id=?", [&task_b], |r| {
                        r.get(0)
                    })?,
                )
            })
            .await?;
        assert_eq!(prompt, "step b new input");
        let untouched = run_row(&db, &original.id).await?;
        assert_eq!(untouched.node.as_deref(), Some("b"));
        assert_eq!(untouched.output, before.output);
        let error = db
            .workflow_as(
                "local".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "missing".into(),
                    input: None,
                },
                agents,
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("目标节点不在该运行版本中"),
            "{error}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn bound_agent_passes_turn_options_to_child_task() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::BoundAgent {
                agent: "worker".into(),
                prompt: "hello {{input}}".into(),
                model: Some("gpt-x".into()),
                reasoning_effort: Some("high".into()),
                host: None,
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        let run = start(&db, &saved.id, &session, "world", &agents).await?;
        drive(&db).await?;
        let running = run_row(&db, &run.id).await?;
        assert_eq!(running.state, "running");
        let task = running.task.clone().unwrap();
        let task_for_query = task.clone();
        let (model, effort): (Option<String>, Option<String>) = db
            .transaction(move |tx| {
                Ok(tx.query_row(
                    "SELECT model,reasoning_effort FROM task_turn_options WHERE task=?",
                    [&task_for_query],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .await?;
        assert_eq!(model.as_deref(), Some("gpt-x"));
        assert_eq!(effort.as_deref(), Some("high"));
        let prompt: String = db
            .transaction(move |tx| {
                Ok(tx.query_row("SELECT prompt FROM tasks WHERE id=?", [&task], |r| r.get(0))?)
            })
            .await?;
        assert_eq!(prompt, "hello world");
        Ok(())
    }

    #[tokio::test]
    async fn bound_agent_host_mismatch_fails_run() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![node(
            "a",
            None,
            Step::BoundAgent {
                agent: "worker".into(),
                prompt: "hi".into(),
                model: None,
                reasoning_effort: None,
                host: Some("definitely-not-this-host-abc".into()),
            },
        )]);
        let saved = save(&db, workflow, &agents).await?;
        let run = start(&db, &saved.id, &session, "x", &agents).await?;
        drive(&db).await?;
        let failed = run_row(&db, &run.id).await?;
        assert_eq!(failed.state, "failed");
        let error = failed.error.unwrap_or_default();
        assert!(
            error.contains("节点固定主机为 definitely-not-this-host-abc"),
            "{error}"
        );
        assert!(error.contains("拒绝跨机执行"), "{error}");
        assert_eq!(failed.task, None);
        Ok(())
    }

    #[tokio::test]
    async fn feature_detail_returns_steps_artifacts_and_pending_approvals() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![
            node(
                "a",
                Some("b"),
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "write {{input}}".into(),
                },
            ),
            node(
                "b",
                None,
                Step::Artifact {
                    title: "报告".into(),
                    format: Format::Markdown,
                },
            ),
        ]);
        let saved = save(&db, workflow, &agents).await?;
        let run = start(&db, &saved.id, &session, "需求", &agents).await?;
        drive(&db).await?;
        let running = run_row(&db, &run.id).await?;
        let task_a = running.task.clone().unwrap();
        db.transaction(move |tx| {
            tx.execute(
                "UPDATE tasks SET state='completed',output='# 结果\n内容' WHERE id=?",
                [&task_a],
            )?;
            Ok(())
        })
        .await?;
        drive(&db).await?;
        let finished = run_row(&db, &run.id).await?;
        assert_eq!(finished.state, "completed");
        let Reply::FeatureDetail(data) = db
            .workflow_as(
                "local".into(),
                FlowAction::FeatureDetail {
                    run: run.id.clone(),
                },
                agents,
            )
            .await?
        else {
            panic!("expected feature detail")
        };
        assert_eq!(data.run.id, run.id);
        assert_eq!(data.run.flow, saved.id);
        assert_eq!(data.input, "需求");
        assert_eq!(data.steps.len(), 3);
        assert_eq!(data.steps[0].step.node, "a");
        assert_eq!(data.steps[0].step.state, "running");
        assert_eq!(data.steps[0].prompt.as_deref(), Some("write 需求"));
        assert_eq!(data.steps[1].step.node, "a");
        assert_eq!(data.steps[1].step.state, "completed");
        assert_eq!(data.steps[1].prompt.as_deref(), Some("write 需求"));
        assert_eq!(data.steps[1].output.as_deref(), Some("# 结果\n内容"));
        assert_eq!(data.steps[1].task_state.as_deref(), Some("completed"));
        assert!(matches!(
            data.steps[1].step.target,
            Some(RunTarget::Agent { .. })
        ));
        assert_eq!(data.steps[2].step.node, "b");
        assert_eq!(data.steps[2].step.state, "completed");
        assert_eq!(data.steps[2].prompt.as_deref(), Some("报告"));
        assert_eq!(data.steps[2].output, None);
        assert_eq!(data.steps[2].task_state, None);
        assert!(matches!(
            data.steps[2].step.target,
            Some(RunTarget::Artifact { .. })
        ));
        assert_eq!(data.artifacts.len(), 1);
        assert_eq!(data.artifacts[0].title, "报告");
        assert_eq!(data.artifacts[0].format, Format::Markdown);
        assert_eq!(data.artifacts[0].version, 1);
        assert_eq!(data.artifacts[0].session, session);
        assert!(data.pending_approvals.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn feature_detail_includes_pending_approvals() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![
            node(
                "a",
                Some("b"),
                Step::Approval {
                    message: "请审批".into(),
                    on_deny: None,
                },
            ),
            node(
                "b",
                None,
                Step::Question {
                    question: "继续吗？".into(),
                },
            ),
        ]);
        let saved = save(&db, workflow, &agents).await?;
        let run = start(&db, &saved.id, &session, "x", &agents).await?;
        drive(&db).await?;
        let waiting = run_row(&db, &run.id).await?;
        assert_eq!(waiting.state, "approval");
        let approval_id = waiting.approval.clone().unwrap();
        let Reply::FeatureDetail(data) = db
            .workflow_as(
                "local".into(),
                FlowAction::FeatureDetail {
                    run: run.id.clone(),
                },
                agents,
            )
            .await?
        else {
            panic!("expected feature detail")
        };
        assert_eq!(data.pending_approvals.len(), 1);
        assert_eq!(data.pending_approvals[0].id, approval_id);
        assert_eq!(data.pending_approvals[0].kind, "workflow");
        assert!(data.pending_approvals[0].details.contains("请审批"));
        assert_eq!(data.steps.len(), 1);
        assert_eq!(data.steps[0].step.node, "a");
        assert_eq!(data.steps[0].prompt.as_deref(), Some("请审批"));
        assert_eq!(data.steps[0].task_state, None);
        Ok(())
    }

    #[tokio::test]
    async fn rerun_enforces_version_gate_and_approval_step_barrier() -> Result<()> {
        let (_dir, db, session) = setup().await?;
        let agents = vec!["worker".to_string()];
        let workflow = flow(vec![
            node(
                "n1",
                Some("g"),
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "prep {{input}}".into(),
                },
            ),
            node(
                "g",
                Some("c"),
                Step::Approval {
                    message: "审核后再执行".into(),
                    on_deny: None,
                },
            ),
            node(
                "c",
                None,
                Step::Agent {
                    agent: "worker".into(),
                    prompt: "write {{output}}".into(),
                },
            ),
        ]);
        let saved = save(&db, workflow, &agents).await?;
        let original = start(&db, &saved.id, &session, "orig", &agents).await?;
        drive(&db).await?;
        let r0 = run_row(&db, &original.id).await?;
        let t1 = r0.task.clone().unwrap();
        db.transaction(move |tx| {
            tx.execute(
                "UPDATE tasks SET state='completed',output='ready' WHERE id=?",
                [&t1],
            )?;
            Ok(())
        })
        .await?;
        drive(&db).await?;
        // Original run is now waiting on Approval node "g".
        let waiting = run_row(&db, &original.id).await?;
        assert_eq!(
            waiting.state, "approval",
            "expected run waiting on approval node g"
        );

        // 1. Turn on version approval gate; before approving, Rerun is rejected by version gate.
        db.workflow_as(
            "admin".into(),
            FlowAction::SetApprovalPolicy {
                id: saved.id.clone(),
                required: true,
            },
            agents.clone(),
        )
        .await?;
        let before_approve = db
            .workflow_as(
                "admin".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "c".into(),
                    input: None,
                },
                agents.clone(),
            )
            .await;
        assert!(
            before_approve.is_err(),
            "unapproved workflow version must block rerun"
        );

        // 2. Approve current version; Approval node g in original run is STILL unapproved -> jumping to c must fail.
        db.workflow_as(
            "admin".into(),
            FlowAction::ApproveVersion {
                id: saved.id.clone(),
                revision: saved.revision,
            },
            agents.clone(),
        )
        .await?;
        let bypass = db
            .workflow_as(
                "admin".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "c".into(),
                    input: None,
                },
                agents.clone(),
            )
            .await;
        assert!(
            bypass.is_err(),
            "rerun cannot leap past unapproved Approval step"
        );
        if let Err(e) = bypass {
            assert!(
                format!("{e:#}").contains("审批"),
                "error explains approval barrier: {e:#}"
            );
        }

        // 3. Rerunning FROM the Approval node itself is allowed because it re-runs approval first.
        let from_gate = db
            .workflow_as(
                "admin".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "g".into(),
                    input: None,
                },
                agents.clone(),
            )
            .await?;
        assert!(matches!(from_gate, Reply::Run(_)));
        // Clean up reran gate run so it doesn't hold capacity on session.
        db.workflow_as(
            "admin".into(),
            FlowAction::Cancel {
                run: run_id_of(&from_gate),
            },
            agents.clone(),
        )
        .await
        .ok();

        // 4. Approve the pending gate in original run -> downstream node c becomes eligible for rerun.
        let ap_id = waiting.approval.clone().unwrap();
        db.transaction(move |tx| {
            tx.execute(
                "UPDATE approvals SET state='approved',decision=1 WHERE id=?1",
                [&ap_id],
            )?;
            Ok(())
        })
        .await?;
        // Original run progresses past approved approval; also record step state as tick/transition does.
        drive(&db).await?;
        let after_approve = db
            .workflow_as(
                "admin".into(),
                FlowAction::Rerun {
                    run: original.id.clone(),
                    node: "c".into(),
                    input: None,
                },
                agents.clone(),
            )
            .await;
        assert!(
            after_approve.is_ok(),
            "after approval is granted, rerun from downstream must succeed: {after_approve:?}"
        );
        Ok(())
    }

    fn run_id_of(reply: &Reply) -> String {
        match reply {
            Reply::Run(r) => r.id.clone(),
            _ => String::new(),
        }
    }
}
