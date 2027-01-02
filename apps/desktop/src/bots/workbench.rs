use super::*;
use aster_protocol::{
    BotAction, BotAuditItem, BotDetail, BotFileItem, BotMemoryItem, BotRunItem, BotSessionItem,
    BotSettings, BotSummary, Call, Reply,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{CursorIcon, FileDialog};
use sha2::{Digest, Sha256};
use std::{
    path::{Path as FsPath, PathBuf},
    time::{Duration, Instant},
};

pub(crate) struct Workbench {
    pub(crate) bots: Vec<BotSummary>,
    pub(crate) selected: Option<String>,
    pub(crate) detail: Option<BotDetail>,
    pub(crate) sessions: Vec<BotSessionItem>,
    pub(crate) tasks: Vec<BotRunItem>,
    pub(crate) memories: Vec<BotMemoryItem>,
    pub(crate) files: Vec<BotFileItem>,
    pub(crate) file_preview: String,
    pub(crate) file_preview_path: String,
    pub(crate) file_message: String,
    pub(crate) audit: Vec<BotAuditItem>,
    pub(crate) routines: Vec<aster_protocol::Routine>,
    pub(crate) webhook_key: Option<String>,
    pub(crate) webhook_message: String,
    pub(crate) creating: bool,
    pub(crate) new_name: String,
    pub(crate) new_role: String,
    pub(crate) new_agent: String,
    pub(crate) new_model: String,
    pub(crate) new_handle: String,
    pub(crate) new_handle_touched: bool,
    pub(crate) new_name_touched: bool,
    pub(crate) new_description: String,
    pub(crate) new_description_edited: bool,
    pub(crate) new_effort: String,
    pub(crate) new_avatar: String,
    pub(crate) new_avatar_touched: bool,
    pub(crate) new_workspace_custom: bool,
    pub(crate) new_workspace_path: String,
    pub(crate) workspace_picker: Option<super::workspace_picker::WorkspacePicker>,
    pub(crate) new_authorized_projects: Vec<String>,
    pub(crate) new_projects_open: bool,
    pub(crate) new_project_filter: String,
    pub(crate) new_ssh_open: bool,
    pub(crate) new_ssh_host: String,
    pub(crate) new_ssh_user: String,
    pub(crate) new_ssh_port: String,
    pub(crate) create_pending: bool,
    pub(crate) create_error: String,
    pub(crate) send_text: String,
    pub(crate) send_session: Option<String>,
    pub(crate) new_session_project: Option<String>,
    pub(crate) select_new_session: bool,
    pub(crate) active_tab: u8,
    pub(crate) memory_key: String,
    pub(crate) memory_body: String,
    pub(crate) memory_message: String,
    pub(crate) page: u8,
    pub(crate) settings_section: u8,
    pub(crate) identity_name: String,
    pub(crate) identity_role: String,
    pub(crate) identity_avatar: String,
    pub(crate) agent_name: String,
    pub(crate) agent_model: String,
    pub(crate) agent_effort: String,
    pub(crate) settings_draft: BotSettings,
    pub(crate) settings_message: String,
    pub(crate) ssh_result: String,
    pub(crate) ssh_port_input: String,
    pub(crate) max_concurrent_input: String,
    pub(crate) max_daily_input: String,
    pub(crate) time_limit_input: String,
    pub(crate) limits_error: String,
    pub(crate) routine_name: String,
    pub(crate) routine_seconds: String,
    pub(crate) routine_prompt: String,
    pub(crate) routine_message: String,
    pub(crate) export_before_delete: bool,
    pub(crate) save_path: String,
    pub(crate) save_path_bot: Option<String>,
    pub(crate) pending_export_delete: Option<(String, PathBuf)>,
    pub(crate) delete_confirm: bool,
    pub(crate) delete_error: String,
    pub(crate) requested_list: bool,
    pub(crate) requested_for: Option<String>,
    pub(crate) routines_requested_for: Option<String>,
    pub(crate) catalog_requested: bool,
    pub(crate) services_requested: bool,
    pub(crate) audit_requested_for: Option<String>,
    pub(crate) pending_file_read: Option<String>,
    pub(crate) pending_ssh: bool,
    pub(crate) pending_delete: bool,
    pub(crate) last_tasks_refresh: Option<Instant>,
    pub(crate) skill_manual: String,
}

impl Default for Workbench {
    fn default() -> Self {
        Self {
            bots: Vec::new(),
            selected: None,
            detail: None,
            sessions: Vec::new(),
            tasks: Vec::new(),
            memories: Vec::new(),
            files: Vec::new(),
            file_preview: String::new(),
            file_preview_path: String::new(),
            file_message: String::new(),
            audit: Vec::new(),
            routines: Vec::new(),
            webhook_key: None,
            webhook_message: String::new(),
            creating: false,
            new_name: String::new(),
            new_role: String::new(),
            new_agent: String::new(),
            new_model: String::new(),
            new_handle: String::new(),
            new_handle_touched: false,
            new_name_touched: false,
            new_description: String::new(),
            new_description_edited: false,
            new_effort: String::new(),
            new_avatar: "🦉".into(),
            new_avatar_touched: false,
            new_workspace_custom: false,
            new_workspace_path: String::new(),
            workspace_picker: None,
            new_authorized_projects: Vec::new(),
            new_projects_open: false,
            new_project_filter: String::new(),
            new_ssh_open: false,
            new_ssh_host: String::new(),
            new_ssh_user: String::new(),
            new_ssh_port: "22".into(),
            create_pending: false,
            create_error: String::new(),
            send_text: String::new(),
            send_session: None,
            new_session_project: None,
            select_new_session: false,
            active_tab: 0,
            memory_key: String::new(),
            memory_body: String::new(),
            memory_message: String::new(),
            page: 0,
            settings_section: 0,
            identity_name: String::new(),
            identity_role: String::new(),
            identity_avatar: String::new(),
            agent_name: String::new(),
            agent_model: String::new(),
            agent_effort: String::new(),
            settings_draft: BotSettings::default(),
            settings_message: String::new(),
            ssh_result: String::new(),
            ssh_port_input: "22".into(),
            max_concurrent_input: "2".into(),
            max_daily_input: "50".into(),
            time_limit_input: "600".into(),
            limits_error: String::new(),
            routine_name: String::new(),
            routine_seconds: "3600".into(),
            routine_prompt: String::new(),
            routine_message: String::new(),
            export_before_delete: true,
            save_path: String::new(),
            save_path_bot: None,
            pending_export_delete: None,
            delete_confirm: false,
            delete_error: String::new(),
            requested_list: false,
            requested_for: None,
            routines_requested_for: None,
            catalog_requested: false,
            services_requested: false,
            audit_requested_for: None,
            pending_file_read: None,
            pending_ssh: false,
            pending_delete: false,
            last_tasks_refresh: None,
            skill_manual: String::new(),
        }
    }
}

pub(super) fn custom_workspace_input_issue(value: &str) -> Option<String> {
    let path = value.trim();
    if path.is_empty() {
        return Some("请填写或选择自定义工作区目录".into());
    }
    if path.chars().count() > 4096 || path.chars().any(char::is_control) {
        return Some("自定义工作区路径无效".into());
    }
    let bytes = path.as_bytes();
    let absolute = bytes.first() == Some(&0x2f)
        || (bytes.len() >= 2 && bytes[0] == 0x5c && bytes[1] == 0x5c)
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], 0x2f | 0x5c));
    if !absolute {
        return Some("自定义工作区须填写 Bot 所在电脑上的绝对路径".into());
    }
    None
}

pub(super) fn current_hostname() -> String {
    if let Ok(value) = std::env::var("HOSTNAME")
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    if let Ok(value) = std::fs::read_to_string("/etc/hostname")
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    "localhost".into()
}

impl Workbench {
    pub(super) fn reset_create_draft(&mut self, default_agent: String) {
        let fresh = Self {
            new_agent: default_agent,
            ..Self::default()
        };
        self.new_name = fresh.new_name;
        self.new_role = fresh.new_role;
        self.new_agent = fresh.new_agent;
        self.new_model = fresh.new_model;
        self.new_handle = fresh.new_handle;
        self.new_handle_touched = false;
        self.new_name_touched = false;
        self.new_description = fresh.new_description;
        self.new_description_edited = false;
        self.new_effort = fresh.new_effort;
        self.new_avatar = fresh.new_avatar;
        self.new_avatar_touched = false;
        self.new_workspace_custom = fresh.new_workspace_custom;
        self.new_workspace_path = fresh.new_workspace_path;
        self.workspace_picker = None;
        self.new_authorized_projects = fresh.new_authorized_projects;
        self.new_projects_open = false;
        self.new_project_filter = fresh.new_project_filter;
        self.new_ssh_open = false;
        self.new_ssh_host = fresh.new_ssh_host;
        self.new_ssh_user = fresh.new_ssh_user;
        self.new_ssh_port = fresh.new_ssh_port;
        self.create_pending = false;
        self.create_error.clear();
    }
}

/// The side of the avatar glyph's ink inside the 56px avatar tile.
const AVATAR_INK: u32 = 48;

const AVATAR_PRESETS: [(&str, &str); 12] = [
    ("鲸鱼", "🐳"),
    ("狐狸", "🦊"),
    ("大象", "🐘"),
    ("企鹅", "🐧"),
    ("兔子", "🐰"),
    ("小熊", "🐻"),
    ("猫头鹰", "🦉"),
    ("狮子", "🦁"),
    ("乌龟", "🐢"),
    ("蜗牛", "🐌"),
    ("蝙蝠", "🦇"),
    ("小羊", "🐑"),
];

const BOT_EXAMPLES: [(&str, &str, &str, &str); 3] = [
    (
        "研发管家",
        "你是我的研发管家。\n\n- 把需求拆解为边界清晰的工作会话，明确目标、约束和验收标准。\n- 优先复用现有实现，重大改动后安排独立审查。\n- 汇报简明扼要，遇到风险或阻塞第一时间说明。",
        "🐘",
        "dev-manager",
    ),
    (
        "PR 审查官",
        "你是严格的只读 PR 审查官。\n\n- 重点检查逻辑正确性、并发竞态、安全隐患与测试覆盖。\n- 按严重程度分组汇报，并给出精确文件路径与复现依据。\n- 未经明确要求不修改文件。",
        "🦊",
        "pr-reviewer",
    ),
    (
        "CI 值班员",
        "你是我的 CI 值班员。\n\n- 复现并定位构建或测试失败的原因，坚持先复现再修补。\n- 只做最小必要修改，并附带相关回归测试。\n- 如实区分已验证结果和未确认假设。",
        "🐧",
        "ci-oncall",
    ),
];

fn avatar_glyph(avatar: &str, name: &str) -> String {
    let avatar = avatar.trim();
    if !avatar.is_empty() {
        return avatar.to_string();
    }
    name.trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_else(|| "B".into())
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn truncated(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        format!("{}…", value.chars().take(max).collect::<String>())
    }
}

pub(super) fn format_time(epoch: i64) -> String {
    if epoch <= 0 {
        return "—".into();
    }
    // Local display without pulling in a date crate: show UTC date-time.
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub(crate) fn write_export_verified(
    base64: &str,
    sha256: &str,
    save_to: &FsPath,
) -> Result<(), String> {
    let bytes = STANDARD
        .decode(base64)
        .map_err(|error| format!("导出内容解码失败：{error}"))?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(sha256) {
        return Err("导出内容校验失败（sha256 不匹配）".into());
    }
    let parent = save_to
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| FsPath::new("."));
    if !parent.is_dir() {
        return Err(format!("保存目录不存在：{}", parent.display()));
    }
    let file_name = save_to
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "请填写有效的保存路径".to_string())?;
    let temp = parent.join(format!(".{file_name}.tmp-{}", Uuid::new_v4()));
    std::fs::write(&temp, &bytes).map_err(|error| format!("写入导出文件失败：{error}"))?;
    if let Err(error) = std::fs::rename(&temp, save_to) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("保存导出文件失败：{error}"));
    }
    Ok(())
}

fn status_label(status: &str) -> &'static str {
    if status == "active" {
        "运行中"
    } else {
        "已暂停"
    }
}

impl Desktop {
    pub(crate) fn bots_select_server_bot(&mut self, id: String) {
        let mut calls = Vec::new();
        self.bots.server.selected = Some(id.clone());
        self.bots.server.page = 0;
        self.bots.server.creating = false;
        self.bots.server.active_tab = 0;
        self.bots.server.file_preview.clear();
        self.bots.server.file_preview_path.clear();
        self.bots.server.file_message.clear();
        self.bots.server.webhook_key = None;
        self.bots.server.webhook_message.clear();
        self.bots.server.settings_message.clear();
        self.bots.server.ssh_result.clear();
        self.bots.server.limits_error.clear();
        self.bots.server.delete_confirm = false;
        self.bots.server.delete_error.clear();
        self.bots.server.send_session = None;
        self.bots.server.new_session_project = None;
        self.bots.server.select_new_session = false;
        self.bots.server.routines_requested_for = None;
        self.bots.server.audit_requested_for = None;
        self.bots.server.last_tasks_refresh = Some(Instant::now());
        if self.bots.server.save_path_bot.as_deref() != Some(id.as_str())
            && let Some(bot) = self.bots.server.bots.iter().find(|bot| bot.id == id)
        {
            self.bots.server.save_path = format!("/tmp/{}.zip", bot.alias);
            self.bots.server.save_path_bot = Some(id.clone());
        }
        calls.push(Call::Bot {
            action: BotAction::Get { id: id.clone() },
        });
        calls.push(Call::Bot {
            action: BotAction::Tasks { id: id.clone() },
        });
        calls.push(Call::Bot {
            action: BotAction::Sessions { id: id.clone() },
        });
        calls.push(Call::Bot {
            action: BotAction::MemoryList { id: id.clone() },
        });
        calls.push(Call::Bot {
            action: BotAction::Files { id },
        });
        self.bots.server.requested_for = self.bots.server.selected.clone();
        for call in calls {
            self.run(call);
        }
    }

    fn apply_bot_detail(&mut self, detail: &BotDetail) {
        if let Some(index) = self
            .bots
            .server
            .bots
            .iter()
            .position(|bot| bot.id == detail.bot.id)
        {
            self.bots.server.bots[index] = detail.bot.clone();
        } else {
            self.bots.server.bots.insert(0, detail.bot.clone());
        }
        if self.bots.server.creating {
            return;
        }
        if self
            .bots
            .server
            .selected
            .as_deref()
            .is_none_or(|id| id == detail.bot.id)
        {
            self.bots.server.selected = Some(detail.bot.id.clone());
        }
        if self.bots.server.selected.as_deref() != Some(detail.bot.id.as_str()) {
            return;
        }
        let workspace_changed = self.bots.server.detail.as_ref().is_some_and(|previous| {
            previous.bot.id == detail.bot.id && previous.bot.workspace != detail.bot.workspace
        });
        self.bots.server.detail = Some(detail.clone());
        if workspace_changed {
            self.run(Call::Bot {
                action: BotAction::Files {
                    id: detail.bot.id.clone(),
                },
            });
        }
        self.bots.server.identity_name = detail.bot.name.clone();
        self.bots.server.identity_role = detail.role_md.clone();
        self.bots.server.identity_avatar = detail.bot.avatar.clone();
        self.bots.server.agent_name = detail.bot.agent.clone();
        self.bots.server.agent_model = detail.settings.model.clone().unwrap_or_default();
        self.bots.server.agent_effort =
            detail.settings.reasoning_effort.clone().unwrap_or_default();
        self.bots.server.settings_draft = detail.settings.clone();
        self.bots.server.ssh_port_input = detail.settings.ssh_port.to_string();
        self.bots.server.max_concurrent_input = detail.settings.max_concurrent.to_string();
        self.bots.server.max_daily_input = detail.settings.max_daily.to_string();
        self.bots.server.time_limit_input = detail.settings.session_time_limit_secs.to_string();
        if self
            .bots
            .server
            .new_session_project
            .as_ref()
            .is_some_and(|project| !detail.settings.authorized_projects.contains(project))
        {
            self.bots.server.new_session_project = None;
        }
        self.bots.server.limits_error.clear();
        if self.bots.server.save_path_bot.as_deref() != Some(detail.bot.id.as_str())
            || self.bots.server.save_path.is_empty()
        {
            self.bots.server.save_path = format!("/tmp/{}.zip", detail.bot.alias);
            self.bots.server.save_path_bot = Some(detail.bot.id.clone());
        }
    }

    pub(crate) fn bots_workbench_receive(&mut self, reply: &Reply) {
        match reply {
            Reply::Bots(items) => {
                self.bots.server.bots = items.clone();
            }
            Reply::BotDetail(detail) => {
                if self.bots.server.create_pending {
                    self.bots.server.create_pending = false;
                    self.reset_server_bot_create_draft();
                    self.bots.server.sessions.clear();
                    self.bots.server.tasks.clear();
                    self.bots.server.memories.clear();
                    self.bots.server.files.clear();
                    self.bots.server.audit.clear();
                    self.bots.server.webhook_key = None;
                    self.bots.server.active_tab = 0;
                    self.bots.server.page = 0;
                    self.bots.server.send_session = None;
                    self.bots.server.selected = Some(detail.bot.id.clone());
                    self.bots.server.requested_for = Some(detail.bot.id.clone());
                    self.bots.server.creating = false;
                    self.apply_bot_detail(detail);
                    let bot_id = detail.bot.id.clone();
                    for action in [
                        BotAction::List,
                        BotAction::Tasks { id: bot_id.clone() },
                        BotAction::Sessions { id: bot_id.clone() },
                        BotAction::MemoryList { id: bot_id.clone() },
                        BotAction::Files { id: bot_id },
                    ] {
                        self.run(Call::Bot { action });
                    }
                    self.dispatch(crate::background::Action::Refresh);
                } else {
                    self.apply_bot_detail(detail);
                }
            }
            Reply::BotSessions(items) => {
                if self.bots.server.select_new_session {
                    let previous: std::collections::BTreeSet<&str> = self
                        .bots
                        .server
                        .sessions
                        .iter()
                        .map(|item| item.session.as_str())
                        .collect();
                    self.bots.server.send_session = items
                        .iter()
                        .find(|item| !previous.contains(item.session.as_str()))
                        .or_else(|| items.iter().find(|item| item.kind == "task"))
                        .map(|item| item.session.clone());
                    self.bots.server.select_new_session = false;
                }
                self.bots.server.sessions = items.clone();
            }
            Reply::BotTasks(items) => {
                self.bots.server.tasks = items.clone();
                self.bots.server.last_tasks_refresh = Some(Instant::now());
            }
            Reply::BotMemories(items) => self.bots.server.memories = items.clone(),
            Reply::BotFiles(items) => self.bots.server.files = items.clone(),
            Reply::BotAudit(items) => self.bots.server.audit = items.clone(),
            Reply::Routines(items) => self.bots.server.routines = items.clone(),
            Reply::BotWebhook { bot, key, enabled } => {
                self.bots.server.webhook_key = key.clone();
                self.bots.server.webhook_message = if *enabled {
                    "Webhook 已启用，请妥善保存密钥；之后不会再次显示明文。".into()
                } else {
                    "Webhook 已停用。".into()
                };
                if let Some(detail) = &mut self.bots.server.detail
                    && &detail.bot.id == bot
                {
                    detail.webhook_enabled = *enabled;
                    detail.settings.webhook_enabled = *enabled;
                    self.bots.server.settings_draft.webhook_enabled = *enabled;
                }
            }
            Reply::BotExport {
                filename,
                base64,
                sha256,
            } => {
                if let Some((bot_id, save_to)) = self.bots.server.pending_export_delete.clone() {
                    match write_export_verified(base64, sha256, &save_to) {
                        Ok(()) => {
                            self.bots.server.pending_export_delete = None;
                            self.bots.server.delete_error.clear();
                            self.bots.server.pending_delete = true;
                            self.run(Call::Bot {
                                action: BotAction::Delete { id: bot_id },
                            });
                        }
                        Err(error) => {
                            self.bots.server.pending_export_delete = None;
                            self.bots.server.delete_error = format!("导出失败：{error}");
                        }
                    }
                } else {
                    self.bots.server.settings_message = format!("已导出 {filename}");
                }
            }
            Reply::BotActionResult { ok, message } => {
                if self.bots.server.create_pending {
                    self.bots.server.create_pending = false;
                    if !*ok {
                        self.bots.server.create_error = message.clone();
                        return;
                    }
                }
                if let Some(path) = self.bots.server.pending_file_read.take() {
                    if *ok {
                        self.bots.server.file_preview = message.clone();
                        self.bots.server.file_preview_path = path;
                        self.bots.server.file_message.clear();
                    } else {
                        self.bots.server.file_message = message.clone();
                    }
                } else if self.bots.server.pending_ssh {
                    self.bots.server.pending_ssh = false;
                    self.bots.server.ssh_result = message.clone();
                } else if self.bots.server.pending_delete
                    || (*ok && self.bots.server.selected.as_deref() == Some(message.as_str()))
                {
                    self.bots.server.pending_delete = false;
                    if *ok {
                        self.bots.server.selected = None;
                        self.bots.server.detail = None;
                        self.bots.server.sessions.clear();
                        self.bots.server.tasks.clear();
                        self.bots.server.memories.clear();
                        self.bots.server.files.clear();
                        self.bots.server.audit.clear();
                        self.bots.server.routines.clear();
                        self.bots.server.webhook_key = None;
                        self.bots.server.requested_for = None;
                        self.bots.server.delete_confirm = false;
                        self.bots.server.delete_error.clear();
                        self.bots.server.page = 0;
                        self.run(Call::Bot {
                            action: BotAction::List,
                        });
                    } else {
                        self.bots.server.delete_error = message.clone();
                    }
                } else {
                    self.bots.server.settings_message = message.clone();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn bots_workbench_page(&mut self, ui: &mut Ui<'_>) {
        let mut calls: Vec<Call> = Vec::new();
        let role = self.view.role;
        if self.bots.server.bots.is_empty()
            && self.bots.server.detail.is_none()
            && !self.bots.server.requested_list
        {
            self.bots.server.requested_list = true;
            calls.push(Call::Bot {
                action: BotAction::List,
            });
        }
        if let Some(id) = self.bots.server.selected.clone() {
            let has_detail = self
                .bots
                .server
                .detail
                .as_ref()
                .is_some_and(|detail| detail.bot.id == id);
            if !has_detail
                && self.bots.server.requested_for.as_deref() != Some(id.as_str())
                && !self.bots.server.creating
            {
                self.bots.server.requested_for = Some(id.clone());
                calls.push(Call::Bot {
                    action: BotAction::Get { id: id.clone() },
                });
                calls.push(Call::Bot {
                    action: BotAction::Tasks { id: id.clone() },
                });
                calls.push(Call::Bot {
                    action: BotAction::Sessions { id: id.clone() },
                });
                calls.push(Call::Bot {
                    action: BotAction::MemoryList { id: id.clone() },
                });
                calls.push(Call::Bot {
                    action: BotAction::Files { id },
                });
            }
        }
        // Refresh running tasks periodically so finished background work appears without
        // requiring a manual click.
        if self.bots.server.page == 0
            && self.bots.server.active_tab == 0
            && !self.bots.server.creating
            && let Some(id) = self.bots.server.selected.clone()
            && self
                .bots
                .server
                .tasks
                .iter()
                .any(|task| matches!(task.state.as_str(), "queued" | "running" | "cancelling"))
        {
            let due = self
                .bots
                .server
                .last_tasks_refresh
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(2));
            if due {
                self.bots.server.last_tasks_refresh = Some(Instant::now());
                calls.push(Call::Bot {
                    action: BotAction::Tasks { id },
                });
            }
        }
        if !role.can_run() {
            design::empty(
                ui,
                I::Users,
                "请在主窗口管理 Bot",
                "需要当前主机的执行权限。",
            );
            for call in calls {
                self.run(call);
            }
            return;
        }

        if self.bots.server.creating {
            self.bot_create_form(ui, &mut calls);
        } else {
            ui.column().w_fill().fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .px(16.)
                    .pt(10.)
                    .pb(4.)
                    .gap(8.)
                    .items_center()
                    .children(|ui| {
                        if ui.button("角色档案").small().outline().clicked() {
                            self.bots.tab = BotsTab::Local;
                        }
                        if role == Role::Admin
                            && ui.button("+ 新建 Bot").small().outline().clicked()
                        {
                            self.start_server_bot_create();
                        }
                        ui.spacer();
                        if self.bots.server.bots.len() > 1 {
                            let mut choices = vec![(None, "选择 Bot".to_string())];
                            choices.extend(
                                self.bots
                                    .server
                                    .bots
                                    .iter()
                                    .map(|bot| (Some(bot.id.clone()), bot.name.clone())),
                            );
                            let mut selected = self.bots.server.selected.clone();
                            if crate::navigation::popup_select!(
                                ui,
                                ui.select(&mut selected, &choices).small().w(200.)
                            )
                            .changed()
                                && let Some(id) = selected
                            {
                                self.bots_select_server_bot(id);
                            }
                        }
                    });
                if self.bots.server.page == 1
                    && let Some(detail) = self.bots.server.detail.clone()
                {
                    self.bots_settings_page(ui, &mut calls, &detail);
                } else {
                    ui.scroll().w_fill().fill().p(20.).children(|ui| {
                        if let Some(detail) = self.bots.server.detail.clone() {
                            self.bot_home(ui, &mut calls, &detail);
                        } else if !self.bots.server.bots.is_empty() {
                            ui.column().w_fill().max_w(860.).gap(10.).children(|ui| {
                                ui.text("Bot").font_semibold().text_size(20.);
                                for bot in self.bots.server.bots.clone() {
                                    let t = ui.theme();
                                    let (_, card) = ui
                                        .column()
                                        .w_fill()
                                        .bg(t.surface)
                                        .border(1, t.border)
                                        .rounded(12.)
                                        .p(14.)
                                        .gap(4.)
                                        .hover(|style| style.border(1, t.accent))
                                        .children_with_response(|ui| {
                                            ui.row().w_fill().items_center().gap(10.).children(
                                                |ui| {
                                                    ui.text(avatar_glyph(&bot.avatar, &bot.name))
                                                        .text_size(22.);
                                                    ui.column().w_fill().gap(2.).children(|ui| {
                                                        ui.text(&bot.name).font_semibold().w_fill();
                                                        ui.text(format!(
                                                            "@{} · {}",
                                                            bot.alias,
                                                            status_label(&bot.status)
                                                        ))
                                                        .text_sm()
                                                        .muted();
                                                    });
                                                },
                                            );
                                        });
                                    if card.hovered() {
                                        ui.set_cursor(CursorIcon::Pointer);
                                    }
                                    if card.clicked() {
                                        self.bots_select_server_bot(bot.id.clone());
                                    }
                                }
                            });
                        } else {
                            design::empty(
                                ui,
                                I::Users,
                                "还没有 Bot",
                                if role == Role::Admin {
                                    "点击上方「新建 Bot」创建第一个持久 Bot。"
                                } else {
                                    "当前主机还没有可查看的 Bot。"
                                },
                            );
                        }
                    });
                }
            });
        }
        self.bot_workspace_picker_dialog(ui);
        for call in calls {
            self.run(call);
        }
    }

    pub(super) fn bot_create_issue(&self) -> Option<String> {
        let draft = &self.bots.server;
        let name = draft.new_name.trim();
        if name.is_empty() {
            return Some("先起个名字".into());
        }
        if name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Some("名字须为 1 到 60 个字符且不含控制字符".into());
        }
        let handle = aster_protocol::normalize_bot_handle(&draft.new_handle);
        if !aster_protocol::bot_handle_valid(&handle) {
            return Some("代号只能用小写字母、数字、- 和 _".into());
        }
        if self
            .bots
            .server
            .bots
            .iter()
            .any(|bot| bot.alias.eq_ignore_ascii_case(&handle))
        {
            return Some(format!("代号 @{handle} 已被其他 Bot 使用"));
        }
        if self
            .bots
            .server
            .bots
            .iter()
            .any(|bot| bot.name.trim().eq_ignore_ascii_case(name))
        {
            return Some("已存在同名 Bot".into());
        }
        let agent = draft.new_agent.trim();
        if agent.is_empty() {
            return Some("这台电脑上没有能跑 Bot 的智能体".into());
        }
        if draft.new_role.len() > 65_536 {
            return Some("角色说明过长".into());
        }
        for id in &draft.new_authorized_projects {
            let Some(project) = self.view.projects.iter().find(|project| &project.id == id) else {
                return Some(format!("项目 {id} 已不可用，请移除后再创建"));
            };
            if !project.agents.iter().any(|item| item == agent) {
                return Some(format!("项目 {} 不支持所选 Agent", project.title));
            }
            if self
                .view
                .project_locations
                .get(id)
                .is_some_and(|location| !location.available)
            {
                return Some(format!("项目 {} 的目录当前不可用", project.title));
            }
        }
        let ssh_port = match draft.new_ssh_port.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => return Some("SSH 端口无效，请输入 1 到 65535。".into()),
        };
        let description = {
            let custom = draft.new_description.trim();
            if custom.is_empty() {
                aster_protocol::bot_role_summary(&draft.new_role)
            } else {
                custom.to_string()
            }
        };
        let workspace_path = if draft.new_workspace_custom {
            let path = draft.new_workspace_path.trim();
            if let Some(issue) = custom_workspace_input_issue(path) {
                return Some(issue);
            }
            Some(path.to_string())
        } else {
            None
        };
        let settings = BotSettings {
            description,
            workspace_path,
            ssh_host: draft.new_ssh_host.trim().to_string(),
            ssh_user: draft.new_ssh_user.trim().to_string(),
            ssh_port,
            ..BotSettings::default()
        };
        if let Err(error) = settings.validate() {
            return Some(error);
        }
        if self.view.role != Role::Admin {
            return Some("创建 Bot 需要管理员权限".into());
        }
        if self.offline {
            return Some("当前离线，恢复连接后才能创建".into());
        }
        None
    }

    pub(super) fn submit_server_bot_create(&mut self, calls: &mut Vec<Call>) {
        if self.bots.server.create_pending {
            return;
        }
        if let Some(issue) = self.bot_create_issue() {
            self.bots.server.create_error = issue;
            return;
        }
        let action = {
            let draft = &self.bots.server;
            let custom_description = draft.new_description.trim();
            let description = if custom_description.is_empty() {
                aster_protocol::bot_role_summary(&draft.new_role)
            } else {
                custom_description.to_string()
            };
            let options = aster_protocol::BotCreateOptions {
                handle: Some(aster_protocol::normalize_bot_handle(&draft.new_handle)),
                description: (!description.is_empty()).then_some(description),
                reasoning_effort: non_empty(&draft.new_effort),
                authorized_projects: draft.new_authorized_projects.clone(),
                workspace_path: if draft.new_workspace_custom {
                    non_empty(&draft.new_workspace_path)
                } else {
                    None
                },
                ssh_host: draft.new_ssh_host.trim().to_string(),
                ssh_user: draft.new_ssh_user.trim().to_string(),
                ssh_port: draft.new_ssh_port.trim().parse().unwrap_or(22),
            };
            BotAction::Create {
                name: draft.new_name.trim().to_string(),
                role_md: draft.new_role.trim().to_string(),
                agent: draft.new_agent.trim().to_string(),
                model: non_empty(&draft.new_model),
                avatar: non_empty(&draft.new_avatar),
                options: Some(options),
            }
        };
        self.bots.server.create_pending = true;
        self.bots.server.create_error.clear();
        calls.push(Call::Bot { action });
    }

    fn apply_bot_example(&mut self, example: Option<usize>) {
        let draft = &mut self.bots.server;
        let selected = example.and_then(|index| BOT_EXAMPLES.get(index)).copied();
        if let Some((name, role, avatar, handle)) = selected {
            if !draft.new_name_touched {
                draft.new_name = name.to_string();
            }
            if !draft.new_handle_touched && !draft.new_name_touched {
                draft.new_handle = handle.to_string();
            }
            if !draft.new_avatar_touched {
                draft.new_avatar = avatar.to_string();
            }
            draft.new_role = role.to_string();
        } else {
            if !draft.new_name_touched {
                draft.new_name.clear();
            }
            if !draft.new_handle_touched && !draft.new_name_touched {
                draft.new_handle = aster_protocol::bot_handle_from_name(&draft.new_name);
            }
            draft.new_role.clear();
        }
        if !draft.new_description_edited {
            draft.new_description = aster_protocol::bot_role_summary(&draft.new_role);
        }
        draft.create_error.clear();
    }

    /// The model and effort chip, in the muted look of the identity row's other chips.
    fn bot_model_picker(&mut self, ui: &mut Ui<'_>, agent: &str, quiet: cpui::Theme) {
        let models = self.composer.model_choices_for(agent).unwrap_or_default();
        let current_model = if self.bots.server.new_model.is_empty() {
            models.iter().find(|model| model.is_default)
        } else {
            models
                .iter()
                .find(|model| model.model == self.bots.server.new_model)
        };
        let mut title = current_model
            .map(|model| {
                if model.display_name.is_empty() {
                    model.model.clone()
                } else {
                    model.display_name.clone()
                }
            })
            .unwrap_or_else(|| {
                if self.bots.server.new_model.is_empty() {
                    "默认模型".into()
                } else {
                    self.bots.server.new_model.clone()
                }
            });
        if !self.bots.server.new_effort.is_empty() {
            title.push_str(&format!(" · {}", self.bots.server.new_effort));
        }
        let trigger = ui.with_theme(quiet, |ui| {
            ui.button(title)
                .small()
                .ghost()
                .icon_end(I::ChevronDown)
                .aria_label("智能体和模型")
                .response()
        });
        if trigger.clicked() {
            self.query_bot_models(agent);
        }
        let efforts = current_model
            .map(|model| model.reasoning_efforts.clone())
            .unwrap_or_default();
        let selected_model = self.bots.server.new_model.clone();
        let selected_effort = self.bots.server.new_effort.clone();
        let mut pick_model: Option<Option<String>> = None;
        let mut pick_effort: Option<Option<String>> = None;
        let mut reload_models = false;
        ui.popover(&trigger)
            .side(cpui::Side::Bottom)
            .w(280.)
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                let default_active = selected_model.is_empty();
                if ui
                    .menu_item("默认模型")
                    .icon(if default_active { I::Check } else { I::Minus })
                    .clicked()
                {
                    pick_model = Some(None);
                    pick_effort = Some(None);
                }
                if models.is_empty() {
                    ui.column().w_fill().px(8.).py(4.).gap(6.).children(|ui| {
                        ui.text("可手动指定模型 ID，或重新读取模型列表。")
                            .text_sm()
                            .muted()
                            .w_fill();
                        ui.text_input(&mut self.bots.server.new_model)
                            .small()
                            .w_fill()
                            .placeholder("模型 ID（留空用默认）")
                            .aria_label("模型 ID");
                    });
                    if ui.menu_item("重新读取模型").clicked() {
                        reload_models = true;
                    }
                } else {
                    for model in &models {
                        let active = if model.is_default {
                            default_active || selected_model == model.model
                        } else {
                            selected_model == model.model
                        };
                        let label = if model.display_name.is_empty() {
                            &model.model
                        } else {
                            &model.display_name
                        };
                        if ui
                            .menu_item(label)
                            .icon(if active { I::Check } else { I::Minus })
                            .clicked()
                        {
                            pick_model = Some((!model.is_default).then(|| model.model.clone()));
                        }
                    }
                }
                if !efforts.is_empty() {
                    ui.menu_separator();
                    ui.menu_label("推理强度");
                    if ui
                        .menu_item("默认强度")
                        .icon(if selected_effort.is_empty() {
                            I::Check
                        } else {
                            I::Minus
                        })
                        .clicked()
                    {
                        pick_effort = Some(None);
                    }
                    for effort in efforts {
                        if ui
                            .menu_item(&effort)
                            .icon(if selected_effort == effort {
                                I::Check
                            } else {
                                I::Minus
                            })
                            .clicked()
                        {
                            pick_effort = Some(Some(effort));
                        }
                    }
                }
            });
        if reload_models {
            self.query_bot_models(agent);
        }
        if let Some(model) = pick_model {
            let target = match model.as_deref() {
                Some(id) => models.iter().find(|entry| entry.model == id),
                None => models.iter().find(|entry| entry.is_default),
            };
            let keep_effort = !self.bots.server.new_effort.is_empty()
                && target.is_some_and(|item| {
                    item.reasoning_efforts
                        .contains(&self.bots.server.new_effort)
                });
            self.bots.server.new_model = model.unwrap_or_default();
            if !keep_effort {
                self.bots.server.new_effort.clear();
            }
        }
        if let Some(effort) = pick_effort {
            self.bots.server.new_effort = effort.unwrap_or_default();
        }
    }

    fn bot_create_form(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>) {
        let mut cancel = false;
        let mut submit = false;
        ui.column().w_fill().fill().children(|ui| {
            ui.scroll()
                .w_fill()
                .fill()
                .px(32.)
                .pt(24.)
                .pb(40.)
                .items_center()
                .children(|ui| {
                    ui.column().w_fill().max_w(704.).gap(20.).children(|ui| {
                        // Identity: avatar, name, @handle, home and agent/model.
                        ui.row().w_fill().gap(16.).items_center().children(|ui| {
                            let t = ui.theme();
                            let hover = design::hover_bg(t.is_dark());
                            // The meta row is secondary information: its chips read muted.
                            let mut quiet = t;
                            quiet.foreground = t.muted_foreground;
                            let avatar = avatar_glyph(
                                &self.bots.server.new_avatar,
                                &self.bots.server.new_name,
                            );
                            let mut tile = t;
                            tile.control_height_lg = 56.;
                            tile.muted = hover;
                            let avatar_trigger = ui.with_theme(tile, |ui| {
                                ui.row()
                                    .w(56.)
                                    .h(56.)
                                    .rounded(14.)
                                    .bg(t.muted)
                                    .children(|ui| {
                                        // The glyph's ink fills the tile, centered, where the
                                        // font's own advance would leave it off-center and small.
                                        let trigger = match crate::glyph_icon::filled(
                                            &avatar,
                                            AVATAR_INK,
                                            t.foreground,
                                        ) {
                                            Some(bitmap) => ui
                                                .button("")
                                                .large()
                                                .icon_only()
                                                .icon(cpui::IconSource::Bitmap(bitmap))
                                                .icon_size(AVATAR_INK as f32)
                                                .ghost()
                                                .aria_label("换头像")
                                                .tooltip("换头像")
                                                .response(),
                                            None => ui
                                                .button(avatar)
                                                .large()
                                                .ghost()
                                                .w(56.)
                                                .aria_label("换头像")
                                                .response(),
                                        };
                                        ui.row()
                                            .absolute()
                                            .right(-4.)
                                            .bottom(-4.)
                                            .w(20.)
                                            .h(20.)
                                            .rounded_full()
                                            .bg(t.surface)
                                            .border(1, t.border)
                                            .items_center()
                                            .justify_center()
                                            .children(|ui| {
                                                ui.icon(I::Edit)
                                                    .size(11.)
                                                    .text_color(t.muted_foreground);
                                            });
                                        trigger
                                    })
                            });
                            let mut picked_avatar = None;
                            let mut use_monogram = false;
                            ui.popover(&avatar_trigger)
                                .side(cpui::Side::Bottom)
                                .align(cpui::Align::Start)
                                .w(300.)
                                .children(|ui| {
                                    crate::navigation::PopupScope::open(ui);
                                    ui.text("头像").font_semibold().text_sm();
                                    ui.text("内置折纸配色或名字字标")
                                        .text_size(11.)
                                        .muted();
                                    for group in AVATAR_PRESETS.chunks(6) {
                                        ui.row().w_fill().gap(4.).children(|ui| {
                                            for (label, emoji) in group {
                                                if ui
                                                    .button(*emoji)
                                                    .small()
                                                    .outline()
                                                    .aria_label(format!("头像 {label}"))
                                                    .clicked()
                                                {
                                                    picked_avatar = Some((*emoji).to_string());
                                                }
                                            }
                                        });
                                    }
                                    if ui.button("使用名字字标").small().ghost().clicked() {
                                        use_monogram = true;
                                    }
                                });
                            if let Some(value) = picked_avatar {
                                self.bots.server.new_avatar = value;
                                self.bots.server.new_avatar_touched = true;
                            } else if use_monogram {
                                self.bots.server.new_avatar.clear();
                                self.bots.server.new_avatar_touched = true;
                            }

                            ui.column().w_fill().gap(4.).children(|ui| {
                                let mut display = t;
                                display.font_size = 21.;
                                let name_response = ui.with_theme(display, |ui| {
                                    ui.column()
                                        .w_fill()
                                        .ml(-6.)
                                        .px(6.)
                                        .rounded(6.)
                                        .hover(|s| s.bg(hover))
                                        .focus_within(|s| s.bg(t.surface).ring(3., t.ring))
                                        .children(|ui| {
                                            ui.text_input(&mut self.bots.server.new_name)
                                                .large()
                                                .unframed()
                                                .w_fill()
                                                .placeholder("给它起个名字")
                                                .max_length(60)
                                                .reject_multiline_paste()
                                                .aria_label("名字")
                                                .response()
                                        })
                                });
                                if name_response.changed() {
                                    self.bots.server.new_name_touched =
                                        !self.bots.server.new_name.trim().is_empty();
                                    if !self.bots.server.new_handle_touched {
                                        self.bots.server.new_handle =
                                            aster_protocol::bot_handle_from_name(
                                                &self.bots.server.new_name,
                                            );
                                    }
                                    self.bots.server.create_error.clear();
                                }

                                ui.row()
                                    .w_fill()
                                    .gap(6.)
                                    .items_center()
                                    .flex_wrap()
                                    .children(|ui| {
                                        ui.with_theme(quiet, |ui| {
                                            ui.row()
                                                .ml(-4.)
                                                .px(4.)
                                                .h(28.)
                                                .rounded(6.)
                                                .items_center()
                                                .hover(|s| s.bg(hover))
                                                .focus_within(|s| {
                                                    s.bg(t.surface).ring(3., t.ring)
                                                })
                                                .children(|ui| {
                                                    // Sized to its text, like the meta chips around it.
                                                    let handle_width = 6.
                                                        + (self.bots.server.new_handle.chars().count()
                                                            + 1) as f32
                                                            * 7.3;
                                                    let handle_response = ui
                                                        .text_input(
                                                            &mut self.bots.server.new_handle,
                                                        )
                                                        .prefix("@")
                                                        .small()
                                                        .unframed()
                                                        .mono()
                                                        .w(handle_width)
                                                        .max_length(32)
                                                        .reject_multiline_paste()
                                                        .aria_label("代号")
                                                        .response();
                                                    if handle_response.changed() {
                                                        self.bots.server.new_handle =
                                                            aster_protocol::normalize_bot_handle(
                                                                &self.bots.server.new_handle,
                                                            );
                                                        self.bots.server.new_handle_touched =
                                                            true;
                                                        self.bots.server.create_error.clear();
                                                    }
                                                });
                                        });
                                        ui.text("·").text_sm().muted();
                                        ui.row().gap(4.).items_center().children(|ui| {
                                            ui.icon(I::Monitor)
                                                .size(14.)
                                                .text_color(t.muted_foreground);
                                            ui.text(format!("住在 {}", self.host_name()))
                                                .text_sm()
                                                .muted()
                                                .line_clamp(1);
                                        });
                                        ui.text("·").text_sm().muted();
                                        ui.text("单实例").text_sm().muted();
                                        ui.text("·").text_sm().muted();
                                        let agents = self.view.agents.clone();
                                        if agents.is_empty() {
                                            if ui
                                                .text_input(&mut self.bots.server.new_agent)
                                                .small()
                                                .w(140.)
                                                .placeholder("Agent")
                                                .aria_label("Agent")
                                                .changed()
                                            {
                                                self.bots.server.new_model.clear();
                                                self.bots.server.new_effort.clear();
                                            }
                                        } else {
                                            let mut selected = self.bots.server.new_agent.clone();
                                            if !agents.contains(&selected) {
                                                selected = agents[0].clone();
                                            }
                                            let dark = t.is_dark();
                                            let agent_trigger = ui.with_theme(quiet, |ui| {
                                                ui.button(&selected)
                                                    .small()
                                                    .ghost()
                                                    .icon(crate::agent_icons::icon(
                                                        &selected, dark,
                                                    ))
                                                    .icon_size(14.)
                                                    .icon_end(I::ChevronDown)
                                                    .aria_label("Agent")
                                                    .response()
                                            });
                                            let mut picked_agent = None;
                                            ui.popover(&agent_trigger)
                                                .side(cpui::Side::Bottom)
                                                .align(cpui::Align::Start)
                                                .w(200.)
                                                .children(|ui| {
                                                    crate::navigation::PopupScope::open(ui);
                                                    for agent in &agents {
                                                        if ui
                                                            .menu_item(agent)
                                                            .icon(crate::agent_icons::icon(
                                                                agent, dark,
                                                            ))
                                                            .icon_size(16)
                                                            .checked(*agent == selected)
                                                            .keep_open(false)
                                                            .clicked()
                                                        {
                                                            picked_agent = Some(agent.clone());
                                                        }
                                                    }
                                                });
                                            if let Some(agent) = picked_agent {
                                                self.bots.server.new_agent = agent;
                                                self.bots.server.new_model.clear();
                                                self.bots.server.new_effort.clear();
                                            }
                                        }
                                        let agent = self.bots.server.new_agent.clone();
                                        self.bot_model_picker(ui, &agent, quiet);
                                    });

                                let handle = aster_protocol::normalize_bot_handle(
                                    &self.bots.server.new_handle,
                                );
                                let handle_error = if !handle.is_empty()
                                    && !aster_protocol::bot_handle_valid(&handle)
                                {
                                    Some("代号只能用小写字母、数字、- 和 _".to_string())
                                } else if !handle.is_empty()
                                    && self.bots.server.bots.iter().any(|bot| {
                                        bot.alias.eq_ignore_ascii_case(&handle)
                                    })
                                {
                                    Some(format!("代号 @{handle} 已被其他 Bot 使用"))
                                } else {
                                    None
                                };
                                if let Some(error) = handle_error {
                                    let danger = ui.theme().danger;
                                    ui.key("bot-handle-error", |ui| {
                                        ui.text(error).text_sm().text_color(danger);
                                    });
                                } else {
                                    ui.text("用于 @ 提及此 Bot，不可与其他 Bot 重复")
                                        .text_sm()
                                        .muted();
                                }
                            });
                        });

                        // ROLE.md with example picker and Kettu's two-part footer hint.
                        ui.column().w_fill().gap(8.).mt(8.).children(|ui| {
                            ui.row().w_fill().items_center().gap(6.).children(|ui| {
                                ui.text("职责").font_semibold().text_size(15.);
                                ui.text("ROLE.md").text_size(15.).muted().mono();
                                ui.spacer();
                                let example_trigger = ui
                                    .button("从示例开始")
                                    .small()
                                    .ghost()
                                    .icon(I::Lightbulb)
                                    .icon_end(I::ChevronDown)
                                    .response();
                                let mut example_choice = None;
                                ui.popover(&example_trigger)
                                    .side(cpui::Side::Bottom)
                                    .align(cpui::Align::End)
                                    .w(320.)
                                    .children(|ui| {
                                        crate::navigation::PopupScope::open(ui);
                                        for (index, (name, _, _, _)) in
                                            BOT_EXAMPLES.iter().enumerate()
                                        {
                                            if ui.menu_item(*name).clicked() {
                                                example_choice = Some(Some(index));
                                            }
                                        }
                                        ui.menu_separator();
                                        if ui.menu_item("从空白开始").clicked() {
                                            example_choice = Some(None);
                                        }
                                        ui.column().w_fill().px(8.).py(4.).children(|ui| {
                                            ui.text("套用会填好职责；你手动改过的名字、头像和简介会保留。")
                                                .text_sm()
                                                .muted()
                                                .w_fill();
                                        });
                                    });
                                if let Some(choice) = example_choice {
                                    self.apply_bot_example(choice);
                                }
                            });
                            let t = ui.theme();
                            ui.column()
                                .w_fill()
                                .bg(t.surface)
                                .border(1, t.border)
                                .rounded(12.)
                                .focus_within(|s| s.border(1, t.border_strong))
                                .children(|ui| {
                                    ui.column().w_fill().px(16.).py(12.).children(|ui| {
                                        if ui
                                            .textarea(&mut self.bots.server.new_role)
                                            .multiline(6)
                                            .w_fill()
                                            .unframed()
                                            .placeholder(
                                                "写给智能体看：它管什么、不管什么、做完怎么交付。",
                                            )
                                            .changed()
                                            && !self.bots.server.new_description_edited
                                        {
                                            self.bots.server.new_description =
                                                aster_protocol::bot_role_summary(
                                                    &self.bots.server.new_role,
                                                );
                                        }
                                    });
                                    ui.row()
                                        .w_fill()
                                        .px(16.)
                                        .py(8.)
                                        .gap(12.)
                                        .items_center()
                                        .border_t(1, t.border)
                                        .children(|ui| {
                                            ui.text("第一句会作为简介的初稿").text_size(11.).muted();
                                            ui.spacer();
                                            ui.text("它开的每段会话开头都会带上")
                                                .text_size(11.)
                                                .muted();
                                        });
                                });
                        });

                        ui.column().w_fill().gap(6.).mt(8.).children(|ui| {
                            ui.text("简介").font_semibold().text_size(15.);
                            ui.text("帮你判断该找哪个 Bot。你没有改过时，按职责自动拟一句。")
                                .text_sm()
                                .muted()
                                .w_fill();
                            let response = ui
                                .text_input(&mut self.bots.server.new_description)
                                .w_fill()
                                .placeholder("用一句话写它负责什么")
                                .max_length(240)
                                .reject_multiline_paste()
                                .aria_label("简介")
                                .response();
                            if response.changed() {
                                self.bots.server.new_description_edited =
                                    !self.bots.server.new_description.trim().is_empty();
                            }
                            if response.lost_focus()
                                && self.bots.server.new_description.trim().is_empty()
                            {
                                self.bots.server.new_description =
                                    aster_protocol::bot_role_summary(&self.bots.server.new_role);
                                self.bots.server.new_description_edited = false;
                            }
                        });

                        ui.column().w_fill().gap(16.).mt(8.).children(|ui| {
                            ui.column().w_fill().gap(4.).children(|ui| {
                                ui.text("资源").font_semibold().text_size(15.);
                                ui.text("Bot 默认在自己的工作区运行；这里列出的项目可直接用于它的工作会话，目录与命令权限仍按权限模式与审批执行。")
                                    .text_sm()
                                    .muted()
                                    .w_fill()
                                    .line_height(20.);
                            });

                            ui.column().w_fill().gap(8.).children(|ui| {
                                ui.text("工作区").font_semibold().text_size(14.);
                                let t = ui.theme();
                                let local_picker = self.local_picker();
                                let host_name = self.host_name().to_string();
                                let custom = self.bots.server.new_workspace_custom;
                                let mut mode_choice: Option<bool> = None;
                                let mut browse_workspace = false;
                                let mut open_remote_workspace = false;
                                let mut path_changed = false;
                                ui.column()
                                    .w_fill()
                                    .bg(t.surface)
                                    .border(1, t.border)
                                    .rounded(12.)
                                    .children(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .px(16.)
                                            .py(12.)
                                            .gap(12.)
                                            .items_center()
                                            .children(|ui| {
                                                ui.icon(I::Folder)
                                                    .size(16.)
                                                    .text_color(t.muted_foreground);
                                                ui.column().w_fill().gap(3.).children(|ui| {
                                                    let name = self.bots.server.new_name.trim();
                                                    let title = if name.is_empty() {
                                                        "它的工作区".to_string()
                                                    } else {
                                                        format!("{name} 的工作区")
                                                    };
                                                    ui.text(title).font_medium().w_fill();
                                                    let subtitle = if custom {
                                                        let path =
                                                            self.bots.server.new_workspace_path.trim();
                                                        if path.is_empty() {
                                                            format!(
                                                                "使用指定文件夹，位于 {host_name}"
                                                            )
                                                        } else {
                                                            path.to_string()
                                                        }
                                                    } else {
                                                        format!(
                                                            "建好后在 {host_name} 上自动建，不用授权"
                                                        )
                                                    };
                                                    ui.text(subtitle)
                                                        .text_sm()
                                                        .muted()
                                                        .w_fill()
                                                        .line_clamp(1);
                                                });
                                                let trigger = ui
                                                    .button(if custom { "自定义" } else { "自动" })
                                                    .small()
                                                    .ghost()
                                                    .icon_end(I::ChevronDown)
                                                    .aria_label("工作区方式")
                                                    .response();
                                                ui.popover(&trigger)
                                                    .side(cpui::Side::Bottom)
                                                    .align(cpui::Align::End)
                                                    .w(160.)
                                                    .children(|ui| {
                                                        crate::navigation::PopupScope::open(ui);
                                                        if ui.menu_item("自动").clicked() {
                                                            mode_choice = Some(false);
                                                        }
                                                        if ui.menu_item("自定义").clicked() {
                                                            mode_choice = Some(true);
                                                        }
                                                    });
                                            });
                                        if custom {
                                            ui.column()
                                                .w_fill()
                                                .px(16.)
                                                .pb(12.)
                                                .pt(12.)
                                                .gap(8.)
                                                .border_t(1, t.border)
                                                .children(|ui| {
                                                    ui.row()
                                                        .w_fill()
                                                        .gap(8.)
                                                        .items_center()
                                                        .children(|ui| {
                                                            let response = ui
                                                                .text_input(
                                                                    &mut self
                                                                        .bots
                                                                        .server
                                                                        .new_workspace_path,
                                                                )
                                                                .w_fill()
                                                                .placeholder(
                                                                    "Bot 所在电脑上的绝对路径",
                                                                )
                                                                .max_length(4096)
                                                                .reject_multiline_paste()
                                                                .aria_label("自定义工作区路径")
                                                                .response();
                                                            if response.changed() {
                                                                path_changed = true;
                                                            }
                                                            if ui
                                                                .button("选择文件夹")
                                                                .small()
                                                                .outline()
                                                                .icon(I::FolderOpen)
                                                                .clicked()
                                                            {
                                                                if local_picker {
                                                                    browse_workspace = true;
                                                                } else {
                                                                    open_remote_workspace = true;
                                                                }
                                                            }
                                                        });
                                                    ui.text(if local_picker {
                                                        "主对话与 Bot 自身会话在此目录运行，不用额外授权；会写入 ROLE.md，删除 Bot 不会删除此目录。"
                                                    } else {
                                                        "可输入远程路径或点「选择文件夹」直接浏览服务器目录；会写入 ROLE.md，删除 Bot 不会删除此目录。"
                                                    })
                                                    .text_size(12.)
                                                    .muted()
                                                    .w_fill();
                                                });
                                        }
                                    });
                                if let Some(custom) = mode_choice {
                                    self.bots.server.new_workspace_custom = custom;
                                    self.bots.server.create_error.clear();
                                }
                                if path_changed {
                                    self.bots.server.create_error.clear();
                                }
                                if browse_workspace {
                                    ui.show_file_dialog(
                                        ("bot-create-workspace-folder", self.pane),
                                        FileDialog::open_folder().title("选择 Bot 工作区目录"),
                                    );
                                }
                                if open_remote_workspace {
                                    let initial = self.bots.server.new_workspace_path.clone();
                                    self.open_bot_workspace_picker(None, &initial);
                                    ui.open_dialog(("bot-workspace-picker", self.pane));
                                }
                                let picked = ui
                                    .file_dialog_result(("bot-create-workspace-folder", self.pane))
                                    .and_then(|paths| paths.first())
                                    .map(|path| path.to_str().map(str::to_string));
                                if let Some(value) = picked {
                                    if let Some(value) = value {
                                        self.bots.server.new_workspace_path = value;
                                        self.bots.server.new_workspace_custom = true;
                                        self.bots.server.create_error.clear();
                                    } else {
                                        self.bots.server.create_error =
                                            "请选择名称为 UTF-8 的目录。".into();
                                    }
                                }
                            });

                            ui.column().w_fill().gap(8.).children(|ui| {
                                ui.row().w_fill().items_center().gap(6.).children(|ui| {
                                    ui.text("项目和电脑").font_semibold().text_size(14.);
                                    if !self.bots.server.new_authorized_projects.is_empty() {
                                        ui.text(format!(
                                            "· {}",
                                            self.bots.server.new_authorized_projects.len()
                                        ))
                                        .text_sm()
                                        .muted();
                                    }
                                });
                                let mut remove_project = None;
                                let mut toggle_projects = false;
                                design::panel(ui, |ui| {
                                    for id in self.bots.server.new_authorized_projects.clone() {
                                        let title = self
                                            .view
                                            .projects
                                            .iter()
                                            .find(|project| project.id == id)
                                            .map_or_else(
                                                || format!("{id}（已不可用）"),
                                                |project| project.title.clone(),
                                            );
                                        let root = self
                                            .view
                                            .project_locations
                                            .get(&id)
                                            .map_or(id.as_str(), |location| location.root.as_str());
                                        let accent = ui.theme().accent;
                                        ui.row().w_fill().gap(8.).items_center().children(|ui| {
                                            ui.icon(I::Folder).size(16.).text_color(accent);
                                            ui.column().w_fill().gap(2.).children(|ui| {
                                                ui.text(&title).text_sm().font_medium().w_fill();
                                                ui.text(root)
                                                    .text_size(11.)
                                                    .muted()
                                                    .w_fill()
                                                    .line_clamp(1);
                                            });
                                            ui.text("已授权").text_size(11.).muted();
                                            if ui
                                                .button("移除")
                                                .icon(I::Trash)
                                                .icon_only()
                                                .small()
                                                .ghost()
                                                .aria_label(format!("移除 {title}"))
                                                .tooltip(format!("移除 {title}"))
                                                .clicked()
                                            {
                                                remove_project = Some(id.clone());
                                            }
                                        });
                                    }
                                    if ui
                                        .button("添加项目、文件夹或整台电脑")
                                        .icon(I::Plus)
                                        .small()
                                        .ghost()
                                        .w_fill()
                                        .clicked()
                                    {
                                        toggle_projects = true;
                                    }
                                });
                                if let Some(id) = remove_project {
                                    self.bots.server.new_authorized_projects.retain(|item| item != &id);
                                }
                                if toggle_projects {
                                    self.bots.server.new_projects_open =
                                        !self.bots.server.new_projects_open;
                                }
                                if self.bots.server.new_projects_open {
                                    ui.key("bot-create-project-picker", |ui| {
                                        design::panel(ui, |ui| {
                                            ui.text_input(&mut self.bots.server.new_project_filter)
                                                .small()
                                                .icon(I::Search)
                                                .placeholder("搜项目或路径")
                                                .w_fill();
                                            let needle = self
                                                .bots
                                                .server
                                                .new_project_filter
                                                .trim()
                                                .to_lowercase();
                                            let agent =
                                                self.bots.server.new_agent.trim().to_string();
                                            let mut compatible_ids = Vec::new();
                                            let mut shown = 0usize;
                                            for project in self.view.projects.clone() {
                                                if !project.agents.iter().any(|item| item == &agent)
                                                {
                                                    continue;
                                                }
                                                compatible_ids.push(project.id.clone());
                                                let root = self
                                                    .view
                                                    .project_locations
                                                    .get(&project.id)
                                                    .map_or("", |location| location.root.as_str());
                                                if !needle.is_empty()
                                                    && !project
                                                        .title
                                                        .to_lowercase()
                                                        .contains(&needle)
                                                    && !root.to_lowercase().contains(&needle)
                                                {
                                                    continue;
                                                }
                                                shown += 1;
                                                let mut checked = self
                                                    .bots
                                                    .server
                                                    .new_authorized_projects
                                                    .contains(&project.id);
                                                if ui
                                                    .checkbox(
                                                        &mut checked,
                                                        format!("{} · {}", project.title, root),
                                                    )
                                                    .aria_label(&project.title)
                                                    .changed()
                                                {
                                                    if checked {
                                                        self.bots
                                                            .server
                                                            .new_authorized_projects
                                                            .push(project.id.clone());
                                                    } else {
                                                        self.bots
                                                            .server
                                                            .new_authorized_projects
                                                            .retain(|id| id != &project.id);
                                                    }
                                                }
                                            }
                                            if shown == 0 {
                                                ui.text(if compatible_ids.is_empty() {
                                                    "本机暂无支持所选 Agent 的已登记项目。"
                                                } else {
                                                    "没有匹配的项目。"
                                                })
                                                .text_sm()
                                                .muted();
                                            }
                                            ui.row().w_fill().gap(8.).items_center().children(
                                                |ui| {
                                                    if ui
                                                        .button("添加全部当前项目")
                                                        .small()
                                                        .outline()
                                                        .disabled(compatible_ids.is_empty())
                                                        .clicked()
                                                    {
                                                        for id in compatible_ids {
                                                            if !self
                                                                .bots
                                                                .server
                                                                .new_authorized_projects
                                                                .contains(&id)
                                                            {
                                                                self.bots
                                                                    .server
                                                                    .new_authorized_projects
                                                                    .push(id);
                                                            }
                                                        }
                                                    }
                                                    if ui
                                                        .button("登记项目文件夹…")
                                                        .small()
                                                        .ghost()
                                                        .clicked()
                                                    {
                                                        self.open_registration(ui);
                                                    }
                                                },
                                            );
                                            ui.text("当前按已登记项目授权；其他文件夹可先登记为项目，「整台电脑」对应添加当前全部项目。")
                                                .text_size(11.)
                                                .muted()
                                                .w_fill();
                                        });
                                    });
                                }
                            });

                            ui.column().w_fill().gap(8.).children(|ui| {
                                ui.row().w_fill().items_center().gap(6.).children(|ui| {
                                    ui.text("SSH 服务器").font_semibold().text_size(14.);
                                    if !self.bots.server.new_ssh_host.trim().is_empty() {
                                        ui.text("· 1").text_sm().muted();
                                    }
                                });
                                let has_ssh = !self.bots.server.new_ssh_host.trim().is_empty();
                                if !has_ssh && !self.bots.server.new_ssh_open {
                                    ui.text("只列本机配置的 SSH 连接；保存后可在「设置 › SSH 服务器」测试连接。")
                                        .text_sm()
                                        .muted()
                                        .w_fill();
                                }
                                if has_ssh || self.bots.server.new_ssh_open {
                                    ui.key("bot-create-ssh-panel", |ui| {
                                        design::panel(ui, |ui| {
                                            ui.row().w_fill().gap(8.).items_center().children(|ui| {
                                                ui.text_input(&mut self.bots.server.new_ssh_host)
                                                    .small()
                                                    .w_fill()
                                                    .placeholder("例如 192.168.1.10")
                                                    .aria_label("SSH 主机");
                                                ui.text_input(&mut self.bots.server.new_ssh_user)
                                                    .small()
                                                    .w(140.)
                                                    .placeholder("用户（可留空）")
                                                    .aria_label("SSH 用户");
                                                ui.text_input(&mut self.bots.server.new_ssh_port)
                                                    .small()
                                                    .w(76.)
                                                    .placeholder("22")
                                                    .aria_label("SSH 端口");
                                            });
                                            ui.row().w_fill().items_center().children(|ui| {
                                                ui.text("使用本机 SSH 配置与密钥；任务会在需要时按权限规则连接。")
                                                    .text_size(11.)
                                                    .muted()
                                                    .w_fill();
                                                if ui
                                                    .button("移除 SSH 服务器")
                                                    .small()
                                                    .ghost()
                                                    .clicked()
                                                {
                                                    self.bots.server.new_ssh_host.clear();
                                                    self.bots.server.new_ssh_user.clear();
                                                    self.bots.server.new_ssh_port = "22".into();
                                                    self.bots.server.new_ssh_open = false;
                                                }
                                            });
                                        });
                                    });
                                } else {
                                    design::panel(ui, |ui| {
                                        if ui
                                            .button("添加 SSH 服务器")
                                            .icon(I::Plus)
                                            .small()
                                            .ghost()
                                            .w_fill()
                                            .clicked()
                                        {
                                            self.bots.server.new_ssh_open = true;
                                        }
                                    });
                                }
                            });
                        });
                    });
                });

            let issue = self.bot_create_issue();
            let pending = self.bots.server.create_pending;
            let remote_error = self.bots.server.create_error.clone();
            let (note, bad) = if pending {
                ("正在创建…".to_string(), false)
            } else if !remote_error.is_empty() {
                (remote_error, true)
            } else if let Some(issue) = issue.clone() {
                let neutral = matches!(
                    issue.as_str(),
                    "先起个名字" | "这台电脑上没有能跑 Bot 的智能体"
                );
                (issue, !neutral)
            } else {
                ("Webhook 和定时任务建好后可在它的「设置」里配置".to_string(), false)
            };
            let border = ui.theme().border;
            let danger = ui.theme().danger;
            ui.row()
                .w_fill()
                .justify_center()
                .border_t(1, border)
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .max_w(704.)
                        .px(32.)
                        .py(12.)
                        .gap(10.)
                        .items_center()
                        .children(|ui| {
                            let text = ui.text(note).text_sm().w_fill().line_clamp(2);
                            if bad {
                                text.text_color(danger);
                            } else {
                                text.muted();
                            }
                            if ui.button("取消").outline().disabled(pending).clicked() {
                                cancel = true;
                            }
                            if ui
                                .button("创建")
                                .primary()
                                .disabled(issue.is_some() || pending)
                                .clicked()
                            {
                                submit = true;
                            }
                        });
                });
        });

        if cancel {
            self.reset_server_bot_create_draft();
            self.bots.server.creating = false;
        } else if submit {
            self.submit_server_bot_create(calls);
        }
    }

    fn bot_home(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>, detail: &BotDetail) {
        let bot = detail.bot.clone();
        ui.column().w_fill().max_w(820.).gap(12.).children(|ui| {
            ui.row().w_fill().items_center().gap(12.).children(|ui| {
                let t = ui.theme();
                ui.row()
                    .w(48.)
                    .h(48.)
                    .rounded(12.)
                    .bg(t.surface)
                    .border(1, t.border)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        ui.text(avatar_glyph(&bot.avatar, &bot.name)).text_size(24.);
                    });
                ui.column().gap(2.).w_fill().children(|ui| {
                    ui.text(&bot.name).font_semibold().text_size(18.);
                    ui.text(format!("@{} · {}", bot.alias, status_label(&bot.status)))
                        .text_sm()
                        .muted();
                    if !detail.settings.description.is_empty() {
                        ui.text(&detail.settings.description)
                            .text_sm()
                            .w_fill()
                            .line_clamp(2);
                    }
                });
                let paused = bot.status != "active";
                if ui
                    .button(if paused { "恢复" } else { "暂停" })
                    .outline()
                    .clicked()
                {
                    calls.push(Call::Bot {
                        action: BotAction::SetStatus {
                            id: bot.id.clone(),
                            paused: !paused,
                        },
                    });
                }
                if ui
                    .button("设置")
                    .icon(I::Settings)
                    .outline()
                    .aria_label("Bot 设置")
                    .clicked()
                {
                    self.bots.server.page = 1;
                    self.bots.server.settings_section = 0;
                    self.bots.server.settings_message.clear();
                }
            });
            design::panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8.).children(|ui| {
                    ui.text(if self.bots.server.send_session.is_some() {
                        "工作会话"
                    } else {
                        "主对话"
                    })
                    .font_semibold();
                    ui.spacer();
                    let mut targets = vec![(None, "主对话（Bot 工作区）".to_string())];
                    for item in self
                        .bots
                        .server
                        .sessions
                        .iter()
                        .filter(|item| item.kind != "main")
                    {
                        targets.push((Some(item.session.clone()), item.title.clone()));
                    }
                    if self.bots.server.send_session.as_ref().is_some_and(|id| {
                        !targets.iter().any(|(value, _)| value.as_ref() == Some(id))
                    }) {
                        self.bots.server.send_session = None;
                    }
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.bots.server.send_session, &targets)
                            .small()
                            .w(240.)
                    );
                });
                ui.textarea(&mut self.bots.server.send_text)
                    .multiline(4)
                    .w_fill()
                    .placeholder(format!("给 {} 交代一件事，或问它手上的活…", bot.name));
                if self.bots.server.send_text.trim().is_empty() {
                    ui.key("bot-starter-prompts", |ui| {
                        ui.row().w_fill().gap(6.).children(|ui| {
                            for suggestion in
                                ["汇总近期各项目的进展与待办", "运行测试并审查近期代码改动"]
                            {
                                if ui.button(suggestion).small().outline().clicked() {
                                    self.bots.server.send_text = suggestion.to_string();
                                }
                            }
                        });
                    });
                }
                ui.row().w_fill().gap(8.).items_center().children(|ui| {
                    let disabled =
                        self.bots.server.send_text.trim().is_empty() || bot.status != "active";
                    if ui.button("发送").primary().disabled(disabled).clicked() {
                        let text = self.bots.server.send_text.trim().to_string();
                        self.bots.server.send_text.clear();
                        calls.push(Call::Bot {
                            action: BotAction::Send {
                                id: bot.id.clone(),
                                text,
                                request_id: Uuid::new_v4().to_string(),
                                session: self.bots.server.send_session.clone(),
                            },
                        });
                    }
                    ui.spacer();
                    if bot.status != "active" {
                        let warning = ui.theme().warning;
                        ui.text("Bot 已暂停，恢复后才能发送。")
                            .text_sm()
                            .text_color(warning);
                    }
                });
                ui.row().w_fill().gap(8.).items_center().children(|ui| {
                    ui.text("新开会话位置").text_sm().muted();
                    let mut project_choices = vec![(None, "它的工作区".to_string())];
                    for project_id in &detail.settings.authorized_projects {
                        let title = self
                            .view
                            .projects
                            .iter()
                            .find(|project| &project.id == project_id)
                            .map_or(project_id.as_str(), |project| project.title.as_str());
                        project_choices.push((Some(project_id.clone()), title.to_string()));
                    }
                    if self
                        .bots
                        .server
                        .new_session_project
                        .as_ref()
                        .is_some_and(|id| {
                            !project_choices
                                .iter()
                                .any(|(value, _)| value.as_ref() == Some(id))
                        })
                    {
                        self.bots.server.new_session_project = None;
                    }
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.bots.server.new_session_project, &project_choices,)
                            .small()
                            .w(220.)
                    );
                    if ui.button("新开会话").small().outline().clicked() {
                        let title = self
                            .bots
                            .server
                            .new_session_project
                            .as_ref()
                            .and_then(|id| self.view.projects.iter().find(|p| &p.id == id))
                            .map_or_else(
                                || format!("{} 工作会话", bot.name),
                                |project| format!("{} · {}", bot.name, project.title),
                            );
                        self.bots.server.select_new_session = true;
                        calls.push(Call::Bot {
                            action: BotAction::NewSession {
                                id: bot.id.clone(),
                                title,
                                project: self.bots.server.new_session_project.clone(),
                            },
                        });
                    }
                });
            });
            ui.row().w_fill().gap(6.).items_center().children(|ui| {
                for (index, label) in ["任务", "记忆", "文件"].iter().enumerate() {
                    let active = self.bots.server.active_tab == index as u8;
                    let button = ui.button(*label).small();
                    let button = if active {
                        button.primary()
                    } else {
                        button.outline()
                    };
                    if button.clicked() {
                        self.bots.server.active_tab = index as u8;
                    }
                }
                ui.spacer();
                ui.text(format!("{} 个会话", self.bots.server.sessions.len()))
                    .text_sm()
                    .muted();
            });
            match self.bots.server.active_tab {
                0 => self.bot_tasks_tab(ui, calls, &bot),
                1 => self.bot_memories_tab(ui, calls, &bot),
                _ => self.bot_files_tab(ui, calls, &bot),
            }
        });
    }

    fn bot_tasks_tab(&mut self, ui: &mut Ui<'_>, _calls: &mut Vec<Call>, _bot: &BotSummary) {
        let tasks = self.bots.server.tasks.clone();
        if tasks.is_empty() {
            ui.text("还没有任务记录。").muted();
            return;
        }
        for run in tasks {
            design::panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8.).children(|ui| {
                    ui.text(truncated(&run.prompt, 120))
                        .font_medium()
                        .w_fill()
                        .line_clamp(2);
                    ui.text(&run.state).text_sm().muted();
                });
                ui.row().w_fill().items_center().gap(8.).children(|ui| {
                    ui.text(format!("{} · {}", format_time(run.created), run.source))
                        .text_sm()
                        .muted()
                        .w_fill();
                    if let Some(seconds) = run.duration_secs {
                        ui.text(format!("耗时 {seconds} 秒")).text_sm().muted();
                    }
                    if ui.button("打开会话").small().outline().clicked() {
                        self.select(run.session.clone());
                    }
                });
                if !run.output.trim().is_empty() {
                    ui.text(truncated(&run.output, 180))
                        .text_sm()
                        .w_fill()
                        .muted()
                        .line_clamp(3);
                }
                if let Some(error) = &run.error
                    && !error.trim().is_empty()
                {
                    let danger = ui.theme().danger;
                    ui.text(truncated(error, 180))
                        .text_sm()
                        .text_color(danger)
                        .w_fill();
                }
            });
        }
    }

    fn bot_memories_tab(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>, bot: &BotSummary) {
        let memories = self.bots.server.memories.clone();
        design::panel(ui, |ui| {
            ui.text("保存一条记忆").font_semibold();
            ui.text_input(&mut self.bots.server.memory_key)
                .w_fill()
                .placeholder("记忆键，例如 发布偏好");
            ui.textarea(&mut self.bots.server.memory_body)
                .multiline(3)
                .w_fill()
                .placeholder("记忆内容");
            ui.row().w_fill().gap(8.).items_center().children(|ui| {
                let disabled = self.bots.server.memory_key.trim().is_empty();
                if ui.button("保存记忆").primary().disabled(disabled).clicked() {
                    let key = self.bots.server.memory_key.trim().to_string();
                    let body = self.bots.server.memory_body.clone();
                    self.bots.server.memory_key.clear();
                    self.bots.server.memory_body.clear();
                    calls.push(Call::Bot {
                        action: BotAction::MemorySave {
                            id: bot.id.clone(),
                            key,
                            body,
                        },
                    });
                }
                if !self.bots.server.memory_message.is_empty() {
                    ui.text(&self.bots.server.memory_message).text_sm().muted();
                }
            });
        });
        if memories.is_empty() {
            ui.text("还没有记忆。").muted();
            return;
        }
        for memory in memories {
            design::panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8.).children(|ui| {
                    ui.text(&memory.key).font_medium().w_fill();
                    ui.text(format!("v{}", memory.revision)).text_sm().muted();
                });
                ui.text(&memory.body).text_sm().w_fill().line_clamp(4);
                ui.row().w_fill().gap(6.).items_center().children(|ui| {
                    if memory.can_undo && ui.button("撤销").small().outline().clicked() {
                        calls.push(Call::Bot {
                            action: BotAction::MemoryUndo {
                                id: bot.id.clone(),
                                memory_id: memory.id.clone(),
                            },
                        });
                    }
                    if ui.button("删除").small().ghost().clicked() {
                        calls.push(Call::Bot {
                            action: BotAction::MemoryRemove {
                                id: bot.id.clone(),
                                memory_id: memory.id.clone(),
                            },
                        });
                    }
                    ui.text(format_time(memory.updated)).text_sm().muted();
                });
            });
        }
    }

    fn bot_files_tab(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>, bot: &BotSummary) {
        let files = self.bots.server.files.clone();
        design::panel(ui, |ui| {
            ui.row().w_fill().items_center().gap(8.).children(|ui| {
                ui.text(format!("工作区：{}", bot.workspace))
                    .text_sm()
                    .muted()
                    .w_fill()
                    .line_clamp(2);
                if ui.button("刷新文件").small().outline().clicked() {
                    calls.push(Call::Bot {
                        action: BotAction::Files { id: bot.id.clone() },
                    });
                }
            });
            if files.is_empty() {
                ui.text("工作区暂无文件。").muted();
            } else {
                for file in &files {
                    let label = if file.is_dir {
                        format!("{}/", file.path)
                    } else {
                        format!("{} ({} B)", file.path, file.size)
                    };
                    if ui.button(label).small().outline().clicked() && !file.is_dir {
                        self.bots.server.pending_file_read = Some(file.path.clone());
                        calls.push(Call::Bot {
                            action: BotAction::FileRead {
                                id: bot.id.clone(),
                                path: file.path.clone(),
                            },
                        });
                    }
                }
            }
            if !self.bots.server.file_message.is_empty() {
                let danger = ui.theme().danger;
                ui.text(&self.bots.server.file_message)
                    .text_sm()
                    .text_color(danger);
            }
            if !self.bots.server.file_preview_path.is_empty() {
                ui.text(format!("预览：{}", self.bots.server.file_preview_path))
                    .text_sm()
                    .font_medium();
                ui.text(truncated(&self.bots.server.file_preview, 8000))
                    .text_sm()
                    .w_fill()
                    .selectable();
            }
        });
    }
}
