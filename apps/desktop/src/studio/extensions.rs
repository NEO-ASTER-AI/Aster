use super::*;
use aster_protocol::{
    ExtensionAction as Op, Format, Node, Package, PackageSource, Routine, RoutineRun, ScheduleSpec,
    Step, Workflow,
};
use cpui::CursorIcon;
use sha2::{Digest, Sha256};
mod routines;
pub(crate) mod skill_file;

fn ext(action: Op) -> Call {
    Call::Extension { action }
}
fn skill_digest(skill: &aster_protocol::Skill) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(skill).unwrap_or_default())
    )
}
fn template_id(name: &str) -> &'static str {
    if name == "项目审查与归档" {
        "00000000-0000-4000-8000-000000000001"
    } else {
        "00000000-0000-4000-8000-000000000002"
    }
}
fn unique_template_name(base: &str, workflows: &[Workflow]) -> String {
    if !workflows.iter().any(|workflow| workflow.name == base) {
        return base.to_owned();
    }
    (2..)
        .map(|suffix| format!("{base}（模板 {suffix}）"))
        .find(|name| !workflows.iter().any(|workflow| &workflow.name == name))
        .unwrap_or_else(|| base.to_owned())
}
fn market_compact(width: f32) -> bool {
    width < 640.
}
fn market_columns(width: f32) -> usize {
    if width >= 1500. { 2 } else { 1 }
}
fn template_columns(width: f32) -> u32 {
    if width >= 760. {
        3
    } else if width >= 500. {
        2
    } else {
        1
    }
}
fn chip(ui: &mut Ui<'_>, symbol: I, text: &str) {
    let t = ui.theme();
    ui.row()
        .px(7)
        .py(2)
        .rounded(6)
        .bg(t.muted)
        .gap(4)
        .items_center()
        .children(|ui| {
            ui.icon(symbol).size(11).text_color(t.muted_foreground);
            ui.text(text).text_size(11).text_color(t.muted_foreground);
        });
}
fn template_card(ui: &mut Ui<'_>, template: &routines::Template, enabled: bool) -> bool {
    let t = ui.theme();
    let (_, card) = ui
        .column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(12)
        .p(13)
        .gap(8)
        .disabled(!enabled)
        .hover(|s| s.border(1, t.border_strong))
        .children_with_response(|ui| {
            ui.text(template.name)
                .text_size(13.5)
                .font_medium()
                .w_fill()
                .line_clamp(1);
            ui.text(template.description)
                .muted()
                .text_sm()
                .w_fill()
                .line_clamp(2)
                .line_height(18);
            ui.flow().w_fill().gap(6).items_center().children(|ui| {
                chip(ui, I::Clock, template.period);
                chip(ui, I::ShieldCheck, "目标会话权限");
            });
        });
    if enabled && card.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    enabled && card.clicked()
}
fn action_button(ui: &mut Ui<'_>, label: &str, symbol: I, compact: bool) -> bool {
    let button = ui.button(label).icon(symbol).small().outline();
    if compact {
        button.icon_only().tooltip(label).clicked()
    } else {
        button.clicked()
    }
}

/// Non-destructive primary CTAs reuse the shared light-blue soft primary pill.
fn soft_primary_button(ui: &mut Ui<'_>, label: &str, small: bool, enabled: bool) -> bool {
    let t = ui.theme();
    let theme = crate::design::soft_primary_theme(t, enabled, t.is_dark());
    ui.with_theme(theme, |ui| {
        let button = ui.button(label).disabled(!enabled);
        if small {
            button.small().primary().clicked()
        } else {
            button.primary().clicked()
        }
    })
}
/// Units the custom interval counts in; the server still stores plain seconds.
const INTERVAL_UNITS: [(u32, &str); 4] = [
    (60, "分钟"),
    (3_600, "小时"),
    (86_400, "天"),
    (604_800, "周"),
];

/// The largest offered unit that expresses `seconds` exactly, with the amount counted in it.
fn interval_amount_and_unit(seconds: u32) -> Option<(String, u32)> {
    INTERVAL_UNITS
        .iter()
        .rev()
        .find(|(unit, _)| seconds != 0 && seconds.is_multiple_of(*unit))
        .map(|(unit, _)| ((seconds / unit).to_string(), *unit))
}

/// The seconds an amount in `unit` stands for, or why the input is not usable yet.
fn interval_seconds(amount: &str, unit: u32) -> Result<u32, String> {
    let typed = amount.trim();
    if typed.is_empty() {
        return Err("请填写间隔数值。".into());
    }
    let value: u64 = typed
        .parse()
        .map_err(|_| format!("「{typed}」不是整数，请填写数字。"))?;
    if value == 0 {
        return Err("数值至少为 1。".into());
    }
    let Some((unit_seconds, label)) = INTERVAL_UNITS
        .iter()
        .find(|(candidate, _)| *candidate == unit)
    else {
        return Err("请选择间隔单位。".into());
    };
    let total = value.checked_mul(u64::from(*unit_seconds));
    let Some(seconds) = total.and_then(|total| u32::try_from(total).ok()) else {
        return Err(format!(
            "{value} {label} 过大，换算后超过服务器允许的最大间隔。"
        ));
    };
    if !routines::valid_seconds(seconds) {
        return Err(format!(
            "换算为 {seconds} 秒，不在服务器允许的 60 到 31536000 秒之间。"
        ));
    }
    Ok(seconds)
}

/// Why a draft cannot be saved under its current name, if it cannot.
fn routine_name_problem(name: &str, routines: &[Routine], editing: Option<&str>) -> Option<String> {
    let typed = name.trim();
    if typed.is_empty() {
        return Some("请填写任务名称。".into());
    }
    routines
        .iter()
        .any(|routine| routine.name.trim() == typed && Some(routine.id.as_str()) != editing)
        .then(|| format!("已存在同名定时任务「{typed}」，请换一个名称。"))
}

/// The list's own "下次运行 … UTC" wording, previewed for a draft before it is saved.
fn next_run_preview(now: i64, seconds: u32) -> String {
    if seconds == 0 {
        return "保存后无定时触发。".into();
    }
    if now <= 0 {
        return "下次运行时间将在保存后由服务器给出。".into();
    }
    format!(
        "保存后下次运行 {} UTC",
        utc_time(now.saturating_add(i64::from(seconds)))
    )
}

#[derive(Default)]
pub(crate) struct Extensions {
    catalog: Vec<Package>,
    expand: String,
    input: String,
    routines: Vec<Routine>,
    runs_for: Option<String>,
    runs: Vec<RoutineRun>,
    runs_loading: bool,
    reveal: Option<String>,
    key: Option<(String, String)>,
    remove: Option<String>,
    market_query: String,
    market_category: String,
    use_session: String,
    editing: Option<RoutineDraft>,
    /// Custom interval form state: the typed amount, its unit, and whether that row is open.
    interval_amount: String,
    interval_unit: u32,
    interval_custom: bool,
    local_import: Option<aster_protocol::Skill>,
    local_import_error: Option<String>,
    local_import_pending: Option<(String, String)>,
    local_import_notice: Option<String>,
    skill_export: Option<Vec<u8>>,
    preview: Vec<i64>,
    preview_ready: bool,
    schedule_error: String,
    bot_options_requested: bool,
}
#[derive(Clone)]
struct RoutineDraft {
    id: Option<String>,
    name: String,
    session: String,
    prompt: String,
    seconds: u32,
    seconds_input: String,
    mode: u8,
    time_input: String,
    weekdays: Vec<bool>,
    cron_input: String,
    once_input: String,
    bot_id: Option<String>,
}
impl Default for RoutineDraft {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            session: String::new(),
            prompt: String::new(),
            seconds: 86_400,
            seconds_input: 86_400.to_string(),
            mode: 0,
            time_input: "09:00".into(),
            weekdays: vec![false; 7],
            cron_input: "0 9 * * 1-5".into(),
            once_input: String::new(),
            bot_id: None,
        }
    }
}
impl Extensions {
    pub(crate) fn catalog(&self) -> &[Package] {
        &self.catalog
    }

    pub(super) fn routines(&self) -> &[Routine] {
        &self.routines
    }

    #[cfg(test)]
    pub(crate) fn editing_draft(&self) -> Option<(Option<&str>, &str, &str, u32)> {
        self.editing.as_ref().map(|draft| {
            (
                draft.id.as_deref(),
                draft.name.as_str(),
                draft.session.as_str(),
                draft.seconds,
            )
        })
    }

    /// Open a draft in the form, seeding the custom interval row from its seconds.
    fn open_draft(&mut self, draft: RoutineDraft) {
        let seeded = interval_amount_and_unit(draft.seconds);
        self.interval_custom = routines::interval_index(draft.seconds) >= routines::INTERVALS.len();
        self.interval_amount = seeded
            .as_ref()
            .map(|(amount, _)| amount.clone())
            .unwrap_or_default();
        self.interval_unit = seeded.map_or(3_600, |(_, unit)| unit);
        self.editing = Some(draft);
        self.preview.clear();
        self.preview_ready = false;
        self.schedule_error.clear();
        self.bot_options_requested = false;
    }

    pub(super) fn reveal_routine(&mut self, id: &str) -> bool {
        if !self.routines.iter().any(|routine| routine.id == id) {
            return false;
        }
        self.reveal = Some(id.to_owned());
        true
    }

    pub(crate) fn prepare_schedule(
        &mut self,
        name: String,
        session: String,
        prompt: String,
    ) -> bool {
        if self.editing.is_some() {
            return false;
        }
        self.open_draft(RoutineDraft {
            id: None,
            name,
            session,
            prompt,
            seconds: 86400,
            seconds_input: "86400".into(),
            ..RoutineDraft::default()
        });
        true
    }

    pub(super) fn receive(&mut self, op: Op, reply: Reply) -> Vec<Call> {
        match reply {
            Reply::Catalog(items) => {
                if let Some((name, expected)) = &self.local_import_pending
                    && items.iter().any(|item| {
                        item.skill.name == *name
                            && item.installed == Some(item.skill.version)
                            && item.source == PackageSource::Installed
                            && item.digest == *expected
                    })
                {
                    self.local_import_pending = None;
                    self.local_import = None;
                    self.local_import_notice = Some("本机技能已安装到当前 Server。".into());
                }
                self.catalog = items;
            }
            Reply::Routines(items) => {
                if matches!(
                    op,
                    Op::Create { .. } | Op::UpdateRoutine { .. } | Op::SaveRoutine { .. }
                ) {
                    self.editing = None;
                }
                if let Some((id, _)) = &self.key
                    && !items.iter().any(|r| &r.id == id && r.webhook)
                {
                    self.key = None
                }
                let mut refresh_runs = None;
                if let Some(open) = self.runs_for.clone() {
                    match items.iter().find(|r| r.id == open) {
                        None => {
                            self.runs_for = None;
                            self.runs.clear();
                            self.runs_loading = false;
                        }
                        Some(updated) => {
                            let changed =
                                self.routines
                                    .iter()
                                    .find(|r| r.id == open)
                                    .is_none_or(|old| {
                                        old.last_task != updated.last_task
                                            || old.last_state != updated.last_state
                                    });
                            if changed {
                                self.runs_loading = true;
                                refresh_runs = Some(open);
                            }
                        }
                    }
                }
                self.routines = items;
                if let Some(id) = refresh_runs {
                    return vec![ext(Op::RoutineRuns { id })];
                }
            }
            Reply::RoutineRuns(items) => {
                if let Op::RoutineRuns { id } = &op
                    && self.runs_for.as_deref() == Some(id.as_str())
                {
                    self.runs = items;
                    self.runs_loading = false;
                }
            }
            Reply::SchedulePreview { next, .. } => {
                if self.editing.is_some() {
                    self.preview = next;
                    self.preview_ready = true;
                    self.schedule_error.clear();
                }
            }
            Reply::Hook { key } => {
                if let Op::Webhook { id, .. } = op {
                    self.key = Some((id, key))
                }
                return vec![ext(Op::Routines)];
            }
            Reply::Triggered { .. } => return vec![ext(Op::Routines)],
            _ => (),
        }
        vec![]
    }
    pub(super) fn skills(
        &mut self,
        ui: &mut Ui<'_>,
        view: &View,
        workflows: &[Workflow],
        out: &mut Changes,
    ) {
        if let Some([path]) = ui.file_dialog_result("studio-skill-import") {
            self.local_import_error = None;
            self.local_import = None;
            let result = (|| {
                if !path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
                {
                    return Err("请选择名为 SKILL.md 的文件".into());
                }
                let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
                if metadata.len() > 64 * 1024 {
                    return Err("SKILL.md 超过 64 KiB 限制".into());
                }
                skill_file::parse(&std::fs::read(path).map_err(|error| error.to_string())?)
            })();
            match result {
                Ok(skill) => self.local_import = Some(skill),
                Err(error) => self.local_import_error = Some(error),
            }
        }
        if let Some([path]) = ui.file_dialog_result("studio-skill-export")
            && let Some(body) = self.skill_export.take()
        {
            out.actions.push(Action::Export(path.clone(), body));
        }
        let t = ui.theme();
        let compact = market_compact(ui.available_width());
        ui.row().w_fill().items_end().gap(10).children(|ui| {
            ui.column().gap(3).w_fill().children(|ui| {
                ui.row().gap(8).items_center().children(|ui| {
                    ui.text("技能").text_size(16).font_semibold();
                    ui.text(format!("{} 个", self.catalog.len()))
                        .text_sm()
                        .muted();
                });
                ui.text("本机目录里的技能：先查看完整指令和摘要，安装后在目标会话里运行；也可以导入本地 SKILL.md。")
                    .muted()
                    .text_sm()
                    .w_fill()
                    .line_height(18);
            });
            if ui
                .button("导入本地技能")
                .icon(I::Upload)
                .small()
                .outline()
                .clicked()
            {
                ui.show_file_dialog(
                    "studio-skill-import",
                    cpui::FileDialog::open_file().title("选择 SKILL.md"),
                );
            }
            if icon(ui, "刷新技能目录", I::Refresh) {
                out.call(ext(Op::Catalog));
            }
        });
        if let Some(notice) = &self.local_import_notice {
            ui.text(notice).text_sm().muted().w_fill();
        }
        if let Some(error) = &self.local_import_error {
            panel(ui, |ui| {
                let danger = ui.theme().danger;
                ui.text(error).text_sm().text_color(danger).w_fill();
            });
        }
        if let Some(skill) = &self.local_import {
            panel(ui, |ui| {
                ui.text("本机技能审核预览").font_semibold().w_fill();
                ui.text(format!("{} · v{}", skill.name, skill.version))
                    .w_fill();
                ui.text(&skill.description).muted().w_fill();
                ui.text(&skill.instructions).selectable().w_fill();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text("SHA-256").text_sm().muted();
                    ui.text(skill_digest(skill))
                        .mono()
                        .text_sm()
                        .selectable()
                        .w_fill();
                });
                let reserved = self.catalog.iter().any(|item| {
                    item.skill.name == skill.name && item.source != PackageSource::Installed
                });
                if reserved {
                    let danger = ui.theme().danger;
                    ui.text("该名称已被内置或 Server 目录占用，请从对应目录卡片安装。")
                        .text_sm()
                        .text_color(danger)
                        .w_fill();
                } else if view.role != Role::Admin {
                    ui.text("需 Server 管理员审核并安装。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    let installed_version = self
                        .catalog
                        .iter()
                        .find(|item| item.skill.name == skill.name)
                        .and_then(|item| item.installed);
                    let version_ok =
                        installed_version.is_none_or(|version| skill.version > version);
                    ui.row().w_fill().gap(8).children(|ui| {
                        if soft_primary_button(ui, "确认安装到 Server", false, version_ok) {
                            let digest = skill_digest(skill);
                            self.local_import_pending = Some((skill.name.clone(), digest.clone()));
                            out.call(ext(Op::ImportLocalSkill {
                                skill: skill.clone(),
                                digest,
                            }));
                        }
                        if let Some(version) = installed_version
                            && !version_ok
                        {
                            ui.text(format!("本机版本需高于已装 v{version}。"))
                                .text_sm()
                                .muted();
                        }
                    });
                }
            });
        }
        let mut categories = vec![(String::new(), "所有分类")];
        let mut seen = std::collections::BTreeSet::new();
        for pkg in &self.catalog {
            if !pkg.category.is_empty() && seen.insert(pkg.category.clone()) {
                categories.push((pkg.category.clone(), pkg.category.as_str()));
            }
        }
        let mut sessions: Vec<_> = view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| (s.id.clone(), s.title.clone()))
            .collect();
        if sessions.is_empty()
            && let Some(s) = view.active.as_ref().filter(|s| !s.archived)
        {
            sessions.push((s.id.clone(), s.title.clone()));
        }
        if self.use_session.is_empty() || !sessions.iter().any(|(id, _)| id == &self.use_session) {
            self.use_session = view
                .active
                .as_ref()
                .filter(|s| !s.archived)
                .map(|s| s.id.clone())
                .or_else(|| sessions.first().map(|(id, _)| id.clone()))
                .unwrap_or_default();
        }
        let show_session = !sessions.is_empty()
            && view.role.can_run()
            && self.catalog.iter().any(|pkg| pkg.installed.is_some());
        if compact {
            ui.text_input(&mut self.market_query)
                .icon(I::Search)
                .clearable()
                .w_fill()
                .placeholder("搜索技能名称、说明或指令");
            ui.row().w_fill().gap(8).children(|ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.market_category, &categories).w_fill()
                );
                if show_session {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.use_session, &sessions)
                            .w_fill()
                            .tooltip("运行已安装技能的目标会话")
                    );
                }
            });
        } else {
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut self.market_query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .placeholder("搜索技能名称、说明或指令");
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.market_category, &categories).w(170)
                );
                if show_session {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.use_session, &sessions)
                            .w(190)
                            .tooltip("运行已安装技能的目标会话")
                    );
                }
            });
        }
        if self.catalog.is_empty() {
            panel(ui, |ui| {
                named(
                    ui,
                    "没有可用技能",
                    "在 Server 配置的 [[skills]] 中声明模板，重启后刷新。",
                    I::Package,
                )
            });
        }
        let query = self.market_query.to_lowercase();
        let columns = market_columns(ui.available_width());
        ui.grid_cols(columns as u32).gap(12).w_fill().children(|ui| {
            for pkg in self.catalog.iter().filter(|pkg| {
                (self.market_category.is_empty() || pkg.category == self.market_category)
                    && (query.is_empty()
                        || pkg.skill.name.to_lowercase().contains(&query)
                        || pkg.skill.description.to_lowercase().contains(&query)
                        || pkg.skill.instructions.to_lowercase().contains(&query))
            }) {
                let skill = &pkg.skill;
                ui.key(&skill.name, |ui| {
                    let active = self.expand == skill.name;
                    let installed = pkg.installed == Some(skill.version);
                    let conflict = pkg.installed.is_some() && !pkg.installed_matches_catalog;
                    let tone = if conflict {
                        t.danger
                    } else if installed {
                        t.success
                    } else {
                        t.accent
                    };
                    let version_status = match pkg.installed {
                        Some(version) if conflict => {
                            format!("版本冲突：已装 v{version} / 目录 v{}", skill.version)
                        }
                        Some(version) if version == skill.version => {
                            format!("已安装 v{version}")
                        }
                        Some(version) => format!("可升级 v{version} → v{}", skill.version),
                        None => format!("可安装 v{}", skill.version),
                    };
                    let source = match pkg.source {
                        PackageSource::BuiltIn => "Aster 内置",
                        PackageSource::Server => "当前 Server 目录",
                        PackageSource::Installed => "已安装到当前 Server",
                        PackageSource::Remote => "公共市场目录",
                    };
                    let category = if pkg.category.is_empty() {
                        "Server 目录"
                    } else {
                        &pkg.category
                    };
                    ui.column()
                        .w_fill()
                        .bg(t.surface)
                        .border(1, t.border)
                        .rounded(12)
                        .p(12)
                        .gap(8)
                        .children(|ui| {
                            ui.row().w_fill().gap(10).items_start().children(|ui| {
                                ui.row().p(8).rounded(10).bg(t.muted).children(|ui| {
                                    ui.icon(I::Package)
                                        .size(16)
                                        .text_color(t.muted_foreground);
                                });
                                ui.column().w_fill().gap(3).children(|ui| {
                                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                                        ui.text(&skill.name).font_medium().line_clamp(1);
                                        ui.text(format!("v{}", skill.version))
                                            .text_size(11)
                                            .muted();
                                    });
                                    ui.text(&skill.description)
                                        .muted()
                                        .text_sm()
                                        .w_fill()
                                        .line_clamp(2);
                                    ui.flow().w_fill().gap(6).items_center().children(|ui| {
                                        badge(ui, &version_status, tone);
                                        ui.text(format!("{source} · {category}"))
                                            .text_size(11)
                                            .muted();
                                    });
                                });
                                ui.row().gap(6).items_center().children(|ui| {
                                    if ui
                                        .button(if active { "收起" } else { "查看" })
                                        .small()
                                        .outline()
                                        .clicked()
                                    {
                                        self.expand = if active {
                                            String::new()
                                        } else {
                                            skill.name.clone()
                                        };
                                        self.input.clear();
                                    }
                                    if view.role == Role::Admin {
                                        if pkg.installed.is_some()
                                            && ui.button("卸载").small().ghost().clicked()
                                        {
                                            out.call(ext(Op::Uninstall {
                                                name: skill.name.clone(),
                                            }))
                                        }
                                        if !installed
                                            && !conflict
                                            && soft_primary_button(
                                                ui,
                                                if pkg.installed.is_some() {
                                                    "升级"
                                                } else {
                                                    "安装"
                                                },
                                                true,
                                                true,
                                            )
                                        {
                                            out.call(ext(Op::Install {
                                                name: skill.name.clone(),
                                                digest: pkg.digest.clone(),
                                            }))
                                        }
                                    }
                                });
                            });
                            if active {
                                ui.text(&skill.instructions).selectable().w_fill();
                                if conflict {
                                    let detail = if pkg.installed.unwrap_or_default() > skill.version {
                                        "已安装版本高于当前目录。更新 Server 目录后再升级，或先卸载后安装目录版本。"
                                    } else {
                                        "摘要与当前目录不一致。安装会被拒绝；可先卸载，再安装目录版本。"
                                    };
                                    ui.text(detail).text_sm().text_color(t.danger).w_fill();
                                }
                                ui.text(&pkg.digest)
                                    .muted()
                                    .text_size(11)
                                    .selectable()
                                    .w_fill();
                                if installed && view.role.can_run() {
                                    ui.textarea(&mut self.input)
                                        .multiline(2)
                                        .placeholder("传给技能的输入")
                                        .w_fill();
                                }
                                ui.flow().w_fill().gap(8).items_center().children(|ui| {
                                    if ui
                                        .button("导出 SKILL.md")
                                        .small()
                                        .outline()
                                        .clicked()
                                    {
                                        self.skill_export = Some(skill_file::render(skill));
                                        ui.show_file_dialog(
                                            "studio-skill-export",
                                            cpui::FileDialog::save_file()
                                                .file_name(format!("{}.SKILL.md", skill.name)),
                                        );
                                    }
                                    if installed
                                        && view.role.can_run()
                                        && !self.use_session.is_empty()
                                        && ui
                                            .button("在当前会话运行")
                                            .icon(I::Play)
                                            .small()
                                            .primary()
                                            .clicked()
                                    {
                                        out.call(ext(Op::UseSkill {
                                            name: skill.name.clone(),
                                            session: self.use_session.clone(),
                                            input: self.input.clone(),
                                            request_id: Uuid::new_v4().to_string(),
                                        }));
                                    }
                                });
                            }
                        });
                });
            }
        });
        if !self.market_query.is_empty()
            && !self.catalog.iter().any(|pkg| {
                (self.market_category.is_empty() || pkg.category == self.market_category)
                    && (pkg.skill.name.to_lowercase().contains(&query)
                        || pkg.skill.description.to_lowercase().contains(&query)
                        || pkg.skill.instructions.to_lowercase().contains(&query))
            })
        {
            empty(ui, I::Search, "没有匹配的技能", "调整搜索词或分类后重试。");
        }
        self.workflow_templates(ui, view, workflows, out);
    }
    fn workflow_templates(
        &self,
        ui: &mut Ui<'_>,
        view: &View,
        workflows: &[Workflow],
        out: &mut Changes,
    ) {
        ui.text("工作流模板").text_size(16).font_semibold();
        ui.text("Aster 内置的可编辑模板；添加后会出现在工作流列表中。")
            .muted()
            .text_sm()
            .w_fill()
            .line_height(18);
        let agent = view
            .active
            .as_ref()
            .map(|s| s.agent.as_str())
            .or_else(|| view.agents.first().map(String::as_str))
            .unwrap_or_default();
        for template in ["项目审查与归档", "计划、审批与交付"] {
            let id = template_id(template);
            let installed = workflows.iter().any(|w| w.id == id);
            panel(ui, |ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    named(
                        ui,
                        template,
                        if template == "项目审查与归档" {
                            "执行审查、请求人工确认，再保存 Markdown 交付。"
                        } else {
                            "先生成计划，经人工审批后整理最终交付。"
                        },
                        I::GitBranch,
                    );
                    label(ui, "Aster 内置模板");
                    if installed {
                        badge(ui, "已添加 / 可编辑", ui.theme().success);
                    } else if view.role.can_review()
                        && !agent.is_empty()
                        && soft_primary_button(ui, "添加到工作流", true, true)
                    {
                        let workflow = if template == "项目审查与归档" {
                            Workflow {
                                id: id.into(),
                                name: unique_template_name(template, workflows),
                                revision: 0,
                                nodes: vec![
                                    Node {
                                        key: "N1".into(),
                                        next: Some("N2".into()),
                                        step: Step::Agent {
                                            agent: agent.into(),
                                            prompt: "请审查项目当前状态，列出发现、风险和建议。\n{{input}}".into(),
                                        },
                                    },
                                    Node {
                                        key: "N2".into(),
                                        next: Some("N3".into()),
                                        step: Step::Approval {
                                            message: "请检查审查结果，批准后生成归档文档。".into(),
                                            on_deny: None,
                                        },
                                    },
                                    Node {
                                        key: "N3".into(),
                                        next: None,
                                        step: Step::Artifact {
                                            title: "项目审查报告".into(),
                                            format: Format::Markdown,
                                        },
                                    },
                                ],
                            }
                        } else {
                            Workflow {
                                id: id.into(),
                                name: unique_template_name(template, workflows),
                                revision: 0,
                                nodes: vec![
                                    Node {
                                        key: "N1".into(),
                                        next: Some("N2".into()),
                                        step: Step::Agent {
                                            agent: agent.into(),
                                            prompt: "请基于输入整理执行计划，写清目标、步骤和验收条件。\n{{input}}".into(),
                                        },
                                    },
                                    Node {
                                        key: "N2".into(),
                                        next: Some("N3".into()),
                                        step: Step::Approval {
                                            message: "请检查计划并批准执行。".into(),
                                            on_deny: None,
                                        },
                                    },
                                    Node {
                                        key: "N3".into(),
                                        next: None,
                                        step: Step::Artifact {
                                            title: "执行交付".into(),
                                            format: Format::Markdown,
                                        },
                                    },
                                ],
                            }
                        };
                        out.call(flow(Flow::Save { workflow }));
                    }
                });
            });
        }
    }
    pub(super) fn bots(&mut self, ui: &mut Ui<'_>, view: &View, out: &mut Changes) {
        let t = ui.theme();
        let can_manage = view.role == Role::Admin;
        let can_run = view.role.can_run();
        ui.text("按计划运行的智能体任务，只在你给的权限和目标会话里执行。")
            .muted()
            .text_sm()
            .w_fill()
            .line_height(18);
        let enabled = self.routines.iter().filter(|r| r.enabled).count();
        let mut open_new = false;
        ui.column()
            .w_fill()
            .items_center()
            .gap(8)
            .rounded(14)
            .border(1, t.border)
            .bg(crate::design::chip_bg(t.is_dark()))
            .px(24)
            .py(24)
            .children(|ui| {
                routines::paint_dots(ui);
                if self.routines.is_empty() {
                    ui.text("还没有定时任务").text_size(15).font_semibold();
                    ui.text("定时任务会在主机按计划把提示词发给目标会话。")
                        .muted()
                        .text_sm()
                        .line_clamp(2);
                } else {
                    ui.text(format!("已有 {} 个定时任务", self.routines.len()))
                        .text_size(15)
                        .font_semibold();
                    ui.text(format!(
                        "{} 个正在启用。任务保存在服务器，已错过的周期会合并，下次运行时间按 UTC 显示。",
                        enabled
                    ))
                    .muted()
                    .text_sm()
                    .line_clamp(2);
                }
                let theme = crate::design::soft_primary_theme(t, can_manage, t.is_dark());
                let clicked = ui.with_theme(theme, |ui| {
                    let button = ui.button("新建定时任务").icon(I::Plus).primary();
                    if can_manage {
                        button.clicked()
                    } else {
                        button
                            .disabled(true)
                            .tooltip(if can_run {
                                "需要 Server 管理员权限"
                            } else {
                                "当前角色为只读，无法创建定时任务"
                            });
                        false
                    }
                });
                if clicked {
                    open_new = true;
                }
                if !can_manage {
                    ui.text(if can_run {
                        "创建定时任务需要 Server 管理员权限。"
                    } else {
                        "当前角色为只读，无法创建定时任务。"
                    })
                    .text_sm()
                    .muted();
                }
            });
        if open_new {
            self.open_draft(routines::new_routine_draft(view));
        }
        if let Some(draft) = &mut self.editing {
            let mut save = false;
            let mut cancel = false;
            let mut preview_click = false;
            let mut blocked = false;
            let mut use_schedule = false;
            let creating = draft.id.is_none();
            let mut sessions: Vec<_> = view
                .sessions
                .iter()
                .filter(|s| !s.archived)
                .map(|s| (s.id.clone(), s.title.clone()))
                .collect();
            if draft.session.is_empty() && !sessions.is_empty() {
                draft.session = sessions[0].0.clone();
            }
            if !draft.session.is_empty() && !sessions.iter().any(|(id, _)| id == &draft.session) {
                sessions.push((draft.session.clone(), "当前会话（已归档）".into()));
            }
            panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(if creating {
                        "新建定时任务"
                    } else {
                        "编辑定时任务"
                    })
                    .font_semibold()
                    .w_fill();
                    if creating {
                        label(ui, "保存前不会运行");
                    }
                });
                ui.text("目标会话").text_sm().muted();
                if sessions.is_empty() {
                    ui.text("没有可用的未归档会话；请先在左侧打开一个会话。")
                        .text_sm()
                        .muted()
                        .w_fill();
                } else {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut draft.session, &sessions).w_fill()
                    );
                }
                ui.text_input(&mut draft.name)
                    .w_fill()
                    .placeholder("任务名称");
                let name_problem =
                    routine_name_problem(&draft.name, &self.routines, draft.id.as_deref());
                if let Some(problem) = &name_problem {
                    ui.text(problem).text_sm().text_color(t.danger).w_fill();
                }
                ui.textarea(&mut draft.prompt)
                    .multiline(3)
                    .w_fill()
                    .placeholder("每次执行的固定指令");
                ui.text("调度方式").text_sm().muted();
                if ui.tabs(&mut draft.mode, &routines::MODES).changed() {
                    self.preview.clear();
                    self.preview_ready = false;
                    self.schedule_error.clear();
                }
                let mut interval_result: Option<Result<u32, String>> = None;
                match draft.mode {
                    0 => {
                        let choices = routines::interval_choices();
                        let mut interval = if self.interval_custom {
                            routines::INTERVALS.len()
                        } else {
                            routines::interval_index(draft.seconds)
                        };
                        if crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut interval, &choices).w_fill()
                        )
                        .changed()
                        {
                            match routines::INTERVALS.get(interval) {
                                Some(&(seconds, _)) => {
                                    draft.seconds = seconds;
                                    draft.seconds_input = seconds.to_string();
                                    self.interval_custom = false;
                                }
                                None => {
                                    self.interval_custom = true;
                                    match interval_amount_and_unit(draft.seconds) {
                                        Some((amount, unit)) => {
                                            self.interval_amount = amount;
                                            self.interval_unit = unit;
                                        }
                                        None => self.interval_amount = Default::default(),
                                    }
                                }
                            }
                        }
                        interval_result = self
                            .interval_custom
                            .then(|| interval_seconds(&self.interval_amount, self.interval_unit));
                        if let Some(Ok(seconds)) = &interval_result {
                            draft.seconds = *seconds;
                            draft.seconds_input = seconds.to_string();
                        }
                        if self.interval_custom {
                            ui.text_input(&mut self.interval_amount)
                                .placeholder("数值")
                                .w_fill();
                            ui.tabs(&mut self.interval_unit, &INTERVAL_UNITS);
                        }
                        if let Some(Ok(_)) = &interval_result {
                            ui.text(format!("最终间隔：{} 秒", draft.seconds_input))
                                .text_sm()
                                .muted()
                                .w_fill();
                        } else if let Some(Err(reason)) = &interval_result {
                            ui.text(reason).text_sm().text_color(t.danger).w_fill();
                        }
                        if interval_result.as_ref().is_none_or(|result| result.is_ok()) {
                            ui.text(next_run_preview(view.server_now, draft.seconds))
                                .text_sm()
                                .muted()
                                .w_fill();
                        }
                    }
                    1 => {
                        ui.text_input(&mut draft.once_input)
                            .w_fill()
                            .placeholder("2027-01-05 09:30");
                        ui.text("本地时间，格式 YYYY-MM-DD HH:MM")
                            .text_sm()
                            .muted()
                            .w_fill();
                    }
                    2 => {
                        ui.text_input(&mut draft.time_input)
                            .w_fill()
                            .placeholder("09:00");
                    }
                    3 => {
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            for (selected, label) in
                                draft.weekdays.iter_mut().zip(routines::WEEKDAY_LABELS)
                            {
                                ui.checkbox(selected, label);
                            }
                        });
                        ui.text_input(&mut draft.time_input)
                            .w_fill()
                            .placeholder("09:00");
                    }
                    _ => {
                        ui.text_input(&mut draft.cron_input)
                            .w_fill()
                            .placeholder("0 9 * * 1-5");
                        ui.text(
                            "分(0-59) 时(0-23) 日(1-31) 月(1-12) 周(0-7，0/7 为周日)，支持 * , - /",
                        )
                        .text_sm()
                        .muted()
                        .w_fill();
                    }
                }
                let mut bot_choices: Vec<(String, String)> =
                    vec![(String::new(), "不用 Bot".into())];
                for (id, name) in crate::bot_picker_cache::bot_options() {
                    bot_choices.push((id, name));
                }
                if let Some(current) = draft.bot_id.as_deref()
                    && !bot_choices.iter().any(|(id, _)| id == current)
                {
                    bot_choices.push((current.to_owned(), current.to_owned()));
                }
                let mut bot_selection = draft.bot_id.clone().unwrap_or_default();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text("Bot").text_sm().muted();
                    let response = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut bot_selection, &bot_choices).w_fill()
                    );
                    if response.changed() {
                        if bot_selection.is_empty() {
                            draft.bot_id = None;
                        } else {
                            draft.bot_id = Some(bot_selection.clone());
                        }
                    }
                    if response.clicked() && !self.bot_options_requested && bot_choices.len() <= 1 {
                        self.bot_options_requested = true;
                        out.call(Call::Bot {
                            action: aster_protocol::BotAction::List,
                        });
                    }
                });
                let editing_scheduled = draft.id.as_ref().is_some_and(|id| {
                    self.routines
                        .iter()
                        .find(|routine| &routine.id == id)
                        .is_some_and(|routine| routine.schedule.is_some())
                });
                use_schedule = draft.mode != 0 || draft.bot_id.is_some() || editing_scheduled;
                let schedule_result = routines::schedule_spec(draft);
                self.schedule_error = if use_schedule {
                    match &schedule_result {
                        Err(reason) => reason.clone(),
                        _ => String::new(),
                    }
                } else {
                    String::new()
                };
                if !self.schedule_error.is_empty() {
                    ui.text(&self.schedule_error)
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                }
                if draft.session.trim().is_empty() {
                    ui.text("请选择目标会话。")
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                }
                if draft.prompt.trim().is_empty() {
                    ui.text("请填写每次执行的固定指令。")
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                }
                let interval_ok = interval_result.as_ref().is_none_or(|result| result.is_ok());
                blocked = name_problem.is_some()
                    || !interval_ok
                    || (use_schedule && schedule_result.is_err())
                    || draft.session.trim().is_empty()
                    || draft.prompt.trim().is_empty();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let preview_enabled = interval_ok && schedule_result.is_ok();
                    preview_click = ui
                        .button("预览")
                        .small()
                        .outline()
                        .disabled(!preview_enabled)
                        .clicked();
                    save = ui
                        .button(if creating {
                            "创建任务"
                        } else {
                            "保存任务"
                        })
                        .primary()
                        .disabled(blocked)
                        .clicked();
                    cancel = ui.button("取消").outline().clicked();
                });
                if self.preview_ready || !self.preview.is_empty() {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text("未来三次").text_sm().font_medium();
                        if self.preview.is_empty() {
                            ui.text("无未来触发时间").text_sm().muted().w_fill();
                        } else {
                            for at in &self.preview {
                                ui.text(routines::local_time(*at))
                                    .text_sm()
                                    .muted()
                                    .selectable()
                                    .w_fill();
                            }
                        }
                    });
                }
            });
            if preview_click && let Ok(schedule) = routines::schedule_spec(draft) {
                self.preview.clear();
                self.preview_ready = false;
                out.call(ext(Op::PreviewSchedule { schedule }));
            }
            if save && !blocked {
                let d = draft.clone();
                let action = if use_schedule {
                    routines::save_schedule_action(&d)
                } else {
                    routines::save_action(&d)
                };
                if let Some(action) = action {
                    out.call(ext(action));
                }
            } else if cancel {
                self.editing = None;
            }
        }
        ui.text("从示例开始").text_size(16).font_semibold();
        ui.text("选一个模板会预先填好新建表单，保存之前什么都不会运行。")
            .muted()
            .text_sm()
            .w_fill();
        let columns = template_columns(ui.available_width());
        let mut picked = None;
        ui.grid_cols(columns).gap(12).w_fill().children(|ui| {
            for template in routines::TEMPLATES.iter() {
                ui.key(template.name, |ui| {
                    if template_card(ui, template, can_manage) {
                        picked = Some(template);
                    }
                });
            }
        });
        if let Some(template) = picked {
            self.open_draft(routines::template_draft(template, view));
        }
        if !self.routines.is_empty() {
            ui.text("已有定时任务").text_size(16).font_semibold();
        }
        let mut start_edit = None;
        let mut toggle_runs = None;
        let reveal = self.reveal.take();
        let bot_names: std::collections::BTreeMap<String, String> =
            crate::bot_picker_cache::bot_options().into_iter().collect();
        for r in &self.routines {
            let (_, row) = ui.key(&r.id, |ui| {
                let period = routines::schedule_label(r);
                let title = view
                    .sessions
                    .iter()
                    .find(|s| s.id == r.session)
                    .map(|s| s.title.as_str())
                    .unwrap_or("已归档");
                let narrow = ui.available_width() < 640.;
                ui.column()
                    .w_fill()
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded(12)
                    .p(12)
                    .gap(8)
                    .children_with_response(|ui| {
                        ui.row().w_fill().items_center().gap(10).children(|ui| {
                            ui.row().p(8).rounded(10).bg(t.muted).children(|ui| {
                                ui.icon(I::Clock).size(16).text_color(t.muted_foreground);
                            });
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.row().w_fill().gap(6).items_center().children(|ui| {
                                    ui.text(&r.name).font_medium().line_clamp(1);
                                    if !r.enabled {
                                        label(ui, "已停用");
                                    }
                                    if let Some(v) = &r.last_state {
                                        state(ui, v);
                                    }
                                    if let Some(bot) = &r.bot {
                                        let name = bot_names
                                            .get(bot)
                                            .cloned()
                                            .unwrap_or_else(|| bot.clone());
                                        badge(ui, &format!("Bot {name}"), t.accent);
                                    }
                                });
                                let meta = match r.next {
                                    Some(next) => format!(
                                        "{title}  ·  {period}  ·  下次运行 {} UTC",
                                        utc_time(next)
                                    ),
                                    None if r.seconds == 0
                                        || matches!(
                                            r.schedule.as_ref(),
                                            Some(ScheduleSpec::Cron { .. })
                                        ) =>
                                    {
                                        format!("{title}  ·  {period}  ·  无定时触发")
                                    }
                                    None => format!("{title}  ·  {period}"),
                                };
                                ui.text(meta).muted().text_sm().w_fill().line_clamp(1);
                            });
                            if icon(ui, "打开会话", I::ArrowRight) {
                                out.session = Some(r.session.clone())
                            }
                        });
                        ui.text(&r.prompt).text_sm().muted().w_fill().selectable();
                        ui.flow().w_fill().gap(6).items_center().children(|ui| {
                            if view.role == Role::Admin {
                                if action_button(ui, "编辑", I::Edit, narrow) {
                                    let mut draft = RoutineDraft {
                                        id: Some(r.id.clone()),
                                        name: r.name.clone(),
                                        session: r.session.clone(),
                                        prompt: r.prompt.clone(),
                                        seconds: r.seconds,
                                        seconds_input: r.seconds.to_string(),
                                        bot_id: r.bot.clone(),
                                        ..RoutineDraft::default()
                                    };
                                    routines::apply_schedule(&mut draft, r.schedule.as_ref());
                                    start_edit = Some(draft);
                                }
                                if action_button(ui, "复制", I::Copy, narrow) {
                                    start_edit = Some(routines::duplicate_draft(r, &self.routines));
                                }
                                if icon(ui, "删除任务", I::Trash) {
                                    self.remove = Some(r.id.clone());
                                    ui.open_dialog("delete-routine")
                                }
                                if action_button(
                                    ui,
                                    if r.enabled { "停用" } else { "启用" },
                                    I::Power,
                                    narrow,
                                ) {
                                    out.call(ext(Op::Enable {
                                        id: r.id.clone(),
                                        enabled: !r.enabled,
                                    }))
                                }
                                if action_button(
                                    ui,
                                    if r.webhook {
                                        "撤销 Webhook"
                                    } else {
                                        "创建 Webhook"
                                    },
                                    I::Plug,
                                    narrow,
                                ) {
                                    out.call(ext(Op::Webhook {
                                        id: r.id.clone(),
                                        enabled: !r.webhook,
                                    }))
                                }
                            }
                            if view.role.can_run() && r.enabled {
                                if !narrow {
                                    ui.spacer();
                                }
                                let button = ui.button("立即运行").icon(I::Play).small().primary();
                                let clicked = if narrow {
                                    button.icon_only().tooltip("立即运行").clicked()
                                } else {
                                    button.clicked()
                                };
                                if clicked {
                                    out.call(ext(Op::Trigger {
                                        id: r.id.clone(),
                                        request_id: Uuid::new_v4().to_string(),
                                    }))
                                }
                            }
                        });
                        if let Some((id, key)) = &self.key
                            && id == &r.id
                        {
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                ui.text("POST /v1/hook  ·  仅此处可复制凭据")
                                    .w_fill()
                                    .muted();
                                if ui.button("复制密钥").small().outline().clicked() {
                                    ui.copy_text(key)
                                }
                            });
                            if ui.button("隐藏密钥").ghost().small().clicked() {
                                self.key = None
                            }
                        }
                        if view.role.can_review() {
                            let open = self.runs_for.as_deref() == Some(r.id.as_str());
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                if ui
                                    .button("运行记录")
                                    .icon(if open { I::ChevronUp } else { I::ChevronDown })
                                    .small()
                                    .outline()
                                    .clicked()
                                {
                                    toggle_runs = Some(r.id.clone());
                                }
                                if open && !self.runs_loading {
                                    ui.text(format!("{} 条", self.runs.len())).text_sm().muted();
                                }
                            });
                            if open {
                                ui.column()
                                    .w_fill()
                                    .bg(t.muted)
                                    .rounded(10)
                                    .p(10)
                                    .gap(8)
                                    .children(|ui| {
                                        if self.runs_loading {
                                            ui.text("正在读取运行记录…").text_sm().muted().w_fill();
                                        } else if self.runs.is_empty() {
                                            ui.text("还没有运行记录；点击立即运行可测试一次。")
                                                .text_sm()
                                                .muted()
                                                .w_fill();
                                        } else {
                                            for run in &self.runs {
                                                ui.column()
                                                    .w_fill()
                                                    .bg(t.surface)
                                                    .border(1, t.border)
                                                    .rounded(8)
                                                    .p(8)
                                                    .gap(4)
                                                    .children(|ui| {
                                                        ui.row()
                                                            .w_fill()
                                                            .gap(6)
                                                            .items_center()
                                                            .children(|ui| {
                                                                run_state_badge(ui, &run.state);
                                                                ui.text(run_source_label(
                                                                    &run.source,
                                                                ))
                                                                .text_sm()
                                                                .muted();
                                                                if let Some(duration) =
                                                                    run.duration_secs
                                                                {
                                                                    ui.text(format!(
                                                                        "· {}",
                                                                        routines::duration_text(
                                                                            duration
                                                                        )
                                                                    ))
                                                                    .text_sm()
                                                                    .muted();
                                                                }
                                                                ui.text(format!(
                                                                    "{} UTC",
                                                                    utc_time(run.created)
                                                                ))
                                                                .text_sm()
                                                                .muted()
                                                                .w_fill();
                                                            });
                                                        if !run.output.trim().is_empty() {
                                                            ui.text(run.output.trim())
                                                                .text_sm()
                                                                .w_fill()
                                                                .line_clamp(2);
                                                        }
                                                        if let Some(error) = run
                                                            .error
                                                            .as_deref()
                                                            .filter(|e| !e.trim().is_empty())
                                                        {
                                                            ui.text(error.trim())
                                                                .text_sm()
                                                                .text_color(t.danger)
                                                                .w_fill()
                                                                .line_clamp(2);
                                                        }
                                                        ui.row()
                                                            .w_fill()
                                                            .gap(6)
                                                            .items_center()
                                                            .children(|ui| {
                                                                if ui
                                                                    .button("打开会话")
                                                                    .small()
                                                                    .outline()
                                                                    .clicked()
                                                                {
                                                                    out.session =
                                                                        Some(run.session.clone());
                                                                }
                                                                if view.role.can_run()
                                                                    && r.enabled
                                                                    && ui
                                                                        .button("再次运行")
                                                                        .small()
                                                                        .outline()
                                                                        .clicked()
                                                                {
                                                                    out.call(ext(Op::Trigger {
                                                                        id: r.id.clone(),
                                                                        request_id: Uuid::new_v4()
                                                                            .to_string(),
                                                                    }))
                                                                }
                                                            });
                                                    });
                                            }
                                        }
                                    });
                            }
                        }
                    })
            });
            if reveal.as_deref() == Some(r.id.as_str()) {
                ui.scroll_into_view(&row);
            }
        }
        if let Some(editing) = start_edit {
            self.open_draft(editing);
        }
        if let Some(id) = toggle_runs {
            if self.runs_for.as_deref() == Some(id.as_str()) {
                self.runs_for = None;
                self.runs.clear();
                self.runs_loading = false;
            } else {
                self.runs_for = Some(id.clone());
                self.runs.clear();
                self.runs_loading = true;
                out.call(ext(Op::RoutineRuns { id }));
            }
        }
        ui.dialog("delete-routine")
            .title("删除任务并撤销 Webhook")
            .children(|ui| {
                crate::navigation::PopupScope::open(ui);
                ui.text("已提交的会话任务将继续执行。");
                if ui.button("确认删除").primary().clicked()
                    && let Some(id) = self.remove.take()
                {
                    out.call(ext(Op::Remove { id }));
                    ui.close_dialog("delete-routine");
                }
            });
    }
}

fn run_source_label(source: &str) -> &str {
    match source {
        "manual" => "手动",
        "timer" => "定时",
        "hook" => "Webhook",
        other => other,
    }
}

fn run_state_label(state: &str) -> &str {
    match state {
        "completed" => "已完成",
        "failed" => "失败",
        "running" => "运行中",
        "queued" => "排队中",
        "interrupted" => "已中断",
        "cancelled" => "已取消",
        "cancelling" => "停止中",
        "unknown" => "未知",
        other => other,
    }
}

fn run_state_badge(ui: &mut Ui<'_>, value: &str) {
    let t = ui.theme();
    let color = match value {
        "completed" => t.success,
        "failed" => t.danger,
        "running" => t.accent,
        "queued" | "interrupted" => t.warning,
        _ => t.muted_foreground,
    };
    badge(ui, run_state_label(value), color);
}

pub(super) fn utc_time(timestamp: i64) -> String {
    let days = timestamp.div_euclid(86_400);
    let seconds = timestamp.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        seconds % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workflow(id: &str, name: &str) -> Workflow {
        Workflow {
            id: id.into(),
            name: name.into(),
            revision: 1,
            nodes: vec![],
        }
    }

    #[test]
    fn template_names_never_replace_existing_workflows() {
        let base = "项目审查与归档";
        let existing = vec![workflow("custom", base)];
        assert_eq!(
            unique_template_name(base, &existing),
            "项目审查与归档（模板 2）"
        );
        assert_ne!(template_id(base), "custom");
    }

    #[test]
    fn market_layout_keeps_560px_single_column_and_uses_wide_grid() {
        assert!(market_compact(560.));
        assert_eq!(market_columns(560.), 1);
        assert!(!market_compact(1500.));
        assert_eq!(market_columns(1500.), 2);
    }

    fn session(id: &str, title: &str, archived: bool) -> Session {
        Session {
            id: id.into(),
            title: title.into(),
            agent: "local".into(),
            archived,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn failed_routine_edit_keeps_its_draft_until_success_reply() {
        let mut extensions = Extensions {
            editing: Some(RoutineDraft {
                id: Some("routine".into()),
                name: "draft".into(),
                session: "session".into(),
                prompt: "prompt".into(),
                seconds: 900,
                seconds_input: "900".into(),
                ..RoutineDraft::default()
            }),
            ..Default::default()
        };
        let action = Op::UpdateRoutine {
            id: "routine".into(),
            name: "draft".into(),
            session: "session".into(),
            prompt: "prompt".into(),
            seconds: 900,
        };
        extensions.receive(action.clone(), Reply::Ok);
        assert!(extensions.editing.is_some());
        extensions.receive(action, Reply::Routines(vec![]));
        assert!(extensions.editing.is_none());
    }

    #[test]
    fn routine_templates_fill_a_draft_and_never_run_on_click() {
        let view = View {
            role: Role::Admin,
            active: Some(session("s1", "项目一", false)),
            sessions: vec![session("s1", "项目一", false)],
            ..Default::default()
        };
        for template in routines::TEMPLATES.iter() {
            assert!(routines::valid_seconds(template.seconds));
            assert!(template.seconds >= 60);
            assert!(!template.period.is_empty());
            let draft = routines::template_draft(template, &view);
            assert_eq!(draft.id, None);
            assert_eq!(draft.session, "s1");
            assert_eq!(draft.name, template.name);
            assert_eq!(draft.prompt, template.prompt);
            assert_eq!(draft.seconds, template.seconds);
            assert_eq!(draft.seconds_input, template.seconds.to_string());
        }
        let mut extensions = Extensions::default();
        let template = &routines::TEMPLATES[0];
        extensions.editing = Some(routines::template_draft(template, &view));
        let changes = Changes::default();
        assert!(changes.actions.is_empty());
        let draft = extensions.editing.clone().unwrap();
        let action = routines::save_action(&draft).unwrap();
        assert!(
            matches!(action, Op::Create { name, session, prompt, seconds }
            if name == template.name && session == "s1" && prompt == template.prompt && seconds == template.seconds)
        );
        assert!(changes.actions.is_empty());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn routine_template_without_session_never_invents_a_target() {
        let empty = View {
            role: Role::Admin,
            sessions: vec![session("old", "旧会话", true)],
            ..Default::default()
        };
        let template = &routines::TEMPLATES[2];
        let mut draft = routines::template_draft(template, &empty);
        assert!(draft.session.is_empty());
        assert!(routines::save_action(&draft).is_none());
        let mut extensions = Extensions::default();
        extensions.editing = Some(draft.clone());
        let _ = extensions.receive(
            Op::Create {
                name: draft.name.clone(),
                session: draft.session.clone(),
                prompt: draft.prompt.clone(),
                seconds: draft.seconds,
            },
            Reply::Ok,
        );
        assert!(extensions.editing.is_some());
        draft.session = "s2".into();
        assert!(routines::save_action(&draft).is_some());
        let list = View {
            role: Role::Admin,
            sessions: vec![session("a", "A", false), session("b", "B", false)],
            ..Default::default()
        };
        let chosen = routines::new_routine_draft(&list);
        assert_eq!(chosen.session, "a");
        assert_eq!(chosen.seconds, 86_400);
        assert!(routines::valid_seconds(chosen.seconds));
    }

    #[test]
    fn routine_intervals_match_server_limits_and_presets() {
        assert_eq!(routines::interval_index(0), 0);
        assert_eq!(routines::interval_index(86_400), 5);
        assert_eq!(routines::interval_index(43_200), 4);
        assert_eq!(routines::interval_index(604_800), 6);
        assert_eq!(routines::interval_index(12_345), routines::INTERVALS.len());
        assert_eq!(
            routines::interval_choices().last().copied(),
            Some((routines::INTERVALS.len(), "自定义间隔"))
        );
        assert!(!routines::valid_seconds(59));
        assert!(routines::valid_seconds(60));
        assert!(routines::valid_seconds(31_536_000));
        assert!(!routines::valid_seconds(31_536_001));
    }

    #[test]
    fn template_grid_is_responsive() {
        assert_eq!(template_columns(900.), 3);
        assert_eq!(template_columns(760.), 3);
        assert_eq!(template_columns(759.), 2);
        assert_eq!(template_columns(500.), 2);
        assert_eq!(template_columns(499.), 1);
    }

    fn first_button_rect(window: &cpui_test::Harness<Desktop>, label: &str) -> cpui::Rect {
        window
            .all(cpui_test::Role::Button)
            .into_iter()
            .find(|button| button.name() == Some(label))
            .unwrap_or_else(|| panic!("button {label} shown"))
            .rect()
    }

    fn click_first_button(window: &mut cpui_test::Harness<Desktop>, label: &str) {
        let rect = first_button_rect(window, label);
        window.click_at((rect.x + rect.w * 0.5, rect.y + rect.h * 0.5));
        window.frame();
    }

    fn button_bg_rgb(window: &cpui_test::Harness<Desktop>, label: &str) -> (i32, i32) {
        let rect = first_button_rect(window, label);
        assert!(rect.w > 24.0 && rect.h >= 20.0, "{label} button visible");
        let snapshot = window.snapshot();
        let mut sums = (0i32, 0i32);
        let xs = [-10.0f32, -5.0, 0.0, 5.0, 10.0];
        for dx in xs {
            let x = (rect.x + rect.w * 0.5 + dx).round() as u32;
            let y = (rect.y + 2.5).round() as u32;
            let pixel = snapshot.pixels[(y * snapshot.width + x) as usize];
            sums.0 += ((pixel >> 16) & 0xff) as i32;
            sums.1 += (pixel & 0xff) as i32;
        }
        (sums.0 / xs.len() as i32, sums.1 / xs.len() as i32)
    }

    #[test]
    fn non_destructive_install_workflow_and_schedule_ctas_use_soft_primary_style() {
        use cpui_test::{Harness, Role as UiRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.agents = vec!["local".into()];
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        app.studio.extensions.catalog = vec![Package {
            skill: aster_protocol::Skill {
                name: "review-skill".into(),
                version: 1,
                description: "审查代码".into(),
                instructions: "Review.".into(),
            },
            installed: None,
            digest: "digest-1".into(),
            source: PackageSource::BuiltIn,
            category: "dev".into(),
            installed_matches_catalog: true,
        }];
        app.page = Page::Studio;
        app.studio.open(Destination::Extensions);
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        let mut window = Harness::with(Setup::new().size(1240, 1000), app);

        let (r, b) = button_bg_rgb(&window, "安装");
        assert!(r > 200 && b - r > 10, "安装 uses soft blue: ({r}, {b})");
        let (r, b) = button_bg_rgb(&window, "添加到工作流");
        assert!(
            r > 200 && b - r > 10,
            "添加到工作流 uses soft blue: ({r}, {b})"
        );

        window.click(UiRole::Button, "安装");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: Op::Install { ref name, .. }
            })) if name == "review-skill"
        ));
        click_first_button(&mut window, "添加到工作流");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workflow { .. }))
        ));

        window.app.studio.open(Destination::Automations);
        window.frame();
        let (r, b) = button_bg_rgb(&window, "新建定时任务");
        assert!(
            r > 200 && b - r > 10,
            "新建定时任务 uses soft blue: ({r}, {b})"
        );
        window.click(UiRole::Button, "新建定时任务");
        assert!(window.app.studio.extensions.editing.is_some());
        assert!(
            actions.try_recv().is_err(),
            "opening new routine never runs a call"
        );
    }

    #[test]
    fn routine_template_click_prefills_form_and_only_save_creates() {
        use cpui_test::{Harness, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(cpui_test::Role::Label, "早间整理");
        assert!(actions.try_recv().is_err());
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "保存前不会运行")
                .is_some()
        );
        window.click(cpui_test::Role::Button, "创建任务");
        let Action::Run(Call::Extension { action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            matches!(action, Op::Create { ref name, ref session, seconds, .. }
            if name == "早间整理" && session == "active" && seconds == 86_400)
        );
    }

    fn routine(id: &str, name: &str) -> Routine {
        Routine {
            schedule: None,
            bot: None,
            id: id.into(),
            name: name.into(),
            session: "session".into(),
            prompt: "prompt".into(),
            seconds: 86_400,
            enabled: true,
            next: None,
            last_task: None,
            last_state: None,
            webhook: false,
        }
    }

    #[test]
    fn custom_interval_units_convert_to_seconds_and_explain_bad_input() {
        assert_eq!(interval_seconds("90", 60), Ok(5_400));
        assert_eq!(interval_seconds("2", 3_600), Ok(7_200));
        assert_eq!(interval_seconds("1", 86_400), Ok(86_400));
        assert_eq!(interval_seconds("1", 604_800), Ok(604_800));
        assert_eq!(interval_seconds("", 60), Err("请填写间隔数值。".to_owned()));
        assert_eq!(
            interval_seconds("abc", 60),
            Err("「abc」不是整数，请填写数字。".to_owned())
        );
        assert_eq!(interval_seconds("0", 60), Err("数值至少为 1。".to_owned()));
        assert_eq!(interval_seconds("1", 7), Err("请选择间隔单位。".to_owned()));
        assert_eq!(interval_seconds("525600", 60), Ok(31_536_000));
        assert!(interval_seconds("525601", 60).is_err());
        assert!(interval_seconds("99999999999999999999", 604_800).is_err());
    }

    #[test]
    fn custom_interval_seeds_the_largest_unit_that_is_exact() {
        assert_eq!(
            interval_amount_and_unit(86_400),
            Some(("1".to_owned(), 86_400))
        );
        assert_eq!(
            interval_amount_and_unit(604_800),
            Some(("1".to_owned(), 604_800))
        );
        assert_eq!(
            interval_amount_and_unit(7_200),
            Some(("2".to_owned(), 3_600))
        );
        assert_eq!(interval_amount_and_unit(1_800), Some(("30".to_owned(), 60)));
        assert_eq!(interval_amount_and_unit(0), None);
        assert_eq!(interval_amount_and_unit(12_345), None);
    }

    #[test]
    fn routine_names_must_be_present_and_unique() {
        let routines = vec![routine("r1", "早间整理"), routine("r2", "夜间测试")];
        assert_eq!(
            routine_name_problem("  ", &routines, None),
            Some("请填写任务名称。".to_owned())
        );
        assert_eq!(
            routine_name_problem("早间整理", &routines, None),
            Some("已存在同名定时任务「早间整理」，请换一个名称。".to_owned())
        );
        assert_eq!(
            routine_name_problem("早间整理", &routines, Some("r1")),
            None
        );
        assert_eq!(routine_name_problem("新任务", &routines, None), None);
    }

    #[test]
    fn next_run_preview_reuses_the_list_utc_wording() {
        assert_eq!(
            next_run_preview(1_700_000_000, 3_600),
            format!("保存后下次运行 {} UTC", utc_time(1_700_003_600))
        );
        assert_eq!(
            next_run_preview(1_700_000_000, 0),
            "保存后无定时触发。".to_owned()
        );
        assert_eq!(
            next_run_preview(0, 3_600),
            "下次运行时间将在保存后由服务器给出。".to_owned()
        );
    }

    #[test]
    fn routine_form_explains_blocked_saves_and_previews_the_custom_interval() {
        use cpui_test::{Harness, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        app.view.server_now = 1_700_000_000;
        app.studio.extensions.routines = vec![routine("r1", "早间整理")];
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(cpui_test::Role::Button, "新建定时任务");
        window.frame();

        // An empty name is named in place, and the button still takes the click.
        assert!(
            window
                .find(cpui_test::Role::Label, "请填写任务名称。")
                .is_some()
        );
        window.click(cpui_test::Role::Button, "创建任务");
        window.frame();
        assert!(actions.try_recv().is_err());

        // A name already taken by another routine is refused the same way.
        let draft = window.app.studio.extensions.editing.as_mut().unwrap();
        draft.name = "早间整理".into();
        draft.prompt = "运行测试".into();
        window.frame();
        assert!(
            window
                .find(
                    cpui_test::Role::Label,
                    "已存在同名定时任务「早间整理」，请换一个名称。"
                )
                .is_some()
        );
        window.click(cpui_test::Role::Button, "创建任务");
        window.frame();
        assert!(actions.try_recv().is_err());

        // A custom interval counts amount × unit, echoes the seconds and previews the next run.
        let draft = window.app.studio.extensions.editing.as_mut().unwrap();
        draft.name = "夜间测试".into();
        window.app.studio.extensions.interval_custom = true;
        window.app.studio.extensions.interval_amount = "2".into();
        window.app.studio.extensions.interval_unit = 3_600;
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "最终间隔：7200 秒")
                .is_some()
        );
        assert!(
            window
                .find(
                    cpui_test::Role::Label,
                    format!("保存后下次运行 {} UTC", utc_time(1_700_007_200)).as_str()
                )
                .is_some()
        );

        // An illegal amount says why instead of quietly disabling the button.
        window.app.studio.extensions.interval_amount = "0".into();
        window.frame();
        assert!(
            window
                .find(cpui_test::Role::Label, "数值至少为 1。")
                .is_some()
        );
        window.click(cpui_test::Role::Button, "创建任务");
        window.frame();
        assert!(actions.try_recv().is_err());

        window.app.studio.extensions.interval_amount = "2".into();
        window.frame();
        window.click(cpui_test::Role::Button, "创建任务");
        let Action::Run(Call::Extension { action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(matches!(action, Op::Create { ref name, seconds, .. }
            if name == "夜间测试" && seconds == 7_200));
    }

    fn routine_run(
        request: &str,
        task: &str,
        session: &str,
        source: &str,
        created: i64,
        state: &str,
        output: &str,
    ) -> RoutineRun {
        RoutineRun {
            duration_secs: None,
            request_id: request.into(),
            task: task.into(),
            session: session.into(),
            source: source.into(),
            created,
            state: state.into(),
            output: output.into(),
            error: None,
        }
    }

    #[test]
    fn routine_runs_replies_follow_the_open_routine_and_refresh_when_its_task_changes() {
        let mut extensions = Extensions::default();
        let mut item = routine("r1", "早间整理");
        item.last_task = Some("t1".into());
        item.last_state = Some("running".into());
        extensions.routines = vec![item.clone()];
        extensions.runs_for = Some("r1".into());
        extensions.runs_loading = true;

        // A late reply for another routine never lands in the visible list.
        extensions.receive(
            Op::RoutineRuns { id: "other".into() },
            Reply::RoutineRuns(vec![routine_run(
                "req-0",
                "t0",
                "session",
                "manual",
                1,
                "completed",
                "x",
            )]),
        );
        assert!(extensions.runs.is_empty());
        assert!(extensions.runs_loading);

        extensions.receive(
            Op::RoutineRuns { id: "r1".into() },
            Reply::RoutineRuns(vec![routine_run(
                "req-1",
                "t1",
                "session",
                "manual",
                10,
                "running",
                "运行中输出",
            )]),
        );
        assert_eq!(extensions.runs.len(), 1);
        assert!(!extensions.runs_loading);

        // An unchanged routine list leaves the visible list alone.
        assert!(
            extensions
                .receive(Op::Routines, Reply::Routines(vec![item.clone()]))
                .is_empty()
        );
        assert_eq!(extensions.runs.len(), 1);

        // A new task/state on the open routine refreshes its runs.
        let mut updated = item.clone();
        updated.last_task = Some("t2".into());
        updated.last_state = Some("completed".into());
        let calls = extensions.receive(Op::Routines, Reply::Routines(vec![updated]));
        assert!(matches!(
            calls.as_slice(),
            [Call::Extension {
                action: Op::RoutineRuns { id }
            }] if id == "r1"
        ));
        assert!(extensions.runs_loading);

        // Deleting the open routine clears its panel state.
        let calls = extensions.receive(Op::Routines, Reply::Routines(vec![]));
        assert!(calls.is_empty());
        assert!(extensions.runs_for.is_none());
        assert!(extensions.runs.is_empty());
        assert!(!extensions.runs_loading);
    }

    #[test]
    fn routine_run_records_panel_loads_on_expand_and_offers_open_and_rerun() {
        use cpui_test::{Harness, Role as UiRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        let mut item = routine("r1", "早间整理");
        item.session = "active".into();
        app.studio.extensions.routines = vec![item];
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 1400), app);

        window.click(UiRole::Button, "运行记录");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: Op::RoutineRuns { ref id }
            })) if id == "r1"
        ));
        window.frame();
        assert!(window.find(UiRole::Label, "正在读取运行记录…").is_some());

        window.app.studio.extensions.receive(
            Op::RoutineRuns { id: "r1".into() },
            Reply::RoutineRuns(vec![
                routine_run(
                    "req-1",
                    "t1",
                    "active",
                    "manual",
                    1_700_000_000,
                    "completed",
                    "手动输出摘要",
                ),
                routine_run(
                    "req-2",
                    "t2",
                    "active",
                    "hook",
                    1_699_999_000,
                    "failed",
                    "Webhook 输出摘要",
                ),
            ]),
        );
        window.frame();
        assert!(window.find(UiRole::Label, "已完成").is_some());
        assert!(window.find(UiRole::Label, "失败").is_some());
        assert!(window.find(UiRole::Label, "手动").is_some());
        assert!(window.find(UiRole::Label, "Webhook").is_some());
        assert!(window.find(UiRole::Label, "手动输出摘要").is_some());
        assert!(window.find(UiRole::Label, "Webhook 输出摘要").is_some());
        assert!(
            window
                .find(
                    UiRole::Label,
                    format!("{} UTC", utc_time(1_700_000_000)).as_str()
                )
                .is_some()
        );

        // Rerun reuses the existing trigger path.
        click_first_button(&mut window, "再次运行");
        let Action::Run(Call::Extension { action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            matches!(action, Op::Trigger { ref id, ref request_id } if id == "r1" && Uuid::parse_str(request_id).is_ok())
        );

        // Opening a run's session uses the existing session navigation change.
        let open_buttons: Vec<_> = window
            .all(UiRole::Button)
            .into_iter()
            .filter(|button| button.name() == Some("打开会话"))
            .collect();
        assert_eq!(open_buttons.len(), 3);
        window.click_at(open_buttons.last().unwrap().center());
        assert_eq!(window.app.page, Page::Thread);
        assert!(matches!(actions.try_recv(), Ok(Action::Select(id)) if id == "active"));
    }

    #[test]
    fn routine_run_records_hide_without_review_permission_and_show_empty_state() {
        use cpui_test::{Harness, Role as UiRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Operator;
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        let mut item = routine("r1", "早间整理");
        item.session = "active".into();
        app.studio.extensions.routines = vec![item];
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 1400), app);

        assert!(window.find(UiRole::Button, "运行记录").is_none());
        window.app.view.role = Role::Reviewer;
        window.frame();
        window.click(UiRole::Button, "运行记录");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: Op::RoutineRuns { .. }
            }))
        ));
        window.app.studio.extensions.receive(
            Op::RoutineRuns { id: "r1".into() },
            Reply::RoutineRuns(vec![]),
        );
        window.frame();
        assert!(
            window
                .find(UiRole::Label, "还没有运行记录；点击立即运行可测试一次。")
                .is_some()
        );

        window.click(UiRole::Button, "运行记录");
        window.frame();
        assert!(window.app.studio.extensions.runs_for.is_none());
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn routine_copy_draft_uses_unique_copy_name_and_preserves_inputs() {
        let mut source = routine("r1", "早间整理");
        source.prompt = "汇总进展".into();
        source.seconds = 7_200;
        source.session = "project-session".into();
        let existing = vec![
            source.clone(),
            routine("r2", "早间整理 副本"),
            routine("r3", "早间整理 副本 2"),
        ];
        let draft = routines::duplicate_draft(&source, &existing);
        assert_eq!(draft.id, None);
        assert_eq!(draft.name, "早间整理 副本 3");
        assert_eq!(draft.session, "project-session");
        assert_eq!(draft.prompt, "汇总进展");
        assert_eq!(draft.seconds, 7_200);
        assert_eq!(draft.seconds_input, "7200");

        let mut extensions = Extensions::default();
        extensions.open_draft(draft);
        assert_eq!(extensions.interval_amount, "2");
        assert_eq!(extensions.interval_unit, 3_600);
        assert!(extensions.interval_custom);
        assert_eq!(extensions.editing.as_ref().unwrap().seconds_input, "7200");
    }

    #[test]
    fn routine_copy_prefills_unique_draft_without_rpc_and_save_creates_new() {
        use cpui_test::{Harness, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        let mut source = routine("r1", "早间整理");
        source.session = "active".into();
        source.prompt = "汇总进展".into();
        source.seconds = 86_400;
        app.studio.extensions.routines = vec![source];
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 1000), app);

        window.click(cpui_test::Role::Button, "复制");
        assert!(
            actions.try_recv().is_err(),
            "copying a routine never sends an RPC"
        );
        window.frame();
        let draft = window
            .app
            .studio
            .extensions
            .editing
            .as_ref()
            .expect("copy opens the form");
        assert_eq!(draft.id, None);
        assert_eq!(draft.name, "早间整理 副本");
        assert_eq!(draft.session, "active");
        assert_eq!(draft.prompt, "汇总进展");
        assert_eq!(draft.seconds, 86_400);

        window.click(cpui_test::Role::Button, "创建任务");
        let Action::Run(Call::Extension { action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(
            matches!(action, Op::Create { ref name, ref session, ref prompt, seconds }
            if name == "早间整理 副本" && session == "active" && prompt == "汇总进展" && seconds == 86_400)
        );
    }

    #[test]
    fn schedule_draft_converts_all_five_modes_and_describes_routines() {
        let now = 1_800_000_000;
        let mut draft = RoutineDraft {
            name: "任务".into(),
            session: "s1".into(),
            prompt: "执行".into(),
            ..RoutineDraft::default()
        };
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap(),
            ScheduleSpec::Interval { seconds: 86_400 }
        );
        draft.mode = 1;
        draft.once_input = routines::local_time(now + 3_600);
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap(),
            ScheduleSpec::Once { at: now + 3_600 }
        );
        draft.once_input = routines::local_time(now - 60);
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap_err(),
            "一次性执行时间必须晚于当前时间"
        );
        draft.mode = 2;
        draft.time_input = "8:00".into();
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap(),
            ScheduleSpec::Daily {
                time: "08:00".into()
            }
        );
        draft.mode = 3;
        draft.time_input = "09:30".into();
        draft.weekdays = vec![false; 7];
        assert!(routines::schedule_spec_at(&draft, now).is_err());
        draft.weekdays[1] = true;
        draft.weekdays[3] = true;
        draft.weekdays[5] = true;
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap(),
            ScheduleSpec::Weekly {
                days: vec![1, 3, 5],
                time: "09:30".into()
            }
        );
        draft.mode = 4;
        draft.cron_input = "0 9 * * 1-5".into();
        assert_eq!(
            routines::schedule_spec_at(&draft, now).unwrap(),
            ScheduleSpec::Cron {
                expr: "0 9 * * 1-5".into()
            }
        );
        draft.cron_input = "0 9 * *".into();
        assert!(routines::schedule_spec_at(&draft, now).is_err());

        let mut item = routine("r1", "任务");
        item.schedule = Some(ScheduleSpec::Daily {
            time: "09:00".into(),
        });
        assert_eq!(routines::schedule_label(&item), "每天 09:00");
        item.schedule = Some(ScheduleSpec::Weekly {
            days: vec![1, 3, 5],
            time: "08:00".into(),
        });
        assert_eq!(routines::schedule_label(&item), "每周 一三五 08:00");
        item.schedule = Some(ScheduleSpec::Cron {
            expr: "0 9 * * 1-5".into(),
        });
        assert_eq!(routines::schedule_label(&item), "Cron 0 9 * * 1-5");
        item.schedule = None;
        item.seconds = 900;
        assert_eq!(routines::schedule_label(&item), "每 900 秒");
        assert_eq!(routines::duration_text(5), "5 秒");
        assert_eq!(routines::duration_text(125), "2 分 05 秒");
    }

    #[test]
    fn save_schedule_action_emits_save_routine_with_bot_binding() {
        let draft = RoutineDraft {
            name: "日报".into(),
            session: "s1".into(),
            prompt: "总结今天".into(),
            mode: 2,
            time_input: "09:00".into(),
            bot_id: Some("bot-1".into()),
            ..RoutineDraft::default()
        };
        let action = routines::save_schedule_action(&draft).unwrap();
        assert!(matches!(
            action,
            Op::SaveRoutine { ref name, ref session, ref prompt, schedule: ScheduleSpec::Daily { ref time }, ref bot, .. }
            if name == "日报" && session == "s1" && prompt == "总结今天" && time == "09:00" && bot.as_deref() == Some("bot-1")
        ));
        let mut bad = draft.clone();
        bad.mode = 4;
        bad.cron_input = "bad".into();
        assert!(routines::save_schedule_action(&bad).is_none());
    }

    #[test]
    fn daily_schedule_form_previews_three_occurrences_and_saves_routine() {
        use cpui_test::{Harness, Role as UiRole, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        app.view.sessions = vec![session("active", "项目一", false)];
        let (tx, mut actions) = mpsc::channel(16);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Automations);
        let mut window = Harness::with(Setup::new().size(1240, 1200), app);
        window.click(UiRole::Button, "新建定时任务");
        window.frame();
        let draft = window.app.studio.extensions.editing.as_mut().unwrap();
        draft.name = "早间".into();
        draft.prompt = "汇总进展".into();
        window.frame();
        window.click(UiRole::Tab, "每天");
        window.frame();
        window.click(UiRole::Button, "预览");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: Op::PreviewSchedule {
                    schedule: ScheduleSpec::Daily { .. }
                }
            }))
        ));
        window.frame();
        window.app.studio.extensions.receive(
            Op::PreviewSchedule {
                schedule: ScheduleSpec::Daily {
                    time: "09:00".into(),
                },
            },
            Reply::SchedulePreview {
                next: vec![1_800_000_000, 1_800_086_400, 1_800_172_800],
                now: 1_799_999_000,
            },
        );
        window.frame();
        assert!(window.find(UiRole::Label, "未来三次").is_some());
        assert!(
            window
                .find(UiRole::Label, routines::local_time(1_800_000_000).as_str())
                .is_some()
        );
        window.click(UiRole::Button, "创建任务");
        let Action::Run(Call::Extension { action }) = actions.try_recv().unwrap() else {
            panic!()
        };
        assert!(matches!(
            action,
            Op::SaveRoutine { ref name, schedule: ScheduleSpec::Daily { ref time }, .. }
            if name == "早间" && time == "09:00"
        ));
    }

    #[test]
    fn schedule_preview_reply_updates_form_state_and_empty_list_is_kept() {
        let mut extensions = Extensions {
            editing: Some(RoutineDraft {
                name: "任务".into(),
                session: "s1".into(),
                prompt: "执行".into(),
                mode: 2,
                ..RoutineDraft::default()
            }),
            ..Default::default()
        };
        let preview = Op::PreviewSchedule {
            schedule: ScheduleSpec::Daily {
                time: "09:00".into(),
            },
        };
        extensions.receive(
            preview.clone(),
            Reply::SchedulePreview {
                next: vec![100, 200, 300],
                now: 50,
            },
        );
        assert_eq!(extensions.preview, vec![100, 200, 300]);
        assert!(extensions.preview_ready);
        extensions.receive(
            preview,
            Reply::SchedulePreview {
                next: vec![],
                now: 50,
            },
        );
        assert!(extensions.preview.is_empty());
        assert!(extensions.preview_ready);
    }
}
