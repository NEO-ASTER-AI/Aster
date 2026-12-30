//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;

pub use files::PatchReview;

use anyhow::{Context, Result, ensure};
use aster_protocol::{Reply, WorkspaceAction as Action};
use aster_storage::Store;
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    #[serde(default)]
    pub read_files: bool,
    #[serde(default)]
    pub write_files: bool,
    #[serde(default)]
    pub agent_commands: bool,
    #[serde(default)]
    pub agent_patches: bool,
    #[serde(default)]
    pub git: bool,
    #[serde(default)]
    pub git_write: bool,
    pub worktrees_dir: Option<PathBuf>,
    pub shell: Option<PathBuf>,
}

#[derive(Clone)]
pub struct Execution {
    db: Store,
    policies: BTreeMap<String, Access>,
    roots: BTreeMap<String, PathBuf>,
    terminals: terminal::Terminals,
    writes: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl Execution {
    pub fn capabilities(&self) -> BTreeMap<String, aster_protocol::Capabilities> {
        self.policies
            .iter()
            .map(|(name, p)| {
                (
                    name.clone(),
                    aster_protocol::Capabilities {
                        files: p.read_files,
                        write_files: p.write_files,
                        git: p.git,
                        git_write: p.git_write,
                        worktrees: p.worktrees_dir.is_some(),
                        terminal: p.shell.is_some(),
                    },
                )
            })
            .collect()
    }
    pub fn new(
        db: Store,
        policies: BTreeMap<String, Access>,
        roots: BTreeMap<String, PathBuf>,
    ) -> Result<Self> {
        for (agent, access) in &policies {
            ensure!(roots.contains_key(agent), "unknown workspace agent");
            ensure!(
                !access.write_files || access.read_files,
                "file writes require read_files"
            );
            ensure!(
                !access.agent_patches || access.write_files,
                "agent_patches requires write_files"
            );
            ensure!(!access.git_write || access.git, "git_write requires git");
            if let Some(dir) = &access.worktrees_dir {
                ensure!(
                    access.git_write
                        && dir.is_absolute()
                        && dir.is_dir()
                        && !dir
                            .canonicalize()?
                            .starts_with(roots[agent].canonicalize()?),
                    "worktrees_dir must be an existing absolute directory outside the repository"
                );
            }
            if let Some(shell) = &access.shell {
                ensure!(
                    shell.is_absolute() && shell.is_file(),
                    "invalid terminal program"
                );
            }
        }
        Ok(Self {
            db,
            policies,
            roots,
            terminals: Default::default(),
            writes: Default::default(),
        })
    }

    pub async fn call(&self, session: String, action: Action) -> Result<Reply> {
        let agent = self.db.workspace(session.clone()).await?.agent;
        let Some(policy) = self.policies.get(&agent) else {
            anyhow::bail!("workspace access disabled")
        };
        let root = self.roots[&agent].clone();
        match action {
            Action::Read { .. }
            | Action::List { .. }
            | Action::Find { .. }
            | Action::Download { .. } => {
                ensure!(policy.read_files, "files disabled");
                tokio::task::spawn_blocking(move || files::read(root, action)).await?
            }
            Action::Write { .. }
            | Action::CreateFile { .. }
            | Action::RemoveFile { .. }
            | Action::Upload { .. } => {
                ensure!(policy.write_files, "file writes disabled");
                let write =
                    tokio::task::spawn_blocking(move || files::prepare(root, action)).await??;
                self.request(session, "file_write", write.details.clone(), async move {
                    tokio::task::spawn_blocking(move || files::commit(write)).await?
                })
                .await
            }
            Action::GitWrite { change } => {
                ensure!(policy.git_write, "Git writes disabled");
                let edit = git::prepare(root, change, policy.worktrees_dir.clone()).await?;
                self.request(session, "git", edit.details.clone(), git::apply(edit))
                    .await
            }
            Action::GitLog
            | Action::GitStatus
            | Action::GitDiff { .. }
            | Action::GitBranches
            | Action::Worktrees => {
                ensure!(policy.git, "Git disabled");
                git::read(root, action).await
            }
            _ => {
                let Some(shell) = &policy.shell else {
                    anyhow::bail!("terminal disabled")
                };
                self.terminals
                    .call(self.db.clone(), session, root, shell.clone(), action)
                    .await
            }
        }
    }

    async fn request(
        &self,
        session: String,
        kind: &'static str,
        details: String,
        operation: impl Future<Output = Result<()>> + Send + 'static,
    ) -> Result<Reply> {
        let approval = self
            .db
            .create_approval(session, kind.into(), details, None)
            .await?;
        let db = self.db.clone();
        let writes = self.writes.clone();
        let id = approval.id.clone();
        tokio::spawn(async move {
            match db.wait_approval(id.clone()).await {
                Ok(true) => {
                    let _guard = writes.lock().await;
                    let error = operation.await.err().map(|e| e.to_string());
                    if let Err(error) = db.finish_approval(id, error).await {
                        tracing::warn!(%error,"could not record operation result");
                    }
                }
                Ok(false) => (),
                Err(error) => tracing::warn!(%error,"operation approval wait stopped"),
            }
        });
        Ok(Reply::Approval(approval))
    }

    pub fn allows_agent_commands(&self, agent: &str) -> bool {
        self.policies.get(agent).is_some_and(|p| p.agent_commands)
    }

    /// Capture the proposed targets for a trusted agent that applies its own
    /// patch. This grants no write access through Aster's filesystem API.
    pub async fn review_agent_patch(
        &self,
        agent: &str,
        paths: Vec<(String, bool)>,
    ) -> Result<PatchReview> {
        ensure!(
            self.policies
                .get(agent)
                .is_some_and(|p| p.agent_patches && p.write_files),
            "agent patches disabled"
        );
        let root = self.roots[agent].clone();
        tokio::task::spawn_blocking(move || files::patch_review(root, paths)).await?
    }

    pub fn file_access(&self, agent: &str) -> (bool, bool) {
        self.policies
            .get(agent)
            .map_or((false, false), |p| (p.read_files, p.write_files))
    }

    pub async fn agent_write_text(
        &self,
        session: String,
        task: String,
        path: String,
        content: String,
    ) -> Result<()> {
        let agent = self.db.workspace(session.clone()).await?.agent;
        let policy = self
            .policies
            .get(&agent)
            .context("workspace access disabled")?;
        ensure!(policy.write_files, "file writes disabled");
        let root = self.roots[&agent].clone();
        let write = tokio::task::spawn_blocking(move || files::prepare_agent(root, path, content))
            .await??;
        let approval = self
            .db
            .create_approval(
                session,
                "file_write".into(),
                write.details.clone(),
                Some(task),
            )
            .await?;
        ensure!(
            self.db.wait_approval(approval.id.clone()).await?,
            "file write denied"
        );
        let _guard = self.writes.lock().await;
        let result = tokio::task::spawn_blocking(move || files::commit(write)).await?;
        let error = result.as_ref().err().map(ToString::to_string);
        self.db.finish_approval(approval.id, error).await?;
        result
    }
}
