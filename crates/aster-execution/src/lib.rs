//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;

use anyhow::{Result, ensure};
use aster_protocol::{Reply, WorkspaceAction as Action};
use aster_storage::Store;
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    #[serde(default)]
    pub read_files: bool,
    #[serde(default)]
    pub git: bool,
    pub shell: Option<PathBuf>,
}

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
}
