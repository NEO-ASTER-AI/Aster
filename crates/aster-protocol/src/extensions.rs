use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Skill {
    pub name: String,
    pub version: u32,
    pub description: String,
    pub instructions: String,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    BuiltIn,
    #[default]
    Server,
    Installed,
    Remote,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Package {
    pub skill: Skill,
    pub installed: Option<u32>,
    pub digest: String,
    #[serde(default)]
    pub source: PackageSource,
    #[serde(default)]
    pub category: String,
    #[serde(default = "default_catalog_match")]
    pub installed_matches_catalog: bool,
}
fn default_catalog_match() -> bool {
    true
}
/// Five-mode schedule specification. Weekly days use 0=Sunday..6=Saturday.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleSpec {
    /// Run once at the given Unix epoch second (must be in the future).
    Once {
        at: i64,
    },
    Interval {
        seconds: u32,
    },
    /// `HH:MM` 24-hour local time.
    Daily {
        time: String,
    },
    /// `days` in 0..=6 (0=Sunday) and local `HH:MM`.
    Weekly {
        days: Vec<u8>,
        time: String,
    },
    /// Standard five-field cron: minute hour day-of-month month day-of-week.
    Cron {
        expr: String,
    },
}

impl Default for ScheduleSpec {
    fn default() -> Self {
        Self::Interval { seconds: 3600 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub session: String,
    pub prompt: String,
    pub seconds: u32,
    pub enabled: bool,
    pub next: Option<i64>,
    pub last_task: Option<String>,
    pub last_state: Option<String>,
    pub webhook: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpService {
    pub name: String,
    pub transport: String,
    pub origin: String,
    pub protocol: String,
    pub authenticated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub schema: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExtensionAction {
    Catalog,
    ImportLocalSkill {
        skill: Skill,
        digest: String,
    },
    Install {
        name: String,
        digest: String,
    },
    Uninstall {
        name: String,
    },
    UpdateRoutine {
        id: String,
        name: String,
        session: String,
        prompt: String,
        seconds: u32,
    },
    UseSkill {
        name: String,
        session: String,
        input: String,
        request_id: String,
    },
    Routines,
    RoutineRuns {
        id: String,
    },
    Create {
        name: String,
        session: String,
        prompt: String,
        seconds: u32,
    },
    Enable {
        id: String,
        enabled: bool,
    },
    Remove {
        id: String,
    },
    Trigger {
        id: String,
        request_id: String,
    },
    Webhook {
        id: String,
        enabled: bool,
    },
    Servers,
    Services,
    AddServer {
        name: String,
        endpoint: McpEndpointInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<SecretString>,
    },
    RemoveServer {
        name: String,
    },
    AddServerAdvanced {
        name: String,
        endpoint: McpEndpointInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secret: Option<SecretString>,
        #[serde(default)]
        extra_headers: Vec<(String, SecretString)>,
        #[serde(default)]
        extra_env: Vec<(String, SecretString)>,
    },
    StartMcpOAuth {
        name: String,
        url: String,
    },
    CompleteMcpOAuth {
        name: String,
        url: String,
        callback_url: String,
    },
    McpOAuthStatus {
        name: String,
    },
    SaveRoutine {
        id: Option<String>,
        name: String,
        session: String,
        prompt: String,
        schedule: ScheduleSpec,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<String>,
    },
    PreviewSchedule {
        schedule: ScheduleSpec,
    },
    SetRemoteCatalog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        enabled: bool,
    },
    SyncRemoteCatalog,
    RemoteCatalogStatus,
    ScanCliHistory {
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_root: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        limit: u32,
        offset: u32,
    },
    ImportCliHistory {
        items: Vec<CliImportItem>,
    },
    ModelRequests {
        session: String,
        limit: u32,
    },
    SearchCount {
        query: String,
        #[serde(default)]
        archived: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    GetProjectConfig {
        project: String,
    },
    SaveProjectConfig {
        project: String,
        expected_updated: i64,
        config: ProjectFeatureConfig,
    },
    Tools {
        server: String,
    },
    Invoke {
        server: String,
        tool: String,
        arguments: serde_json::Value,
        session: String,
    },
    Result {
        approval: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRun {
    pub request_id: String,
    pub task: String,
    pub session: String,
    pub source: String,
    pub created: i64,
    pub state: String,
    #[serde(default)]
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCatalogInfo {
    pub url: Option<String>,
    pub enabled: bool,
    pub last_sync: Option<i64>,
    pub error: Option<String>,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthStart {
    pub name: String,
    pub auth_url: String,
    pub state: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthState {
    pub name: String,
    pub state: String,
    pub completed: bool,
    pub error: Option<String>,
    pub authenticated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliHistoryItem {
    pub source: String,
    pub path: String,
    pub external_id: String,
    pub cwd: String,
    pub title: String,
    pub updated: i64,
    pub message_count: u32,
    pub turns: u32,
    pub first_prompt: String,
    pub last_reply: String,
    pub preview: String,
    pub native_supported: bool,
    pub native_reason: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliImportItem {
    pub source: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub native: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CliImportedItem {
    pub session: crate::Session,
    pub native_bound: bool,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRequestRecord {
    pub id: String,
    pub session: String,
    pub task: Option<String>,
    pub granularity: String,
    pub provider: String,
    pub model: String,
    pub status: String,
    pub http_status: Option<u16>,
    pub duration_ms: Option<i64>,
    pub input: Option<i64>,
    pub cached: Option<i64>,
    pub output: Option<i64>,
    pub reasoning: Option<i64>,
    pub system_prompt: Option<String>,
    pub messages_json: Option<String>,
    pub tools_json: Option<String>,
    pub error: Option<String>,
    pub created: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeTemplate {
    pub branch_template: String,
    pub copy_files: Vec<String>,
    pub init_command: String,
    pub wait_init: bool,
    /// Per-project override for the host default workspace; `None` inherits the host setting.
    #[serde(default)]
    pub new_session_workspace: Option<crate::NewSessionWorkspace>,
}

impl Default for WorktreeTemplate {
    fn default() -> Self {
        Self {
            branch_template: "aster/{slug}".into(),
            copy_files: Vec::new(),
            init_command: String::new(),
            wait_init: true,
            new_session_workspace: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProjectFeatureConfig {
    pub extra_roots: Vec<String>,
    pub skill_names: Vec<String>,
    pub skills_restricted: bool,
    pub mcp_servers: Vec<String>,
    pub mcp_restricted: bool,
    pub worktree: WorktreeTemplate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFeatureConfigReply {
    pub project: String,
    pub updated: i64,
    pub config: ProjectFeatureConfig,
}

/// Bearer token carried in an authenticated RPC. Never printed by Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(\"***\")")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpEndpointInput {
    Http { url: String },
    Stdio { command: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookRequest {
    pub request_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_admin_actions_serialize_tags_and_redact_secret_in_debug() {
        let action = ExtensionAction::AddServer {
            name: "demo".into(),
            endpoint: McpEndpointInput::Http {
                url: "https://mcp.example.com/mcp".into(),
            },
            secret: Some(SecretString::new("tok_super_private_123")),
        };
        let debug = format!("{action:?}");
        assert!(!debug.contains("tok_super_private_123"));
        assert!(debug.contains("***"));
        let json = serde_json::to_string(&action).unwrap();
        assert!(json.contains("\"op\":\"add_server\""));
        assert!(json.contains("\"transport\":\"http\""));
        let back: ExtensionAction = serde_json::from_str(&json).unwrap();
        assert_eq!(
            serde_json::to_value(&back).unwrap(),
            serde_json::to_value(&action).unwrap()
        );
        let stdio = ExtensionAction::AddServer {
            name: "local".into(),
            endpoint: McpEndpointInput::Stdio {
                command: "/usr/bin/python3 mcp.py".into(),
            },
            secret: None,
        };
        let j2 = serde_json::to_string(&stdio).unwrap();
        assert!(j2.contains("\"transport\":\"stdio\"") && !j2.contains("secret"));
        let rr = ExtensionAction::RoutineRuns { id: "r1".into() };
        assert!(
            serde_json::to_string(&rr)
                .unwrap()
                .contains("\"op\":\"routine_runs\"")
        );
    }

    #[test]
    fn packages_from_older_servers_keep_deserializing() {
        let package: Package = serde_json::from_str(
            r#"{"skill":{"name":"legacy","version":2,"description":"desc","instructions":"do"},"installed":null,"digest":"abc"}"#,
        )
        .unwrap();
        assert_eq!(package.source, PackageSource::Server);
        assert!(package.category.is_empty());
        assert!(package.installed_matches_catalog);
    }
}
