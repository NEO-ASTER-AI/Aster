mod access;
mod agents;
pub use agents::*;
mod context;
pub use context::*;
mod extensions;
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
    Inbox,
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
    Workspace {
        session: String,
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
    Rename {
        session: String,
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
    Cancel {
        id: String,
    },
    Decide {
        id: String,
        allow: bool,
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
    GitLog,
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
        projects: Vec<Project>,
    },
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
    Board(Vec<Card>),
    Catalog(Vec<Package>),
    Routines(Vec<Routine>),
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
    Inbox(Vec<Notice>),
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
        cursor: Option<(u16, u16)>,
        /// Terminal output and resize events through this sequence are reflected in the screen.
        after: i64,
        #[serde(default)]
        closed: bool,
    },
    Terminals(Vec<String>),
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memories: Vec<MemoryRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub session: String,
    pub task: Option<String>,
    pub kind: String,
    pub text: String,
}
