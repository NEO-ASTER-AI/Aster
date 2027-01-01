//! Project settings edit one host registration at a time. Drafts are keyed by
//! project ID so a late reply or a switch in the sidebar cannot apply values
//! to another project. Agent tool sandboxes remain unchanged.
use super::*;
use crate::design::heading;
use aster_protocol::{ProjectAccess, ProjectLocation, WorktreeOption};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Reading,
    Ready,
    Saving,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    General,
    Folders,
    Skills,
    Mcp,
    Worktrees,
}

struct WorktreeDraft {
    agent: String,
    phase: Phase,
    items: Vec<WorktreeOption>,
    selection: usize,
    title: String,
    title_auto: String,
    creating: bool,
    message: String,
    init_note_open: bool,
}

impl WorktreeDraft {
    fn new(agent: String) -> Self {
        Self {
            agent,
            phase: Phase::Ready,
            items: Vec::new(),
            selection: 0,
            title: String::new(),
            title_auto: String::new(),
            creating: false,
            message: String::new(),
            init_note_open: false,
        }
    }

    fn selected(&self) -> Option<&WorktreeOption> {
        self.items.get(self.selection)
    }

    /// A session can be created whenever a worktree is selected: an empty
    /// title falls back to the worktree name instead of blocking the button.
    fn ready(&self) -> bool {
        self.selected()
            .is_some_and(|tree| !workspace::worktree_session_title(&self.title, tree).is_empty())
    }
}

struct Draft {
    title: String,
    root: String,
    original_title: String,
    original_root: String,
    saving_general: bool,
    general_message: String,
    access_phase: Phase,
    original_access: ProjectAccess,
    access: ProjectAccess,
    access_message: String,
    terminal_confirmed: bool,
    remove_armed: bool,
    removing: bool,
    remove_message: String,
    worktrees: WorktreeDraft,
}

impl Draft {
    fn new(project: &Project, location: Option<&ProjectLocation>, access: ProjectAccess) -> Self {
        let root = location.map_or_else(String::new, |location| location.root.clone());
        Self {
            title: project.title.clone(),
            original_title: project.title.clone(),
            original_root: root.clone(),
            root,
            saving_general: false,
            general_message: String::new(),
            access_phase: Phase::Ready,
            original_access: access,
            access,
            access_message: String::new(),
            terminal_confirmed: false,
            remove_armed: false,
            removing: false,
            remove_message: String::new(),
            worktrees: WorktreeDraft::new(project.agents.first().cloned().unwrap_or_default()),
        }
    }

    fn valid_general(&self) -> bool {
        !self.saving_general
            && !self.title.trim().is_empty()
            && self.title.trim().len() <= 128
            && !self.title.chars().any(char::is_control)
            && !self.root.trim().is_empty()
            && (self.title.trim() != self.original_title || self.root != self.original_root)
    }

    fn can_apply_access(&self) -> bool {
        self.access_phase == Phase::Ready
            && self.access != self.original_access
            && (self.access.read_files || !self.access.write_files)
            && (self.access.git_read || !self.access.git_write)
            && (!self.access.terminal || self.original_access.terminal || self.terminal_confirmed)
    }
}

pub struct AccessEditor {
    id: String,
    tab: SettingsTab,
    drafts: BTreeMap<String, Draft>,
    return_to_new: bool,
    close_after_access_save: bool,
}

enum SettingsAction {
    Close,
    Browse,
    RetryAccess,
    SaveGeneral,
    SaveAccess,
    Remove,
    LoadWorktrees,
    CreateWorktree,
    CreateProjectSession,
    OpenGit(String),
    OpenSkills,
    OpenMcp,
}

/// The folders tab never advertises a folder count it cannot show; it only
/// flags an authorized root the server can no longer reach.
fn folders_caption(location: Option<&ProjectLocation>) -> &'static str {
    if location.is_some_and(|location| !location.available) {
        "文件夹 ⚠"
    } else {
        "文件夹"
    }
}

fn cached_access(capabilities: Capabilities) -> ProjectAccess {
    ProjectAccess {
        read_files: capabilities.files,
        write_files: capabilities.write_files,
        git_read: capabilities.git,
        git_write: capabilities.git_write,
        terminal: capabilities.terminal,
    }
}

#[derive(Clone, Copy)]
struct ProjectSettingsAccess {
    editable: bool,
    picker: bool,
    editable_access: bool,
    runnable: bool,
}

impl AccessEditor {
    fn draft(&self) -> &Draft {
        &self.drafts[&self.id]
    }

    fn draft_mut(&mut self) -> &mut Draft {
        self.drafts
            .get_mut(&self.id)
            .expect("current project draft")
    }

    fn access_form(
        draft: &mut Draft,
        ui: &mut Ui<'_>,
        enabled: bool,
        configured: bool,
        managed: bool,
    ) {
        let t = ui.theme();
        if draft.access_phase == Phase::Reading {
            ui.text("正在读取当前权限…").muted();
            return;
        }
        let data = &mut draft.access;
        ui.column()
            .gap(7)
            .w_fill()
            .disabled(!enabled || draft.access_phase != Phase::Ready)
            .children(|ui| {
                if ui.checkbox(&mut data.read_files, "读取项目文件").changed()
                    && !data.read_files
                {
                    data.write_files = false;
                }
                ui.checkbox(&mut data.write_files, "申请写入文件")
                    .disabled(!data.read_files);
                if ui
                    .checkbox(&mut data.git_read, "查看 Git 状态、差异和历史")
                    .changed()
                    && !data.git_read
                {
                    data.git_write = false;
                }
                ui.checkbox(&mut data.git_write, "申请 Git 变更")
                    .disabled(!data.git_read);
                if ui.checkbox(&mut data.terminal, "开启交互式终端").changed() {
                    draft.terminal_confirmed = false;
                }
                if data.terminal {
                    ui.text("终端使用主机账户运行，可访问项目外的文件。管理员和维护者可以直接执行命令，无需逐条审批。")
                        .text_sm()
                        .w_fill()
                        .text_color(t.warning);
                    if !draft.original_access.terminal {
                        ui.checkbox(
                            &mut draft.terminal_confirmed,
                            "我了解终端会授予主机命令执行权限",
                        );
                    }
                }
            });
        if !managed {
            ui.text("此 Server 未开启项目独立授权；此处显示项目内所有 Agent 权限的交集，修改请使用主机配置。")
                .muted()
                .text_sm()
                .w_fill();
        } else if !configured {
            ui.text("保存后将建立此项目的独立授权；在此之前沿用项目内所有 Agent 权限的交集。")
                .muted()
                .text_sm()
                .w_fill();
        }
        ui.text("文件与 Git 变更仍需审批。Agent 自身的工具权限保持不变。")
            .muted()
            .text_sm()
            .w_fill();
        match draft.access_phase {
            Phase::Reading => {
                ui.text("正在读取当前权限…").muted();
            }
            Phase::Failed => {
                ui.text("无法读取此项目的权限。草稿已保留，可重试。")
                    .text_sm()
                    .text_color(t.danger)
                    .w_fill();
            }
            Phase::Ready | Phase::Saving => {}
        }
        if !draft.access_message.is_empty() {
            ui.text(&draft.access_message)
                .text_sm()
                .text_color(t.danger)
                .w_fill();
        }
    }

    fn general(
        &mut self,
        ui: &mut Ui<'_>,
        location: Option<&ProjectLocation>,
        editable: bool,
        picker: bool,
    ) -> Option<SettingsAction> {
        let mut action = None;
        let t = ui.theme();
        let draft = self.draft_mut();
        ui.column().w_fill().gap(12).children(|ui| {
            heading(ui, "通用", "");
            if location.is_some_and(|location| !location.available) {
                ui.text(
                    "项目目录当前不可用。磁盘上的登记仍保留；可修复路径，或移除 Kettu 中的项目。",
                )
                .text_sm()
                .text_color(t.warning)
                .w_fill();
            }
            if !location.is_some_and(|location| location.registered) {
                ui.text("此项目由 host.toml 配置，名称、目录和移除操作请在 Server 配置中修改。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            label(ui, "名称");
            ui.text_input(&mut draft.title)
                .w_fill()
                .disabled(!editable || draft.saving_general);
            label(ui, "项目目录");
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.text_input(&mut draft.root)
                    .w_fill()
                    .placeholder("主机上的绝对路径")
                    .disabled(!editable || draft.saving_general);
                if ui
                    .button("更换…")
                    .small()
                    .outline()
                    .disabled(!editable || !picker || draft.saving_general)
                    .clicked()
                {
                    action = Some(SettingsAction::Browse);
                }
            });
            if let Some(location) = location {
                ui.text(if location.available {
                    "授权根已由 Server 校验"
                } else {
                    "授权根已失效"
                })
                .muted()
                .text_sm();
            } else {
                ui.text("此 Server 版本不提供目录详情，项目设置为只读。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            if !draft.general_message.is_empty() {
                ui.text(&draft.general_message).text_sm().w_fill();
            }
            if editable
                && ui
                    .button(if draft.saving_general {
                        "正在校验并保存…"
                    } else {
                        "保存通用设置"
                    })
                    .primary()
                    .disabled(!draft.valid_general())
                    .clicked()
            {
                action = Some(SettingsAction::SaveGeneral);
            }
            ui.separator();
            ui.text("移除会删除它在 Kettu 里的会话，磁盘上的文件和工作树不动。")
                .muted()
                .text_sm()
                .w_fill();
            if draft.remove_armed {
                ui.text("确认前 Server 会再次校验项目 ID、原目录和运行状态。")
                    .text_sm()
                    .text_color(t.warning)
                    .w_fill();
                ui.row().gap(8).children(|ui| {
                    if ui
                        .button("取消移除")
                        .ghost()
                        .disabled(draft.removing)
                        .clicked()
                    {
                        draft.remove_armed = false;
                    }
                    if ui
                        .button(if draft.removing {
                            "正在移除…"
                        } else {
                            "确认移除项目"
                        })
                        .danger()
                        .disabled(draft.removing)
                        .clicked()
                    {
                        action = Some(SettingsAction::Remove);
                    }
                });
            } else if ui.button("移除…").danger().disabled(!editable).clicked() {
                draft.remove_armed = true;
            }
            if !draft.remove_message.is_empty() {
                ui.text(&draft.remove_message)
                    .text_sm()
                    .text_color(t.danger)
                    .w_fill();
            }
        });
        action
    }

    fn folders(
        &mut self,
        ui: &mut Ui<'_>,
        view: &View,
        location: Option<&ProjectLocation>,
        editable: bool,
        picker: bool,
        editable_access: bool,
    ) -> Option<SettingsAction> {
        let configured = view.configured_projects.contains(&self.id);
        let managed = view.managed_project_access;
        let can_read = editable_access;
        let mut action = None;
        let t = ui.theme();
        let mut show_general = false;
        let draft = self.draft_mut();
        ui.column().w_fill().gap(11).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                heading(ui, "文件夹", "");
                ui.spacer();
                if ui
                    .button("更换授权根…")
                    .small()
                    .outline()
                    .disabled(!editable || !picker || draft.saving_general)
                    .clicked()
                {
                    show_general = true;
                    action = Some(SettingsAction::Browse);
                }
            });
            ui.text(
                "这个项目的会话只能使用下面这个真实授权根；v1 不合并其他项目或 Agent 默认目录。",
            )
            .muted()
            .text_sm()
            .w_fill();
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.icon(I::Folder).size(15);
                ui.text(if draft.root.is_empty() {
                    "目录详情不可用"
                } else {
                    &draft.root
                })
                .mono()
                .text_sm()
                .w_fill()
                .truncate()
                .tooltip(draft.root.clone());
            });
            if location.is_some_and(|location| !location.available) {
                ui.text("目录不可用；权限草稿和 Server 中的既有授权均未清除。")
                    .text_sm()
                    .text_color(t.warning)
                    .w_fill();
            }
            ui.text("没有额外文件夹。多授权根尚未接入，不会伪造可添加的目录。")
                .muted()
                .text_sm()
                .w_fill();
            ui.separator();
            ui.text("文件、Git 与终端").font_semibold();
            Self::access_form(draft, ui, can_read, configured, managed);
            ui.row().w_fill().gap(8).justify_end().children(|ui| {
                if draft.access_phase == Phase::Failed && ui.button("重试").outline().clicked() {
                    action = Some(SettingsAction::RetryAccess);
                }
                if editable_access
                    && ui
                        .button(if draft.access_phase == Phase::Saving {
                            "正在保存…"
                        } else {
                            "保存项目权限"
                        })
                        .primary()
                        .disabled(!draft.can_apply_access())
                        .clicked()
                {
                    action = Some(SettingsAction::SaveAccess);
                }
            });
        });
        if show_general {
            self.tab = SettingsTab::General;
        }
        action
    }

    fn worktrees(
        &mut self,
        ui: &mut Ui<'_>,
        view: &View,
        runnable: bool,
    ) -> Option<SettingsAction> {
        let mut action = None;
        let t = ui.theme();
        let id = self.id.clone();
        let draft = self.draft_mut();
        ui.column().w_fill().gap(11).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                heading(ui, "工作树", "");
                ui.spacer();
                if ui.button("刷新").small().outline().disabled(!runnable || draft.worktrees.phase == Phase::Reading).clicked() {
                    action = Some(SettingsAction::LoadWorktrees);
                }
            });
            ui.text("创建和清理复用现有 Git/会话链路；清理仍需在会话的 Git 面板中审批。")
                .muted()
                .text_sm()
                .w_fill();
            match draft.worktrees.phase {
                Phase::Reading => {
                    ui.text("正在读取此项目的真实工作树…").muted();
                }
                Phase::Failed => {
                    ui.text("无法读取工作树。请检查 Git、目录和 Agent 的 worktree 配置。")
                        .text_sm()
                        .text_color(t.danger)
                        .w_fill();
                }
                Phase::Ready | Phase::Saving if draft.worktrees.items.is_empty() => {
                    ui.text("没有可选择的工作树。可在项目会话的 Git 面板中创建。")
                        .muted()
                        .text_sm()
                        .w_fill();
                }
                Phase::Ready | Phase::Saving => {
                    let options: Vec<_> = draft.worktrees.items.iter().enumerate().map(|(index, tree)| {
                        (index, format!("{}{}", tree.name, tree.branch.as_deref().map_or_else(String::new, |branch| format!(" · {branch}"))))
                    }).collect();
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut draft.worktrees.selection, &options).w_fill()
                    );
                }
            }
            workspace::follow_worktree_title(
                &mut draft.worktrees.title,
                &mut draft.worktrees.title_auto,
                draft.worktrees.items.get(draft.worktrees.selection),
            );
            if runnable {
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    ui.text_input(&mut draft.worktrees.title).placeholder("新工作树会话名称").w_fill();
                    if ui.button(if draft.worktrees.creating { "正在创建…" } else { "创建会话" })
                        .primary()
                        .disabled(draft.worktrees.creating || !draft.worktrees.ready())
                        .clicked()
                    {
                        action = Some(SettingsAction::CreateWorktree);
                    }
                });
            }
            if !draft.worktrees.message.is_empty() {
                ui.text(&draft.worktrees.message).text_sm().text_color(t.danger).w_fill();
            }
            let sessions: Vec<_> = view.sessions.iter().filter(|session| {
                session.project.as_deref() == Some(id.as_str()) && session.worktree.is_some()
            }).collect();
            if !sessions.is_empty() {
                ui.separator();
                ui.text("工作树会话").font_semibold();
                for session in sessions {
                    let state = view.cards.iter().find(|card| card.session.id == session.id).map_or("未知", |card| match card.state.as_str() {
                        "running" => "运行中",
                        "cancelling" => "停止中",
                        "failed" => "失败",
                        "interrupted" => "已中断",
                        "queued" => "排队中",
                        _ if card.paused => "已暂停",
                        _ => "空闲",
                    });
                    ui.row().w_fill().gap(7).items_center().children(|ui| {
                        ui.icon(I::Worktree).size(14);
                        ui.text(&session.title).w_fill().truncate();
                        ui.text(format!("{} · {state}", session.worktree.as_deref().unwrap_or_default())).muted().text_sm();
                    });
                }
            }
            ui.separator();
            if ui
                .button(if draft.worktrees.init_note_open {
                    "收起初始化说明"
                } else {
                    "关于初始化"
                })
                .small()
                .ghost()
                .clicked()
            {
                draft.worktrees.init_note_open = !draft.worktrees.init_note_open;
            }
            if draft.worktrees.init_note_open {
                ui.text("初始化：当前 Server 没有项目级初始化脚本配置或独立初始化状态。这里只展示已有会话的真实任务状态，不把普通任务标成初始化。")
                    .muted()
                    .text_sm()
                    .w_fill();
            }
            let git_session = view.sessions.iter().find(|session| {
                session.project.as_deref() == Some(id.as_str()) && !session.archived
            }).map(|session| session.id.clone());
            if let Some(session) = git_session {
                if ui.button("打开 Git 面板创建 / 清理工作树").outline().clicked() {
                    action = Some(SettingsAction::OpenGit(session));
                }
            } else {
                ui.text("此项目还没有可承载 Git 审批的会话；可先创建项目会话。")
                    .muted()
                    .text_sm()
                    .w_fill();
                if runnable && ui.button("创建项目会话").primary().clicked() {
                    action = Some(SettingsAction::CreateProjectSession);
                }
            }
        });
        action
    }

    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        key: (&str, u8),
        view: &View,
        location: Option<&ProjectLocation>,
        access: ProjectSettingsAccess,
    ) -> Option<SettingsAction> {
        let ProjectSettingsAccess {
            editable,
            picker,
            editable_access,
            runnable,
        } = access;
        let project = view.project(&self.id)?;
        let title = project.title.clone();
        let root = location
            .map_or("", |location| location.root.as_str())
            .to_owned();
        let mut action = None;
        ui.sheet(key).title(format!("{title} 的设置")).size(920).children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.row().fill().gap(16).children(|ui| {
                ui.column().w(142).gap(4).children(|ui| {
                    ui.text(&title).font_semibold().w_fill().truncate().tooltip(&title);
                    ui.text(&root).muted().text_sm().w_fill().truncate().tooltip(&root);
                    ui.row().h(8).children(|_| {});
                    for (tab, caption) in [
                        (SettingsTab::General, "通用"),
                        (SettingsTab::Folders, folders_caption(location)),
                        (SettingsTab::Skills, "技能"),
                        (SettingsTab::Mcp, "MCP 服务器"),
                        (SettingsTab::Worktrees, "工作树"),
                    ] {
                        let button = ui.button(caption).small().w_fill();
                        if if self.tab == tab { button.primary().clicked() } else { button.ghost().clicked() } {
                            self.tab = tab;
                            if tab == SettingsTab::Worktrees && self.draft().worktrees.items.is_empty() {
                                action = Some(SettingsAction::LoadWorktrees);
                            }
                        }
                    }
                    ui.spacer();
                    if ui.button("关闭").small().ghost().clicked() {
                        action = Some(SettingsAction::Close);
                    }
                });
                ui.scroll().fill().children(|ui| {
                    action = match self.tab {
                        SettingsTab::General => self.general(ui, location, editable, picker),
                        SettingsTab::Folders => {
                            self.folders(ui, view, location, editable, picker, editable_access)
                        }
                        SettingsTab::Skills => {
                            ui.column().w_fill().gap(12).children(|ui| {
                                heading(ui, "Server 级技能", "");
                                ui.text("技能安装属于当前 Server 的全局目录，由所有项目共享，不按项目配置。这里不提供伪造的项目专属安装。")
                                    .muted().text_sm().w_fill();
                                if ui.button("前往 Server 级技能目录").small().ghost().clicked() {
                                    action = Some(SettingsAction::OpenSkills);
                                }
                            });
                            None
                        }
                        SettingsTab::Mcp => {
                            ui.column().w_fill().gap(12).children(|ui| {
                                heading(ui, "Server 级 MCP 服务器", "");
                                ui.text("MCP 配置属于当前 Server 全局作用域，不按项目隔离。安装或修改会影响其他项目。")
                                    .muted().text_sm().w_fill();
                                if ui.button("前往 Server 级 MCP 目录").small().ghost().clicked() {
                                    action = Some(SettingsAction::OpenMcp);
                                }
                            });
                            None
                        }
                        SettingsTab::Worktrees => self.worktrees(ui, view, runnable),
                    }.or(action.take());
                });
            });
        });
        action
    }
}

impl View {
    pub(crate) fn can_edit_access(&self, id: &str) -> bool {
        self.role == Role::Admin
            && self.managed_project_access
            && self.project(id).is_some()
            && self.project_access.contains_key(id)
            && self
                .project_locations
                .get(id)
                .is_none_or(|location| location.registered)
    }
}

impl Desktop {
    pub(crate) fn can_edit_access(&self, id: &str) -> bool {
        !self.offline && self.view.can_edit_access(id)
    }

    pub(crate) fn can_edit_project(&self, id: &str) -> bool {
        self.can_register()
            && self
                .view
                .project_locations
                .get(id)
                .is_some_and(|location| location.registered)
    }

    pub(crate) fn open_settings(&mut self, ui: &mut Ui<'_>, id: String, tab: SettingsTab) {
        self.open_settings_inner(ui, id, tab, false, false);
    }

    fn open_settings_inner(
        &mut self,
        ui: &mut Ui<'_>,
        id: String,
        tab: SettingsTab,
        return_to_new: bool,
        close_after_access_save: bool,
    ) {
        if self.view.project(&id).is_none() {
            return;
        }
        let mut drafts = self
            .access_editor
            .take()
            .map_or_else(BTreeMap::new, |editor| editor.drafts);
        let needs_access = !drafts.contains_key(&id);
        if needs_access {
            let access = self
                .view
                .project_grants
                .get(&id)
                .copied()
                .or_else(|| {
                    self.view
                        .project_access
                        .get(&id)
                        .copied()
                        .map(cached_access)
                })
                .unwrap_or_else(|| {
                    cached_access(
                        self.view.project_capabilities(
                            &id,
                            self.view
                                .project(&id)
                                .and_then(|p| p.agents.first())
                                .map_or("", String::as_str),
                        ),
                    )
                });
            let draft = Draft::new(
                self.view.project(&id).unwrap(),
                self.view.project_locations.get(&id),
                access,
            );
            drafts.insert(id.clone(), draft);
        }
        self.access_editor = Some(AccessEditor {
            id: id.clone(),
            tab,
            drafts,
            return_to_new,
            close_after_access_save,
        });
        if return_to_new {
            ui.close_dialog(("new", self.pane));
        }
        ui.open_dialog(("project-access", self.pane));
        if needs_access && self.can_edit_access(&id) {
            self.access_editor
                .as_mut()
                .unwrap()
                .draft_mut()
                .access_phase = Phase::Reading;
            self.run(Call::ProjectAccess {
                project: id.clone(),
            });
        }
        if tab == SettingsTab::Worktrees {
            self.request_project_worktrees();
        }
    }

    pub(crate) fn edit_access(&mut self, ui: &mut Ui<'_>, id: String, return_to_new: bool) {
        if !self.can_edit_access(&id) {
            return;
        }
        self.open_settings_inner(ui, id, SettingsTab::Folders, return_to_new, true);
    }

    pub(crate) fn receive_access(
        &mut self,
        ui: &mut Ui<'_>,
        id: &str,
        saving: bool,
        result: Option<ProjectAccess>,
    ) {
        let Some(editor) = self.access_editor.as_mut() else {
            return;
        };
        let current = editor.id == id;
        let close_after_save = editor.close_after_access_save;
        let Some(draft) = editor.drafts.get_mut(id).filter(|draft| {
            draft.access_phase
                == if saving {
                    Phase::Saving
                } else {
                    Phase::Reading
                }
        }) else {
            return;
        };
        match result {
            Some(value) if saving && value == draft.access => {
                draft.original_access = value;
                draft.access_phase = Phase::Ready;
                draft.access_message.clear();
                self.view.project_grants.insert(id.into(), value);
                if current {
                    self.notice = "项目权限已更新。".into();
                    if close_after_save {
                        self.close_access(ui);
                    }
                }
            }
            Some(value) if !saving => {
                draft.original_access = value;
                draft.access = value;
                draft.access_message.clear();
                draft.access_phase = Phase::Ready;
            }
            Some(_) => {
                draft.access_phase = Phase::Ready;
                draft.access_message = "Server 返回了不同权限，请核对后再保存。".into();
            }
            None if saving => {
                draft.access_phase = Phase::Ready;
                draft.access_message =
                    "未能保存。草稿已保留；请确认授权并关闭项目中仍在运行的终端后重试。".into();
            }
            None => {
                draft.access_phase = Phase::Failed;
                draft.access_message = "无法读取此项目的权限。请检查主机连接与管理员授权。".into();
            }
        }
    }

    fn close_access(&mut self, ui: &mut Ui<'_>) {
        ui.close_dialog(("project-access", self.pane));
        if self
            .access_editor
            .take()
            .is_some_and(|editor| editor.return_to_new)
        {
            ui.open_dialog(("new", self.pane));
        }
    }

    fn request_project_worktrees(&mut self) {
        if self.offline || !self.view.role.can_run() {
            return;
        }
        let Some(editor) = self.access_editor.as_mut() else {
            return;
        };
        let id = editor.id.clone();
        if self
            .view
            .project_locations
            .get(&id)
            .is_some_and(|location| !location.available)
        {
            return;
        }
        let draft = editor.draft_mut();
        if draft.worktrees.agent.is_empty() || draft.worktrees.creating {
            return;
        }
        draft.worktrees.phase = Phase::Reading;
        draft.worktrees.message.clear();
        let agent = draft.worktrees.agent.clone();
        self.run(Call::WorktreeOptions {
            agent,
            project: Some(id),
        });
    }

    pub(crate) fn receive_project_worktrees(
        &mut self,
        id: &str,
        agent: &str,
        result: Option<Vec<WorktreeOption>>,
    ) {
        let Some(draft) = self
            .access_editor
            .as_mut()
            .and_then(|editor| editor.drafts.get_mut(id))
        else {
            return;
        };
        if draft.worktrees.agent != agent || draft.worktrees.phase != Phase::Reading {
            return;
        }
        match result {
            Some(items) => {
                draft.worktrees.items = items;
                draft.worktrees.selection = 0;
                draft.worktrees.phase = Phase::Ready;
                workspace::follow_worktree_title(
                    &mut draft.worktrees.title,
                    &mut draft.worktrees.title_auto,
                    draft.worktrees.items.first(),
                );
            }
            None => {
                draft.worktrees.phase = Phase::Failed;
                draft.worktrees.message = "读取失败，已有输入已保留。".into();
            }
        }
    }

    pub(crate) fn receive_project_worktree_created(
        &mut self,
        _ui: &mut Ui<'_>,
        id: &str,
        created: bool,
    ) {
        let Some(editor) = self.access_editor.as_mut() else {
            return;
        };
        let current = editor.id == id;
        let Some(draft) = editor
            .drafts
            .get_mut(id)
            .filter(|draft| draft.worktrees.creating)
        else {
            return;
        };
        draft.worktrees.creating = false;
        if created {
            draft.worktrees.title.clear();
            draft.worktrees.title_auto.clear();
            if current {
                self.notice = "工作树会话已创建；其他设置页的未保存草稿仍保留。".into();
            }
        } else {
            draft.worktrees.message = "创建工作树会话失败，名称和选择已保留。".into();
        }
    }

    pub(crate) fn receive_project_update(
        &mut self,
        id: &str,
        result: Option<(Project, ProjectLocation)>,
    ) {
        if let Some((project, location)) = result {
            if let Some(existing) = self
                .view
                .projects
                .iter_mut()
                .find(|project| project.id == id)
            {
                *existing = project.clone();
            }
            self.view
                .project_locations
                .insert(id.into(), location.clone());
            if let Some(draft) = self
                .access_editor
                .as_mut()
                .and_then(|editor| editor.drafts.get_mut(id))
                .filter(|draft| draft.saving_general)
            {
                draft.saving_general = false;
                draft.title = project.title.clone();
                draft.original_title = project.title;
                draft.root = location.root.clone();
                draft.original_root = location.root;
                draft.general_message =
                    "名称与授权根已由 Server 重新校验并保存；权限保持不变。".into();
            }
            self.notice = "项目设置已更新。".into();
        } else if let Some(draft) = self
            .access_editor
            .as_mut()
            .and_then(|editor| editor.drafts.get_mut(id))
            .filter(|draft| draft.saving_general)
        {
            draft.saving_general = false;
            draft.general_message = "保存失败，草稿已保留。目录必须存在且不能与其他项目重复；Server 也已重新检查原路径、任务、终端和 worktree 绑定。".into();
        }
    }

    pub(crate) fn receive_project_removal(&mut self, ui: &mut Ui<'_>, id: &str, removed: bool) {
        if removed {
            self.view.projects.retain(|project| project.id != id);
            self.view.project_locations.remove(id);
            self.view.project_access.remove(id);
            self.view.project_grants.remove(id);
            self.view.configured_projects.remove(id);
            if self.project == id {
                self.select_project(String::new());
            }
            if self.new_project == id {
                self.new_project.clear();
            }
            let current = self
                .access_editor
                .as_ref()
                .is_some_and(|editor| editor.id == id);
            if let Some(editor) = self.access_editor.as_mut() {
                editor.drafts.remove(id);
            }
            if current {
                self.close_access(ui);
            }
            self.notice = "项目及其 Kettu 会话已移除，磁盘文件未改动。".into();
        } else if let Some(draft) = self
            .access_editor
            .as_mut()
            .and_then(|editor| editor.drafts.get_mut(id))
            .filter(|draft| draft.removing)
        {
            draft.removing = false;
            draft.remove_message = "移除失败，所有草稿和授权均保留。Server 要求原路径仍匹配，且项目没有运行任务或打开的终端。".into();
        }
    }

    fn apply_settings_action(&mut self, ui: &mut Ui<'_>, action: SettingsAction) {
        let Some(editor) = self.access_editor.as_mut() else {
            return;
        };
        let id = editor.id.clone();
        match action {
            SettingsAction::Close => self.close_access(ui),
            SettingsAction::Browse => {
                ui.show_file_dialog(
                    ("project-settings-folder", self.pane, &self.address),
                    cpui::FileDialog::open_folder().title("选择项目授权根"),
                );
            }
            SettingsAction::RetryAccess => {
                editor.draft_mut().access_phase = Phase::Reading;
                editor.draft_mut().access_message.clear();
                self.run(Call::ProjectAccess { project: id });
            }
            SettingsAction::SaveGeneral => {
                let draft = editor.draft_mut();
                let call = Call::UpdateProject {
                    project: id,
                    title: draft.title.trim().into(),
                    root: draft.root.clone(),
                    expected_root: draft.original_root.clone(),
                };
                if self.actions.try_send(Action::Run(call)).is_ok() {
                    draft.saving_general = true;
                    draft.general_message.clear();
                } else {
                    draft.general_message = "请求队列繁忙，草稿已保留。".into();
                }
            }
            SettingsAction::SaveAccess => {
                let draft = editor.draft_mut();
                if self
                    .actions
                    .try_send(Action::Run(Call::SetProjectAccess {
                        project: id,
                        access: draft.access,
                    }))
                    .is_ok()
                {
                    draft.access_phase = Phase::Saving;
                    draft.access_message.clear();
                } else {
                    draft.access_message = "请求队列繁忙，权限草稿已保留。".into();
                }
            }
            SettingsAction::Remove => {
                let draft = editor.draft_mut();
                let call = Call::RemoveProject {
                    project: id,
                    expected_root: draft.original_root.clone(),
                };
                if self.actions.try_send(Action::Run(call)).is_ok() {
                    draft.removing = true;
                    draft.remove_message.clear();
                } else {
                    draft.remove_message = "请求队列繁忙，项目尚未移除。".into();
                }
            }
            SettingsAction::LoadWorktrees => self.request_project_worktrees(),
            SettingsAction::CreateWorktree => {
                editor.return_to_new = false;
                let draft = editor.draft_mut();
                let Some(worktree) = draft
                    .worktrees
                    .items
                    .get(draft.worktrees.selection)
                    .cloned()
                else {
                    return;
                };
                let title = workspace::worktree_session_title(&draft.worktrees.title, &worktree);
                if title.is_empty() {
                    draft.worktrees.message =
                        "所选工作树没有可用的名称或分支，请手动填写会话名称。".into();
                    return;
                }
                let call = Call::CreateInWorktree {
                    title,
                    agent: draft.worktrees.agent.clone(),
                    project: Some(id),
                    worktree: worktree.id,
                };
                if self.actions.try_send(Action::Run(call)).is_ok() {
                    draft.worktrees.creating = true;
                    draft.worktrees.message.clear();
                } else {
                    draft.worktrees.message = "请求队列繁忙，名称和选择已保留。".into();
                }
            }
            SettingsAction::CreateProjectSession => {
                editor.return_to_new = false;
                self.close_access(ui);
                self.start_project_draft(ui, Some(&id), None);
            }
            SettingsAction::OpenGit(session) => {
                editor.return_to_new = false;
                self.close_access(ui);
                self.select(session.clone());
                if let Some(action) = self.panel.activate(workspace::Tab::Git, &session) {
                    self.dispatch(action);
                }
            }
            SettingsAction::OpenSkills => {
                editor.return_to_new = false;
                self.close_access(ui);
                self.open_studio(studio::Destination::Extensions);
            }
            SettingsAction::OpenMcp => {
                editor.return_to_new = false;
                self.close_access(ui);
                self.studio.open_mcp();
                self.open(Page::Studio);
            }
        }
    }

    pub(crate) fn project_access_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("project-access", self.pane);
        if !ui.is_dialog_open(key) {
            self.access_editor = None;
            return;
        }
        let Some(id) = self.access_editor.as_ref().map(|editor| editor.id.clone()) else {
            ui.close_dialog(key);
            return;
        };
        if self.view.project(&id).is_none() {
            self.access_editor = None;
            ui.close_dialog(key);
            return;
        }
        // Keep the chat submission chord from toggling a grant or activating a
        // destructive confirmation in this modal.
        if ui
            .input()
            .shortcuts
            .contains(&Shortcut::command(cpui::Key::Enter))
        {
            ui.take_key(cpui::Key::Enter);
        }
        if let Some([path]) =
            ui.file_dialog_result(("project-settings-folder", self.pane, &self.address))
            && let Some(editor) = self.access_editor.as_mut()
        {
            if let Some(path) = path.to_str() {
                editor.draft_mut().root = path.to_owned();
                editor.draft_mut().general_message.clear();
            } else {
                editor.draft_mut().general_message =
                    "请选择名称为 UTF-8 的目录；原草稿仍保留。".into();
            }
        }
        let editable = self.can_edit_project(&id);
        let editable_access = self.can_edit_access(&id);
        let picker = self.local_picker();
        let runnable = !self.offline && self.view.role.can_run();
        let location = self.view.project_locations.get(&id).cloned();
        let action = self.access_editor.as_mut().and_then(|editor| {
            editor.show(
                ui,
                key,
                &self.view,
                location.as_ref(),
                ProjectSettingsAccess {
                    editable,
                    picker,
                    editable_access,
                    runnable,
                },
            )
        });
        if let Some(action) = action {
            self.apply_settings_action(ui, action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str) -> Project {
        Project {
            id: id.into(),
            title: id.into(),
            agents: vec!["cli".into()],
        }
    }

    fn location(root: &str, available: bool) -> ProjectLocation {
        ProjectLocation {
            root: root.into(),
            available,
            registered: true,
        }
    }

    struct EditorHarness {
        editor: AccessEditor,
        view: View,
        location: Option<ProjectLocation>,
        actions: Vec<SettingsAction>,
    }

    impl cpui::App for EditorHarness {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let key = ("project-access", 0u8);
            ui.open_dialog(key);
            let action = self.editor.show(
                ui,
                key,
                &self.view,
                self.location.as_ref(),
                ProjectSettingsAccess {
                    editable: true,
                    picker: true,
                    editable_access: true,
                    runnable: true,
                },
            );
            if let Some(action) = action {
                self.actions.push(action);
            }
        }
    }

    fn editor_harness(tab: SettingsTab, location: Option<ProjectLocation>) -> EditorHarness {
        let north = project("north");
        let view = View {
            projects: vec![north.clone()],
            ..Default::default()
        };
        let draft = Draft::new(&north, location.as_ref(), ProjectAccess::default());
        EditorHarness {
            editor: AccessEditor {
                id: "north".into(),
                tab,
                drafts: BTreeMap::from([("north".into(), draft)]),
                return_to_new: false,
                close_after_access_save: false,
            },
            view,
            location,
            actions: Vec::new(),
        }
    }

    const INIT_NOTE: &str = "初始化：当前 Server 没有项目级初始化脚本配置或独立初始化状态。这里只展示已有会话的真实任务状态，不把普通任务标成初始化。";

    #[test]
    fn project_worktree_title_prefills_and_only_a_missing_selection_blocks_creation() {
        let mut draft = WorktreeDraft::new("cli".into());
        assert!(!draft.ready());
        draft.items = vec![WorktreeOption {
            id: "tree".into(),
            name: "review".into(),
            branch: Some("review".into()),
        }];
        workspace::follow_worktree_title(
            &mut draft.title,
            &mut draft.title_auto,
            draft.items.first(),
        );
        assert_eq!(draft.title, "review");
        assert!(draft.ready());
        draft.title.clear();
        assert!(draft.ready(), "an empty name must not block creation");
        assert_eq!(
            workspace::worktree_session_title(&draft.title, &draft.items[0]),
            "review"
        );
        draft.selection = 4;
        assert!(!draft.ready());
    }

    #[test]
    fn folders_tab_caption_drops_the_fake_count_and_flags_an_unusable_root() {
        assert_eq!(
            folders_caption(Some(&location("/srv/north", true))),
            "文件夹"
        );
        assert_eq!(
            folders_caption(Some(&location("/missing/north", false))),
            "文件夹 ⚠"
        );
        assert_eq!(folders_caption(None), "文件夹");
    }

    #[test]
    fn folders_tab_button_never_shows_a_hardcoded_count() {
        use cpui_test::{Harness, Role, Setup};
        for (root, available) in [("/srv/north", true), ("/missing/north", false)] {
            let current = location(root, available);
            let window = Harness::with(
                Setup::new().size(1240, 820),
                editor_harness(SettingsTab::General, Some(current.clone())),
            );
            assert!(window.find(Role::Button, "文件夹 1").is_none());
            assert!(
                window
                    .find(Role::Button, folders_caption(Some(&current)))
                    .is_some()
            );
        }
    }

    #[test]
    fn skills_and_mcp_pages_are_titled_server_scoped_with_a_de_emphasized_jump() {
        use cpui_test::{Harness, Role, Setup};
        for (tab, title, jump, previous) in [
            (
                SettingsTab::Skills,
                "Server 级技能",
                "前往 Server 级技能目录",
                "打开 Server 级技能目录",
            ),
            (
                SettingsTab::Mcp,
                "Server 级 MCP 服务器",
                "前往 Server 级 MCP 目录",
                "打开 Server 级 MCP 目录",
            ),
        ] {
            let window = Harness::with(Setup::new().size(1240, 820), editor_harness(tab, None));
            assert!(window.find(Role::Label, title).is_some());
            assert!(window.find(Role::Button, jump).is_some());
            assert!(window.find(Role::Button, previous).is_none());
        }
    }

    #[test]
    fn worktree_init_note_is_collapsed_and_a_session_entry_appears_without_sessions() {
        use cpui_test::{Harness, Role, Setup};
        let mut window = Harness::with(
            Setup::new().size(1240, 820),
            editor_harness(SettingsTab::Worktrees, None),
        );
        assert!(window.find(Role::Label, INIT_NOTE).is_none());
        assert!(window.find(Role::Button, "关于初始化").is_some());
        assert!(window.find(Role::Button, "创建项目会话").is_some());
        window.click(Role::Button, "关于初始化");
        assert!(window.find(Role::Label, INIT_NOTE).is_some());
        window.click(Role::Button, "收起初始化说明");
        assert!(window.find(Role::Label, INIT_NOTE).is_none());
        window.click(Role::Button, "创建项目会话");
        assert!(
            window
                .app
                .actions
                .iter()
                .any(|action| matches!(action, SettingsAction::CreateProjectSession))
        );
    }

    #[test]
    fn failed_and_late_updates_preserve_only_the_matching_project_draft() {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        let north = project("north");
        let south = project("south");
        app.view.projects = vec![north.clone(), south.clone()];
        let north_location = location("/missing/north", false);
        let south_location = location("/srv/south", true);
        app.view
            .project_locations
            .insert("north".into(), north_location.clone());
        app.view
            .project_locations
            .insert("south".into(), south_location.clone());
        let mut north_draft = Draft::new(&north, Some(&north_location), ProjectAccess::default());
        north_draft.title = "North unsaved".into();
        north_draft.root = "/repair/north".into();
        north_draft.access.read_files = true;
        north_draft.saving_general = true;
        north_draft.worktrees.phase = Phase::Reading;
        let mut south_draft = Draft::new(&south, Some(&south_location), ProjectAccess::default());
        south_draft.title = "South unsaved".into();
        south_draft.saving_general = true;
        south_draft.worktrees.phase = Phase::Reading;
        app.access_editor = Some(AccessEditor {
            id: "south".into(),
            tab: SettingsTab::General,
            drafts: BTreeMap::from([("north".into(), north_draft), ("south".into(), south_draft)]),
            return_to_new: false,
            close_after_access_save: false,
        });

        app.receive_project_update("north", None);
        let editor = app.access_editor.as_ref().unwrap();
        assert_eq!(editor.drafts["north"].title, "North unsaved");
        assert_eq!(editor.drafts["north"].root, "/repair/north");
        assert!(editor.drafts["north"].access.read_files);
        assert_eq!(editor.drafts["north"].original_root, "/missing/north");
        assert!(editor.drafts["south"].saving_general);
        assert_eq!(editor.drafts["south"].title, "South unsaved");

        app.receive_project_worktrees(
            "north",
            "cli",
            Some(vec![WorktreeOption {
                id: "tree".into(),
                name: "review".into(),
                branch: Some("review".into()),
            }]),
        );
        let editor = app.access_editor.as_ref().unwrap();
        assert_eq!(editor.drafts["north"].worktrees.items.len(), 1);
        assert_eq!(editor.drafts["south"].worktrees.phase, Phase::Reading);

        app.access_editor
            .as_mut()
            .unwrap()
            .drafts
            .get_mut("north")
            .unwrap()
            .saving_general = true;
        app.receive_project_update(
            "north",
            Some((
                Project {
                    title: "North saved".into(),
                    ..north
                },
                location("/repair/north", true),
            )),
        );
        let editor = app.access_editor.as_ref().unwrap();
        assert_eq!(editor.drafts["north"].original_title, "North saved");
        assert_eq!(editor.drafts["north"].original_root, "/repair/north");
        assert!(editor.drafts["north"].access.read_files);
        assert_eq!(editor.drafts["south"].original_root, "/srv/south");
        assert_eq!(editor.drafts["south"].title, "South unsaved");
    }
}
