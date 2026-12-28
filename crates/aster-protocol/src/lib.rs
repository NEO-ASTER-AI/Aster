use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    Status,
    Sessions,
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
    Events {
        session: Option<String>,
        after: i64,
        #[serde(default)]
        wait_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Reply {
    Status {
        version: String,
        agents: Vec<String>,
    },
    Sessions(Vec<Session>),
    Session(Session),
    Task(Task),
    History(Vec<Task>),
    Events(Vec<Event>),
    Ok,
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
