//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;
mod worktrees;

pub use files::PatchReview;

use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Reply, Session, WorkspaceAction as Action, WorktreeOption};
use aster_storage::{Checkout, Store};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Default, Deserialize)]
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
    terminals: terminal::Terminals,
    writes: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl Execution {
    pub async fn set_project_access(
        &self,
        project: String,
        access: aster_protocol::ProjectAccess,
    ) -> Result<Reply> {
        let _guard = self.writes.lock().await;
        if !access.terminal {
            let Reply::Sessions(sessions) = self.db.call(Call::Sessions).await? else {
                anyhow::bail!("could not inspect project terminals")
            };
            ensure!(
                !sessions
                    .iter()
                    .filter(|session| session.project.as_deref() == Some(project.as_str()))
                    .any(|session| self.terminals.has_open(&session.id)),
                "close project terminals before disabling terminal access"
            );
        }
        self.db
            .call(Call::SetProjectAccess { project, access })
            .await
    }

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
                        git_updates: p.git,
                        git_write: p.git_write,
                        worktrees: p.worktrees_dir.is_some(),
                        worktree_sessions: p.worktrees_dir.is_some(),
                        terminal: p.shell.is_some(),
                        terminal_snapshots: p.shell.is_some(),
                    },
                )
            })
            .collect()
    }
    pub fn new(db: Store, mut policies: BTreeMap<String, Access>) -> Result<Self> {
        for (agent, access) in &mut policies {
            ensure!(!db.agent_roots(agent).is_empty(), "unknown workspace agent");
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
                    access.git_write && dir.is_absolute() && dir.is_dir(),
                    "worktrees_dir must be an existing absolute directory outside the repository"
                );
                let dir = dir.canonicalize()?;
                ensure!(
                    !db.agent_roots(agent)
                        .iter()
                        .any(|root| dir.starts_with(root)),
                    "worktrees_dir must be outside every workspace for {agent}"
                );
                access.worktrees_dir = Some(dir);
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
            terminals: Default::default(),
            writes: Default::default(),
        })
    }

    fn worktrees_dir(&self, agent: &str) -> Result<PathBuf> {
        self.policies
            .get(agent)
            .and_then(|policy| policy.worktrees_dir.clone())
            .context("worktree sessions disabled for this agent")
    }

    pub fn validate_project_registration(&self, root: &Path, agents: &[String]) -> Result<()> {
        ensure!(
            root.is_absolute() && root.is_dir(),
            "invalid project directory"
        );
        let root = root.canonicalize()?;
        for agent in agents {
            if let Some(worktrees) = self
                .policies
                .get(agent)
                .and_then(|policy| policy.worktrees_dir.as_ref())
            {
                ensure!(
                    !worktrees.starts_with(&root),
                    "project directory cannot contain the configured worktree directory"
                );
            }
        }
        Ok(())
    }

    async fn worktree_options(
        &self,
        agent: &str,
        project: Option<&str>,
    ) -> Result<Vec<(WorktreeOption, Checkout)>> {
        let root = self.db.workspace_root_for(agent, project)?;
        worktrees::options(root, self.worktrees_dir(agent)?).await
    }

    pub async fn workspace_root(&self, session: &Session) -> Result<PathBuf> {
        let root = self.db.workspace_root(session)?;
        if session.worktree.is_none() {
            return Ok(root);
        }
        let checkout = self
            .db
            .checkout(session.id.clone())
            .await?
            .context("missing session worktree")?;
        let base = self.worktrees_dir(&session.agent)?;
        tokio::task::spawn_blocking(move || worktrees::validate(checkout, &base, &root)).await?
    }

    pub async fn session_call(&self, call: Call) -> Result<Reply> {
        match &call {
            Call::WorktreeOptions { agent, project } => {
                let items = self.worktree_options(agent, project.as_deref()).await?;
                return Ok(Reply::WorktreeOptions {
                    agent: agent.clone(),
                    project: project.clone(),
                    items: items.into_iter().map(|(option, _)| option).collect(),
                });
            }
            Call::CreateInWorktree { .. }
            | Call::Fork { .. }
            | Call::Branch { .. }
            | Call::Restore { .. }
            | Call::Archive { .. } => (),
            _ => anyhow::bail!("invalid workspace session operation"),
        }
        // Serialize changes to checkout usage with approved removal and PTY opening.
        let _guard = self.writes.lock().await;
        let id = match &call {
            Call::CreateInWorktree {
                title,
                agent,
                project,
                worktree,
            } => {
                ensure!(worktree.len() == 64, "invalid worktree selection");
                let (_, checkout) = self
                    .worktree_options(agent, project.as_deref())
                    .await?
                    .into_iter()
                    .find(|(option, _)| &option.id == worktree)
                    .context("worktree selection expired")?;
                return self
                    .db
                    .create_in_worktree(title.clone(), agent.clone(), project.clone(), checkout)
                    .await;
            }
            Call::Fork { session, .. }
            | Call::Branch { session, .. }
            | Call::Restore { session }
            | Call::Archive { session, .. } => session,
            _ => anyhow::bail!("invalid workspace session operation"),
        };
        let mut state = self.db.session_for_workspace_change(id.clone()).await?;
        if state.worktree.is_some() {
            if matches!(call, Call::Archive { archived: true, .. }) {
                ensure!(
                    !self.terminals.has_open(id),
                    "close the session terminals before archiving"
                );
            } else {
                if let Call::Branch { agent, .. } = &call {
                    state.agent.clone_from(agent);
                }
                self.workspace_root(&state).await?;
            }
        }
        self.db.call(call).await
    }

    pub async fn call(&self, session: String, action: Action) -> Result<Reply> {
        self.call_with_project_access(session, action, None).await
    }

    pub async fn call_project(
        &self,
        session: String,
        action: Action,
        access: Option<aster_protocol::ProjectAccess>,
        managed_shell: Option<PathBuf>,
    ) -> Result<Reply> {
        self.call_with_project_access(session, action, Some((access, managed_shell)))
            .await
    }

    async fn call_with_project_access(
        &self,
        session: String,
        action: Action,
        project_access: Option<(Option<aster_protocol::ProjectAccess>, Option<PathBuf>)>,
    ) -> Result<Reply> {
        let _guard = if matches!(action, Action::OpenTerminal { .. }) {
            Some(self.writes.lock().await)
        } else {
            None
        };
        let workspace = self.db.workspace(session.clone()).await?;
        let base = self.policies.get(&workspace.agent);
        let managed_project = project_access.is_some();
        let managed_access = project_access.as_ref().and_then(|(access, _)| *access);
        ensure!(
            !managed_project || !matches!(action, Action::Worktrees),
            "worktrees are not managed by project access"
        );
        let managed_policy;
        let policy = if let Some((access, managed_shell)) = project_access {
            ensure!(
                workspace.project.is_some(),
                "managed access requires a registered project"
            );
            let mut policy = base.cloned().unwrap_or_default();
            if let Some(access) = access {
                policy.read_files = access.read_files;
                policy.write_files = access.write_files;
                policy.git = access.git_read;
                policy.git_write = access.git_write;
                policy.shell = if access.terminal {
                    policy.shell.or(managed_shell)
                } else {
                    None
                };
            }
            managed_policy = policy;
            &managed_policy
        } else {
            base.context("workspace access disabled")?
        };
        match action {
            Action::Read { .. }
            | Action::List { .. }
            | Action::Find { .. }
            | Action::Download { .. } => {
                ensure!(policy.read_files, "files disabled");
                let root = self.workspace_root(&workspace).await?;
                tokio::task::spawn_blocking(move || files::read(root, action)).await?
            }
            Action::Write { .. }
            | Action::CreateFile { .. }
            | Action::RemoveFile { .. }
            | Action::Upload { .. } => {
                ensure!(policy.write_files, "file writes disabled");
                let root = self.workspace_root(&workspace).await?;
                let write =
                    tokio::task::spawn_blocking(move || files::prepare(root, action)).await??;
                let (root, path, before, after) = write.snapshot();
                let execution = self.clone();
                let recorded_session = session.clone();
                let project = managed_project.then(|| workspace.project.clone()).flatten();
                let base_write = base.is_some_and(|policy| policy.write_files);
                self.request(session, "file_write", write.details.clone(), async move {
                    if let Some(project) = project {
                        let current = execution.db.project_access_override(project).await?;
                        ensure!(
                            current.map_or(base_write, |access| access.write_files),
                            "project file writes disabled"
                        );
                    }
                    execution.workspace_root(&workspace).await?;
                    tokio::task::spawn_blocking(move || files::commit(write)).await??;
                    execution
                        .db
                        .record_file_change(recorded_session, None, root, path, before, after)
                        .await?;
                    Ok(())
                })
                .await
            }
            Action::RestoreFileChange { change, direction } => {
                self.restore_file_change(
                    workspace,
                    change,
                    direction,
                    managed_access,
                    managed_project,
                )
                .await
            }
            Action::GitWrite { change } => {
                ensure!(policy.git_write, "Git writes disabled");
                let root = self.workspace_root(&workspace).await?;
                let removal = git::removal_path(&change, policy.worktrees_dir.as_deref())?;
                let edit = git::prepare(root, change, policy.worktrees_dir.clone()).await?;
                let execution = self.clone();
                let project = managed_project.then(|| workspace.project.clone()).flatten();
                let base_write = base.is_some_and(|policy| policy.git_write);
                self.request(session, "git", edit.details.clone(), async move {
                    if let Some(project) = project {
                        let current = execution.db.project_access_override(project).await?;
                        ensure!(
                            current.map_or(base_write, |access| access.git_write),
                            "project Git writes disabled"
                        );
                    }
                    execution.workspace_root(&workspace).await?;
                    if let Some(path) = removal {
                        ensure!(
                            !execution.db.active_checkout(path).await?,
                            "worktree is used by an active session"
                        );
                    }
                    git::apply(edit).await
                })
                .await
            }
            Action::GitLog
            | Action::GitHistoryPage { .. }
            | Action::GitCommitDetail { .. }
            | Action::GitCommitFileDiff { .. }
            | Action::GitStatus
            | Action::GitDiff { .. }
            | Action::GitBranches
            | Action::ObserveGit { .. }
            | Action::Worktrees => {
                ensure!(policy.git, "Git disabled");
                let root = self.workspace_root(&workspace).await?;
                git::read(root, action).await
            }
            _ => {
                let Some(shell) = &policy.shell else {
                    anyhow::bail!("terminal disabled")
                };
                let root = if matches!(action, Action::OpenTerminal { .. }) {
                    Some(self.workspace_root(&workspace).await?)
                } else {
                    None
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
        session: String,
        paths: Vec<(String, bool)>,
    ) -> Result<PatchReview> {
        let workspace = self.db.workspace(session).await?;
        ensure!(
            self.policies
                .get(&workspace.agent)
                .is_some_and(|p| p.agent_patches && p.write_files),
            "agent patches disabled"
        );
        let root = self.workspace_root(&workspace).await?;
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
        let workspace = self.db.workspace(session.clone()).await?;
        let policy = self
            .policies
            .get(&workspace.agent)
            .context("workspace access disabled")?;
        ensure!(policy.write_files, "file writes disabled");
        let root = self.workspace_root(&workspace).await?;
        let write = tokio::task::spawn_blocking(move || files::prepare_agent(root, path, content))
            .await??;
        let (root, path, before, after) = write.snapshot();
        let recorded_session = session.clone();
        let recorded_task = task.clone();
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
        let mut result = async {
            self.workspace_root(&workspace).await?;
            tokio::task::spawn_blocking(move || files::commit(write)).await?
        }
        .await;
        if result.is_ok()
            && let Err(error) = self
                .db
                .record_file_change(
                    recorded_session,
                    Some(recorded_task),
                    root,
                    path,
                    before,
                    after,
                )
                .await
        {
            result = Err(error);
        }
        let error = result.as_ref().err().map(ToString::to_string);
        self.db.finish_approval(approval.id, error).await?;
        result
    }

    async fn restore_file_change(
        &self,
        workspace: aster_protocol::Session,
        id: String,
        direction: aster_protocol::FileChangeDirection,
        managed_access: Option<aster_protocol::ProjectAccess>,
        managed_project: bool,
    ) -> Result<Reply> {
        use aster_protocol::FileChangeDirection as Direction;
        let policy = self
            .policies
            .get(&workspace.agent)
            .context("workspace access disabled")?;
        ensure!(
            managed_access.map_or(policy.write_files, |access| access.write_files),
            "file writes disabled"
        );
        let change = self.db.file_change(id).await?;
        ensure!(
            change.session == workspace.id,
            "file change belongs to another session"
        );
        let root = self.workspace_root(&workspace).await?;
        ensure!(
            root.to_string_lossy() == change.root,
            "file change workspace no longer matches"
        );
        let (expected, target) = match direction {
            Direction::Undo => (1, 0),
            Direction::Redo => (0, 1),
        };
        ensure!(
            change.side == expected,
            "file change is already on the requested side"
        );
        let (current, desired) = if target == 0 {
            (change.after.clone(), change.before.clone())
        } else {
            (change.before.clone(), change.after.clone())
        };
        let write = tokio::task::spawn_blocking({
            let root = root.clone();
            let path = change.path.clone();
            move || files::prepare_restore(root, path, current, desired, direction)
        })
        .await??;
        let execution = self.clone();
        let session = workspace.id.clone();
        let request_session = session.clone();
        let project = managed_project.then(|| workspace.project.clone()).flatten();
        let base_write = policy.write_files;
        self.request(
            request_session,
            "file_restore",
            write.details.clone(),
            async move {
                if let Some(project) = project {
                    let current = execution.db.project_access_override(project).await?;
                    ensure!(
                        current.map_or(base_write, |access| access.write_files),
                        "project file writes disabled"
                    );
                }
                execution.workspace_root(&workspace).await?;
                tokio::task::spawn_blocking(move || files::commit(write)).await??;
                execution
                    .db
                    .set_file_change_side(change.id, session, expected, target)
                    .await
            },
        )
        .await
    }
}
