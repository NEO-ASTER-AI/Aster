//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;
mod turn;
mod worktrees;

pub use files::PatchReview;

use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Reply, Session, WorkspaceAction as Action, WorktreeOption};
use aster_storage::{Checkout, Store};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt};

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub read_files: bool,
    pub write_files: bool,
    pub agent_commands: bool,
    pub agent_patches: bool,
    pub git: bool,
    pub git_write: bool,
    pub terminal: bool,
    pub worktrees: bool,
}

impl Permissions {
    pub fn exceeds(&self, previous: &Self) -> bool {
        (self.read_files && !previous.read_files)
            || (self.write_files && !previous.write_files)
            || (self.agent_commands && !previous.agent_commands)
            || (self.agent_patches && !previous.agent_patches)
            || (self.git && !previous.git)
            || (self.git_write && !previous.git_write)
            || (self.terminal && !previous.terminal)
            || (self.worktrees && !previous.worktrees)
    }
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

    fn permissions(policy: &Access) -> Permissions {
        Permissions {
            read_files: policy.read_files,
            write_files: policy.write_files,
            agent_commands: policy.agent_commands,
            agent_patches: policy.agent_patches,
            git: policy.git,
            git_write: policy.git_write,
            terminal: policy.shell.is_some(),
            worktrees: policy.worktrees_dir.is_some(),
        }
    }

    /// Base permissions for one configured agent without project overrides.
    /// A missing policy grants nothing, matching file_access/allows_agent_commands.
    pub fn agent_permissions(&self, agent: &str) -> Permissions {
        self.policies
            .get(agent)
            .map(Self::permissions)
            .unwrap_or_default()
    }

    fn effective_policy(
        &self,
        agent: &str,
        project_access: Option<(Option<aster_protocol::ProjectAccess>, Option<PathBuf>)>,
    ) -> Result<Access> {
        let mut policy = if project_access.is_some() {
            self.policies.get(agent).cloned().unwrap_or_default()
        } else {
            self.policies
                .get(agent)
                .context("workspace access disabled")?
                .clone()
        };
        if let Some((Some(access), managed_shell)) = project_access {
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
        Ok(policy)
    }

    pub fn effective_permissions(
        &self,
        agent: &str,
        project_access: Option<(Option<aster_protocol::ProjectAccess>, Option<PathBuf>)>,
    ) -> Result<Permissions> {
        let policy = self.effective_policy(agent, project_access)?;
        Ok(Self::permissions(&policy))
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

    /// Serialize project mutations with terminal opening and approved
    /// worktree/file writes, then revalidate the stored registration in Store.
    pub async fn update_project(
        &self,
        id: String,
        title: String,
        root: PathBuf,
        expected_root: String,
    ) -> Result<(aster_protocol::Project, aster_protocol::ProjectLocation)> {
        let _guard = self.writes.lock().await;
        let project = self
            .db
            .projects()
            .into_iter()
            .find(|project| project.id == id)
            .context("project is unavailable")?;
        self.validate_project_registration(&root, &project.agents)?;
        for session in self.db.project_session_ids(id.clone()).await? {
            ensure!(
                !self.terminals.has_open(&session),
                "close project terminals before changing its directory"
            );
        }
        self.db.update_project(id, title, root, expected_root).await
    }

    pub async fn remove_project(&self, id: String, expected_root: String) -> Result<()> {
        let _guard = self.writes.lock().await;
        for session in self.db.project_session_ids(id.clone()).await? {
            ensure!(
                !self.terminals.has_open(&session),
                "close project terminals before removing it"
            );
        }
        self.db.remove_project(id, expected_root).await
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
            | Call::ForkAt { .. }
            | Call::Fork { .. }
            | Call::Branch { .. }
            | Call::Restore { .. }
            | Call::Archive { .. }
            | Call::SetSideAgent { .. } => (),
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
            Call::ForkAt { session, .. }
            | Call::Fork { session, .. }
            | Call::Branch { session, .. }
            | Call::Restore { session }
            | Call::Archive { session, .. }
            | Call::SetSideAgent { session, .. } => session,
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
                if let Call::Branch { agent, .. } | Call::SetSideAgent { agent, .. } = &call {
                    state.agent.clone_from(agent);
                }
                self.workspace_root(&state).await?;
            }
        }
        self.db.call(call).await
    }

    pub async fn side_agent_call(
        &self,
        call: Call,
        managed_project_access: bool,
        managed_shell: Option<PathBuf>,
    ) -> Result<Reply> {
        let Call::SetSideAgent { session, agent, .. } = &call else {
            anyhow::bail!("invalid side agent operation");
        };
        // Share the workspace write lock with project ACL and checkout changes
        // so the policy snapshot and update are one serialized decision.
        let _guard = self.writes.lock().await;
        let workspace = self.db.workspace(session.clone()).await?;
        if agent == &workspace.agent {
            return self.db.call(call).await;
        }
        let project_access = if managed_project_access && workspace.project.is_some() {
            let access = self
                .db
                .project_access_override(workspace.project.clone().unwrap())
                .await?;
            Some((access, managed_shell))
        } else {
            None
        };
        let previous = self.effective_permissions(&workspace.agent, project_access.clone())?;
        let next = self.effective_permissions(agent, project_access)?;
        ensure!(
            !next.exceeds(&previous),
            "switching agents would expand effective permissions"
        );
        ensure!(
            !self.terminals.has_open(session),
            "close side chat terminals before switching agents"
        );
        let state = self
            .db
            .session_for_workspace_change(session.clone())
            .await?;
        let previous_root = self.workspace_root(&state).await?;
        let project = state.project.clone();
        let worktree = state.worktree.is_some();
        let mut candidate = state;
        candidate.agent.clone_from(agent);
        let next_root = self.workspace_root(&candidate).await?;
        if project.is_none() && !worktree {
            ensure!(
                previous_root == next_root,
                "switching agents would change the session working directory"
            );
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
        let _guard = if matches!(
            action,
            Action::OpenTerminal { .. }
                | Action::RestoreTurnFiles { .. }
                | Action::PreviewTurnFiles { .. }
        ) {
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
        let policy = if project_access.is_some() {
            ensure!(
                workspace.project.is_some(),
                "managed access requires a registered project"
            );
            self.effective_policy(&workspace.agent, project_access)?
        } else {
            base.context("workspace access disabled")?.clone()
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
                self.request(
                    session,
                    "file_write",
                    write.details.clone(),
                    move |_| async move {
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
                    },
                )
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
            Action::PreviewTurnFiles { task, direction } => {
                self.turn_files(workspace, task, direction, managed_project, None)
                    .await
            }
            Action::RestoreTurnFiles {
                task,
                direction,
                fingerprint,
            } => {
                self.turn_files(
                    workspace,
                    task,
                    direction,
                    managed_project,
                    Some(fingerprint),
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
                self.request(session, "git", edit.details.clone(), move |_| async move {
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

    async fn request<F: Future<Output = Result<()>> + Send>(
        &self,
        session: String,
        kind: &'static str,
        details: String,
        operation: impl FnOnce(String) -> F + Send + 'static,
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
                    let error = operation(id.clone()).await.err().map(|e| e.to_string());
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

    /// Run one non-interactive shell command for an agent gateway approval.
    /// The caller owns the approval lifecycle; this method enforces the
    /// effective access policy, workspace root, env hygiene, bounded output and
    /// process-group timeout.
    pub async fn agent_command(
        &self,
        session: String,
        command: String,
        timeout_secs: u64,
        project_access: Option<(Option<aster_protocol::ProjectAccess>, Option<PathBuf>)>,
    ) -> Result<CommandOutput> {
        ensure!(
            !command.trim().is_empty() && command.len() <= 65536 && !command.contains('\0'),
            "invalid command"
        );
        ensure!((1..=300).contains(&timeout_secs), "invalid timeout");
        let workspace = self.db.workspace(session).await?;
        let policy = self.effective_policy(&workspace.agent, project_access)?;
        ensure!(policy.agent_commands, "agent commands disabled");
        let shell = policy.shell.clone().context("terminal disabled")?;
        let root = self.workspace_root(&workspace).await?;
        let mut builder = tokio::process::Command::new(&shell);
        #[cfg(windows)]
        builder.arg("/C");
        #[cfg(not(windows))]
        builder.arg("-c");
        builder
            .arg(&command)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_remove("ASTER_TOKEN")
            .env_remove("ASTER_RELAY_TOKEN")
            .env_remove("ASTER_AGENT_MCP_URL")
            .env_remove("ASTER_AGENT_MCP_TOKEN");
        #[cfg(unix)]
        builder.process_group(0);
        let mut child = builder.spawn().context("could not start command")?;
        let mut stdout = child.stdout.take().context("command stdout unavailable")?;
        let mut stderr = child.stderr.take().context("command stderr unavailable")?;
        let out_task =
            tokio::spawn(async move { read_capped(&mut stdout, COMMAND_READ_CAP).await });
        let err_task =
            tokio::spawn(async move { read_capped(&mut stderr, COMMAND_READ_CAP).await });
        let waited = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
        let (status, timed_out) = match waited {
            Ok(result) => (Some(result?), false),
            Err(_) => {
                if let Some(pid) = child.id() {
                    #[cfg(unix)]
                    unsafe {
                        libc::killpg(pid as i32, libc::SIGKILL);
                    }
                    #[cfg(not(unix))]
                    let _ = pid;
                }
                let _ = child.start_kill();
                let status = child.wait().await.ok();
                (status, true)
            }
        };
        let (stdout, out_truncated) = tokio::time::timeout(Duration::from_secs(2), out_task)
            .await
            .ok()
            .and_then(|result| result.ok())
            .unwrap_or_default();
        let (stderr, err_truncated) = tokio::time::timeout(Duration::from_secs(2), err_task)
            .await
            .ok()
            .and_then(|result| result.ok())
            .unwrap_or_default();
        Ok(CommandOutput {
            exit_code: status.and_then(|status| status.code()),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            truncated: out_truncated || err_truncated,
            timed_out,
        })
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
            move |_| async move {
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
}

const COMMAND_READ_CAP: usize = 1024 * 1024;

async fn read_capped(stream: &mut (impl AsyncRead + Unpin), cap: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                if bytes.len() + read > cap {
                    let room = cap.saturating_sub(bytes.len());
                    bytes.extend_from_slice(&chunk[..room]);
                    truncated = true;
                    break;
                }
                bytes.extend_from_slice(&chunk[..read]);
            }
            Err(_) => break,
        }
    }
    (bytes, truncated)
}

#[cfg(test)]
mod side_agent_tests {
    use super::*;
    use aster_protocol::{BranchKind, ProjectAccess, Reply};
    use std::collections::BTreeMap;

    fn access() -> Access {
        Access::default()
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "aster-exec-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn shell_path() -> PathBuf {
        PathBuf::from("/bin/sh")
    }

    fn call(session: &str, agent: &str) -> Call {
        Call::SetSideAgent {
            session: session.into(),
            agent: agent.into(),
            expected_agent: "old".into(),
        }
    }

    async fn setup(old: Access, new: Access) -> (TempDir, Store, Execution, String, String) {
        let dir = TempDir::new();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        let db = Store::open(&dir.path().join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([
                    ("old".to_owned(), root.clone()),
                    ("new".to_owned(), root.clone()),
                ]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        let Reply::Session(main) = db
            .call(Call::Create {
                title: "main".into(),
                agent: "old".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let Reply::Session(side) = db
            .call(Call::Branch {
                session: main.id.clone(),
                agent: "old".into(),
                title: "side".into(),
                kind: BranchKind::Side,
                prompt: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let execution = Execution::new(
            db.clone(),
            BTreeMap::from([("old".to_owned(), old), ("new".to_owned(), new)]),
        )
        .unwrap();
        (dir, db, execution, main.id, side.id)
    }

    #[tokio::test]
    async fn side_agent_switch_rejects_every_effective_permission_expansion() {
        let shell = std::env::current_exe().unwrap();
        let cases = [
            (
                Access {
                    read_files: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    write_files: true,
                    ..access()
                },
            ),
            (
                Access {
                    read_files: true,
                    git: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    git: true,
                    git_write: true,
                    ..access()
                },
            ),
            (
                Access {
                    read_files: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    git: true,
                    ..access()
                },
            ),
            (
                Access {
                    read_files: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    shell: Some(shell.clone()),
                    ..access()
                },
            ),
            (
                Access {
                    read_files: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    agent_commands: true,
                    ..access()
                },
            ),
            (
                Access {
                    read_files: true,
                    write_files: true,
                    ..access()
                },
                Access {
                    read_files: true,
                    write_files: true,
                    agent_patches: true,
                    ..access()
                },
            ),
        ];
        for (old, new) in cases {
            let (_dir, _db, execution, _main, side) = setup(old, new).await;
            assert!(
                execution
                    .side_agent_call(call(&side, "new"), false, None)
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn side_agent_switch_allows_narrowing_and_project_override_equivalence() {
        let shell = std::env::current_exe().unwrap();
        let (_dir, _db, execution, _main, side) = setup(
            Access {
                read_files: true,
                write_files: true,
                git: true,
                ..access()
            },
            Access {
                read_files: true,
                ..access()
            },
        )
        .await;
        assert!(
            execution
                .side_agent_call(call(&side, "new"), false, None)
                .await
                .is_ok()
        );

        // Explicit project access is authoritative for files/Git/terminal, while
        // agent_commands/agent_patches remain base capabilities.
        let dir = TempDir::new();
        let root = dir.path().join("root");
        let project = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&project).unwrap();
        let db = Store::open(&dir.path().join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([
                    ("old".to_owned(), root.clone()),
                    ("new".to_owned(), root.clone()),
                ]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        db.register_project(
            "north".into(),
            "North".into(),
            project,
            vec!["old".into(), "new".into()],
        )
        .await
        .unwrap();
        let Reply::Session(main) = db
            .call(Call::Create {
                title: "main".into(),
                agent: "old".into(),
                project: Some("north".into()),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let Reply::Session(side) = db
            .call(Call::Branch {
                session: main.id.clone(),
                agent: "old".into(),
                title: "side".into(),
                kind: BranchKind::Side,
                prompt: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        db.call(Call::SetProjectAccess {
            project: "north".into(),
            access: ProjectAccess {
                read_files: true,
                write_files: true,
                ..ProjectAccess::default()
            },
        })
        .await
        .unwrap();
        let execution = Execution::new(
            db.clone(),
            BTreeMap::from([
                (
                    "old".to_owned(),
                    Access {
                        read_files: true,
                        write_files: true,
                        git: true,
                        shell: Some(shell.clone()),
                        agent_commands: true,
                        ..access()
                    },
                ),
                (
                    "new".to_owned(),
                    Access {
                        read_files: true,
                        agent_commands: true,
                        ..access()
                    },
                ),
            ]),
        )
        .unwrap();
        // Base policies differ, but the explicit project override leaves the
        // same effective read/write/git/terminal and base command permissions.
        assert!(
            execution
                .side_agent_call(call(&side.id, "new"), true, None)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn side_agent_switch_rejects_default_cwd_change_and_missing_base_with_override() {
        let dir = TempDir::new();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let db = Store::open(&dir.path().join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([
                    ("old".to_owned(), first.clone()),
                    ("new".to_owned(), second.clone()),
                ]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        let Reply::Session(main) = db
            .call(Call::Create {
                title: "main".into(),
                agent: "old".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let Reply::Session(side) = db
            .call(Call::Branch {
                session: main.id.clone(),
                agent: "old".into(),
                title: "side".into(),
                kind: BranchKind::Side,
                prompt: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let execution = Execution::new(
            db.clone(),
            BTreeMap::from([
                (
                    "old".to_owned(),
                    Access {
                        read_files: true,
                        ..access()
                    },
                ),
                (
                    "new".to_owned(),
                    Access {
                        read_files: true,
                        ..access()
                    },
                ),
            ]),
        )
        .unwrap();
        assert!(
            execution
                .side_agent_call(call(&side.id, "new"), false, None)
                .await
                .is_err()
        );

        // Managed explicit project access still works when the base policy is
        // absent, matching call_with_project_access's existing semantics.
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let db2 = Store::open(&dir.path().join("db2"))
            .unwrap()
            .with_projects(
                BTreeMap::from([
                    ("old".to_owned(), first.clone()),
                    ("new".to_owned(), second.clone()),
                ]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        db2.register_project(
            "north".into(),
            "North".into(),
            project,
            vec!["old".into(), "new".into()],
        )
        .await
        .unwrap();
        let Reply::Session(main) = db2
            .call(Call::Create {
                title: "main".into(),
                agent: "old".into(),
                project: Some("north".into()),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let Reply::Session(side) = db2
            .call(Call::Branch {
                session: main.id.clone(),
                agent: "old".into(),
                title: "side".into(),
                kind: BranchKind::Side,
                prompt: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        db2.call(Call::SetProjectAccess {
            project: "north".into(),
            access: ProjectAccess {
                read_files: true,
                ..ProjectAccess::default()
            },
        })
        .await
        .unwrap();
        let execution = Execution::new(
            db2.clone(),
            BTreeMap::from([(
                "old".to_owned(),
                Access {
                    read_files: true,
                    ..access()
                },
            )]),
        )
        .unwrap();
        assert!(
            execution
                .side_agent_call(call(&side.id, "new"), true, None)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn side_agent_switch_rejects_worktree_capability_expansion() {
        let outside = TempDir::new();
        let worktrees = outside.path().join("worktrees");
        std::fs::create_dir(&worktrees).unwrap();
        let (_dir, _db, execution, _main, side) = setup(
            Access {
                read_files: true,
                git: true,
                git_write: true,
                ..access()
            },
            Access {
                read_files: true,
                git: true,
                git_write: true,
                worktrees_dir: Some(worktrees),
                ..access()
            },
        )
        .await;
        assert!(
            execution
                .side_agent_call(call(&side, "new"), false, None)
                .await
                .is_err(),
            "false->true worktrees capability must be rejected by exceeds.worktrees"
        );
    }

    // Real PTY coverage runs on Unix. On Windows the in-process portable-pty
    // open/close path is unavailable in this test environment, so the Windows
    // test run does not cover this open-terminal switch guard branch.
    #[cfg(unix)]
    #[tokio::test]
    async fn side_agent_switch_rejects_open_terminal_and_allows_after_close() {
        let shell = shell_path();
        let (_dir, db, execution, _main, side) = setup(
            Access {
                read_files: true,
                shell: Some(shell.clone()),
                ..access()
            },
            Access {
                read_files: true,
                shell: Some(shell),
                ..access()
            },
        )
        .await;
        let Reply::Terminal(terminal) = execution
            .call(side.clone(), Action::OpenTerminal { rows: 24, cols: 80 })
            .await
            .unwrap()
        else {
            panic!("expected terminal id")
        };
        let Reply::Session(unchanged) = execution
            .side_agent_call(call(&side, "old"), false, None)
            .await
            .expect("same agent must remain idempotent even with an open terminal")
        else {
            panic!()
        };
        assert_eq!(unchanged.agent, "old");
        assert!(
            execution
                .side_agent_call(call(&side, "new"), false, None)
                .await
                .is_err(),
            "open side chat terminal must block switching"
        );
        assert_eq!(db.workspace(side.clone()).await.unwrap().agent, "old");
        execution
            .call(side.clone(), Action::CloseTerminal { id: terminal })
            .await
            .unwrap();
        let mut closed = false;
        for _ in 0..150 {
            if matches!(
                execution.call(side.clone(), Action::Terminals).await,
                Ok(Reply::Terminals(items)) if items.is_empty()
            ) {
                closed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(closed, "terminal did not close");
        let Reply::Session(switched) = execution
            .side_agent_call(call(&side, "new"), false, None)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(switched.agent, "new");
    }
}
