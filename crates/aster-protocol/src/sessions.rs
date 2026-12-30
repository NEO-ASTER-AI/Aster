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
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub questions: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_run: Option<String>,
    #[serde(default)]
    pub artifacts: i64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
}

/// Daily UTC buckets are contiguous, including days on which no model reported usage.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UsageDay {
    pub date: String,
    pub turns: i64,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UsageReport {
    pub session: Option<String>,
    pub days: u16,
    pub rows: Vec<Usage>,
    pub timeline: Vec<UsageDay>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Steering {
    pub id: String,
    pub text: String,
    pub state: String,
}

/// Acknowledgements from the extension are distinct from queue submission.
#[derive(Clone, Copy, Debug)]
pub enum SteeringOutcome {
    Injected,
    PromptRequired,
    Rejected,
    Unknown,
}

impl SteeringOutcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Injected => "injected",
            Self::PromptRequired => "prompt_required",
            Self::Rejected => "rejected",
            Self::Unknown => "unknown",
        }
    }
}
