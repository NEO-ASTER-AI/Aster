//! A parallel attempt is a marker followed by one task reference per branch,
//! in definition order. The marker, sessions, queued tasks and cursor commit
//! together. Reusing workflow_steps keeps old run snapshots readable.
use super::*;
use aster_protocol::ParallelBranch;
use std::path::PathBuf;

fn private_directory(path: &Path) -> Result<()> {
    let builder = &mut std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = path.symlink_metadata()?;
    ensure!(metadata.is_dir(), "invalid workflow directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "workflow directory must be private"
        );
    }
    Ok(())
}

impl Store {
    /// Allocate only after the enqueue transaction commits. All file, agent,
    /// terminal, fork and MCP operations resolve the same session checkout.
    pub async fn workflow_directory(&self, lane: String) -> Result<PathBuf> {
        ensure!(Uuid::parse_str(&lane)?.to_string() == lane, "invalid lane");
        let database = self
            .transaction(|db| {
                Ok(PathBuf::from(
                    db.path()
                        .context("workflow directory requires a file database")?,
                ))
            })
            .await?;
        tokio::task::spawn_blocking(move || {
            let mut name = database
                .file_name()
                .context("missing database filename")?
                .to_os_string();
            name.push(".workflows");
            let base = database
                .parent()
                .context("missing database directory")?
                .canonicalize()?
                .join(name);
            private_directory(&base)?;
            let path = base.join(lane);
            private_directory(&path)?;
            ensure!(path.canonicalize()? == path, "workflow directory changed");
            Ok(path)
        })
        .await?
    }
}

fn checkout(
    db: &Transaction,
    parent: &Session,
    branch: &ParallelBranch,
    workspaces: &Workspaces,
) -> Result<Checkout> {
    let Some(id) = &branch.worktree_session else {
        return Ok(Checkout::Isolated {
            lane: Uuid::new_v4().to_string(),
        });
    };
    let source = get_session(db, id)?;
    ensure!(
        !source.archived && source.project == parent.project && source.agent == branch.agent,
        "worktree session must match the project and agent"
    );
    let Some(Checkout::Git(tree)) = checkouts::get(db, id)? else {
        bail!("a linked Git worktree is required")
    };
    ensure!(
        tree.repository == workspaces.root(&source)?
            && tree.repository == workspaces.root(parent)?,
        "worktree belongs to another repository"
    );
    if let Some(Checkout::Git(main)) = checkouts::get(db, &parent.id)? {
        ensure!(
            main.path != tree.path,
            "parallel branch cannot use the parent worktree"
        );
    }
    // Catch aliases: two session IDs may refer to the same checkout. An
    // earlier branch in this very transaction is already queued here.
    let busy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions s
         WHERE s.checkout IS NOT NULL AND s.archived=0 AND s.deleted=0
           AND json_extract(s.checkout,'$.path')=? AND (
             EXISTS(SELECT 1 FROM tasks t WHERE t.session=s.id AND t.state IN ('queued','running','cancelling'))
             OR EXISTS(SELECT 1 FROM workflow_runs w WHERE w.session=s.id AND w.state IN ('ready','running','approval','question'))))",
        [tree.path.to_str().context("invalid checkout path")?], |row| row.get(0)
    )?;
    ensure!(
        !busy,
        "parallel branches require separate idle Git worktrees"
    );
    Ok(Checkout::Git(tree))
}

/// References since the most recent launch, including any reused successes.
/// Previous iterations and failed attempts remain visible in the timeline.
pub(super) fn tasks(db: &Transaction, r: &FlowRun) -> Result<Vec<Task>> {
    let mut stmt = db.prepare(
        "SELECT t.* FROM workflow_steps s JOIN tasks t ON t.id=s.reference
         WHERE s.run=?1 AND s.node=?2 AND s.state IN ('branch','reused')
           AND s.seq>(SELECT max(seq) FROM workflow_steps WHERE run=?1 AND node=?2 AND state='parallel')
         ORDER BY s.seq"
    )?;
    Ok(stmt
        .query_map(params![r.id, r.node], task)?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn launch(
    db: &Transaction,
    r: &FlowRun,
    branches: &[ParallelBranch],
    input: &str,
    workspaces: &Workspaces,
) -> Result<()> {
    let parent = get_session(db, &r.session)?;
    let previous = if let Some(first) = &r.task {
        let previous = tasks(db, r)?;
        ensure!(
            previous.len() == branches.len() && previous[0].id == *first,
            "invalid parallel attempt"
        );
        previous
    } else {
        vec![]
    };
    record(db, r, "parallel", None)?;
    let mut first = None;
    for (index, branch) in branches.iter().enumerate() {
        let id = if let Some(t) = previous.get(index).filter(|t| t.state == "completed") {
            record(db, r, "reused", Some(&t.id))?;
            t.id.clone()
        } else {
            if parent.project.is_some() {
                ensure!(
                    workspaces.agents(&parent, &[])?.contains(&branch.agent),
                    "agent is unavailable in this project"
                );
            }
            let prompt = aster_workflow::render(&branch.prompt, input, &r.output)?;
            let selected = checkout(db, &parent, branch, workspaces)?;
            let id = submit_child(
                db,
                r,
                &parent,
                format!(
                    "{} · {} · 分支 {}",
                    r.name,
                    r.node.as_deref().unwrap_or_default(),
                    index + 1
                ),
                branch.agent.clone(),
                prompt,
                Some(selected),
            )?;
            record(db, r, "branch", Some(&id))?;
            id
        };
        first.get_or_insert(id);
    }
    mark_running(db, r, &first.context("missing parallel branches")?)
}

pub(super) fn join(
    db: &Transaction,
    r: &FlowRun,
    branches: &[ParallelBranch],
    next: Option<&str>,
) -> Result<()> {
    let children = tasks(db, r)?;
    ensure!(
        children.len() == branches.len() && children.first().map(|t| &t.id) == r.task.as_ref(),
        "incomplete parallel attempt"
    );
    let failures: Vec<_> = children
        .iter()
        .enumerate()
        .filter(|(_, t)| t.state != "completed")
        .map(|(index, t)| format!("{} · {} ({})", index + 1, branches[index].agent, t.state))
        .collect();
    ensure!(failures.is_empty(), "分支未完成：{}", failures.join("，"));
    let mut output = String::new();
    for (index, t) in children.iter().enumerate() {
        if index != 0 {
            output.push_str("\n\n");
        }
        output.push_str(&format!(
            "### 分支 {} · {}\n\n",
            index + 1,
            branches[index].agent
        ));
        ensure!(
            output.len() + t.output.len() <= 1024 * 1024,
            "parallel output exceeds 1 MiB"
        );
        output.push_str(&t.output);
    }
    advance(db, r, next, &output, None)
}
