use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    Status,
    Sessions,
    Workspace {
        session: String,
        action: WorkspaceAction,
    },
    Create {
        title: String,
        agent: String,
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
    GitStatus,
    GitDiff {
        staged: bool,
    },
    GitBranches,
    Worktrees,
    Terminals,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Reply {
    Status {
        version: String,
        agents: Vec<String>,
        #[serde(default)]
        access: std::collections::BTreeMap<String, Capabilities>,
        #[serde(default)]
        agent_details: Vec<AgentInfo>,
    },
    Approval(Approval),
    Approvals(Vec<Approval>),
    Devices(Vec<Device>),
    Device(Device),
    Pairing {
        device: Device,
        code: String,
    },
    Sessions(Vec<Session>),
    Session(Session),
    Task(Task),
    History(Vec<Task>),
    Events(Vec<Event>),
    Files(Vec<FileEntry>),
    Text(String),
    Terminal(String),
    Terminals(Vec<String>),
    Ok,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct Capabilities {
    pub files: bool,
    #[serde(default)]
    pub write_files: bool,
    pub git: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    pub protocol: String,
    pub discovered: bool,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub session: String,
    pub prompt: String,
    pub output: String,
    pub state: String,
    pub error: Option<String>,
    pub approval: Option<String>,
    pub approval_details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub session: String,
    pub task: Option<String>,
    pub kind: String,
    pub text: String,
}
