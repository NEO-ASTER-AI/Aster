mod agent_mcp;
mod auth;
mod catalog;
use catalog::Catalog;
pub use catalog::DesktopAgents;
mod bot_domain;
mod cli_import;
mod desktop;
mod dev_tools;
mod extensions;
mod mcp_admin;
mod project_config;
mod remote_catalog;
mod repo_jobs;
mod session_titles;

use anyhow::{Context, Result, ensure};
use aster_protocol::{AgentInfo, Call, Reply};
use aster_runtime::gateway::AgentGateway;
use aster_runtime::{Agent, schedule};
use aster_storage::Store;
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    desktop: desktop::Sharing,
    #[serde(default)]
    skills: Vec<aster_protocol::Skill>,
    #[serde(default)]
    mcp: BTreeMap<String, aster_mcp::Server>,
    #[serde(default)]
    access: BTreeMap<String, aster_execution::Access>,
    listen: SocketAddr,
    database: PathBuf,
    parallel: usize,
    #[serde(default)]
    agents: BTreeMap<String, Agent>,
    #[serde(default)]
    projects: BTreeMap<String, aster_storage::ProjectConfig>,
    #[serde(default)]
    allow_project_registration: Option<bool>,
    #[serde(default)]
    managed_project_access: bool,
    #[serde(default = "default_session_titles")]
    session_titles: bool,
    #[serde(skip, default)]
    managed_desktop: bool,
    #[serde(skip, default)]
    managed_shell: Option<PathBuf>,
    #[serde(skip)]
    managed_harnesses: Option<aster_runtime::managed_harness::ManagedHarnesses>,
    discovery: Option<aster_runtime::Discovery>,
    #[serde(default)]
    relay: Vec<aster_relay::Link>,
}

impl Config {
    pub fn listen(&self) -> SocketAddr {
        self.listen
    }

    pub fn enable_managed_project_registration(&mut self) {
        self.allow_project_registration = Some(true);
        self.managed_project_access = true;
        self.managed_desktop = true;
        self.managed_shell = managed_shell();
    }

    /// An in-process desktop capability, never a host.toml or RPC option.
    pub fn set_desktop_harnesses(&mut self, dir: PathBuf) {
        if self.managed_desktop {
            self.managed_harnesses =
                Some(aster_runtime::managed_harness::ManagedHarnesses::new(dir));
        }
    }
}

/// Shared MCP server registry. Static entries come from host configuration;
/// dynamic entries are added and removed by the local admin at runtime.
struct McpRegistry {
    pub(crate) specs: std::sync::RwLock<BTreeMap<String, aster_mcp::Server>>,
    pub(crate) static_names: BTreeSet<String>,
    pub(crate) edit: tokio::sync::Mutex<()>,
    pub(crate) token_dir: PathBuf,
    pub(crate) home_root: PathBuf,
    revision: std::sync::atomic::AtomicU64,
}

impl McpRegistry {
    fn new(
        specs: BTreeMap<String, aster_mcp::Server>,
        static_names: BTreeSet<String>,
        token_dir: PathBuf,
        home_root: PathBuf,
    ) -> Self {
        Self {
            specs: std::sync::RwLock::new(specs),
            static_names,
            edit: tokio::sync::Mutex::new(()),
            token_dir,
            home_root,
            revision: std::sync::atomic::AtomicU64::new(0),
        }
    }
    pub(crate) fn names(&self) -> Vec<String> {
        self.specs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .keys()
            .cloned()
            .collect()
    }
    pub(crate) fn snapshot(&self) -> Vec<(String, aster_mcp::Server)> {
        self.specs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|(name, spec)| (name.clone(), spec.clone()))
            .collect()
    }
    pub(crate) fn get(&self, name: &str) -> Option<aster_mcp::Server> {
        self.specs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .get(name)
            .cloned()
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.specs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty()
    }
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.specs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(name)
    }
    pub(crate) fn is_static(&self, name: &str) -> bool {
        self.static_names.contains(name)
    }
    pub(crate) fn insert(&self, name: String, spec: aster_mcp::Server) {
        self.specs
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .insert(name, spec);
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    pub(crate) fn remove(&self, name: &str) -> Option<aster_mcp::Server> {
        let removed = self
            .specs
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .remove(name);
        if removed.is_some() {
            self.revision
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        removed
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub(crate) fn token_file(&self, name: &str) -> PathBuf {
        self.token_dir.join(format!(
            "{}.token",
            aster_runtime::gateway::sha256_hex(name.as_bytes())
        ))
    }
    pub(crate) fn home_dir(&self, name: &str) -> PathBuf {
        self.home_root
            .join(aster_runtime::gateway::sha256_hex(name.as_bytes()))
    }
}

struct Api {
    desktop: desktop::Desktop,
    skills: Arc<Vec<aster_protocol::Skill>>,
    mcp: Arc<McpRegistry>,
    mcp_cache:
        tokio::sync::Mutex<BTreeMap<String, (tokio::time::Instant, Vec<aster_protocol::Tool>)>>,
    execution: aster_execution::Execution,
    db: Store,
    gh_logins: dev_tools::GhLogins,
    repo_clones: repo_jobs::RepoClones,
    auth: String,
    agents: Catalog,
    gateway: Arc<AgentGateway>,
    parallel: u16,
    allow_project_registration: bool,
    managed_project_access: bool,
    managed_shell: Option<PathBuf>,
}

fn database_dir(database: &Path) -> Result<PathBuf> {
    let absolute = if database.is_absolute() {
        database.to_path_buf()
    } else {
        std::env::current_dir()?.join(database)
    };
    Ok(absolute
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf())
}

fn managed_shell() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let path = PathBuf::from("/bin/zsh");
    #[cfg(all(unix, not(target_os = "macos")))]
    let path = PathBuf::from("/bin/sh");
    #[cfg(windows)]
    let path = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| root.join("System32/cmd.exe"))?;
    #[cfg(not(any(unix, windows)))]
    let path = return None;
    path.is_file().then_some(path)
}

impl Api {
    async fn turn_choices(&self, agent: &str) -> Result<aster_protocol::TurnChoices, StatusCode> {
        let spec = self.agents.get(agent).ok_or(StatusCode::BAD_REQUEST)?;
        aster_runtime::turn_choices(agent, &spec)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)
    }

    async fn validate_turn_options(
        &self,
        session: &str,
        options: &aster_protocol::TurnOptions,
    ) -> Result<String, StatusCode> {
        let workspace = self
            .db
            .workspace(session.to_owned())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let spec = self
            .agents
            .get(&workspace.agent)
            .ok_or(StatusCode::BAD_REQUEST)?;
        if let Some(mode) = options.permission_mode
            && !aster_protocol::PermissionMode::modes_for_protocol(spec.protocol.as_str())
                .contains(&mode)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        if options.model.is_some() || options.reasoning_effort.is_some() {
            let choices = self.turn_choices(&workspace.agent).await?;
            let selected = if let Some(model) = &options.model {
                choices.models.iter().find(|choice| &choice.model == model)
            } else {
                choices
                    .models
                    .iter()
                    .find(|choice| choice.model == spec.model)
                    .or_else(|| choices.models.iter().find(|choice| choice.is_default))
            };
            if let Some(model) = &options.model {
                if selected.is_none() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                if model.trim().is_empty() || model.len() > 256 {
                    return Err(StatusCode::BAD_REQUEST);
                }
            }
            if let Some(effort) = &options.reasoning_effort
                && (effort.trim().is_empty()
                    || effort.len() > 64
                    || selected.is_none_or(|model| !model.reasoning_efforts.contains(effort)))
            {
                return Err(StatusCode::BAD_REQUEST);
            }
        }
        Ok(workspace.agent)
    }
}

fn pi_managed_arg(arg: &str) -> bool {
    let flag = arg.split_once('=').map_or(arg, |(flag, _)| flag);
    matches!(
        flag,
        "--no-tools"
            | "-nt"
            | "--tools"
            | "-t"
            | "--exclude-tools"
            | "-xt"
            | "--no-builtin-tools"
            | "-nbt"
            | "--session"
            | "--session-id"
            | "--session-dir"
            | "--no-session"
            | "--continue"
            | "-c"
            | "--resume"
            | "-r"
            | "--fork"
            | "-e"
            | "--extension"
    )
}

pub fn validate_agent(name: &str, agent: &Agent) -> Result<()> {
    ensure!(!name.trim().is_empty(), "invalid agent name");
    ensure!(
        agent.cwd.is_absolute() && agent.cwd.is_dir() && (1..=86400).contains(&agent.timeout_secs),
        "invalid agent {name}"
    );
    if matches!(agent.protocol, aster_runtime::Protocol::OpenAiChat) {
        aster_runtime::validate_chat_base_url(&agent.base_url)?;
        ensure!(
            !agent.model.trim().is_empty()
                && !agent.provider.trim().is_empty()
                && (!agent.model_allowlist.is_empty() || !agent.model.is_empty()),
            "OpenAI chat agent {name} requires provider and model"
        );
        if let Some(path) = &agent.api_key_file {
            ensure!(
                path.is_absolute() && path.is_file(),
                "invalid API key file for agent {name}"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(path)?.permissions().mode();
                ensure!(
                    mode & 0o077 == 0,
                    "API key file for agent {name} must be private"
                );
            }
        }
    } else {
        ensure!(
            agent.program.is_absolute() && agent.program.is_file(),
            "invalid agent program for {name}"
        );
        ensure!(
            agent.base_url.is_empty() && agent.api_key_file.is_none(),
            "chat settings require openai-chat protocol"
        );
        if matches!(agent.protocol, aster_runtime::Protocol::PiRpc) {
            for (index, arg) in agent.args.iter().enumerate() {
                ensure!(
                    !pi_managed_arg(arg),
                    "Pi agent {name} cannot set {arg}; tools, sessions and extensions are managed by access and the runtime"
                );
                if arg == "--mode"
                    && let Some(mode) = agent.args.get(index + 1)
                {
                    ensure!(mode == "rpc", "Pi agent {name} requires --mode rpc");
                }
            }
        }
    }
    let models: std::collections::BTreeSet<_> = agent.model_allowlist.iter().collect();
    let efforts: std::collections::BTreeSet<_> = agent.reasoning_efforts.iter().collect();
    ensure!(
        models.len() == agent.model_allowlist.len()
            && agent.model_allowlist.len() <= 256
            && agent.model_allowlist.iter().all(|model| {
                !model.trim().is_empty()
                    && model.len() <= 256
                    && !model.chars().any(char::is_control)
            })
            && (agent.model.is_empty()
                || agent.model_allowlist.is_empty()
                || agent.model_allowlist.contains(&agent.model)),
        "invalid model allowlist for agent {name}"
    );
    ensure!(
        efforts.len() == agent.reasoning_efforts.len()
            && agent.reasoning_efforts.len() <= 32
            && agent.reasoning_efforts.iter().all(|effort| {
                !effort.trim().is_empty()
                    && effort.len() <= 64
                    && !effort.chars().any(char::is_control)
            })
            && agent
                .default_reasoning_effort
                .as_ref()
                .is_none_or(|effort| {
                    agent.reasoning_efforts.is_empty() || agent.reasoning_efforts.contains(effort)
                }),
        "invalid reasoning effort list for agent {name}"
    );
    Ok(())
}

async fn dispatch(api: &Api, call: Call, actor: String) -> Result<Reply, StatusCode> {
    if matches!(
        &call,
        Call::ProjectAccess { .. } | Call::SetProjectAccess { .. }
    ) && !api.managed_project_access
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Call::SetProjectAccess { project, access } = call {
        return api
            .execution
            .set_project_access(project, access)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    if let Call::ListFileChanges { session, .. } = &call {
        let workspace = api
            .db
            .workspace(session.clone())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let allowed = if api.managed_project_access {
            if let Some(project) = &workspace.project {
                api.db
                    .project_access_override(project.clone())
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                    .map_or_else(
                        || api.execution.file_access(&workspace.agent).0,
                        |a| a.read_files,
                    )
            } else {
                api.execution.file_access(&workspace.agent).0
            }
        } else {
            api.execution.file_access(&workspace.agent).0
        };
        if !allowed {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if let Call::Workspace { session, action } = call {
        let workspace = api
            .db
            .workspace(session.clone())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if api.managed_project_access
            && let Some(project) = &workspace.project
        {
            let access = api
                .db
                .project_access_override(project.clone())
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return api
                .execution
                .call_project(session, action, access, api.managed_shell.clone())
                .await
                .map_err(|_| StatusCode::BAD_REQUEST);
        }
        return api
            .execution
            .call(session, action)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    if let Call::ProjectWorkspace {
        project,
        agent,
        action,
    } = call
    {
        let project_access = if api.managed_project_access {
            let access = match &project {
                Some(id) => api
                    .db
                    .project_access_override(id.clone())
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
                None => None,
            };
            Some((access, api.managed_shell.clone()))
        } else {
            None
        };
        return api
            .execution
            .call_project_workspace(project, agent, action, project_access)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "project workspace call failed");
                StatusCode::BAD_REQUEST
            });
    }
    if let Call::FindProject { root } = call {
        if !api.allow_project_registration {
            return Err(StatusCode::FORBIDDEN);
        }
        return api
            .db
            .project_at(&PathBuf::from(root))
            .map(Reply::ProjectLocated)
            .map_err(|_| StatusCode::NOT_FOUND);
    }
    if let Call::RegisterProject {
        id,
        title,
        root,
        agents,
    } = call
    {
        if !api.allow_project_registration {
            return Err(StatusCode::FORBIDDEN);
        }
        if agents.iter().any(|agent| !api.agents.contains(agent)) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let root = PathBuf::from(root);
        api.execution
            .validate_project_registration(&root, &agents)
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let project = api
            .db
            .register_project(id, title, root, agents)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok(Reply::ProjectRegistered(project));
    }
    if let Call::UpdateProject {
        project,
        title,
        root,
        expected_root,
    } = call
    {
        if !api.allow_project_registration {
            return Err(StatusCode::FORBIDDEN);
        }
        let (project, location) = api
            .execution
            .update_project(project, title, PathBuf::from(root), expected_root)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok(Reply::ProjectUpdated { project, location });
    }
    if let Call::RemoveProject {
        project,
        expected_root,
    } = call
    {
        if !api.allow_project_registration {
            return Err(StatusCode::FORBIDDEN);
        }
        api.execution
            .remove_project(project.clone(), expected_root)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        return Ok(Reply::ProjectRemoved { project });
    }
    if matches!(&call, Call::SetSideAgent { .. }) {
        let Call::SetSideAgent { agent, .. } = &call else {
            unreachable!()
        };
        if !api.agents.contains(agent) {
            return Err(StatusCode::BAD_REQUEST);
        }
        return api
            .execution
            .side_agent_call(call, api.managed_project_access, api.managed_shell.clone())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    if let Call::Create {
        title,
        agent,
        project: Some(project),
    } = &call
        && let Some(reply) =
            dev_tools::maybe_create_worktree_session(api, &actor, title, agent, project).await
    {
        return Ok(reply);
    }
    // HTTP requests reach auth.rs first, which intercepts SubmitWithOptions and
    // performs the same validate_turn_options + context_call_checked sequence.
    // Keep this defensive path identical so any direct dispatch caller closes
    // the validate/rebind race too.
    if matches!(&call, Call::SubmitWithOptions { .. }) {
        let Call::SubmitWithOptions {
            session, options, ..
        } = &call
        else {
            unreachable!()
        };
        let agent = api.validate_turn_options(session, options).await?;
        return api
            .db
            .context_call_checked(actor, call, Some(agent))
            .await
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    match &call {
        Call::Status => {
            let details = api.agents.details();
            let names = details.iter().map(|a| a.name.clone()).collect();
            let (cursor, agent_details) = api
                .db
                .agent_snapshot(details, api.parallel)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let projects = api.db.projects();
            let project_locations = api.db.project_locations();
            let configured = api
                .db
                .project_accesses()
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let agent_access = api.execution.capabilities();
            let mut project_access = BTreeMap::new();
            let mut project_grants = BTreeMap::new();
            for project in &projects {
                let caps = if let Some(access) = configured.get(&project.id) {
                    aster_protocol::Capabilities {
                        files: access.read_files,
                        write_files: access.write_files,
                        git: access.git_read,
                        git_updates: access.git_read,
                        git_write: access.git_write,
                        terminal: access.terminal,
                        terminal_snapshots: access.terminal,
                        worktrees: false,
                        worktree_sessions: false,
                    }
                } else {
                    let mut agents = project
                        .agents
                        .iter()
                        .map(|name| agent_access.get(name).copied().unwrap_or_default());
                    let mut caps = agents.next().unwrap_or_default();
                    for next in agents {
                        caps.files &= next.files;
                        caps.write_files &= next.write_files;
                        caps.git &= next.git;
                        caps.git_updates &= next.git_updates;
                        caps.git_write &= next.git_write;
                        caps.terminal &= next.terminal;
                        caps.terminal_snapshots &= next.terminal_snapshots;
                        caps.worktrees &= next.worktrees;
                        caps.worktree_sessions &= next.worktree_sessions;
                    }
                    caps
                };
                let grant =
                    configured
                        .get(&project.id)
                        .copied()
                        .unwrap_or(aster_protocol::ProjectAccess {
                            read_files: caps.files,
                            write_files: caps.write_files,
                            git_read: caps.git,
                            git_write: caps.git_write,
                            terminal: caps.terminal,
                        });
                project_grants.insert(project.id.clone(), grant);
                let mut caps = caps;
                caps.worktrees = false;
                caps.worktree_sessions = false;
                project_access.insert(project.id.clone(), caps);
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs() as i64)
                .unwrap_or_default();
            return Ok(Reply::Status {
                role: aster_protocol::Role::Viewer,
                cursor,
                version: env!("CARGO_PKG_VERSION").into(),
                platform: std::env::consts::OS.into(),
                agents: names,
                access: api.execution.capabilities(),
                agent_details,
                harnesses: api.agents.harnesses(),
                projects,
                project_locations,
                project_registration: api.allow_project_registration,
                side_agent_switch: true,
                fork_at: true,
                managed_project_access: api.managed_project_access,
                project_access,
                project_grants,
                configured_projects: configured.into_keys().collect(),
                acp_permission_choices: true,
                later: true,
                now,
                terminal_ctrl_copy_paste: api.execution.dev_settings().ctrl_copy_paste,
            });
        }
        Call::PairStart { name, certificate } => {
            let fingerprint = aster_relay::certificate_fingerprint(certificate)
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            let (device, code) = api
                .db
                .pair_start(name.clone(), fingerprint)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            return Ok(Reply::Pairing { device, code });
        }
        Call::TurnChoices { agent } => {
            return api.turn_choices(agent).await.map(Reply::TurnChoices);
        }
        Call::RateLimits { agent } => {
            let spec = api.agents.get(agent).ok_or(StatusCode::BAD_REQUEST)?;
            let windows = aster_runtime::rate_limits(&spec)
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            return Ok(Reply::RateLimits(aster_protocol::RateLimitInfo {
                agent: agent.clone(),
                windows,
            }));
        }
        Call::Create { agent, .. } | Call::Branch { agent, .. } if !api.agents.contains(agent) => {
            return Err(StatusCode::BAD_REQUEST);
        }
        Call::WorktreeOptions { .. }
        | Call::CreateInWorktree { .. }
        | Call::ForkAt { .. }
        | Call::Fork { .. }
        | Call::Branch { .. }
        | Call::Archive { .. }
        | Call::Restore { .. }
        | Call::Purge { .. } => {
            return api
                .execution
                .session_call(call)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST);
        }
        _ => (),
    }
    let mut changes = api.db.subscribe();
    let wait = match &call {
        Call::Events { wait_ms, .. } => *wait_ms,
        _ => 0,
    };
    let deadline = Instant::now() + Duration::from_millis(wait.min(25000));
    loop {
        let result = api
            .db
            .call(call.clone())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if matches!(&call, Call::PairConfirm { .. })
            && matches!(&result, Reply::Device(device) if device.state != "active")
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        if !matches!(&result,Reply::Events(v) if v.is_empty())
            || Instant::now() >= deadline
            || timeout_at(deadline, changes.changed()).await.is_err()
        {
            return Ok(result);
        }
    }
}

fn default_session_titles() -> bool {
    true
}

pub struct Service {
    listener: TcpListener,
    router: Router,
    db: Store,
    execution: aster_execution::Execution,
    agents: Catalog,
    gateway: Arc<AgentGateway>,
    local_edits: Option<Arc<tokio::sync::Mutex<()>>>,
    parallel: usize,
    relay: Vec<aster_relay::Link>,
    session_titles: bool,
}

impl Service {
    pub async fn bind(
        config: Config,
        token: String,
        listener: std::net::TcpListener,
    ) -> Result<Self> {
        ensure!(
            config.listen.ip().is_loopback(),
            "use a TLS proxy or relay for non-loopback access"
        );
        ensure!(
            (1..=64).contains(&config.parallel),
            "configure 1..64 workers"
        );
        ensure!(
            token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
            "use a random token of at least 32 ASCII characters"
        );
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let address = listener.local_addr()?;
        let host = match address.ip() {
            std::net::IpAddr::V4(ip) => ip.to_string(),
            std::net::IpAddr::V6(ip) => format!("[{ip}]"),
        };
        let gateway = Arc::new(AgentGateway::new(format!(
            "http://{host}:{}/agent-mcp",
            address.port()
        )));
        let mut agents = config.agents.clone();
        let mut discovered = std::collections::BTreeSet::new();
        let mut harnesses = Vec::new();
        if let Some(discovery) = &config.discovery {
            let scan =
                aster_runtime::scan_with_harnesses(discovery, config.managed_harnesses.as_ref())?;
            harnesses = scan.harnesses;
            for (name, agent) in scan.agents {
                if let std::collections::btree_map::Entry::Vacant(slot) = agents.entry(name.clone())
                {
                    slot.insert(agent);
                    discovered.insert(name);
                }
            }
        }
        for (name, agent) in &agents {
            validate_agent(name, agent)?;
        }
        let db = Store::open(&config.database)?
            .with_projects(
                agents
                    .iter()
                    .map(|(name, spec)| (name.clone(), spec.cwd.clone()))
                    .collect(),
                config.projects,
            )
            .await?;
        let execution = aster_execution::Execution::new(db.clone(), config.access)?;
        let execution = if config.database.to_string_lossy() == ":memory:" {
            execution
        } else {
            let parent = config
                .database
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            execution.with_scratch_root(parent.join("scratch"))
        };
        let initial_dev_tools = db.dev_tools_settings().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not load developer tool settings; using defaults");
            aster_protocol::DevToolsSettings::default()
        });
        execution.set_dev_settings(initial_dev_tools);
        let agents = Catalog::new(agents, discovered, harnesses, config.discovery.clone())
            .with_managed_harnesses(config.managed_harnesses);
        aster_storage::validate_catalog(&config.skills)?;
        let mut static_names = BTreeSet::new();
        for (name, spec) in &config.mcp {
            ensure!(
                !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
                "invalid MCP server name"
            );
            spec.validate()?;
            static_names.insert(name.clone());
        }
        let database_dir = database_dir(&config.database)?;
        let mut mcp_specs = config.mcp;
        for row in db.mcp_servers().await? {
            if static_names.contains(&row.name) {
                tracing::warn!(
                    server = %row.name,
                    "skipping persisted MCP server that duplicates static configuration"
                );
                continue;
            }
            let spec = match serde_json::from_str::<aster_mcp::Server>(&row.spec) {
                Ok(spec) => spec,
                Err(error) => {
                    tracing::warn!(
                        server = %row.name,
                        %error,
                        "skipping unreadable persisted MCP server"
                    );
                    continue;
                }
            };
            if let Err(error) = spec.validate() {
                tracing::warn!(
                    server = %row.name,
                    %error,
                    "skipping invalid persisted MCP server"
                );
                continue;
            }
            mcp_specs.insert(row.name, spec);
        }
        let mcp = Arc::new(McpRegistry::new(
            mcp_specs,
            static_names,
            database_dir.join("mcp-tokens"),
            database_dir.join("mcp-homes"),
        ));
        let allow_project_registration = config.allow_project_registration.unwrap_or(false);
        let state = Api {
            desktop: desktop::Desktop::new(config.desktop)?,
            skills: Arc::new(config.skills),
            mcp,
            mcp_cache: Default::default(),
            execution: execution.clone(),
            db: db.clone(),
            gh_logins: dev_tools::GhLogins::default(),
            repo_clones: repo_jobs::RepoClones::default(),
            auth: format!("Bearer {token}"),
            agents: agents.clone(),
            gateway: gateway.clone(),
            parallel: config.parallel as u16,
            allow_project_registration,
            managed_project_access: config.managed_project_access,
            managed_shell: config.managed_shell,
        };
        let router = Router::new()
            .route(
                "/agent-mcp",
                post(agent_mcp::rpc).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
            )
            .route(
                "/v1/hook",
                post(extensions::hook).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/bot-hook",
                post(bot_domain::hook).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/shared",
                post(auth::shared).layer(DefaultBodyLimit::max(4096)),
            )
            .route("/healthz", get(|| async { "ok" }))
            .route(
                "/v1/desktop",
                post(desktop::serve).layer(DefaultBodyLimit::max(4096)),
            )
            .route(
                "/v1/call",
                post(auth::call).layer(DefaultBodyLimit::max(14 * 1024 * 1024)),
            )
            .route(
                "/v1/pair",
                post(auth::enroll).layer(DefaultBodyLimit::max(4096)),
            )
            .layer(axum::middleware::map_response(
                |mut response: axum::response::Response| async move {
                    response.headers_mut().insert(
                        "cache-control",
                        axum::http::HeaderValue::from_static("no-store"),
                    );
                    response
                },
            ))
            .with_state(Arc::new(state));
        Ok(Self {
            listener,
            router,
            db,
            execution,
            agents,
            gateway,
            local_edits: config.managed_desktop.then(Default::default),
            parallel: config.parallel,
            relay: config.relay,
            session_titles: config.session_titles,
        })
    }

    pub async fn run(self) -> Result<()> {
        self.run_until(std::future::pending()).await
    }

    pub async fn run_until(self, shutdown: impl Future<Output = ()> + Send) -> Result<()> {
        let Self {
            listener,
            router,
            db,
            execution,
            agents,
            gateway,
            local_edits: _,
            parallel,
            relay,
            session_titles,
        } = self;
        if session_titles {
            tokio::spawn(session_titles::run(db.clone(), agents.clone()));
        }
        for link in relay {
            let routes = router.clone();
            let db = db.clone();
            tokio::spawn(async move {
                if let Err(error) = link
                    .run(move |peer, stream| auth::serve(db.clone(), routes.clone(), peer, stream))
                    .await
                {
                    tracing::error!(%error,"relay link unavailable");
                }
            });
        }
        tracing::info!(address=%listener.local_addr()?,"Aster ready");
        let fetch_execution = execution.clone();
        tokio::select! {
            _ = shutdown => Ok(()),
            _ = dev_tools::background_fetch_loop(fetch_execution) => Ok(()),
            timers=db.schedule_routines()=>timers,
            flows=db.drive_flows()=>flows,
            run=schedule(db.clone(),execution,|name|agents.get(name),parallel,gateway)=>run,
            serving=axum::serve(listener,router)=>Ok(serving?),
        }
    }
}

pub async fn listen(config: Config, token: String) -> Result<()> {
    ensure!(
        config.listen.ip().is_loopback(),
        "use a TLS proxy or relay for non-loopback access"
    );
    let listener = std::net::TcpListener::bind(config.listen)
        .with_context(|| format!("bind {}", config.listen))?;
    Service::bind(config, token, listener).await?.run().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_runtime::{Agent, Protocol};

    fn pi_agent(args: Vec<&str>) -> (tempfile::TempDir, Agent) {
        let dir = tempfile::tempdir().unwrap();
        let agent = Agent {
            program: std::env::current_exe().unwrap(),
            args: args.into_iter().map(str::to_owned).collect(),
            cwd: dir.path().to_path_buf(),
            timeout_secs: 60,
            protocol: Protocol::PiRpc,
            model: String::new(),
            provider: "Pi".into(),
            env: BTreeMap::new(),
            resume: true,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        (dir, agent)
    }

    #[test]
    fn pi_rpc_rejects_runtime_managed_flags() {
        let (_dir, base) = pi_agent(vec!["--mode", "rpc"]);
        validate_agent("pi", &base).unwrap();
        for flag in [
            "--no-tools",
            "-nt",
            "--tools",
            "-t",
            "--exclude-tools",
            "-xt",
            "--no-builtin-tools",
            "-nbt",
            "--session",
            "--session-id",
            "--session-dir",
            "--no-session",
            "--continue",
            "-c",
            "--resume",
            "-r",
            "--fork",
            "-e",
            "--extension",
            "--tools=read",
        ] {
            let (_dir, mut agent) = pi_agent(vec!["--mode", "rpc", flag]);
            assert!(
                validate_agent("pi", &agent).is_err(),
                "{flag} should be rejected"
            );
            agent.args.push("value".into());
            assert!(
                validate_agent("pi", &agent).is_err(),
                "{flag} value should be rejected"
            );
        }
        let (_dir, agent) = pi_agent(vec!["--mode", "rpc", "--no-extensions", "--no-mcp"]);
        validate_agent("pi", &agent).unwrap();
        let (_dir, agent) = pi_agent(vec!["--mode", "text"]);
        assert!(validate_agent("pi", &agent).is_err());
    }
}
