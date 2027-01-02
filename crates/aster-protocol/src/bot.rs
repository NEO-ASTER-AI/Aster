//! Server-hosted Bot domain types shared by Desktop and Server.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotSettings {
    #[serde(default)]
    pub description: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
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
            description: String::new(),
            model: None,
            reasoning_effort: None,
            skill_names: Vec::new(),
            mcp_servers: Vec::new(),
            authorized_projects: Vec::new(),
            workspace_path: None,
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
        if self.description.chars().count() > 240 || self.description.chars().any(char::is_control)
        {
            return Err("简介须为不超过 240 字的单行文本".into());
        }
        if let Some(path) = &self.workspace_path {
            let path = path.trim();
            if path.is_empty() || path.chars().count() > 4096 || path.chars().any(char::is_control)
            {
                return Err("自定义工作区路径无效".into());
            }
        }
        let host = self.ssh_host.trim();
        if host.len() > 253
            || host.starts_with('-')
            || host.chars().any(|c| {
                !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
            })
        {
            return Err("SSH 主机格式无效，请填写主机名或 IP".into());
        }
        let user = self.ssh_user.trim();
        if user.len() > 64
            || user.starts_with('-')
            || user
                .chars()
                .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        {
            return Err("SSH 用户名格式无效".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct BotCreateOptions {
    pub handle: Option<String>,
    pub description: Option<String>,
    pub reasoning_effort: Option<String>,
    pub authorized_projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    pub ssh_host: String,
    pub ssh_user: String,
    pub ssh_port: u16,
}

impl Default for BotCreateOptions {
    fn default() -> Self {
        Self {
            handle: None,
            description: None,
            reasoning_effort: None,
            authorized_projects: Vec::new(),
            workspace_path: None,
            ssh_host: String::new(),
            ssh_user: String::new(),
            ssh_port: 22,
        }
    }
}

pub fn normalize_bot_handle(input: &str) -> String {
    input.trim().trim_start_matches('@').trim().to_lowercase()
}

pub fn bot_handle_valid(handle: &str) -> bool {
    let mut bytes = handle.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    handle.len() <= 32
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

pub fn bot_handle_from_name(name: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_') {
            slug.push(ch);
            dash = false;
        } else if !dash && !slug.is_empty() {
            slug.push('-');
            dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let candidate: String = trimmed.chars().take(32).collect();
    let candidate = candidate.trim_end_matches('-');
    if bot_handle_valid(candidate) {
        candidate.to_string()
    } else {
        "bot".into()
    }
}

pub fn bot_role_summary(role_md: &str) -> String {
    for raw in role_md.split('\n') {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let hashes = line.chars().take_while(|ch| *ch == '#').count();
        if (1..=6).contains(&hashes)
            && (line.len() == hashes
                || line
                    .as_bytes()
                    .get(hashes)
                    .is_some_and(u8::is_ascii_whitespace))
        {
            continue;
        }
        let compact: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
        let mut compact_chars = compact.chars();
        if compact.chars().count() >= 3
            && compact_chars.next().is_some_and(|first| {
                matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
            })
        {
            continue;
        }
        let mut text = line;
        loop {
            let next = text.trim_start();
            if let Some(rest) = next.strip_prefix('>') {
                text = rest;
                continue;
            }
            let bytes = next.as_bytes();
            if bytes.len() >= 2
                && matches!(bytes[0], b'-' | b'*' | b'+')
                && bytes[1].is_ascii_whitespace()
            {
                text = &next[2..];
                continue;
            }
            let digits = next.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0
                && let Some(rest) = next.get(digits..)
                && let mut rest_chars = rest.chars()
                && rest_chars.next().is_some_and(|ch| matches!(ch, '.' | ')'))
            {
                let after_punct = rest_chars.as_str();
                if after_punct.chars().next().is_some_and(char::is_whitespace) {
                    text = after_punct;
                    continue;
                }
            }
            text = next;
            break;
        }
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let end = text
            .char_indices()
            .find_map(|(index, ch)| match ch {
                '。' | '！' | '？' | '!' | '?' => Some(index + ch.len_utf8()),
                '.' if text[index + 1..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace) =>
                {
                    Some(index + 1)
                }
                _ => None,
            })
            .unwrap_or(text.len());
        let summary: String = text[..end]
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(240)
            .collect();
        return summary.trim().to_string();
    }
    String::new()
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<BotCreateOptions>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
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
    BrowseWorkspace {
        #[serde(default)]
        path: String,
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
pub struct BotWorkspaceDirEntry {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceBrowse {
    pub request: String,
    pub folder: String,
    pub home: String,
    pub parent: Option<String>,
    pub target: Option<String>,
    pub exact_dir: bool,
    pub entries: Vec<BotWorkspaceDirEntry>,
    pub truncated: bool,
    pub error: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_slug_and_validation_match_bot_handle_rules() {
        assert_eq!(bot_handle_from_name("PR Reviewer"), "pr-reviewer");
        assert_eq!(bot_handle_from_name("  研究员 "), "bot");
        assert_eq!(normalize_bot_handle(" @@My-Bot_1 "), "my-bot_1");
        assert!(bot_handle_valid("my-bot_1"));
        assert!(!bot_handle_valid("-bad"));
        assert!(!bot_handle_valid("MyBot"));
        assert!(!bot_handle_valid(&"a".repeat(33)));
    }

    #[test]
    fn role_summary_skips_markdown_noise_and_stops_at_first_sentence() {
        let role = "# 审查官\n\n---\n- 只读审查代码，按严重程度汇报。后续细节略。\n\n第二段";
        assert_eq!(bot_role_summary(role), "只读审查代码，按严重程度汇报。");
        assert_eq!(
            bot_role_summary("1. First sentence. Next sentence"),
            "First sentence."
        );
        assert_eq!(
            bot_role_summary("## 只有标题\n> 引用内容! 下一句"),
            "引用内容!"
        );
        assert_eq!(bot_role_summary("-\t审查\t代码。"), "审查 代码。");
    }

    #[test]
    fn legacy_create_wire_payload_defaults_options_and_new_settings_fields() {
        let action: BotAction = serde_json::from_value(serde_json::json!({
            "op": "create",
            "name": "测试",
            "role_md": "职责",
            "agent": "pi"
        }))
        .unwrap();
        assert!(matches!(action, BotAction::Create { options: None, .. }));
        assert_eq!(BotSettings::default().description, "");
        assert_eq!(BotSettings::default().workspace_path, None);
        let browse: BotAction = serde_json::from_value(serde_json::json!({
            "op": "browse_workspace"
        }))
        .unwrap();
        assert!(matches!(browse, BotAction::BrowseWorkspace { ref path } if path.is_empty()));
        let mut custom = BotSettings {
            workspace_path: Some("/srv/bot".to_string()),
            ..Default::default()
        };
        assert!(custom.validate().is_ok());
        custom.workspace_path = Some("   ".to_string());
        assert!(custom.validate().is_err());
        custom.workspace_path = Some("/srv/bad\npath".to_string());
        assert!(custom.validate().is_err());
        let mut settings = BotSettings {
            ssh_host: "-oProxyCommand=evil".into(),
            ..Default::default()
        };
        assert!(settings.validate().is_err());
        settings.ssh_host = "example.internal".into();
        settings.ssh_user = "dev".into();
        assert!(settings.validate().is_ok());
    }
}
