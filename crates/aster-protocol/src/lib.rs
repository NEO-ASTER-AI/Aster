mod access;
mod acp_permissions;
pub use acp_permissions::*;
mod desktop;
pub use desktop::*;
mod agents;
pub use agents::*;
mod context;
pub use context::*;
mod dev_tools;
pub use dev_tools::*;
mod repo;
pub use repo::*;
mod bot;
mod extensions;
pub use bot::*;
mod progress;
pub use progress::*;
mod questions;
mod sessions;
pub use questions::*;
mod studio;
pub use access::*;
pub use extensions::*;
use serde::{Deserialize, Serialize};
pub use sessions::*;
pub use studio::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    Status,
    DevTools {
        action: DevToolAction,
    },
    Repo {
        action: RepoAction,
    },
    AnswerQuestion {
        session: String,
        task: String,
        id: String,
        action: QuestionAction,
        #[serde(default)]
        values: Answers,
    },
    ControlAgent {
        agent: String,
        revision: i64,
        action: AgentAction,
    },
    Sessions,
    Board,
    Pin {
        session: String,
        pinned: bool,
    },
    Extension {
        action: ExtensionAction,
    },
    Bot {
        action: BotAction,
    },
    Workflow {
        action: FlowAction,
    },
    Artifact {
        action: ArtifactAction,
    },
    Search {
        query: String,
        #[serde(default)]
        archived: bool,
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    /// Temporarily hide the latest finished turn from the conversation.
    /// `task` is an optimistic concurrency check against the current visible tip.
    Rewind {
        session: String,
        task: String,
    },
    /// Move a finished turn and every later visible turn into the reversible rewind stack.
    /// `task` is the turn to edit again; it must still be visible and finished.
    RewindTurns {
        session: String,
        task: String,
    },
    /// Restore the newest turn in the session's reversible rewind stack.
    /// `task` is the expected top of that stack.
    Redo {
        session: String,
        task: String,
    },
    /// Restore every turn currently in the session's reversible rewind stack.
    /// `task` is an optimistic concurrency check against the stack top.
    RedoTurns {
        session: String,
        task: String,
    },
    /// Read the current rewind tip and the newest turn that can be restored.
    Rewound {
        session: String,
    },
    ListFileChanges {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
    },
    SubmitWithOptions {
        session: String,
        id: String,
        prompt: String,
        #[serde(default)]
        files: Vec<AttachmentInput>,
        #[serde(default)]
        memories: Vec<MemoryRef>,
        #[serde(default)]
        options: TurnOptions,
    },
    TurnChoices {
        agent: String,
    },
    RateLimits {
        agent: String,
    },
    Inbox,
    Later {
        seq: i64,
        until: Option<i64>,
    },
    LaterList,
    SetNotice {
        seq: i64,
        seen: bool,
    },
    MarkRead {
        through: i64,
    },
    UsageReport {
        session: Option<String>,
        days: u16,
    },
    Usage {
        session: Option<String>,
        #[serde(default)]
        since: i64,
    },
    PauseQueue {
        session: String,
        paused: bool,
    },
    Prioritize {
        id: String,
        #[serde(default)]
        interrupt: bool,
    },
    EditQueued {
        id: String,
        prompt: String,
    },
    Delete {
        session: String,
    },
    /// Irreversibly delete a session subtree and all of its records.
    Purge {
        session: String,
    },
    Trash,
    Restore {
        session: String,
    },
    Branch {
        session: String,
        agent: String,
        title: String,
        kind: BranchKind,
        prompt: Option<String>,
    },
    SetSideAgent {
        session: String,
        agent: String,
        expected_agent: String,
    },
    Workspace {
        session: String,
        action: WorkspaceAction,
    },
    /// Project-rooted workspace tools for the right sidebar, independent of any
    /// session. `project: None` uses the agent's default workspace directory.
    ProjectWorkspace {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        agent: String,
        action: WorkspaceAction,
    },
    Create {
        title: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    WorktreeOptions {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    CreateInWorktree {
        title: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        worktree: String,
    },
    FindProject {
        root: String,
    },
    RegisterProject {
        id: String,
        title: String,
        root: String,
        agents: Vec<String>,
    },
    /// Rename or revalidate a registered project's single authorization root.
    /// `expected_root` prevents a stale settings draft from moving a newer registration.
    UpdateProject {
        project: String,
        title: String,
        root: String,
        expected_root: String,
    },
    /// Remove the registration and hide its sessions without touching files.
    RemoveProject {
        project: String,
        expected_root: String,
    },
    ProjectAccess {
        project: String,
    },
    SetProjectAccess {
        project: String,
        access: ProjectAccess,
    },
    Rename {
        session: String,
        title: String,
    },
    ForkAt {
        session: String,
        task: String,
        title: String,
    },
    Fork {
        session: String,
        title: String,
    },
    Archive {
        session: String,
        archived: bool,
    },
    History {
        session: String,
    },
    Submit {
        session: String,
        id: String,
        prompt: String,
    },
    Steer {
        session: String,
        task: String,
        id: String,
        text: String,
    },
    Compose {
        session: String,
        id: String,
        prompt: String,
        #[serde(default)]
        files: Vec<AttachmentInput>,
        #[serde(default)]
        memories: Vec<MemoryRef>,
    },
    Attachment {
        session: String,
        task: String,
        index: u8,
    },
    Memory {
        session: String,
        action: MemoryAction,
    },
    /// Memory operations for a session that has not been created yet.
    /// Only host and project/default-directory memories are visible; session
    /// memories require a created session.
    DraftMemory {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        action: MemoryAction,
    },
    Cancel {
        id: String,
    },
    Decide {
        id: String,
        allow: bool,
    },
    DecideAcp {
        id: String,
        choice: AcpDecision,
    },
    Approvals {
        session: String,
    },
    Devices,
    Invite {
        role: Role,
    },
    AuthorizeDevice {
        id: String,
        fingerprint: String,
    },
    DeviceRole {
        id: String,
        role: Role,
    },
    Audit,
    RotateToken,
    PairStart {
        name: String,
        certificate: String,
    },
    PairConfirm {
        id: String,
        code: String,
    },
    PairRevoke {
        id: String,
    },
    Events {
        session: Option<String>,
        after: i64,
        #[serde(default)]
        wait_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkspaceAction {
    List {
        path: String,
    },
    Read {
        path: String,
    },
    Write {
        path: String,
        content: String,
        expected: String,
    },
    Find {
        path: String,
        query: String,
    },
    CreateFile {
        path: String,
        content: String,
    },
    RemoveFile {
        path: String,
        expected: String,
    },
    Upload {
        path: String,
        base64: String,
        sha256: String,
    },
    Download {
        path: String,
    },
    RestoreFileChange {
        change: String,
        direction: FileChangeDirection,
    },
    /// Inspect a complete turn, combining multiple writes to the same file.
    PreviewTurnFiles {
        task: String,
        direction: FileChangeDirection,
    },
    /// Request review of the exact checkpoint returned by PreviewTurnFiles.
    RestoreTurnFiles {
        task: String,
        direction: FileChangeDirection,
        fingerprint: String,
    },
    /// Restore the reviewed files and move the conversation by one turn together.
    /// Separate variant so an older host cannot silently perform a partial restore.
    RestoreTurnWithConversation {
        task: String,
        direction: FileChangeDirection,
        fingerprint: String,
    },
    GitLog,
    GitHistoryPage {
        before: Option<String>,
    },
    GitCommitDetail {
        commit: String,
    },
    GitCommitFileDiff {
        commit: String,
        path: String,
    },
    GitWrite {
        change: GitChange,
    },
    GitStatus,
    GitDiff {
        staged: bool,
    },
    GitBranches,
    Worktrees,
    ObserveGit {
        view: GitView,
        revision: Option<String>,
    },
    Terminals,
    TerminalScreen {
        id: String,
    },
    ObserveTerminal {
        id: String,
    },
    OpenTerminal {
        rows: u16,
        cols: u16,
    },
    Input {
        id: String,
        data: String,
    },
    Resize {
        id: String,
        rows: u16,
        cols: u16,
    },
    CloseTerminal {
        id: String,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitView {
    #[default]
    Status,
    Changes,
    Staged,
    Branches,
    History,
    Worktrees,
}

impl GitView {
    pub fn action(self) -> WorkspaceAction {
        match self {
            Self::Status => WorkspaceAction::GitStatus,
            Self::Changes => WorkspaceAction::GitDiff { staged: false },
            Self::Staged => WorkspaceAction::GitDiff { staged: true },
            Self::Branches => WorkspaceAction::GitBranches,
            Self::History => WorkspaceAction::GitLog,
            Self::Worktrees => WorkspaceAction::Worktrees,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitChange {
    Stage { path: String },
    Unstage { path: String },
    Commit { message: String },
    CreateBranch { branch: String },
    SwitchBranch { branch: String },
    AddWorktree { branch: String },
    RemoveWorktree { branch: String },
    Push,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileMatch {
    pub path: String,
    pub line: Option<u32>,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Reply {
    Status {
        version: String,
        /// Operating system of the machine running Server (`std::env::consts::OS`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        platform: String,
        #[serde(default)]
        cursor: i64,
        #[serde(default)]
        role: Role,
        agents: Vec<String>,
        #[serde(default)]
        access: std::collections::BTreeMap<String, Capabilities>,
        #[serde(default)]
        agent_details: Vec<AgentInfo>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        harnesses: Vec<HarnessInfo>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        projects: Vec<Project>,
        #[serde(default)]
        project_locations: std::collections::BTreeMap<String, ProjectLocation>,
        #[serde(default)]
        project_registration: bool,
        #[serde(default)]
        side_agent_switch: bool,
        #[serde(default)]
        fork_at: bool,
        #[serde(default)]
        managed_project_access: bool,
        #[serde(default)]
        project_access: std::collections::BTreeMap<String, Capabilities>,
        /// Read-only grant metadata for project settings. Unlike capabilities,
        /// role projection does not clear these host authorization facts.
        #[serde(default)]
        project_grants: std::collections::BTreeMap<String, ProjectAccess>,
        #[serde(default)]
        configured_projects: Vec<String>,
        #[serde(default)]
        later: bool,
        #[serde(default)]
        acp_permission_choices: bool,
        #[serde(default)]
        now: i64,
        #[serde(default)]
        terminal_ctrl_copy_paste: bool,
    },
    DevToolsStatus(DevToolsStatus),
    GhLogin(GhLoginState),
    Repo(RepoReply),
    Approval(Approval),
    Approvals(Vec<Approval>),
    Devices(Vec<Device>),
    Invitation(Invitation),
    Credential(Credential),
    Audit(Vec<AuditEntry>),
    Device(Device),
    Pairing {
        device: Device,
        code: String,
    },
    Sessions(Vec<Session>),
    WorktreeOptions {
        agent: String,
        project: Option<String>,
        items: Vec<WorktreeOption>,
    },
    ProjectLocated(Project),
    ProjectRegistered(Project),
    ProjectUpdated {
        project: Project,
        location: ProjectLocation,
    },
    ProjectRemoved {
        project: String,
    },
    ProjectAccess {
        project: String,
        access: ProjectAccess,
    },
    Board(Vec<Card>),
    Catalog(Vec<Package>),
    Routines(Vec<Routine>),
    RoutineRuns(Vec<RoutineRun>),
    Hook {
        key: String,
    },
    Triggered {
        task: String,
    },
    Servers(Vec<String>),
    Services(Vec<McpService>),
    Tools(Vec<Tool>),
    ToolResult(serde_json::Value),
    Workflow(Workflow),
    Workflows(Vec<Workflow>),
    Run(FlowRun),
    Runs(Vec<FlowRun>),
    RunDetail {
        run: FlowRun,
        steps: Vec<RunStep>,
    },
    Artifacts(Vec<Artifact>),
    Revision(Revision),
    Shares(Vec<Share>),
    Published {
        share: Share,
        key: String,
    },
    Hits(Vec<Hit>),
    Usage(Vec<Usage>),
    UsageReport(UsageReport),
    Rewound(RewindState),
    FileChanges(Vec<FileChange>),
    TurnFiles(TurnFiles),
    TurnChoices(TurnChoices),
    RateLimits(RateLimitInfo),
    Inbox(Vec<Notice>),
    Snoozed(Vec<Notice>),
    Session(Session),
    Task(Task),
    Memories(Vec<Memory>),
    Memory(Memory),
    History(Vec<Task>),
    Events(Vec<Event>),
    Files(Vec<FileEntry>),
    Matches {
        items: Vec<FileMatch>,
        truncated: bool,
    },
    Download {
        base64: String,
        sha256: String,
    },
    Text(String),
    GitSnapshot {
        revision: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Terminal(String),
    TerminalScreen {
        id: String,
        rows: u16,
        cols: u16,
        lines: Vec<String>,
        /// Bounded prior rows for interactive observers. Plain screen reads omit history.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scrollback: Vec<String>,
        cursor: Option<(u16, u16)>,
        /// Terminal output and resize events through this sequence are reflected in the screen.
        after: i64,
        #[serde(default)]
        closed: bool,
    },
    Terminals(Vec<String>),
    Bots(Vec<BotSummary>),
    BotDetail(BotDetail),
    BotSessions(Vec<BotSessionItem>),
    BotTasks(Vec<BotRunItem>),
    BotMemories(Vec<BotMemoryItem>),
    BotFiles(Vec<BotFileItem>),
    BotWorkspaceBrowse(BotWorkspaceBrowse),
    BotWebhook {
        bot: String,
        key: Option<String>,
        enabled: bool,
    },
    BotExport {
        filename: String,
        base64: String,
        sha256: String,
    },
    BotActionResult {
        ok: bool,
        message: String,
    },
    BotAudit(Vec<BotAuditItem>),
    SchedulePreview {
        next: Vec<i64>,
        now: i64,
    },
    RemoteCatalogState(RemoteCatalogInfo),
    McpOAuthStart(McpOAuthStart),
    McpOAuthState(McpOAuthState),
    CliHistory {
        items: Vec<CliHistoryItem>,
        total: usize,
        truncated: bool,
    },
    CliImportResult {
        imported: Vec<CliImportedItem>,
        errors: Vec<String>,
    },
    ModelRequests(Vec<ModelRequestRecord>),
    SearchCount {
        total: i64,
        capped: bool,
    },
    ProjectFeatureConfig(ProjectFeatureConfigReply),
    WorkflowPolicies(Vec<WorkflowPolicy>),
    FeatureDetail(Box<FeatureDetailData>),
    Ok,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Capabilities {
    pub files: bool,
    #[serde(default)]
    pub write_files: bool,
    pub git: bool,
    #[serde(default)]
    pub git_updates: bool,
    #[serde(default)]
    pub git_write: bool,
    #[serde(default)]
    pub worktrees: bool,
    #[serde(default)]
    pub worktree_sessions: bool,
    pub terminal: bool,
    #[serde(default)]
    pub terminal_snapshots: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    pub protocol: String,
    pub discovered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<AgentState>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub session: String,
    pub kind: String,
    pub details: String,
    pub state: String,
    pub decision: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub kind: String,
    pub id: String,
    pub name: String,
    pub fingerprint: String,
    pub state: String,
    pub expires: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub directory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub agent: String,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeOption {
    pub id: String,
    pub name: String,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub agents: Vec<String>,
}

/// The host-owned root behind a project. Registered projects can be edited;
/// configured projects remain controlled by host.toml.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectLocation {
    pub root: String,
    pub available: bool,
    pub registered: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectAccess {
    pub read_files: bool,
    pub write_files: bool,
    pub git_read: bool,
    pub git_write: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    #[serde(default)]
    pub steerable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<Steering>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AgentQuestion>,
    #[serde(default, skip_serializing_if = "Progress::is_empty")]
    pub progress: Progress,
    pub session: String,
    pub prompt: String,
    pub output: String,
    pub state: String,
    pub error: Option<String>,
    pub approval: Option<String>,
    pub approval_details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryRef>,
}

/// Rewind controls and the one task currently available to restore.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RewindState {
    pub session: String,
    pub latest: Option<String>,
    pub redo: Option<Task>,
    pub depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeDirection {
    Undo,
    Redo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub id: String,
    pub task: Option<String>,
    pub path: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    /// 0 means the before side is active; 1 means the after side is active.
    pub side: u8,
    pub created: i64,
}

/// A file-only checkpoint never modifies the conversation or runs the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFiles {
    pub task: String,
    pub direction: FileChangeDirection,
    /// Counts differ if any of this turn's snapshots have expired.
    pub recorded: usize,
    pub retained: usize,
    pub files: Vec<TurnFile>,
    /// Only a complete, conflict-free checkpoint with changes may be submitted.
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFile {
    pub path: String,
    pub edits: usize,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub before_bytes: Option<usize>,
    pub after_bytes: Option<usize>,
    /// Unified text diff when available within the review budget.
    pub diff: Option<String>,
    pub conflict: Option<TurnFileConflict>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnFileConflict {
    Discontinuous,
    Modified,
    Missing,
    Exists,
    Unavailable,
}

/// Agent session permission mode, using Kettu's mode identifiers and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    Auto,
    Plan,
    FullAccess,
}

const PI_PERMISSION_MODES: [PermissionMode; 5] = [
    PermissionMode::Default,
    PermissionMode::AcceptEdits,
    PermissionMode::Auto,
    PermissionMode::Plan,
    PermissionMode::FullAccess,
];

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "accept-edits",
            Self::Auto => "auto",
            Self::Plan => "plan",
            Self::FullAccess => "full-access",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "accept-edits" => Some(Self::AcceptEdits),
            "auto" => Some(Self::Auto),
            "plan" => Some(Self::Plan),
            "full-access" => Some(Self::FullAccess),
            _ => None,
        }
    }

    /// Modes enforced end-to-end for this agent protocol. Agents without a
    /// native policy hook expose no mode option (matching Kettu hiding it).
    pub fn modes_for_protocol(protocol: &str) -> &'static [Self] {
        match protocol {
            "pi-rpc" => &PI_PERMISSION_MODES,
            _ => &[],
        }
    }

    /// Kettu's `DEFAULT_PI_MODE` for new interactive sessions. Legacy callers
    /// that omit `TurnOptions.permission_mode` keep Aster's asking `Default`.
    pub fn default_for_protocol(protocol: &str) -> Option<Self> {
        match protocol {
            "pi-rpc" => Some(Self::Auto),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TurnOptions {
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub permission_mode: Option<PermissionMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnModel {
    pub model: String,
    pub display_name: String,
    pub is_default: bool,
    pub default_reasoning_effort: Option<String>,
    pub reasoning_efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnChoices {
    pub agent: String,
    pub provider: String,
    pub protocol: String,
    pub models: Vec<TurnModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitInfo {
    pub agent: String,
    pub windows: Vec<RateLimitWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitWindow {
    pub window_duration_mins: Option<u32>,
    pub used_percent: u32,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub session: String,
    pub task: Option<String>,
    pub kind: String,
    pub text: String,
}

#[cfg(test)]
mod permission_mode_tests {
    use super::*;

    #[test]
    fn permission_mode_uses_kettu_ids_and_protocol_defaults() {
        for (mode, id) in [
            (PermissionMode::Default, "default"),
            (PermissionMode::AcceptEdits, "accept-edits"),
            (PermissionMode::Auto, "auto"),
            (PermissionMode::Plan, "plan"),
            (PermissionMode::FullAccess, "full-access"),
        ] {
            assert_eq!(mode.as_str(), id);
            assert_eq!(PermissionMode::parse(id), Some(mode));
            assert_eq!(serde_json::to_string(&mode).unwrap(), format!("\"{id}\""));
            assert_eq!(
                serde_json::from_str::<PermissionMode>(&format!("\"{id}\"")).unwrap(),
                mode
            );
        }
        assert_eq!(PermissionMode::parse("yolo"), None);
        assert_eq!(
            PermissionMode::default_for_protocol("pi-rpc"),
            Some(PermissionMode::Auto)
        );
        assert_eq!(PermissionMode::default_for_protocol("acp"), None);
        assert!(PermissionMode::modes_for_protocol("codex").is_empty());
        let legacy: TurnOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy, TurnOptions::default());
    }
}
