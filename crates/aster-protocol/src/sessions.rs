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
    #[serde(default)]
    pub active_workflows: i64,
    #[serde(default)]
    pub idle: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_task: Option<String>,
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

/// Real context-window occupancy reported by a driver. A missing `used` is
/// unknown, never zero.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
    pub limit: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<i64>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notice {
    pub seq: i64,
    pub session: String,
    pub title: String,
    pub kind: String,
    pub created: i64,
    pub seen: bool,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze_until: Option<i64>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn card_without_current_task_from_an_older_server_defaults_to_none() {
        let legacy = json!({
            "session": {
                "id": "session-1",
                "title": "Legacy session",
                "agent": "cli",
                "archived": false
            },
            "parent": null,
            "origin": "user",
            "state": "running",
            "queued": 0,
            "pending": 0,
            "turns": 1,
            "paused": false,
            "updated": 1,
            "preview": "working"
        });
        let card: Card = serde_json::from_value(legacy).unwrap();
        assert_eq!(card.current_task, None);
        assert_eq!(card.active_workflows, 0);
        assert_eq!(card.state, "running");
    }

    #[test]
    fn notice_without_waiting_from_an_older_server_defaults_to_false() {
        let legacy = json!({
            "seq": 7,
            "session": "session-1",
            "title": "Legacy session",
            "kind": "AgentQuestion",
            "created": 1,
            "seen": false
        });
        let notice: Notice = serde_json::from_value(legacy).unwrap();
        assert!(!notice.waiting);
        assert_eq!(notice.reference, None);
        assert_eq!(notice.version, None);
        assert_eq!(notice.snooze_until, None);
    }

    #[test]
    fn notice_round_trips_waiting() {
        let notice = Notice {
            seq: 7,
            session: "session-1".into(),
            title: "Current session".into(),
            kind: "AgentQuestion".into(),
            created: 1,
            seen: false,
            waiting: true,
            reference: Some("question-1".into()),
            version: None,
            snooze_until: Some(1_700_000_000),
        };
        let value = serde_json::to_value(&notice).unwrap();
        assert_eq!(value["waiting"], true);
        assert_eq!(value["reference"], "question-1");
        assert_eq!(value["snooze_until"], 1_700_000_000);
        let restored: Notice = serde_json::from_value(value).unwrap();
        assert!(restored.waiting);
        assert_eq!(restored.reference.as_deref(), Some("question-1"));
        assert_eq!(restored.snooze_until, Some(1_700_000_000));
    }

    #[test]
    fn card_round_trips_the_running_task_id() {
        let card = Card {
            session: Session {
                id: "session-1".into(),
                title: "Current session".into(),
                agent: "cli".into(),
                archived: false,
                project: None,
                worktree: None,
            },
            parent: None,
            origin: "user".into(),
            state: "running".into(),
            queued: 0,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: false,
            current_task: Some("task-1".into()),
            updated: 1,
            preview: "working".into(),
        };
        let value = serde_json::to_value(&card).unwrap();
        assert_eq!(value["current_task"], "task-1");
        let restored: Card = serde_json::from_value(value).unwrap();
        assert_eq!(restored.current_task.as_deref(), Some("task-1"));
    }

    #[test]
    fn context_usage_allows_unknown_used_and_extra_fields() {
        let context: ContextUsage = serde_json::from_value(json!({
            "limit": 128000,
            "futureField": "ignored"
        }))
        .unwrap();
        assert_eq!(
            context,
            ContextUsage {
                limit: 128_000,
                used: None,
                provider: String::new(),
                model: String::new(),
            }
        );
        let value = serde_json::to_value(&context).unwrap();
        assert_eq!(value["limit"], 128_000);
        assert!(
            value.get("used").is_none(),
            "unknown used must not become 0"
        );
        let restored: ContextUsage = serde_json::from_value(value).unwrap();
        assert_eq!(restored, context);
    }

    #[test]
    fn context_usage_round_trips_known_used_provider_and_model() {
        let context = ContextUsage {
            limit: 200_000,
            used: Some(26_000),
            provider: "fixture".into(),
            model: "model-a".into(),
        };
        let value = serde_json::to_value(&context).unwrap();
        assert_eq!(value["used"], 26_000);
        assert_eq!(value["provider"], "fixture");
        assert_eq!(value["model"], "model-a");
        let restored: ContextUsage = serde_json::from_value(value).unwrap();
        assert_eq!(restored, context);
    }
}
