//! Server-hosted Bot domain types shared by Desktop and Server.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub authorized_projects: Vec<String>,
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_true")]
    pub show_in_projects: bool,
    #[serde(default)]
    pub webhook_enabled: bool,
    #[serde(default)]
    pub private_bot: bool,
    #[serde(default = "default_true")]
    pub allow_peer_delegation: bool,
    #[serde(default = "default_true")]
    pub notify_waiting: bool,
    #[serde(default = "default_true")]
    pub notify_done: bool,
    #[serde(default)]
    pub notify_failed: bool,
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
    #[serde(default = "default_max_daily")]
    pub max_daily: u32,
    #[serde(default = "default_time_limit")]
    pub session_time_limit_secs: u32,
    #[serde(default)]
    pub primary_host: String,
    #[serde(default)]
    pub local_only: bool,
}

fn default_ssh_port() -> u16 {
    22
}
fn default_true() -> bool {
    true
}
fn default_max_concurrent() -> u32 {
    2
}
fn default_max_daily() -> u32 {
    50
}
fn default_time_limit() -> u32 {
    600
}

impl Default for BotSettings {
    fn default() -> Self {
        Self {
            model: None,
            reasoning_effort: None,
            skill_names: Vec::new(),
            mcp_servers: Vec::new(),
            authorized_projects: Vec::new(),
            ssh_host: String::new(),
            ssh_user: String::new(),
            ssh_port: 22,
            show_in_projects: true,
            webhook_enabled: false,
            private_bot: false,
            allow_peer_delegation: true,
            notify_waiting: true,
            notify_done: true,
            notify_failed: false,
            max_concurrent: 2,
            max_daily: 50,
            session_time_limit_secs: 600,
            primary_host: String::new(),
            local_only: false,
        }
    }
}

impl BotSettings {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=64).contains(&self.max_concurrent) {
            return Err("同时在做上限须在 1..=64 之间".into());
        }
        if !(1..=100_000).contains(&self.max_daily) {
            return Err("每日任务上限须在 1..=100000 之间".into());
        }
        if self.session_time_limit_secs != 0
            && !(30..=86_400).contains(&self.session_time_limit_secs)
        {
            return Err("会话时限须为 0（不限）或 30..=86400 秒".into());
        }
        if !(1..=65_535).contains(&self.ssh_port) {
            return Err("SSH 端口无效".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BotAction {
    List,
    Get {
        id: String,
    },
    Create {
        name: String,
        role_md: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
    },
    Update {
        id: String,
        name: String,
        role_md: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<String>,
    },
    SaveSettings {
        id: String,
        settings: BotSettings,
    },
    SetAgent {
        id: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<String>,
    },
    Delete {
        id: String,
    },
    SetStatus {
        id: String,
        paused: bool,
    },
    Send {
        id: String,
        text: String,
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    NewSession {
        id: String,
        title: String,
    },
    Sessions {
        id: String,
    },
    Tasks {
        id: String,
    },
    MemoryList {
        id: String,
    },
    MemorySave {
        id: String,
        key: String,
        body: String,
    },
    MemoryRemove {
        id: String,
        memory_id: String,
    },
    MemoryUndo {
        id: String,
        memory_id: String,
    },
    Files {
        id: String,
    },
    FileRead {
        id: String,
        path: String,
    },
    Webhook {
        id: String,
        enabled: bool,
        rotate: bool,
    },
    TestSsh {
        id: String,
    },
    Export {
        id: String,
    },
    AuditLog {
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSummary {
    pub id: String,
    pub name: String,
    pub alias: String,
    pub avatar: String,
    pub agent: String,
    pub model: Option<String>,
    pub status: String,
    pub workspace: String,
    pub session_count: i64,
    pub task_count: i64,
    pub running_count: i64,
    pub updated: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BotDetail {
    pub bot: BotSummary,
    pub role_md: String,
    pub settings: BotSettings,
    pub created: i64,
    pub webhook_enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSessionItem {
    pub session: String,
    pub title: String,
    pub kind: String,
    pub created: i64,
    pub last_state: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotRunItem {
    pub id: String,
    pub session: String,
    pub task: String,
    pub source: String,
    pub prompt: String,
    pub created: i64,
    pub state: String,
    pub output: String,
    pub error: Option<String>,
    pub duration_secs: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemoryItem {
    pub id: String,
    pub key: String,
    pub body: String,
    pub revision: i64,
    pub updated: i64,
    pub can_undo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotFileItem {
    pub path: String,
    pub size: u64,
    pub modified: i64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAuditItem {
    pub action: String,
    pub target: String,
    pub created: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotTextResult {
    pub text: String,
}
