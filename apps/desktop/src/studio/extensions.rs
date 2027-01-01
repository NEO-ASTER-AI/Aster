use super::*;
use aster_protocol::{
    ExtensionAction as Op, Format, Node, Package, PackageSource, Routine, Step, Workflow,
};
use cpui::CursorIcon;
use sha2::{Digest, Sha256};
mod routines;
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
#[derive(Default)]
pub(crate) struct Extensions {
    catalog: Vec<Package>,
    expand: String,
    input: String,
    routines: Vec<Routine>,
    reveal: Option<String>,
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
    id: Option<String>,
    name: String,
    session: String,
    prompt: String,
    seconds: u32,
    seconds_input: String,
}
impl Extensions {
    pub(super) fn routines(&self) -> &[Routine] {
        &self.routines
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
        self.editing = Some(RoutineDraft {
            id: None,
            name,
            session,
            prompt,
            seconds: 86400,
            seconds_input: "86400".into(),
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
                if matches!(op, Op::Create { .. } | Op::UpdateRoutine { .. }) {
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
            self.editing = Some(routines::new_routine_draft(view));
        }
        if let Some(draft) = &mut self.editing {
            let mut save = false;
            let mut cancel = false;
            let mut seconds_valid = true;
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
                ui.textarea(&mut draft.prompt)
                    .multiline(3)
                    .w_fill()
                    .placeholder("每次执行的固定指令");
                let mut interval = routines::interval_index(draft.seconds);
                let choices = routines::interval_choices();
                if crate::navigation::popup_select!(ui, ui.select(&mut interval, &choices).w_fill())
                    .changed()
                    && let Some(&(seconds, _)) = routines::INTERVALS.get(interval)
                {
                    draft.seconds = seconds;
                    draft.seconds_input = seconds.to_string();
                }
                if interval >= routines::INTERVALS.len() {
                    ui.text_input(&mut draft.seconds_input)
                        .placeholder("间隔秒数（至少 60）")
                        .w_fill();
                    match draft.seconds_input.parse::<u32>() {
                        Ok(seconds) if routines::valid_seconds(seconds) => {
                            draft.seconds = seconds;
                        }
                        _ => seconds_valid = false,
                    }
                }
                let action = if seconds_valid {
                    routines::save_action(draft)
                } else {
                    None
                };
                ui.row().w_fill().gap(8).children(|ui| {
                    save = ui
                        .button(if creating {
                            "创建任务"
                        } else {
                            "保存任务"
                        })
                        .primary()
                        .disabled(action.is_none())
                        .clicked();
                    cancel = ui.button("取消").outline().clicked();
                });
            });
            if save {
                let d = draft.clone();
                if let Some(action) = routines::save_action(&d) {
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
            self.editing = Some(routines::template_draft(template, view));
        }
        if !self.routines.is_empty() {
            ui.text("已有定时任务").text_size(16).font_semibold();
        }
        let mut start_edit = None;
        let reveal = self.reveal.take();
        for r in &self.routines {
            let (_, row) = ui.key(&r.id, |ui| {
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
                                });
                                let meta = match r.next {
                                    Some(next) => format!(
                                        "{title}  ·  {period}  ·  下次运行 {} UTC",
                                        utc_time(next)
                                    ),
                                    None if r.seconds == 0 => {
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
                                    start_edit = Some(RoutineDraft {
                                        id: Some(r.id.clone()),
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
                    })
            });
            if reveal.as_deref() == Some(r.id.as_str()) {
                ui.scroll_into_view(&row);
            }
        }
        if let Some(editing) = start_edit {
            self.editing = Some(editing);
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
}
