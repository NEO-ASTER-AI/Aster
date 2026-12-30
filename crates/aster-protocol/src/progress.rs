//! Sanitized, bounded projection of the latest plan and tool state. A host
//! never needs to expose a provider's raw object to render this information.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub plan: Vec<PlanStep>,
    pub tools: Vec<ToolActivity>,
    pub more_steps: bool,
    pub more_tools: bool,
}

impl Progress {
    pub fn is_empty(&self) -> bool {
        self.plan.is_empty() && self.tools.is_empty()
    }
    pub fn close(&mut self) {
        for step in &mut self.plan {
            step.state.close();
        }
        for tool in &mut self.tools {
            tool.state.close();
        }
    }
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
