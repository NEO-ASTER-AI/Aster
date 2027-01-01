use super::*;
use aster_protocol::{
    BotAction, BotAuditItem, BotDetail, BotFileItem, BotMemoryItem, BotRunItem, BotSessionItem,
    BotSettings, BotSummary, Call, Reply,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::CursorIcon;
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
    pub(crate) create_error: String,
    pub(crate) send_text: String,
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
            create_error: String::new(),
            send_text: String::new(),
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

pub(crate) fn alias_preview(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "@bot".into()
    } else {
        format!(
            "@{}",
            slug.chars().take(48).collect::<String>().trim_matches('-')
        )
    }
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
        self.bots.server.detail = Some(detail.clone());
        self.bots.server.creating = false;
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
            Reply::BotDetail(detail) => self.apply_bot_detail(detail),
            Reply::BotSessions(items) => self.bots.server.sessions = items.clone(),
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

        ui.row().fill().gap(0.).children(|ui| {
            let border = ui.theme().border;
            ui.column()
                .w(250.)
                .fill()
                .border(1, border)
                .p(12.)
                .gap(8.)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(4.).children(|ui| {
                        if ui.button("角色档案").small().outline().clicked() {
                            self.bots.tab = BotsTab::Local;
                        }
                        if ui.button("Bot 工作台").small().primary().clicked() {
                            self.bots.tab = BotsTab::Server;
                        }
                    });
                    if ui.button("+ 新建 Bot").primary().w_fill().clicked() {
                        self.bots.server.creating = true;
                        self.bots.server.create_error.clear();
                        self.bots.server.new_name.clear();
                        self.bots.server.new_role.clear();
                        self.bots.server.new_model.clear();
                        if self.bots.server.new_agent.is_empty() {
                            self.bots.server.new_agent = self
                                .view
                                .agents
                                .first()
                                .cloned()
                                .unwrap_or_else(|| self.agent.clone());
                        }
                    }
                    ui.scroll().w_fill().fill().gap(6.).children(|ui| {
                        let bots = self.bots.server.bots.clone();
                        for bot in bots {
                            let selected = self.bots.server.selected.as_deref() == Some(&bot.id);
                            let t = ui.theme();
                            let (_, card) = ui
                                .column()
                                .w_fill()
                                .bg(if selected {
                                    t.surface.mix(t.accent, 0.12)
                                } else {
                                    t.surface
                                })
                                .border(1, if selected { t.accent } else { t.border })
                                .rounded(10.)
                                .p(10.)
                                .gap(3.)
                                .hover(|s| s.border(1, t.border_strong))
                                .children_with_response(|ui| {
                                    ui.row().w_fill().items_center().gap(6.).children(|ui| {
                                        ui.text(&bot.name).font_medium().w_fill().line_clamp(1);
                                        let (label, color) = if bot.status == "active" {
                                            (status_label(&bot.status), t.success)
                                        } else {
                                            (status_label(&bot.status), t.warning)
                                        };
                                        ui.text(label).text_size(11.).text_color(color);
                                    });
                                    ui.row().w_fill().items_center().gap(6.).children(|ui| {
                                        ui.text(format!("@{}", bot.alias))
                                            .text_sm()
                                            .muted()
                                            .w_fill()
                                            .line_clamp(1);
                                        ui.text(format!("{} 个任务", bot.task_count))
                                            .text_size(11.)
                                            .muted();
                                    });
                                });
                            if card.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if card.clicked() {
                                self.bots_select_server_bot(bot.id.clone());
                            }
                        }
                    });
                });
            ui.scroll().fill().w_fill().p(16.).children(|ui| {
                if self.bots.server.creating {
                    self.bot_create_form(ui, &mut calls);
                } else if let Some(detail) = self.bots.server.detail.clone() {
                    if self.bots.server.page == 1 {
                        self.bots_settings_page(ui, &mut calls, &detail);
                    } else {
                        self.bot_home(ui, &mut calls, &detail);
                    }
                } else {
                    design::empty(
                        ui,
                        I::Users,
                        "还没有 Bot",
                        "点击左侧「+ 新建 Bot」创建第一个服务端 Bot。",
                    );
                }
            });
        });
        for call in calls {
            self.run(call);
        }
    }

    fn bot_create_form(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>) {
        ui.column().w_fill().max_w(720.).gap(10.).children(|ui| {
            ui.text("新建 Bot").font_semibold().text_size(18.);
            ui.text("名字").text_sm().font_medium();
            if ui
                .text_input(&mut self.bots.server.new_name)
                .w_fill()
                .placeholder("Bot 名称")
                .changed()
            {
                self.bots.server.create_error.clear();
            }
            let preview = alias_preview(self.bots.server.new_name.trim());
            ui.text(format!("代号预览：{preview}"))
                .text_sm()
                .muted();
            let duplicate = self.bots.server.bots.iter().any(|bot| {
                bot.name.trim().to_lowercase()
                    == self.bots.server.new_name.trim().to_lowercase()
                    && !self.bots.server.new_name.trim().is_empty()
            });
            if duplicate {
                let danger = ui.theme().danger;
                ui.text("不可与其他 Bot 重复。")
                    .text_sm()
                    .text_color(danger);
            }
            ui.text("职责 ROLE.md").text_sm().font_medium();
            if ui.button("从示例开始").small().outline().clicked() {
                self.bots.server.new_role = "你负责整理项目进展、识别风险，并把结论写成清晰可执行的下一步。只依据真实证据汇报，不编造未验证结果。".into();
            }
            ui.textarea(&mut self.bots.server.new_role)
                .multiline(6)
                .w_fill()
                .placeholder("角色职责、工作边界与交付格式");
            ui.text("Agent").text_sm().font_medium();
            let agents: Vec<(String, String)> = self
                .view
                .agents
                .iter()
                .map(|agent| (agent.clone(), agent.clone()))
                .collect();
            if agents.is_empty() {
                ui.text_input(&mut self.bots.server.new_agent)
                    .w_fill()
                    .placeholder("Agent 名称");
            } else {
                let mut selected = self.bots.server.new_agent.clone();
                if selected.is_empty() {
                    selected = agents[0].0.clone();
                }
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut selected, &agents).w_fill()
                );
                self.bots.server.new_agent = selected;
            }
            ui.text("模型（可选）").text_sm().font_medium();
            ui.text_input(&mut self.bots.server.new_model)
                .w_fill()
                .placeholder("留空沿用 Agent 默认模型");
            if !self.bots.server.create_error.is_empty() {
                let danger = ui.theme().danger;
                ui.text(&self.bots.server.create_error)
                    .text_sm()
                    .text_color(danger);
            }
            ui.row().w_fill().gap(8.).items_center().children(|ui| {
                if ui.button("取消").outline().clicked() {
                    self.bots.server.creating = false;
                    self.bots.server.create_error.clear();
                }
                let disabled = self.bots.server.new_name.trim().is_empty()
                    || duplicate
                    || self.bots.server.new_agent.trim().is_empty();
                if ui.button("创建").primary().disabled(disabled).clicked() {
                    if disabled {
                        self.bots.server.create_error = "请填写不重复的名字并选择 Agent。".into();
                    } else {
                        calls.push(Call::Bot {
                            action: BotAction::Create {
                                name: self.bots.server.new_name.trim().to_string(),
                                role_md: self.bots.server.new_role.clone(),
                                agent: self.bots.server.new_agent.trim().to_string(),
                                model: {
                                    let value = self.bots.server.new_model.trim();
                                    if value.is_empty() {
                                        None
                                    } else {
                                        Some(value.to_string())
                                    }
                                },
                                avatar: None,
                            },
                        });
                    }
                }
            });
        });
    }

    fn bot_home(&mut self, ui: &mut Ui<'_>, calls: &mut Vec<Call>, detail: &BotDetail) {
        let bot = detail.bot.clone();
        ui.column().w_fill().max_w(820.).gap(12.).children(|ui| {
            ui.row().w_fill().items_center().gap(8.).children(|ui| {
                ui.column().gap(2.).w_fill().children(|ui| {
                    ui.text(&bot.name).font_semibold().text_size(18.);
                    ui.text(format!("@{} · {}", bot.alias, status_label(&bot.status)))
                        .text_sm()
                        .muted();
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
                if ui.button("设置").icon(I::Settings).outline().clicked() {
                    self.bots.server.page = 1;
                    self.bots.server.settings_section = 0;
                    self.bots.server.settings_message.clear();
                }
            });
            design::panel(ui, |ui| {
                ui.text("主对话").font_semibold();
                ui.textarea(&mut self.bots.server.send_text)
                    .multiline(4)
                    .w_fill()
                    .placeholder("把任务交给这个 Bot…");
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
                                session: None,
                            },
                        });
                    }
                    if ui.button("新开会话").outline().clicked() {
                        calls.push(Call::Bot {
                            action: BotAction::NewSession {
                                id: bot.id.clone(),
                                title: format!("{} 新会话", bot.name),
                            },
                        });
                    }
                    if bot.status != "active" {
                        let warning = ui.theme().warning;
                        ui.text("Bot 已暂停，恢复后才能发送。")
                            .text_sm()
                            .text_color(warning);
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
