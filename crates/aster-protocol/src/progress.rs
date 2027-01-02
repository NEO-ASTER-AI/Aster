//! Sanitized, bounded projection of the latest plan and tool state. A host
//! never needs to expose a provider's raw object to render this information.
use serde::{Deserialize, Serialize};

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub plan: Vec<PlanStep>,
    pub tools: Vec<ToolActivity>,
    /// Ordered, per-turn thinking and detailed tool timeline. Persisted in
    /// `task_progress` snapshots and hydrated onto `Task.progress`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ProgressItem>,
    pub more_steps: bool,
    pub more_tools: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub more_items: bool,
}

impl Progress {
    pub fn is_empty(&self) -> bool {
        self.plan.is_empty() && self.tools.is_empty() && self.items.is_empty()
    }
    pub fn close(&mut self) {
        for step in &mut self.plan {
            step.state.close();
        }
        for tool in &mut self.tools {
            tool.state.close();
        }
        for item in &mut self.items {
            if let ProgressItem::Tool { state, .. } = item {
                state.close();
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProgressItem {
    Thinking {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed_ms: Option<u64>,
    },
    Text {
        text: String,
        #[serde(default)]
        msg_id: u64,
    },
    Tool {
        id: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        state: ActivityState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started: Option<i64>,
        updated: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityState {
    Pending,
    Running,
    Completed,
    Cancelled,
    Declined,
    Failed,
    #[serde(other)]
    Unconfirmed,
}
impl ActivityState {
    pub fn active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
    fn close(&mut self) {
        if self.active() {
            *self = Self::Unconfirmed;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub state: ActivityState,
    pub priority: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolActivity {
    pub id: String,
    pub kind: String,
    pub name: Option<String>,
    pub state: ActivityState,
    pub started: Option<i64>,
    pub updated: i64,
}
