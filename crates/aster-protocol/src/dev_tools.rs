use crate::SecretString;
use serde::{Deserialize, Serialize};

/// Default workspace for new project sessions on one host.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewSessionWorkspace {
    #[default]
    Local,
    Worktree,
    Remember,
}

/// Per-machine developer tool preferences stored by the host itself.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevToolsSettings {
    pub background_fetch: bool,
    pub new_session_workspace: NewSessionWorkspace,
    /// `None` places new worktrees beside each project (or uses the static host policy directory).
    pub worktree_root: Option<String>,
    /// `None` keeps the agent policy shell or the host managed default shell.
    pub shell_path: Option<String>,
    pub ctrl_copy_paste: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolProbe {
    pub found: bool,
    pub version: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GhState {
    #[default]
    NotInstalled,
    SignedOut,
    Ready,
    /// Transient probe failure (timeout or network); callers should offer a retry.
    Unavailable,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GhStatus {
    pub state: GhState,
    pub version: Option<String>,
    pub account: Option<String>,
    /// Credential source reported by gh, e.g. `keyring` or `GH_TOKEN`. Never a token value.
    pub token_source: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellCandidate {
    pub label: String,
    pub path: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevToolsStatus {
    pub settings: DevToolsSettings,
    pub git: ToolProbe,
    pub gh: GhStatus,
    pub default_shell: String,
    pub platform: String,
    pub can_edit: bool,
    pub can_login: bool,
    pub shell_candidates: Vec<ShellCandidate>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GhLoginKind {
    #[default]
    Idle,
    Starting,
    Waiting,
    Succeeded,
    Failed,
    Cancelled,
}

/// Public state of one `gh auth login` attempt on a host. Never carries tokens.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GhLoginState {
    pub kind: GhLoginKind,
    pub id: String,
    pub code: Option<String>,
    pub url: Option<String>,
    pub account: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DevToolAction {
    Status,
    Save {
        settings: DevToolsSettings,
    },
    LoginStart,
    LoginToken {
        token: SecretString,
    },
    LoginStatus {
        #[serde(default)]
        id: Option<String>,
    },
    LoginCancel,
    Logout {
        #[serde(default)]
        account: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_partial_deserialization() {
        let settings: DevToolsSettings =
            serde_json::from_str(r#"{"background_fetch":true}"#).unwrap();
        assert!(settings.background_fetch);
        assert_eq!(settings.new_session_workspace, NewSessionWorkspace::Local);
        assert!(settings.worktree_root.is_none());
        assert!(!settings.ctrl_copy_paste);
    }

    #[test]
    fn secret_token_is_redacted_in_action_debug() {
        let action = DevToolAction::LoginToken {
            token: SecretString::new("ghp_supersecretvalue"),
        };
        let debug = format!("{action:?}");
        assert!(!debug.contains("ghp_supersecretvalue"));
        assert!(debug.contains("***"));
    }
}
