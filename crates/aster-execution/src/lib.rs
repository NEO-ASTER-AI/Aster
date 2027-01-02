//! Server-owned filesystem, Git and terminal execution.
mod files;
mod git;
mod terminal;
mod turn;
mod worktrees;

pub use files::PatchReview;

use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Call, Reply, Session, WorkspaceAction as Action, WorktreeOption};
use aster_storage::{Checkout, GitCheckout, Store};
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
    dev_settings: std::sync::Arc<std::sync::RwLock<aster_protocol::DevToolsSettings>>,
    terminals: terminal::Terminals,
    writes: std::sync::Arc<tokio::sync::Mutex<()>>,
    scratch_root: Option<PathBuf>,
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
        let terminal_allowed = project_access
            .as_ref()
            .and_then(|(access, _)| *access)
            .is_none_or(|access| access.terminal);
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
        if terminal_allowed && let Some(shell) = self.dev_settings().shell_path {
            policy.shell = Some(PathBuf::from(shell));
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
            dev_settings: Default::default(),
            terminals: Default::default(),
            writes: Default::default(),
            scratch_root: None,
        })
    }

    pub fn with_scratch_root(mut self, dir: PathBuf) -> Self {
        self.scratch_root = Some(dir);
        self
    }

    pub fn has_agent_policy(&self, agent: &str) -> bool {
        self.policies.contains_key(agent)
    }

    /// Working directory for a session without project/worktree overrides.
    /// Like Kettu's no-project scratch folders, brand-new sessions get their
    /// own `scratch-*` subfolder; sessions that already ran in their default
    /// root keep that root so existing native session bindings stay valid.
    pub async fn session_cwd(&self, session: &Session, current_task: &str) -> Result<PathBuf> {
        if session.project.is_some() || session.worktree.is_some() {
            return self.workspace_root(session).await;
        }
        if let Some(bot_root) = self
            .db
            .bot_workspace_for_session(session.id.clone())
            .await?
        {
            return Ok(bot_root);
        }
        let default_root = self.db.workspace_root(session)?;
        let Some(base) = &self.scratch_root else {
            return Ok(default_root);
        };
        let short: String = session
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(12)
            .collect();
        if short.is_empty() {
            return Ok(default_root);
        }
        let dir = base.join(format!("scratch-{short}"));
        if dir.is_dir() {
            return Ok(dir);
        }
        if let Reply::History(items) = self
            .db
            .call(Call::History {
                session: session.id.clone(),
            })
            .await?
            && items.iter().any(|task| task.id != current_task)
        {
            return Ok(default_root);
        }
        tokio::fs::create_dir_all(&dir).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).await?;
        }
        Ok(dir)
    }

    pub fn dev_settings(&self) -> aster_protocol::DevToolsSettings {
        self.dev_settings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set_dev_settings(&self, settings: aster_protocol::DevToolsSettings) {
        *self
            .dev_settings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = settings;
    }

    /// Base directory holding new worktrees for one workspace root.
    /// Resolution order: explicit settings `worktree_root`, static `access.worktrees_dir`,
    /// then a sibling `<project>-worktrees` directory next to the project.
    fn resolve_worktree_base(&self, agent: &str, root: &Path, create: bool) -> Result<PathBuf> {
        let root = root
            .canonicalize()
            .context("workspace root is unavailable")?;
        let configured = self
            .dev_settings()
            .worktree_root
            .map(PathBuf::from)
            .or_else(|| {
                self.policies
                    .get(agent)
                    .and_then(|policy| policy.worktrees_dir.clone())
            });
        let candidate = match configured {
            Some(dir) => {
                ensure!(dir.is_absolute(), "worktree directory must be absolute");
                if dir.is_dir() {
                    dir.canonicalize()?
                } else {
                    let parent = dir
                        .parent()
                        .context("worktree directory has no parent")?
                        .canonicalize()?;
                    let name = dir
                        .file_name()
                        .context("worktree directory has no file name")?;
                    parent.join(name)
                }
            }
            None => {
                let parent = root.parent().context("workspace root has no parent")?;
                let name = root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("workspace directory name must be UTF-8")?;
                parent.join(format!("{name}-worktrees"))
            }
        };
        ensure!(
            candidate.is_absolute() && candidate != root && !candidate.starts_with(&root),
            "worktree directory must be outside the repository"
        );
        if create {
            std::fs::create_dir_all(&candidate)?;
            ensure!(candidate.is_dir(), "worktree directory is unavailable");
        }
        Ok(candidate)
    }

    pub async fn project_worktree_eligible(&self, agent: &str, project: &str) -> bool {
        let Ok(root) = self.db.workspace_root_for(agent, Some(project)) else {
            return false;
        };
        git::has_commit(&root).await
    }

    /// Fetch remotes for up to 32 known project roots with a non-interactive Git environment.
    pub async fn background_fetch(&self) -> usize {
        let mut roots: Vec<PathBuf> = self
            .db
            .project_locations()
            .into_values()
            .filter(|location| location.available && !location.root.is_empty())
            .map(|location| PathBuf::from(location.root))
            .collect();
        roots.sort();
        roots.dedup();
        let mut fetched = 0;
        for root in roots.into_iter().take(32) {
            if git::fetch_remotes(&root).await.is_ok() {
                fetched += 1;
            }
        }
        fetched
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
    ) -> Result<Vec<(WorktreeOption, GitCheckout)>> {
        let root = self.db.workspace_root_for(agent, project)?;
        let base = self.resolve_worktree_base(agent, &root, false)?;
        worktrees::options(root, base).await
    }

    pub async fn workspace_root(&self, session: &Session) -> Result<PathBuf> {
        if session.worktree.is_none() {
            if session.project.is_none()
                && let Some(bot_root) = self
                    .db
                    .bot_workspace_for_session(session.id.clone())
                    .await?
            {
                return Ok(bot_root);
            }
            return self.db.workspace_root(session);
        }
        let root = self.db.workspace_root(session)?;
        let checkout = self
            .db
            .checkout(session.id.clone())
            .await?
            .context("missing session worktree")?;
        match checkout {
            Checkout::Isolated { lane } => self.db.workflow_directory(lane).await,
            Checkout::Git(checkout) => {
                let base = self.resolve_worktree_base(&session.agent, &root, false)?;
                tokio::task::spawn_blocking(move || worktrees::validate(checkout, &base, &root))
                    .await?
            }
        }
    }

    async fn create_templated_worktree(
        &self,
        title: String,
        agent: String,
        project: Option<String>,
        feature: &aster_protocol::ProjectFeatureConfig,
    ) -> Result<Reply> {
        let root = self.db.workspace_root_for(&agent, project.as_deref())?;
        let base = self.resolve_worktree_base(&agent, &root, true)?;
        let branches = git::branch_names(&root).await.unwrap_or_default();
        let existing_dirs: std::collections::BTreeSet<String> = std::fs::read_dir(&base)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        let template = feature.worktree.branch_template.clone();
        let mut branch = render_branch_template(&template, &title);
        if branch.is_empty() {
            branch = render_branch_template("aster/{slug}", &title);
        }
        if branch.is_empty() {
            branch = format!("aster/{}", worktree_slug(&title));
        }
        let mut candidate = branch.clone();
        let mut dir_name = worktree_dir_name(&candidate);
        let mut suffix = 1u32;
        while branches.iter().any(|item| item == &candidate)
            || existing_dirs.contains(&dir_name)
            || base.join(&dir_name).exists()
        {
            suffix += 1;
            let suffix_text = format!("-{suffix}");
            let truncated = truncate_branch(&branch, 120usize.saturating_sub(suffix_text.len()));
            candidate = format!("{truncated}{suffix_text}");
            dir_name = worktree_dir_name(&candidate);
        }
        git::add_worktree(&root, &base, &dir_name, &candidate).await?;
        let path = base.join(&dir_name);
        let checkout =
            worktrees::identify_at(&path, &base, &root).context("无法识别新创建的工作树")?;
        self.finish_configured_worktree_session(title, agent, project, feature, checkout, root)
            .await
    }

    async fn finish_configured_worktree_session(
        &self,
        title: String,
        agent: String,
        project: Option<String>,
        feature: &aster_protocol::ProjectFeatureConfig,
        checkout: GitCheckout,
        root: PathBuf,
    ) -> Result<Reply> {
        let worktree_path = checkout.path.clone();
        copy_worktree_files(&root, &worktree_path, &feature.worktree.copy_files)?;
        let init = feature.worktree.init_command.trim().to_owned();
        if !init.is_empty() && feature.worktree.wait_init {
            run_shell_init(&worktree_path, &init).await?;
        }
        let reply = self
            .db
            .create_in_worktree(title, agent, project, Checkout::Git(checkout))
            .await?;
        if !init.is_empty()
            && !feature.worktree.wait_init
            && let Reply::Session(session) = &reply
        {
            spawn_worktree_init(self.db.clone(), session.id.clone(), worktree_path, init);
        }
        Ok(reply)
    }

    /// Create a brand-new branch and worktree for a session from the project template.
    pub async fn create_new_worktree_session(
        &self,
        title: String,
        agent: String,
        project: Option<String>,
    ) -> Result<Reply> {
        let feature = match project.as_deref() {
            Some(id) => self.db.project_feature_config(id.to_owned()).await?.1,
            None => aster_protocol::ProjectFeatureConfig::default(),
        };
        self.create_templated_worktree(title, agent, project, &feature)
            .await
    }

    pub async fn session_call(&self, call: Call) -> Result<Reply> {
        match &call {
            Call::Purge { session } => {
                let _guard = self.writes.lock().await;
                ensure!(
                    !self.terminals.has_open(session),
                    "close the session terminals before permanently deleting it"
                );
                return self.db.call(call).await;
            }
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
                if worktree == "new" {
                    return self
                        .create_new_worktree_session(title.clone(), agent.clone(), project.clone())
                        .await;
                }
                let feature = if let Some(project_id) = project.as_deref() {
                    let (updated, config) = self
                        .db
                        .project_feature_config(project_id.to_owned())
                        .await?;
                    (updated > 0).then_some(config)
                } else {
                    None
                };
                if let Some(feature) = feature {
                    if !feature.worktree.branch_template.trim().is_empty() {
                        return self
                            .create_templated_worktree(
                                title.clone(),
                                agent.clone(),
                                project.clone(),
                                &feature,
                            )
                            .await;
                    }
                    ensure!(worktree.len() == 64, "invalid worktree selection");
                    let (_, checkout) = self
                        .worktree_options(agent, project.as_deref())
                        .await?
                        .into_iter()
                        .find(|(option, _)| &option.id == worktree)
                        .context("worktree selection expired")?;
                    let root = self.db.workspace_root_for(agent, project.as_deref())?;
                    return self
                        .finish_configured_worktree_session(
                            title.clone(),
                            agent.clone(),
                            project.clone(),
                            &feature,
                            checkout,
                            root,
                        )
                        .await;
                }
                ensure!(worktree.len() == 64, "invalid worktree selection");
                let (_, checkout) = self
                    .worktree_options(agent, project.as_deref())
                    .await?
                    .into_iter()
                    .find(|(option, _)| &option.id == worktree)
                    .context("worktree selection expired")?;
                return self
                    .db
                    .create_in_worktree(
                        title.clone(),
                        agent.clone(),
                        project.clone(),
                        Checkout::Git(checkout),
                    )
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

    /// Session-independent workspace tools rooted at a project's directory (or
    /// the agent's default directory). Permissions come from the host policy or
    /// the project's managed access override, never from the caller.
    pub async fn call_project_workspace(
        &self,
        project: Option<String>,
        agent: String,
        action: Action,
        project_access: Option<(Option<aster_protocol::ProjectAccess>, Option<PathBuf>)>,
    ) -> Result<Reply> {
        let root = self.db.workspace_root_for(&agent, project.as_deref())?;
        let policy = self.effective_policy(&agent, project_access)?;
        let _guard = if matches!(
            action,
            Action::Write { .. }
                | Action::CreateFile { .. }
                | Action::RemoveFile { .. }
                | Action::Upload { .. }
                | Action::GitWrite { .. }
                | Action::OpenTerminal { .. }
        ) {
            Some(self.writes.lock().await)
        } else {
            None
        };
        match action {
            action @ (Action::Read { .. }
            | Action::List { .. }
            | Action::Find { .. }
            | Action::Download { .. }) => {
                ensure!(policy.read_files, "files disabled");
                let extra_roots = self.db.project_extra_roots(project.as_deref());
                tokio::task::spawn_blocking(move || files::read(root, extra_roots, action)).await?
            }
            action @ (Action::Write { .. }
            | Action::CreateFile { .. }
            | Action::RemoveFile { .. }
            | Action::Upload { .. }) => {
                ensure!(policy.write_files, "file writes disabled");
                let write =
                    tokio::task::spawn_blocking(move || files::prepare(root, action)).await??;
                tokio::task::spawn_blocking(move || files::commit(write)).await??;
                Ok(Reply::Ok)
            }
            Action::RestoreFileChange { .. }
            | Action::PreviewTurnFiles { .. }
            | Action::RestoreTurnFiles { .. }
            | Action::RestoreTurnWithConversation { .. } => {
                bail!("turn file operations require a session")
            }
            Action::GitWrite { change } => {
                ensure!(policy.git_write, "Git writes disabled");
                let worktrees_dir = self
                    .resolve_worktree_base(&agent, &root, false)
                    .ok()
                    .filter(|dir| dir.is_dir());
                let removal = git::removal_path(&change, worktrees_dir.as_deref())?;
                let edit = git::prepare(root, change, worktrees_dir).await?;
                if let Some(path) = removal {
                    ensure!(
                        !self.db.active_checkout(path).await?,
                        "worktree is used by an active session"
                    );
                }
                git::apply(edit).await?;
                Ok(Reply::Ok)
            }
            action @ (Action::GitLog
            | Action::GitHistoryPage { .. }
            | Action::GitCommitDetail { .. }
            | Action::GitCommitFileDiff { .. }
            | Action::GitStatus
            | Action::GitDiff { .. }
            | Action::GitBranches
            | Action::ObserveGit { .. }
            | Action::Worktrees) => {
                ensure!(policy.git, "Git disabled");
                git::read(root, action).await
            }
            action => {
                let Some(shell) = &policy.shell else {
                    bail!("terminal disabled")
                };
                let owner = format!(
                    "project-workspace:{}:{}",
                    project.as_deref().unwrap_or(""),
                    root.display()
                );
                let term_root = if matches!(action, Action::OpenTerminal { .. }) {
                    Some(root)
                } else {
                    None
                };
                self.terminals
                    .call_project(self.db.clone(), owner, term_root, shell.clone(), action)
                    .await
            }
        }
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
                | Action::RestoreTurnWithConversation { .. }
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
        let mut policy = if project_access.is_some() {
            ensure!(
                workspace.project.is_some(),
                "managed access requires a registered project"
            );
            self.effective_policy(&workspace.agent, project_access)?
        } else {
            base.context("workspace access disabled")?.clone()
        };
        if let Some(shell) = self.dev_settings().shell_path
            && managed_access.is_none_or(|access| access.terminal)
        {
            policy.shell = Some(PathBuf::from(shell));
        }
        match action {
            Action::Read { .. }
            | Action::List { .. }
            | Action::Find { .. }
            | Action::Download { .. } => {
                ensure!(policy.read_files, "files disabled");
                let root = self.workspace_root(&workspace).await?;
                let extra_roots = self.db.project_extra_roots(workspace.project.as_deref());
                tokio::task::spawn_blocking(move || files::read(root, extra_roots, action)).await?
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
                    Some((fingerprint, false)),
                )
                .await
            }
            Action::RestoreTurnWithConversation {
                task,
                direction,
                fingerprint,
            } => {
                self.turn_files(
                    workspace,
                    task,
                    direction,
                    managed_project,
                    Some((fingerprint, true)),
                )
                .await
            }
            Action::GitWrite { change } => {
                ensure!(policy.git_write, "Git writes disabled");
                let root = self.workspace_root(&workspace).await?;
                let worktrees_dir = self
                    .resolve_worktree_base(&workspace.agent, &root, false)
                    .ok()
                    .filter(|dir| dir.is_dir());
                let removal = git::removal_path(&change, worktrees_dir.as_deref())?;
                let edit = git::prepare(root, change, worktrees_dir).await?;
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

fn worktree_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut previous_dash = false;
    for character in title.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            previous_dash = false;
        } else if !previous_dash {
            slug.push('-');
            previous_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "task".into()
    } else {
        slug.to_owned()
    }
}

fn worktree_change_type(title: &str) -> &'static str {
    let lower = title.to_lowercase();
    if lower.contains("fix") || lower.contains("bug") || title.contains("修复") {
        "fix"
    } else {
        "feature"
    }
}

fn worktree_issue(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '#' {
            let start = index + 1;
            let mut end = start;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            if end > start {
                return chars[start..end].iter().collect();
            }
        }
        index += 1;
    }
    let mut start = 0;
    while start < chars.len() {
        if chars[start].is_ascii_digit() {
            let mut end = start;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            return chars[start..end].iter().collect();
        }
        start += 1;
    }
    String::new()
}

fn clean_branch(raw: &str) -> String {
    let mut cleaned = String::new();
    let mut previous_dash = false;
    for character in raw.chars() {
        let normalized =
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | '/') {
                character
            } else {
                '-'
            };
        if normalized == '-' {
            if previous_dash {
                continue;
            }
            previous_dash = true;
        } else {
            previous_dash = false;
        }
        cleaned.push(normalized);
    }
    let mut merged = cleaned;
    while merged.contains("//") {
        merged = merged.replace("//", "/");
    }
    let mut branch = truncate_branch(&merged, 120);
    while branch.starts_with(['/', '-', '.']) || branch.ends_with(['/', '-', '.']) {
        let next = branch
            .trim_start_matches(['/', '-', '.'])
            .trim_end_matches(['/', '-', '.'])
            .to_owned();
        if next == branch {
            break;
        }
        branch = next;
    }
    branch
}

fn truncate_branch(value: &str, limit: usize) -> String {
    let mut branch: String = value.chars().take(limit).collect();
    while branch.len() > 1 && branch.ends_with(['/', '-', '.']) {
        branch.pop();
    }
    branch.trim_start_matches(['/', '.']).to_owned()
}

fn render_branch_template(template: &str, title: &str) -> String {
    let slug = worktree_slug(title);
    let kind = worktree_change_type(title);
    let issue = worktree_issue(title);
    let rendered = template
        .replace("{slug}", &slug)
        .replace("{type}", kind)
        .replace("{issue}", &issue);
    clean_branch(&rendered)
}

fn worktree_dir_name(branch: &str) -> String {
    let mut name: String = branch
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect();
    while name.contains("--") {
        name = name.replace("--", "-");
    }
    let name = name.trim_matches(['-', '.']);
    if name.is_empty() {
        "worktree".into()
    } else {
        name.chars().take(96).collect()
    }
}

fn copy_worktree_files(root: &Path, worktree: &Path, files: &[String]) -> Result<()> {
    let root = root.canonicalize().context("项目主目录不可用")?;
    let worktree = worktree.canonicalize().context("工作树目录不可用")?;
    for raw in files {
        let value = raw.trim();
        if value.is_empty() {
            continue;
        }
        let relative = Path::new(value);
        if relative.is_absolute()
            || relative.components().any(|component| {
                !matches!(
                    component,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            })
        {
            tracing::warn!(path = %value, "skipping invalid worktree copy path");
            continue;
        }
        let source = root.join(relative);
        let metadata = match std::fs::symlink_metadata(&source) {
            Ok(metadata) => metadata,
            Err(error) => {
                tracing::warn!(path = %value, %error, "skipping unreadable worktree copy source");
                continue;
            }
        };
        ensure!(
            !metadata.file_type().is_symlink(),
            "要复制的文件不能是符号链接：{value}"
        );
        if !metadata.is_file() {
            tracing::warn!(path = %value, "skipping non-regular worktree copy source");
            continue;
        }
        let canonical_source = match source.canonicalize() {
            Ok(path) if path.starts_with(&root) => path,
            Ok(_) => anyhow::bail!("要复制的文件逃出了项目主目录：{value}"),
            Err(error) => {
                tracing::warn!(path = %value, %error, "skipping unresolved worktree copy source");
                continue;
            }
        };
        let destination = worktree.join(relative);
        if destination.exists() {
            continue;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
            let canonical_parent = parent.canonicalize()?;
            ensure!(
                canonical_parent.starts_with(&worktree),
                "worktree copy destination escaped the worktree"
            );
        }
        if let Err(error) = std::fs::copy(&canonical_source, &destination) {
            tracing::warn!(path = %value, %error, "could not copy file into worktree");
        }
    }
    Ok(())
}

fn tail_text(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    chars[chars.len().saturating_sub(limit)..].iter().collect()
}

async fn run_shell_init(cwd: &Path, command: &str) -> Result<String> {
    let mut builder = tokio::process::Command::new("/bin/sh");
    builder
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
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
    let mut child = builder.spawn().context("无法启动工作树初始化命令")?;
    let mut stdout = child.stdout.take().context("初始化命令 stdout 不可用")?;
    let mut stderr = child.stderr.take().context("初始化命令 stderr 不可用")?;
    let out_task = tokio::spawn(async move { read_capped(&mut stdout, 64 * 1024).await });
    let err_task = tokio::spawn(async move { read_capped(&mut stderr, 64 * 1024).await });
    let waited = tokio::time::timeout(Duration::from_secs(120), child.wait()).await;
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
    let (stdout, _) = tokio::time::timeout(Duration::from_secs(2), out_task)
        .await
        .ok()
        .and_then(|result| result.ok())
        .unwrap_or_default();
    let (stderr, _) = tokio::time::timeout(Duration::from_secs(2), err_task)
        .await
        .ok()
        .and_then(|result| result.ok())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    let detail = || {
        let mut text = String::new();
        let err = tail_text(stderr.trim(), 1000);
        let out = tail_text(stdout.trim(), 1000);
        if !err.is_empty() {
            text.push('：');
            text.push_str(&err);
        }
        if !out.is_empty() {
            text.push_str(" / ");
            text.push_str(&out);
        }
        text
    };
    if timed_out {
        bail!("工作树初始化命令超时（120 秒）{}", detail());
    }
    let status = status.context("初始化命令没有退出状态")?;
    if !status.success() {
        let code = status
            .code()
            .map_or_else(|| "未知".to_owned(), |code| code.to_string());
        bail!("工作树初始化命令失败（退出码 {code}）{}", detail());
    }
    Ok(tail_text(stdout.trim(), 500))
}

fn spawn_worktree_init(db: Store, session: String, cwd: PathBuf, command: String) {
    tokio::spawn(async move {
        let result = run_shell_init(&cwd, &command).await;
        let text = match result {
            Ok(output) if output.is_empty() => "工作树初始化命令已完成。".to_owned(),
            Ok(output) => format!("工作树初始化命令已完成：{output}"),
            Err(error) => format!("工作树初始化命令失败：{error}"),
        };
        if let Err(error) = db
            .terminal_event(session, "WorktreeInitFinished", text)
            .await
        {
            tracing::warn!(%error, "could not record worktree init result");
        }
    });
}

#[cfg(test)]
mod worktree_template_tests {
    use super::*;

    #[test]
    fn branch_template_substitutes_type_slug_and_issue() {
        assert_eq!(
            render_branch_template("kettu/{type}-{slug}", "Fix checkout #123"),
            "kettu/fix-fix-checkout-123"
        );
        assert_eq!(
            render_branch_template("kettu/{type}/{slug}-{issue}", "Bug 42"),
            "kettu/fix/bug-42-42"
        );
        assert_eq!(
            render_branch_template("team/{type}/{slug}", "Build docs"),
            "team/feature/build-docs"
        );
        assert_eq!(
            render_branch_template("team/{type}/{slug}/{issue}", "修复登录 #45"),
            "team/fix/45/45"
        );
        assert_eq!(
            render_branch_template("bad//{slug}--x", "One   Two"),
            "bad/one-two-x"
        );
        assert_eq!(worktree_slug("***"), "task");
        assert_eq!(worktree_dir_name("kettu/feature-x"), "kettu-feature-x");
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

#[cfg(all(test, unix))]
mod dev_tools_tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("aster-dev-tools-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(root: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    fn init_repo(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "hello").unwrap();
        git(root, &["add", "README.md"]);
        git(
            root,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        );
    }

    async fn store_with_project(tmp: &Path) -> Store {
        Store::open(&tmp.join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([("cli".to_owned(), tmp.join("agent-cwd"))]),
                BTreeMap::new(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn default_workspace_creates_new_worktrees_beside_project_and_in_custom_root() {
        let dir = TempDir::new();
        let project_root = dir.0.join("project");
        init_repo(&project_root);
        std::fs::create_dir_all(dir.0.join("agent-cwd")).unwrap();
        let db = store_with_project(&dir.0).await;
        let project = db
            .register_project(
                "p".into(),
                "Project".into(),
                project_root.clone(),
                vec!["cli".into()],
            )
            .await
            .unwrap();
        let execution = Execution::new(
            db,
            BTreeMap::from([(
                "cli".to_owned(),
                Access {
                    git: true,
                    git_write: true,
                    ..Default::default()
                },
            )]),
        )
        .unwrap();

        assert!(
            execution
                .project_worktree_eligible("cli", &project.id)
                .await
        );
        let Reply::Session(session) = execution
            .create_new_worktree_session("Fix login".into(), "cli".into(), Some(project.id.clone()))
            .await
            .unwrap()
        else {
            panic!("expected worktree session");
        };
        assert!(session.worktree.is_some());
        let root = execution.workspace_root(&session).await.unwrap();
        let expected_base = dir.0.join("project-worktrees").canonicalize().unwrap();
        assert_eq!(root.parent(), Some(expected_base.as_path()));
        assert_ne!(root, project_root.canonicalize().unwrap());

        let custom = dir.0.join("custom-worktrees");
        execution.set_dev_settings(aster_protocol::DevToolsSettings {
            worktree_root: Some(custom.to_string_lossy().into_owned()),
            ..Default::default()
        });
        let Reply::Session(second) = execution
            .create_new_worktree_session("Second".into(), "cli".into(), Some(project.id))
            .await
            .unwrap()
        else {
            panic!("expected worktree session");
        };
        let second_root = execution.workspace_root(&second).await.unwrap();
        let custom_real = custom.canonicalize().unwrap();
        assert_eq!(second_root.parent(), Some(custom_real.as_path()));
    }

    #[tokio::test]
    async fn non_git_workspace_is_not_worktree_eligible() {
        let dir = TempDir::new();
        let plain = dir.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(dir.0.join("agent-cwd")).unwrap();
        let db = store_with_project(&dir.0).await;
        let project = db
            .register_project("plain".into(), "Plain".into(), plain, vec!["cli".into()])
            .await
            .unwrap();
        let execution = Execution::new(db, BTreeMap::new()).unwrap();
        assert!(
            !execution
                .project_worktree_eligible("cli", &project.id)
                .await
        );
    }

    #[tokio::test]
    async fn background_fetch_updates_remote_tracking_refs() {
        let dir = TempDir::new();
        let bare = dir.0.join("remote.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);

        let repo = dir.0.join("repo");
        init_repo(&repo);
        git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&repo, &["push", "-q", "origin", "main"]);

        let other = dir.0.join("other");
        let clone_status = std::process::Command::new("git")
            .args([
                "clone",
                "-q",
                bare.to_str().unwrap(),
                other.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(clone_status.success());
        std::fs::write(other.join("NEW.md"), "second").unwrap();
        git(&other, &["add", "NEW.md"]);
        git(
            &other,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-q",
                "-m",
                "second",
            ],
        );
        git(&other, &["push", "-q", "origin", "main"]);

        std::fs::create_dir_all(dir.0.join("agent-cwd")).unwrap();
        let db = store_with_project(&dir.0).await;
        db.register_project(
            "repo".into(),
            "Repo".into(),
            repo.clone(),
            vec!["cli".into()],
        )
        .await
        .unwrap();
        let execution = Execution::new(db, BTreeMap::new()).unwrap();
        assert_eq!(execution.background_fetch().await, 1);

        let count = std::process::Command::new("git")
            .current_dir(&repo)
            .args(["rev-list", "--count", "HEAD..origin/main"])
            .output()
            .unwrap();
        assert!(count.status.success());
        assert_eq!(String::from_utf8_lossy(&count.stdout).trim(), "1");
    }

    #[tokio::test]
    async fn shell_override_applies_without_bypassing_project_terminal_denial() {
        let dir = TempDir::new();
        let cwd = dir.0.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        let db = Store::open(&dir.0.join("db"))
            .unwrap()
            .with_projects(BTreeMap::from([("cli".to_owned(), cwd)]), BTreeMap::new())
            .await
            .unwrap();
        let execution = Execution::new(
            db,
            BTreeMap::from([(
                "cli".to_owned(),
                Access {
                    shell: Some(PathBuf::from("/bin/sh")),
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
        execution.set_dev_settings(aster_protocol::DevToolsSettings {
            shell_path: Some("/bin/bash".into()),
            ..Default::default()
        });
        let open_policy = execution.effective_policy("cli", None).unwrap();
        assert_eq!(open_policy.shell, Some(PathBuf::from("/bin/bash")));

        let denied = execution
            .effective_policy(
                "cli",
                Some((
                    Some(aster_protocol::ProjectAccess {
                        terminal: false,
                        ..Default::default()
                    }),
                    None,
                )),
            )
            .unwrap();
        assert_eq!(denied.shell, None);
    }
}

#[cfg(test)]
mod scratch_tests {
    use super::*;
    use aster_protocol::Reply;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn no_project_scratch_cwd_applies_to_new_sessions_only() {
        let dir = std::env::temp_dir().join(format!(
            "aster-scratch-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let root = dir.join("default-root");
        std::fs::create_dir_all(&root).unwrap();
        let scratch_base = dir.join("data").join("scratch");
        let db = Store::open(&dir.join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([("pi".to_owned(), root.clone())]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        let execution = Execution::new(db.clone(), BTreeMap::new())
            .unwrap()
            .with_scratch_root(scratch_base.clone());
        assert!(!execution.has_agent_policy("pi"));
        let policy_execution = Execution::new(
            db.clone(),
            BTreeMap::from([("pi".to_owned(), Access::default())]),
        )
        .unwrap();
        assert!(policy_execution.has_agent_policy("pi"));

        let Reply::Session(new_session) = db
            .call(Call::Create {
                title: "new".into(),
                agent: "pi".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!("session")
        };
        let cwd1 = execution.session_cwd(&new_session, "t1").await.unwrap();
        assert!(cwd1.starts_with(&scratch_base));
        assert_ne!(cwd1, root);
        assert!(cwd1.is_dir());
        // Subsequent turns reuse the same scratch folder even after a task ran.
        let cwd2 = execution.session_cwd(&new_session, "t2").await.unwrap();
        assert_eq!(cwd1, cwd2);

        // Legacy session that already ran before scratch existed keeps default root.
        let Reply::Session(legacy) = db
            .call(Call::Create {
                title: "legacy".into(),
                agent: "pi".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!("session")
        };
        db.call(Call::Submit {
            session: legacy.id.clone(),
            id: uuid::Uuid::new_v4().to_string(),
            prompt: "earlier".into(),
        })
        .await
        .unwrap();
        let legacy_cwd = execution
            .session_cwd(&legacy, "brand-new-turn")
            .await
            .unwrap();
        assert_eq!(legacy_cwd, root.canonicalize().unwrap());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn bot_sessions_run_in_bot_workspace_and_granted_projects() {
        let dir = std::env::temp_dir().join(format!(
            "aster-bot-cwd-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let root = dir.join("default-root");
        let project_root = dir.join("north-root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        let scratch_base = dir.join("data").join("scratch");
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let db = Store::open(&dir.join("data").join("bots.sqlite"))
            .unwrap()
            .with_projects(
                BTreeMap::from([("pi".to_owned(), root)]),
                BTreeMap::from([(
                    "north".to_owned(),
                    aster_storage::ProjectConfig {
                        title: Some("North".into()),
                        cwd: project_root.clone(),
                        agents: vec!["pi".into()],
                    },
                )]),
            )
            .await
            .unwrap();
        let execution = Execution::new(db.clone(), BTreeMap::new())
            .unwrap()
            .with_scratch_root(scratch_base.clone());

        let Reply::BotDetail(detail) = db
            .bot_create(
                "admin".into(),
                "项目助手".into(),
                "负责项目协作。".into(),
                "pi".into(),
                None,
                None,
                Some(aster_protocol::BotCreateOptions {
                    authorized_projects: vec!["north".into()],
                    ..Default::default()
                }),
            )
            .await
            .unwrap()
        else {
            panic!("BotDetail")
        };
        let bot_workspace = PathBuf::from(&detail.bot.workspace).canonicalize().unwrap();
        let Reply::BotSessions(items) = db.bot_sessions_for(detail.bot.id.clone()).await.unwrap()
        else {
            panic!("BotSessions")
        };
        let main_session = db
            .workspace(
                items
                    .iter()
                    .find(|s| s.kind == "main")
                    .unwrap()
                    .session
                    .clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            execution.session_cwd(&main_session, "t1").await.unwrap(),
            bot_workspace
        );
        assert_eq!(
            execution.workspace_root(&main_session).await.unwrap(),
            bot_workspace
        );
        assert!(!bot_workspace.starts_with(&scratch_base));

        let Reply::BotSessions(with_task) = db
            .bot_new_session(
                detail.bot.id.clone(),
                "在 North 中处理".into(),
                Some("north".into()),
            )
            .await
            .unwrap()
        else {
            panic!("BotSessions")
        };
        let task_item = with_task.iter().find(|s| s.kind == "task").unwrap();
        let task_session = db.workspace(task_item.session.clone()).await.unwrap();
        assert_eq!(task_session.project.as_deref(), Some("north"));
        assert_eq!(
            execution.session_cwd(&task_session, "t1").await.unwrap(),
            project_root.canonicalize().unwrap()
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
#[cfg(test)]
mod project_workspace_tests {
    use super::*;
    use aster_protocol::ProjectAccess;
    use std::process::Command;

    fn git_symlink_allowed() -> bool {
        if !cfg!(windows) {
            return true;
        }
        let base = std::env::temp_dir().join(format!("aster-symlink-probe-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&base);
        let target = base.join("target.txt");
        let link = base.join("link.txt");
        std::fs::write(&target, b"x").unwrap_or(());
        let ok = std::os::windows::fs::symlink_file(&target, &link).is_ok();
        let _ = std::fs::remove_dir_all(&base);
        ok
    }

    struct Env {
        dir: PathBuf,
        db: Store,
        execution: Execution,
        project_root: PathBuf,
    }

    async fn setup(terminal: bool) -> Env {
        let dir = std::env::temp_dir().join(format!(
            "aster-pw-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let default_root = dir.join("default");
        let project_root = dir.join("proj");
        std::fs::create_dir_all(&default_root).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        std::fs::write(project_root.join("notes.txt"), "hello project\n").unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@example.com"],
            vec!["add", "."],
            vec!["commit", "-q", "-m", "init"],
        ] {
            let ok = Command::new("git")
                .args(&args)
                .current_dir(&project_root)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?} failed");
        }
        let db = Store::open(&dir.join("db"))
            .unwrap()
            .with_projects(
                BTreeMap::from([("pi".to_owned(), default_root.clone())]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        db.register_project(
            "demo".into(),
            "Demo".into(),
            project_root.clone(),
            vec!["pi".into()],
        )
        .await
        .unwrap();
        let shell = if terminal {
            let path = if cfg!(windows) {
                std::env::var_os("COMSPEC")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("C:\\Windows\\System32\\cmd.exe"))
            } else {
                PathBuf::from("/bin/sh")
            };
            assert!(path.is_absolute() && path.is_file(), "shell path invalid: {path:?}");
            Some(path)
        } else {
            None
        };
        let policy = Access {
            read_files: true,
            write_files: true,
            git: true,
            git_write: true,
            shell,
            ..Access::default()
        };
        let execution = Execution::new(db.clone(), BTreeMap::from([("pi".to_owned(), policy)]))
            .unwrap();
        Env {
            dir,
            db,
            execution,
            project_root,
        }
    }

    #[tokio::test]
    async fn project_files_and_git_work_without_sessions_or_approvals() {
        let env = setup(false).await;
        let reply = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::Read {
                    path: "notes.txt".into(),
                },
                None,
            )
            .await
            .unwrap();
        assert!(matches!(reply, Reply::Text(text) if text == "hello project\n"));

        let write = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::Write {
                    path: "notes.txt".into(),
                    content: "updated\n".into(),
                    expected: "hello project\n".into(),
                },
                None,
            )
            .await
            .unwrap();
        assert!(matches!(write, Reply::Ok), "project write returns Ok directly, got {write:?}");
        assert_eq!(
            std::fs::read_to_string(env.project_root.join("notes.txt")).unwrap(),
            "updated\n"
        );

        if git_symlink_allowed() {
            let status = env
                .execution
                .call_project_workspace(
                    Some("demo".into()),
                    "pi".into(),
                    Action::GitStatus,
                    None,
                )
                .await
                .unwrap();
            assert!(matches!(status, Reply::Text(text) if text.contains("notes.txt")));
        }

        // No approval rows or session rows were fabricated for project actions.
        assert_eq!(env.db.cursor().await.unwrap(), 0);
        std::fs::remove_dir_all(&env.dir).ok();
    }

    #[tokio::test]
    async fn project_policy_and_agent_membership_are_enforced() {
        let env = setup(false).await;
        let managed_read_only = Some((
            Some(ProjectAccess {
                read_files: true,
                write_files: false,
                git_read: true,
                git_write: false,
                terminal: false,
            }),
            None,
        ));
        // Read allowed by managed override.
        assert!(
            env.execution
                .call_project_workspace(
                    Some("demo".into()),
                    "pi".into(),
                    Action::List {
                        path: ".".into()
                    },
                    managed_read_only.clone(),
                )
                .await
                .is_ok()
        );
        // Write denied by managed override even though agent policy allows it.
        assert!(
            env.execution
                .call_project_workspace(
                    Some("demo".into()),
                    "pi".into(),
                    Action::Write {
                        path: "notes.txt".into(),
                        content: "nope".into(),
                        expected: "hello project\n".into(),
                    },
                    managed_read_only,
                )
                .await
                .is_err()
        );
        // Agent not belonging to the project is rejected even with a permissive policy.
        assert!(
            env.execution
                .call_project_workspace(
                    Some("demo".into()),
                    "unrelated-agent".into(),
                    Action::Read {
                        path: "notes.txt".into()
                    },
                    None,
                )
                .await
                .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn project_terminal_streams_snapshots_without_session_event_rows() {
        let env = setup(true).await;
        let opened = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::OpenTerminal {
                    rows: 24,
                    cols: 80,
                },
                None,
            )
            .await
            .unwrap();
        let Reply::Terminal(id) = opened else {
            panic!("expected terminal id, got {opened:?}")
        };
        let cursor_before = env.db.cursor().await.unwrap();
        let data = if cfg!(windows) {
            "echo pw-marker-42\r"
        } else {
            "echo pw-marker-42\n"
        };
        env.execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::Input {
                    id: id.clone(),
                    data: data.into(),
                },
                None,
            )
            .await
            .unwrap();
        let mut found = false;
        let mut last_dump = String::new();
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if let Ok(Reply::TerminalScreen { lines, .. }) = env
                .execution
                .call_project_workspace(
                    Some("demo".into()),
                    "pi".into(),
                    Action::ObserveTerminal { id: id.clone() },
                    None,
                )
                .await
            {
                last_dump = lines
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" | ");
                if lines.iter().any(|line| line.contains("pw-marker-42")) {
                    found = true;
                    break;
                }
            }
        }
        assert!(found, "project terminal snapshot never contained echoed marker; screen: {last_dump}");
        assert_eq!(
            env.db.cursor().await.unwrap(),
            cursor_before,
            "project terminal must not emit session-scoped events"
        );
        let _ = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::CloseTerminal { id },
                None,
            )
            .await;
        std::fs::remove_dir_all(&env.dir).ok();
    }

    #[tokio::test]
    async fn project_terminal_queries_never_touch_session_tables() {
        let env = setup(false).await;
        let before = env.db.cursor().await.unwrap();
        let listed = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::Terminals,
                None,
            )
            .await;
        assert!(listed.is_err(), "terminal disabled without shell policy");
        let screen = env
            .execution
            .call_project_workspace(
                Some("demo".into()),
                "pi".into(),
                Action::ObserveTerminal {
                    id: "missing".into(),
                },
                None,
            )
            .await;
        assert!(screen.is_err());
        assert_eq!(env.db.cursor().await.unwrap(), before);
        std::fs::remove_dir_all(&env.dir).ok();
    }
}

