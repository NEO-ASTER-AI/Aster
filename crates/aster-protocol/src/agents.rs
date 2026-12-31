use serde::{Deserialize, Serialize};

/// Server jobs are spawned on demand. Enabling does not pre-spawn a process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentAction {
    /// Let the active turns finish but hold new work.
    Drain,
    Resume,
    /// Interrupt only the exact set of turns confirmed by the caller.
    Stop {
        active: Vec<String>,
    },
    /// Interrupt the confirmed turns and clear external conversation handles.
    Restart {
        active: Vec<String>,
    },
    /// None inherits the server worker count.
    Limit {
        concurrency: Option<u16>,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentState {
    pub revision: i64,
    pub enabled: bool,
    pub concurrency: Option<u16>,
    pub workers: u16,
    pub sessions: i64,
    pub queued: i64,
    pub active: Vec<String>,
    pub cancelling: i64,
    pub approvals: i64,
}

impl AgentState {
    pub fn effective_limit(&self) -> u16 {
        self.concurrency.unwrap_or(self.workers).min(self.workers)
    }
}

/// Static harness metadata plus the most recent local directory scan. Pi is
/// exposed with a basic-text profile while a full JSON/RPC adapter is pending.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessInfo {
    pub id: String,
    pub label: String,
    pub command: String,
    pub protocol: String,
    pub provider: String,
    pub supported: bool,
    pub installed: bool,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub install_hint: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_info_roundtrips_legacy_defaults() {
        let legacy = serde_json::json!({
            "id": "pi",
            "label": "Pi",
            "command": "pi",
            "protocol": "text",
            "provider": "Pi",
            "supported": true,
            "installed": false
        });
        let info: HarnessInfo = serde_json::from_value(legacy).unwrap();
        assert_eq!(info.id, "pi");
        assert!(!info.installed);
        assert_eq!(info.version, "");
        assert_eq!(info.path, "");
        assert_eq!(info.install_hint, "");
    }
}
