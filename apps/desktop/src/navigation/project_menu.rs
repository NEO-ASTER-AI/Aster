use super::*;
use crate::{
    background::Action,
    pages::shortcuts,
    workspace::{Tab, Target},
};

pub(super) struct ProjectRemoveDraft {
    pub(super) id: String,
    pub(super) root: String,
    pub(super) removing: bool,
    pub(super) error: String,
}

pub(super) enum ProjectMenuAction {
    Pin { id: String, pinned: bool },
    NewSession(String),
    NewRoutine(String),
    OpenTerminal(String),
    ShowInFileManager(String),
    CopyPath(String),
    Import(String),
    ArchiveFinished(Vec<(String, String)>),
    ShowArchived(String),
    Settings(String),
    ChangeFolder(String),
    ArchiveProject(String),
    RemoveProject { id: String, root: String },
}

fn project_finished_sessions(view: &View, project: &str) -> Vec<(String, String)> {
    view.cards
        .iter()
        .filter(|card| {
            !card.session.archived
                && card.session.project.as_deref() == Some(project)
                && card.idle
                && matches!(card.state.as_str(), "idle" | "completed")
                && card.queued == 0
                && card.pending == 0
                && card.questions == 0
        })
        .map(|card| (card.session.id.clone(), card.session.title.clone()))
        .collect()
}

fn file_manager_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "访达"
    } else if cfg!(target_os = "windows") {
        "文件资源管理器"
    } else {
        "文件管理器"
    }
}

fn reveal_in_file_manager(root: &str) -> std::io::Result<std::process::Child> {
    if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-R")
            .arg(root)
            .spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("explorer.exe").arg(root).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(root).spawn()
    }
}

impl Desktop {
    fn project_terminal_agent(&self, id: &str) -> String {
        let names = self.view.project_agents(id);
        if names.contains(&self.agent) {
            self.agent.clone()
        } else {
            names
                .first()
                .or_else(|| self.view.agents.first())
                .cloned()
                .unwrap_or_else(|| self.agent.clone())
        }
    }

    fn can_open_project_terminal(&self, id: &str, missing: bool) -> bool {
        !self.offline
            && !missing
            && self.view.role.can_shell()
            && self
                .view
                .project_capabilities(id, &self.project_terminal_agent(id))
                .terminal
    }

    pub(super) fn project_menu(
        &self,
        ui: &mut Ui<'_>,
        handle: &cpui::Response,
        id: &str,
    ) -> Option<ProjectMenuAction> {
        let project = self.view.project(id)?;
        let title = project.title.clone();
        let location = self.view.project_locations.get(id);
        let root = location
            .map(|location| location.root.clone())
            .filter(|root| !root.trim().is_empty());
        let missing = location.is_some_and(|location| !location.available);
        let online = !self.offline;
        let favorite = self.nav.layout.favorites.contains(id);
        let role_can_run = self.view.role.can_run();
        let is_admin = self.view.role == Role::Admin;
        let finished = project_finished_sessions(&self.view, id);
        let can_edit = self.can_edit_project(id);
        let can_terminal = self.can_open_project_terminal(id, missing);
        let revealable = self.local_picker() && !missing && root.is_some();
        let default_shortcuts = std::collections::BTreeMap::new();
        let shortcut_overrides = self
            .changes
            .as_ref()
            .map(|saver| &saver.last.shortcut_overrides)
            .unwrap_or(&default_shortcuts);
        let new_session_shortcut =
            shortcuts::resolved_shortcut(shortcut_overrides, shortcuts::Action::NewSession);
        let host = self.host_name().to_owned();
        let host_where = if self.current.kind() == HostType::Local && host == "这台电脑" {
            "在这台电脑上".to_owned()
        } else {
            format!("在 {host} 上")
        };

        let mut chosen = None;
        ui.context_menu(handle).children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.row()
                .w(248)
                .h(26)
                .items_center()
                .gap(12)
                .px(6)
                .children(|ui| {
                    ui.text(&title).text_sm().muted().w_fill().truncate();
                    ui.text(&host_where).text_sm().muted().truncate();
                });

            if role_can_run || is_admin {
                if role_can_run
                    && ui
                        .menu_item("新建会话")
                        .icon(I::Edit)
                        .shortcut(new_session_shortcut)
                        .disabled(!online || missing)
                        .clicked()
                {
                    chosen = Some(ProjectMenuAction::NewSession(id.into()));
                }
                if is_admin
                    && ui
                        .menu_item("新建定时任务…")
                        .icon(I::Clock)
                        .disabled(!online || missing)
                        .clicked()
                {
                    chosen = Some(ProjectMenuAction::NewRoutine(id.into()));
                }
                ui.menu_separator();
            }

            ui.submenu("置顶").icon(I::Pin).children(|ui| {
                if ui
                    .menu_item("全局置顶")
                    .icon(I::Pin)
                    .checked(favorite)
                    .keep_open(false)
                    .clicked()
                {
                    chosen = Some(ProjectMenuAction::Pin {
                        id: id.into(),
                        pinned: !favorite,
                    });
                }
                if favorite {
                    ui.menu_separator();
                    if ui.menu_item("取消置顶").icon(I::ArrowDown).clicked() {
                        chosen = Some(ProjectMenuAction::Pin {
                            id: id.into(),
                            pinned: false,
                        });
                    }
                }
            });
            ui.menu_separator();

            ui.submenu("打开方式").icon(I::ArrowUpRight).children(|ui| {
                if can_terminal && ui.menu_item("在终端中打开").icon(I::Terminal).clicked() {
                    chosen = Some(ProjectMenuAction::OpenTerminal(id.into()));
                }
                if revealable
                    && ui
                        .menu_item(format!("在{}中显示", file_manager_name()))
                        .icon(I::Folder)
                        .clicked()
                {
                    chosen = Some(ProjectMenuAction::ShowInFileManager(id.into()));
                }
                if ui
                    .menu_item("复制路径")
                    .icon(I::Copy)
                    .disabled(root.is_none())
                    .clicked()
                    && let Some(root) = &root
                {
                    chosen = Some(ProjectMenuAction::CopyPath(root.clone()));
                }
            });
            if role_can_run
                && ui
                    .menu_item("导入会话…")
                    .icon(I::DownloadLine)
                    .disabled(!online || missing)
                    .clicked()
            {
                chosen = Some(ProjectMenuAction::Import(id.into()));
            }
            ui.menu_separator();

            if role_can_run
                && !finished.is_empty()
                && ui
                    .menu_item(format!("归档已完成会话  {}", finished.len()))
                    .icon(I::Archive)
                    .disabled(!online)
                    .clicked()
            {
                chosen = Some(ProjectMenuAction::ArchiveFinished(finished.clone()));
            }
            if ui.menu_item("显示已归档").icon(I::Eye).clicked() {
                chosen = Some(ProjectMenuAction::ShowArchived(id.into()));
            }
            ui.menu_separator();

            if ui
                .menu_item("项目设置…")
                .icon(I::Settings)
                .disabled(!online)
                .clicked()
            {
                chosen = Some(ProjectMenuAction::Settings(id.into()));
            }
            if ui
                .menu_item("更换文件夹…")
                .icon(I::FolderOpen)
                .disabled(!can_edit)
                .clicked()
            {
                chosen = Some(ProjectMenuAction::ChangeFolder(id.into()));
            }
            if ui.menu_item("归档项目").icon(I::Archive).clicked() {
                chosen = Some(ProjectMenuAction::ArchiveProject(id.into()));
            }
            if ui
                .menu_item("移除项目…")
                .icon(I::Trash)
                .danger()
                .disabled(!can_edit)
                .clicked()
                && let Some(root) = &root
            {
                chosen = Some(ProjectMenuAction::RemoveProject {
                    id: id.into(),
                    root: root.clone(),
                });
            }
        });
        chosen
    }

    fn open_project_terminal(&mut self, id: &str) {
        let agent = self.project_terminal_agent(id);
        let target = Target::Project {
            project: Some(id.to_owned()),
            agent,
        };
        if self.browser.side {
            self.shelf.open_browser_tab = true;
        }
        self.shelf.launcher = false;
        self.browser.side = false;
        if !self.shelf.open_tabs.contains(&Tab::Terminal) {
            self.shelf.open_tabs.push(Tab::Terminal);
        }
        self.shelf.tab = None;
        self.panel.project_pinned = true;
        if let Some(action) = self.panel.activate_target(Tab::Terminal, target) {
            self.dispatch(action);
        }
    }

    fn open_project_routine(&mut self, ui: &mut Ui<'_>, id: &str) {
        let target = self
            .view
            .active
            .as_ref()
            .filter(|s| !s.archived && s.project.as_deref() == Some(id))
            .or_else(|| {
                self.view
                    .sessions
                    .iter()
                    .find(|s| !s.archived && s.project.as_deref() == Some(id))
            })
            .map(|s| s.id.clone());
        match target {
            None => {
                self.error = "该项目还没有未归档会话，请先在此项目新建会话。".into();
            }
            Some(session) => {
                let name = self
                    .view
                    .project(id)
                    .map(|project| project.title.trim())
                    .filter(|title| !title.is_empty())
                    .map(|title| format!("{title} 定时任务"))
                    .unwrap_or_else(|| "新定时任务".into());
                if self
                    .studio
                    .extensions
                    .prepare_schedule(name, session, String::new())
                {
                    self.open_studio(studio::Destination::Automations);
                } else {
                    self.error = "请先保存或取消当前未完成的定时任务编辑".into();
                }
            }
        }
        ui.close_dialog("nav");
    }

    pub(super) fn run_project_menu_action(&mut self, ui: &mut Ui<'_>, action: ProjectMenuAction) {
        match action {
            ProjectMenuAction::Pin { id, pinned } => {
                if pinned {
                    self.nav.layout.favorites.insert(id);
                } else {
                    self.nav.layout.favorites.remove(&id);
                }
            }
            ProjectMenuAction::NewSession(id) => {
                self.start_project_draft(ui, Some(&id), None);
                ui.close_dialog("nav");
            }
            ProjectMenuAction::NewRoutine(id) => self.open_project_routine(ui, &id),
            ProjectMenuAction::OpenTerminal(id) => {
                self.open_project_terminal(&id);
                ui.close_dialog("nav");
            }
            ProjectMenuAction::ShowInFileManager(root) => match reveal_in_file_manager(&root) {
                Ok(mut child) => {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                    self.notice = "已在文件管理器中显示项目文件夹".into();
                }
                Err(error) => self.error = format!("无法打开文件管理器：{error}"),
            },
            ProjectMenuAction::CopyPath(root) => {
                ui.copy_text(root);
                self.notice = "已复制路径".into();
            }
            ProjectMenuAction::Import(id) => {
                self.open_import_for_project(Some(id));
                ui.close_dialog("nav");
            }
            ProjectMenuAction::ArchiveFinished(sessions) => {
                self.dispatch(Action::ArchiveBatch(sessions));
            }
            ProjectMenuAction::ShowArchived(id) => {
                self.select_project(id);
                self.open(Page::Archive);
                ui.close_dialog("nav");
            }
            ProjectMenuAction::Settings(id) => {
                self.open_settings(ui, id, projects::SettingsTab::General);
                ui.close_dialog("nav");
            }
            ProjectMenuAction::ChangeFolder(id) => {
                if self.local_picker() {
                    self.nav.folder_change = Some(id);
                    ui.show_file_dialog(
                        ("project-change-folder", self.pane),
                        cpui::FileDialog::open_folder().title("更换项目文件夹"),
                    );
                } else {
                    self.open_settings(ui, id, projects::SettingsTab::General);
                    ui.close_dialog("nav");
                }
            }
            ProjectMenuAction::ArchiveProject(id) => {
                self.nav.layout.set_project_archived(&id, true);
                self.nav.layout.favorites.remove(&id);
                if self.project == id {
                    self.select_project(String::new());
                }
                let title = self
                    .view
                    .project(&id)
                    .map_or(id.as_str(), |project| project.title.as_str());
                self.notice =
                    format!("已归档项目「{title}」；仅在此设备侧栏隐藏，可在显示已归档中恢复。");
            }
            ProjectMenuAction::RemoveProject { id, root } => {
                self.nav.project_remove = Some(ProjectRemoveDraft {
                    id,
                    root,
                    removing: false,
                    error: String::new(),
                });
                ui.open_dialog("project-remove");
            }
        }
    }

    pub(super) fn project_menu_dialogs(&mut self, ui: &mut Ui<'_>) {
        if let Some(paths) = ui.file_dialog_result(("project-change-folder", self.pane))
            && let Some(project) = self.nav.folder_change.take()
        {
            let Some(path) = paths.first().and_then(|path| path.to_str()) else {
                self.error = "请选择名称为 UTF-8 的项目文件夹。".into();
                return;
            };
            if !self.can_edit_project(&project) {
                self.error = "当前项目登记已变化，无法更换文件夹。".into();
            } else if let (Some(title), Some(expected_root)) = (
                self.view.project(&project).map(|p| p.title.clone()),
                self.view
                    .project_locations
                    .get(&project)
                    .map(|location| location.root.clone()),
            ) {
                self.nav.folder_update = Some(project.clone());
                self.run(Call::UpdateProject {
                    project,
                    title,
                    root: path.to_owned(),
                    expected_root,
                });
            }
        }

        if self.nav.project_remove.is_some() && !ui.is_dialog_open("project-remove") {
            self.nav.project_remove = None;
            return;
        }
        let Some(draft) = self.nav.project_remove.as_ref() else {
            return;
        };
        let id = draft.id.clone();
        let removing = draft.removing;
        let error = draft.error.clone();
        let title = self
            .view
            .project(&id)
            .map_or(id.as_str(), |project| project.title.as_str())
            .to_owned();
        let session_count = self
            .view
            .sessions
            .iter()
            .filter(|session| session.project.as_deref() == Some(id.as_str()))
            .count();
        let running = self
            .view
            .cards
            .iter()
            .filter(|card| {
                !card.session.archived
                    && card.session.project.as_deref() == Some(id.as_str())
                    && matches!(card.state.as_str(), "running" | "cancelling" | "queued")
            })
            .count();

        let theme = ui.theme();
        let mut cancel = false;
        let mut confirm = false;
        ui.dialog("project-remove")
            .title(format!("移除「{title}」？"))
            .w(420)
            .children(|ui| {
                if session_count > 0 {
                    ui.text(format!(
                        "{session_count} 个会话及其记录（含已归档会话）会移入回收站。"
                    ))
                    .text_sm()
                    .w_fill();
                } else {
                    ui.text("它会从侧边栏移除；随时可以再打开。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                ui.text("文件夹、里面的文件和工作树都会留在磁盘上。")
                    .text_sm()
                    .muted()
                    .w_fill();
                if running > 0 {
                    ui.text(format!(
                        "当前有 {running} 个会话正在运行或排队，请先停止后再移除。"
                    ))
                    .text_sm()
                    .text_color(theme.warning)
                    .w_fill();
                } else {
                    ui.text("Server 会在移除前再次检查运行任务、终端和工作树。")
                        .text_sm()
                        .muted()
                        .w_fill();
                }
                if !error.is_empty() {
                    ui.text(&error).text_sm().text_color(theme.danger).w_fill();
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button("取消").ghost().disabled(removing).clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(if removing {
                            "正在移除…"
                        } else {
                            "移除"
                        })
                        .danger()
                        .disabled(removing || running > 0)
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if cancel {
            ui.close_dialog("project-remove");
            self.nav.project_remove = None;
        } else if confirm && let Some(draft) = self.nav.project_remove.as_ref() {
            let call = Call::RemoveProject {
                project: draft.id.clone(),
                expected_root: draft.root.clone(),
            };
            let sent = self.dispatch(Action::Run(call));
            if let Some(draft) = self.nav.project_remove.as_mut() {
                draft.removing = sent;
                draft.error = if sent {
                    String::new()
                } else {
                    "请求队列繁忙，项目尚未移除。".into()
                };
            }
        }
    }

    pub(crate) fn finish_project_menu_remove(&mut self, ui: &mut Ui<'_>, id: &str, removed: bool) {
        let Some(draft) = self.nav.project_remove.as_mut() else {
            return;
        };
        if draft.id != id {
            return;
        }
        if removed {
            ui.close_dialog("project-remove");
            self.nav.project_remove = None;
        } else {
            draft.removing = false;
            draft.error = "移除失败。请确认目录未变化，且项目没有运行任务或打开的终端。".into();
        }
    }

    pub(crate) fn finish_project_folder_update(&mut self, id: &str, updated: bool) {
        if self.nav.folder_update.as_deref() != Some(id) {
            return;
        }
        self.nav.folder_update = None;
        if updated {
            self.notice = "项目文件夹已更换。".into();
        } else {
            self.error =
                "更换项目文件夹失败。目录必须存在、不能与其他项目重复，且项目需满足可变更条件。"
                    .into();
        }
    }
}
