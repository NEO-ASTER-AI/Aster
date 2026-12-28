//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;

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
    pub git: bool,
    pub shell: Option<PathBuf>,
}

#[derive(Clone)]
pub struct Execution {
    db: Store,
    policies: BTreeMap<String, Access>,
    roots: BTreeMap<String, PathBuf>,
    terminals: terminal::Terminals,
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
        })
    }

    pub async fn call(&self, session: String, action: Action) -> Result<Reply> {
        let agent = self.db.workspace(session.clone()).await?.agent;
        let Some(policy) = self.policies.get(&agent) else {
            anyhow::bail!("workspace access disabled")
        };
        let root = self.roots[&agent].clone();
        match action {
            Action::Read { .. } | Action::List { .. } => {
                ensure!(policy.read_files, "files disabled");
                tokio::task::spawn_blocking(move || files::read(root, action)).await?
            }
            Action::Write { .. } => {
                ensure!(policy.write_files, "file writes disabled");
                let write =
                    tokio::task::spawn_blocking(move || files::prepare(root, action)).await??;
                let approval = self
                    .db
                    .create_approval(
                        session.clone(),
                        "file_write".into(),
                        write.details.clone(),
                        None,
                    )
                    .await?;
                let db = self.db.clone();
                let id = approval.id.clone();
                let path = write.path.clone();
                tokio::spawn(async move {
                    match db.wait_approval(id.clone()).await {
                        Ok(true) => {
                            let result =
                                tokio::task::spawn_blocking(move || files::commit(write)).await;
                            let error = match result {
                                Ok(Ok(())) => None,
                                Ok(Err(error)) => Some(error.to_string()),
                                Err(error) => Some(error.to_string()),
                            };
                            if let Err(error) = db.finish_approval(id, error).await {
                                tracing::warn!(%error,"could not record file write result");
                            }
                        }
                        Ok(false) => {
                            if let Err(error) =
                                db.terminal_event(session, "FileWriteRejected", path).await
                            {
                                tracing::warn!(%error,"could not record file rejection");
                            }
                        }
                        Err(error) => tracing::warn!(%error,"file approval wait stopped"),
                    }
                });
                Ok(Reply::Approval(approval))
            }
            Action::GitStatus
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

    pub async fn agent_file(&self, session: String, task: String, action: Action) -> Result<Reply> {
        if !matches!(action, Action::Write { .. }) {
            return self.call(session, action).await;
        }
        let agent = self.db.workspace(session.clone()).await?.agent;
        let policy = self
            .policies
            .get(&agent)
            .context("workspace access disabled")?;
        ensure!(policy.write_files, "file writes disabled");
        let root = self.roots[&agent].clone();
        let write = tokio::task::spawn_blocking(move || files::prepare(root, action)).await??;
        let path = write.path.clone();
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
        let result = tokio::task::spawn_blocking(move || files::commit(write)).await?;
        let error = result.as_ref().err().map(ToString::to_string);
        self.db.finish_approval(approval.id, error).await?;
        result?;
        Ok(Reply::Text(path))
    }
}
