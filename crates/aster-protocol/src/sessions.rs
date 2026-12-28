use super::Session;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchKind {
    Subagent,
    Side,
    Handoff,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Card {
    pub session: Session,
    pub parent: Option<String>,
    pub origin: String,
    pub state: String,
    pub queued: i64,
    pub pending: i64,
    pub turns: i64,
    pub paused: bool,
    pub updated: i64,
    pub preview: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hit {
    pub session: Session,
    pub task: Option<String>,
    pub source: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Usage {
    pub agent: String,
    pub provider: String,
    pub model: String,
    pub turns: i64,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notice {
    pub seq: i64,
    pub session: String,
    pub title: String,
    pub kind: String,
    pub created: i64,
    pub seen: bool,
}
