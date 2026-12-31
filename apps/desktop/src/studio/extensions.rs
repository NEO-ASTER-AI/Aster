use super::*;
use aster_protocol::{
    ExtensionAction as Op, Format, Node, Package, PackageSource, Routine, Step, Workflow,
};
use sha2::{Digest, Sha256};
mod skill_file;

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
#[derive(Default)]
pub(super) struct Extensions {
    catalog: Vec<Package>,
    expand: String,
    input: String,
    routines: Vec<Routine>,
    name: String,
    prompt: String,
    interval: usize,
    key: Option<(String, String)>,
    remove: Option<String>,
    market_query: String,
    market_category: String,
    use_session: String,
    editing: Option<RoutineDraft>,
    local_import: Option<aster_protocol::Skill>,
    local_import_error: Option<String>,
    local_import_pending: Option<(String, String)>,
    local_import_notice: Option<String>,
    skill_export: Option<Vec<u8>>,
}
#[derive(Clone)]
struct RoutineDraft {
    id: String,
    name: String,
    session: String,
    prompt: String,
    seconds: u32,
    seconds_input: String,
}
impl Extensions {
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
                if matches!(op, Op::Create { .. } | Op::UpdateRoutine { .. }) {
                    self.name.clear();
                    self.prompt.clear();
                }
                if matches!(op, Op::UpdateRoutine { .. }) {
                    self.editing = None;
                }
                if let Some((id, _)) = &self.key
                    && !items.iter().any(|r| &r.id == id && r.webhook)
                {
                    self.key = None
                }
                self.routines = items;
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
        heading(
            ui,
            "技能市场",
            "内置目录与当前 Server 管理员配置的目录。安装前可查看完整指令和摘要；不会连接公共市场。",
        );
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if ui.button("导入本机 SKILL.md").small().outline().clicked() {
                ui.show_file_dialog(
                    "studio-skill-import",
                    cpui::FileDialog::open_file().title("选择 SKILL.md"),
                );
            }
            if let Some(notice) = &self.local_import_notice {
                ui.text(notice).text_sm().muted().w_fill();
            }
        });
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
                        if ui
                            .button("确认安装到 Server")
                            .primary()
                            .disabled(!version_ok)
                            .clicked()
                        {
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
        if market_compact(ui.available_width()) {
            ui.text_input(&mut self.market_query)
                .icon(I::Search)
                .clearable()
                .w_fill()
                .placeholder("搜索技能名称、说明或指令");
            ui.select(&mut self.market_category, &categories).w_fill();
        } else {
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut self.market_query)
                    .icon(I::Search)
                    .clearable()
                    .w_fill()
                    .placeholder("搜索技能名称、说明或指令");
                ui.select(&mut self.market_category, &categories).w(180);
            });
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
        if !sessions.is_empty() {
            ui.select(&mut self.use_session, &sessions)
                .w_fill()
                .tooltip("运行已安装技能的目标会话");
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
                    panel(ui, |ui| {
                        let active = self.expand == skill.name;
                        let installed = pkg.installed == Some(skill.version);
                        let conflict = pkg.installed.is_some() && !pkg.installed_matches_catalog;
                        let tone = if conflict {
                            ui.theme().danger
                        } else if installed {
                            ui.theme().success
                        } else {
                            ui.theme().accent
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
                        };
                        let category = if pkg.category.is_empty() {
                            "Server 目录"
                        } else {
                            &pkg.category
                        };
                        if ui.available_width() < 740. {
                            named(ui, &skill.name, &skill.description, I::Package);
                            ui.row().w_fill().gap(7).items_center().children(|ui| {
                                badge(ui, &version_status, tone);
                                label(ui, &format!("{source} · v{}", skill.version));
                                label(ui, category);
                                if ui
                                    .button(if active { "收起" } else { "查看" })
                                    .small()
                                    .outline()
                                    .clicked()
                                {
                                    self.expand = if active { String::new() } else { skill.name.clone() };
                                    self.input.clear();
                                }
                            });
                        } else {
                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                named(ui, &skill.name, &skill.description, I::Package);
                                badge(ui, &version_status, tone);
                                label(ui, &format!("{source} · v{}", skill.version));
                                label(ui, category);
                                if ui
                                    .button(if active { "收起" } else { "查看" })
                                    .small()
                                    .outline()
                                    .clicked()
                                {
                                    self.expand = if active { String::new() } else { skill.name.clone() };
                                    self.input.clear();
                                }
                            });
                        }
                        if active {
                            ui.text(&skill.instructions).selectable().w_fill();
                            if conflict {
                                let detail = if pkg.installed.unwrap_or_default() > skill.version {
                                    "已安装版本高于当前目录。更新 Server 目录后再升级，或先卸载后安装目录版本。"
                                } else {
                                    "摘要与当前目录不一致。安装会被拒绝；可先卸载，再安装目录版本。"
                                };
                                let danger = ui.theme().danger;
                                ui.text(detail).text_sm().text_color(danger).w_fill();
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
                            ui.row().w_fill().gap(9).items_center().children(|ui| {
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
                                if view.role == Role::Admin {
                                    if pkg.installed.is_some()
                                        && ui.button("卸载").small().outline().clicked()
                                    {
                                        out.call(ext(Op::Uninstall {
                                            name: skill.name.clone(),
                                        }))
                                    }
                                    if !installed
                                        && !conflict
                                        && ui
                                            .button(if pkg.installed.is_some() {
                                                "升级"
                                            } else {
                                                "安装"
                                            })
                                            .primary()
                                            .clicked()
                                    {
                                        out.call(ext(Op::Install {
                                            name: skill.name.clone(),
                                            digest: pkg.digest.clone(),
                                        }))
                                    }
                                }
                                if installed && view.role.can_run() && !self.use_session.is_empty()
                                {
                                    ui.spacer();
                                    if ui
                                        .button("在当前会话运行")
                                        .icon(I::Play)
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
                                }
                            });
                        }
                    })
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
        heading(
            ui,
            "工作流模板",
            "Aster 内置的可编辑模板；添加后会出现在工作流列表中。",
        );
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
                        && ui.button("添加到工作流").small().primary().clicked()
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
        heading(
            ui,
            "自动化",
            "任务保存在服务器。已错过的周期会合并，手动运行也会进入会话队列。下次运行时间按 UTC 显示。",
        );
        if let Some(s) = view
            .active
            .as_ref()
            .filter(|s| view.role == Role::Admin && !s.archived)
        {
            panel(ui, |ui| {
                named(
                    ui,
                    "创建任务",
                    &format!("{}  ·  {}", s.title, s.agent),
                    I::Clock,
                );
                ui.text_input(&mut self.name)
                    .w_fill()
                    .placeholder("任务名称");
                ui.textarea(&mut self.prompt)
                    .multiline(2)
                    .w_fill()
                    .placeholder("每次执行的固定指令");
                ui.row().w_fill().gap(9).items_center().children(|ui| {
                    ui.select(
                        &mut self.interval,
                        &[
                            (0, "仅手动或 Webhook"),
                            (1, "每 15 分钟"),
                            (2, "每小时"),
                            (3, "每 24 小时"),
                        ],
                    )
                    .w_fill();
                    if ui
                        .button("创建任务")
                        .primary()
                        .disabled(self.name.trim().is_empty() || self.prompt.trim().is_empty())
                        .clicked()
                    {
                        out.call(ext(Op::Create {
                            name: self.name.clone(),
                            session: s.id.clone(),
                            prompt: self.prompt.clone(),
                            seconds: [0, 900, 3600, 86400][self.interval],
                        }))
                    }
                });
            });
        }
        if let Some(draft) = &mut self.editing {
            let mut save = false;
            let mut cancel = false;
            let mut seconds_valid = true;
            let mut sessions: Vec<_> = view
                .sessions
                .iter()
                .filter(|s| !s.archived)
                .map(|s| (s.id.clone(), s.title.clone()))
                .collect();
            if !sessions.iter().any(|(id, _)| id == &draft.session) {
                sessions.push((draft.session.clone(), "当前会话（已归档）".into()));
            }
            panel(ui, |ui| {
                ui.text("编辑定时任务").font_semibold();
                ui.select(&mut draft.session, &sessions).w_fill();
                ui.text_input(&mut draft.name)
                    .w_fill()
                    .placeholder("任务名称");
                ui.textarea(&mut draft.prompt)
                    .multiline(3)
                    .w_fill()
                    .placeholder("每次执行的固定指令");
                let mut interval = match draft.seconds {
                    900 => 1,
                    3600 => 2,
                    86400 => 3,
                    0 => 0,
                    _ => 4,
                };
                let choices = [
                    (0, "仅手动或 Webhook"),
                    (1, "每 15 分钟"),
                    (2, "每小时"),
                    (3, "每 24 小时"),
                    (4, "自定义间隔"),
                ];
                if ui.select(&mut interval, &choices).w_fill().changed() && interval < 4 {
                    draft.seconds = [0, 900, 3600, 86400][interval];
                    draft.seconds_input = draft.seconds.to_string();
                }
                if interval == 4 {
                    ui.text_input(&mut draft.seconds_input)
                        .placeholder("间隔秒数（至少 60）")
                        .w_fill();
                    match draft.seconds_input.parse::<u32>() {
                        Ok(seconds) if seconds == 0 || (60..=31_536_000).contains(&seconds) => {
                            draft.seconds = seconds;
                        }
                        _ => seconds_valid = false,
                    }
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    save = ui
                        .button("保存任务")
                        .primary()
                        .disabled(
                            draft.name.trim().is_empty()
                                || draft.prompt.trim().is_empty()
                                || !seconds_valid
                                || !(draft.seconds == 0
                                    || (60..=31_536_000).contains(&draft.seconds)),
                        )
                        .clicked();
                    cancel = ui.button("取消").outline().clicked();
                });
            });
            if save {
                let d = draft.clone();
                out.call(ext(Op::UpdateRoutine {
                    id: d.id,
                    name: d.name,
                    session: d.session,
                    prompt: d.prompt,
                    seconds: d.seconds,
                }));
            } else if cancel {
                self.editing = None;
            }
        }
        let mut start_edit = None;
        for r in &self.routines {
            ui.key(&r.id, |ui| {
                panel(ui, |ui| {
                    let period = if r.seconds == 0 {
                        "手动".into()
                    } else {
                        format!("每 {} 秒", r.seconds)
                    };
                    let title = view
                        .sessions
                        .iter()
                        .find(|s| s.id == r.session)
                        .map(|s| s.title.as_str())
                        .unwrap_or("已归档");
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        named(ui, &r.name, &format!("{title}  ·  {period}"), I::Clock);
                        if !r.enabled {
                            label(ui, "已停用")
                        }
                        if let Some(v) = &r.last_state {
                            state(ui, v)
                        }
                        if icon(ui, "打开会话", I::ArrowRight) {
                            out.session = Some(r.session.clone())
                        }
                    });
                    if let Some(next) = r.next {
                        ui.text(format!("下次运行 · {} UTC", utc_time(next)))
                            .text_sm()
                            .muted();
                    } else if r.seconds == 0 {
                        ui.text("无定时触发 · 手动或 Webhook").text_sm().muted();
                    }
                    ui.text(&r.prompt).w_fill().selectable();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if view.role == Role::Admin {
                            if ui.button("编辑").small().outline().clicked() {
                                start_edit = Some(RoutineDraft {
                                    id: r.id.clone(),
                                    name: r.name.clone(),
                                    session: r.session.clone(),
                                    prompt: r.prompt.clone(),
                                    seconds: r.seconds,
                                    seconds_input: r.seconds.to_string(),
                                });
                            }
                            if icon(ui, "删除任务", I::Trash) {
                                self.remove = Some(r.id.clone());
                                ui.open_dialog("delete-routine")
                            }
                            if ui
                                .button(if r.enabled { "停用" } else { "启用" })
                                .small()
                                .outline()
                                .clicked()
                            {
                                out.call(ext(Op::Enable {
                                    id: r.id.clone(),
                                    enabled: !r.enabled,
                                }))
                            }
                            if ui
                                .button(if r.webhook {
                                    "撤销 Webhook"
                                } else {
                                    "创建 Webhook"
                                })
                                .small()
                                .outline()
                                .clicked()
                            {
                                out.call(ext(Op::Webhook {
                                    id: r.id.clone(),
                                    enabled: !r.webhook,
                                }))
                            }
                        }
                        if view.role.can_run() && r.enabled {
                            ui.spacer();
                            if ui
                                .button("立即运行")
                                .icon(I::Play)
                                .small()
                                .primary()
                                .clicked()
                            {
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
                })
            });
        }
        if let Some(editing) = start_edit {
            self.editing = Some(editing);
        }
        ui.dialog("delete-routine")
            .title("删除任务并撤销 Webhook")
            .children(|ui| {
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

    #[test]
    fn failed_routine_edit_keeps_its_draft_until_success_reply() {
        let mut extensions = Extensions {
            editing: Some(RoutineDraft {
                id: "routine".into(),
                name: "draft".into(),
                session: "session".into(),
                prompt: "prompt".into(),
                seconds: 900,
                seconds_input: "900".into(),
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
}
