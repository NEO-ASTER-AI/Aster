//! Each transition, its effects and the next durable cursor share a transaction.
use super::*;
use crate::projects::Workspaces;
use aster_protocol::{FlowAction, FlowRun, Node, RunStep, RunTarget, Step, Workflow};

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
        output: r.get("output")?,
        error: r.get("error")?,
        updated: r.get("updated")?,
    })
}
fn run(db: &Transaction, id: &str) -> Result<FlowRun> {
    Ok(db.query_row("SELECT * FROM workflow_runs WHERE id=?", [id], read_run)?)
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
    ensure!(output.len() <= 1024 * 1024, "step output exceeds 1 MiB");
    record(db, r, "completed", reference)?;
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

fn transition(db: &Transaction, r: &FlowRun, workspaces: &Workspaces) -> Result<()> {
    let (input, node) = current(db, &r.id)?;
    let mut next = node.next.as_deref();
    match r.state.as_str() {
        "running" => {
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
    match node.step {
        Step::Agent { agent, prompt } => {
            let prompt = aster_workflow::render(&prompt, &input, &r.output)?;
            let parent = get_session(db, &r.session)?;
            if parent.project.is_some() {
                ensure!(
                    workspaces.agents(&parent, &[])?.contains(&agent),
                    "agent is unavailable in this project"
                );
            }
            let child = create(
                db,
                format!("{} · {}", r.name, node.key),
                agent,
                parent.project,
                checkouts::get(db, &r.session)?,
            )?;
            sessions::link(db, &r.session, &child.id, "workflow", false)?;
            let id = Uuid::new_v4().to_string();
            dispatch(
                db,
                Call::Submit {
                    session: child.id,
                    id: id.clone(),
                    prompt,
                },
            )?;
            db.execute(
                "UPDATE workflow_runs SET state='running',task=?,updated=unixepoch() WHERE id=?",
                params![id, r.id],
            )?;
            record(db, r, "running", Some(&id))?;
            emit(db, &r.session, None, "WorkflowRunning", &r.id)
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
        state='ready' OR (state='running' AND EXISTS (SELECT 1 FROM tasks t WHERE t.id=w.task AND t.state NOT IN ('queued','running','cancelling')))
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
        ensure!(db.execute("UPDATE workflows SET revision=revision+1,body=?,updated=unixepoch() WHERE id=? AND revision=?",params![body,workflow.id,previous])?==1,"workflow revision conflict");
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
        return Ok(r);
    }
    let parent = get_session(db, session)?;
    ensure!(!parent.archived, "archived session");
    let active:i64=db.query_row("SELECT count(*) FROM workflow_runs WHERE session=? AND state IN ('running','ready','approval','question')",[session],|r|r.get(0))?;
    ensure!(active < 16, "too many active workflows");
    let spec: String = db.query_row("SELECT body FROM workflows WHERE id=?", [id], |r| r.get(0))?;
    let workflow: Workflow = serde_json::from_str(&spec)?;
    let available = workspaces.agents(&parent, agents)?;
    aster_workflow::validate(&workflow, &available)?;
    db.execute("INSERT INTO workflow_runs(id,flow,session,name,spec,input,output,state,node) VALUES(?,?,?,?,?,?,?,'ready',?)",
        params![request,id,session,workflow.name,spec,input,input,workflow.nodes[0].key])?;
    emit(db, session, None, "WorkflowStarted", request)?;
    run(db, request)
}

fn handle(
    db: &Transaction,
    action: FlowAction,
    agents: &[String],
    workspaces: &Workspaces,
) -> Result<Reply> {
    match action {
        FlowAction::Save { workflow } => Ok(Reply::Workflow(save_workflow(db, workflow, agents)?)),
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
            Ok(Reply::Runs(
                stmt.query_map([session], read_run)?
                    .collect::<rusqlite::Result<_>>()?,
            ))
        }
        FlowAction::Inspect { run: id } => {
            // A workflow can be edited or removed while a run is paused. Only the
            // snapshot that actually executed is authoritative for its timeline.
            let spec: String =
                db.query_row("SELECT spec FROM workflow_runs WHERE id=?", [&id], |r| {
                    r.get(0)
                })?;
            let snapshot: Workflow = serde_json::from_str(&spec)?;
            let mut stmt = db.prepare(
                "SELECT s.*, t.session AS child FROM workflow_steps s
                 LEFT JOIN tasks t ON t.id=s.reference WHERE s.run=? ORDER BY s.seq",
            )?;
            let steps = stmt
                .query_map([&id], |r| {
                    let node: String = r.get("node")?;
                    let target = match snapshot
                        .nodes
                        .iter()
                        .find(|n| n.key == node)
                        .map(|n| &n.step)
                    {
                        Some(Step::Agent { agent, .. }) => Some(RunTarget::Agent {
                            agent: agent.clone(),
                            session: r.get("child")?,
                        }),
                        Some(Step::Approval { .. }) => Some(RunTarget::Approval),
                        Some(Step::Question { .. }) => Some(RunTarget::Question),
                        Some(Step::Condition { .. }) => Some(RunTarget::Condition),
                        Some(Step::Artifact { title, .. }) => Some(RunTarget::Artifact {
                            title: title.clone(),
                        }),
                        None => None,
                    };
                    Ok(RunStep {
                        node,
                        target,
                        state: r.get("state")?,
                        reference: r.get("reference")?,
                        created: r.get("created")?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Reply::RunDetail {
                run: run(db, &id)?,
                steps,
            })
        }
        FlowAction::Answer {
            run: id,
            node,
            text,
        } => {
            let r = run(db, &id)?;
            ensure!(
                !r.paused && r.state == "question" && r.node.as_ref() == Some(&node),
                "question no longer open"
            );
            ensure!(
                !text.trim().is_empty() && text.len() <= 65536,
                "invalid answer"
            );
            let (_, step) = current(db, &id)?;
            record(db, &r, "answered", None)?;
            advance(db, &r, step.next.as_deref(), &text, None)?;
            Ok(Reply::Run(run(db, &id)?))
        }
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
        let workspaces = self.workspace_snapshot();
        self.transaction(move |db| handle(db, action, &agents, &workspaces))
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
