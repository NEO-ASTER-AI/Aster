//! Command palette entries, filtering, and keyboard selection.
use super::*;
use cpui::Key;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PaletteAction {
    NewSession,
    NewUnscoped,
    RegisterProject,
    OpenPage(Page),
    OpenStudio(studio::Destination),
    ToggleSidebar,
    ToggleTheme,
    Split,
    SelectSession(String),
    SelectHost(String),
    SelectMessage { session: String, task: String },
    SelectWorkflow(String),
    SelectArtifact { id: String, version: Option<u32> },
    SelectRoutine(String),
    SelectProject(String),
    OpenSetting(&'static str),
    SearchAll,
}

const SCOPE_ALL: usize = 0;
const SCOPE_SESSIONS: usize = 1;
const SCOPE_WORKFLOWS: usize = 2;
const SCOPE_ARTIFACTS: usize = 3;
const SCOPE_ROUTINES: usize = 4;
const SCOPE_PROJECTS: usize = 5;
const SCOPE_SETTINGS: usize = 6;

const SCOPES: &[(usize, &str)] = &[
    (SCOPE_ALL, "全部"),
    (SCOPE_SESSIONS, "会话"),
    (SCOPE_WORKFLOWS, "工作流"),
    (SCOPE_ARTIFACTS, "产物"),
    (SCOPE_ROUTINES, "定时任务"),
    (SCOPE_PROJECTS, "项目"),
    (SCOPE_SETTINGS, "设置"),
];

fn in_scope(selected: usize, domain: usize) -> bool {
    selected == SCOPE_ALL || selected == domain
}

#[derive(Clone)]
pub(super) struct PaletteEntry {
    pub group: &'static str,
    pub label: String,
    pub hint: String,
    pub detail: String,
    pub icon: I,
    pub action: PaletteAction,
}

struct ActionDef {
    label: &'static str,
    keywords: &'static str,
    shortcut: Option<pages::shortcuts::Action>,
    icon: I,
    action: PaletteAction,
}

const ACTION_DEFS: &[ActionDef] = &[
    ActionDef {
        label: "新建会话",
        keywords: "new session chat",
        shortcut: Some(pages::shortcuts::Action::NewSession),
        icon: I::Edit,
        action: PaletteAction::NewSession,
    },
    ActionDef {
        label: "新建无项目会话",
        keywords: "new unscoped session global",
        shortcut: Some(pages::shortcuts::Action::NewUnscopedSession),
        icon: I::PlusCircle,
        action: PaletteAction::NewUnscoped,
    },
    ActionDef {
        label: "打开项目目录",
        keywords: "open project directory folder register",
        shortcut: Some(pages::shortcuts::Action::OpenProject),
        icon: I::FolderPlus,
        action: PaletteAction::RegisterProject,
    },
    ActionDef {
        label: "打开总览",
        keywords: "overview dashboard home",
        shortcut: None,
        icon: I::Table,
        action: PaletteAction::OpenPage(Page::Overview),
    },
    ActionDef {
        label: "打开收件箱",
        keywords: "open inbox notifications 通知",
        shortcut: Some(pages::shortcuts::Action::OpenInbox),
        icon: I::Inbox,
        action: PaletteAction::OpenPage(Page::Inbox),
    },
    ActionDef {
        label: "打开用量",
        keywords: "usage tokens metrics",
        shortcut: None,
        icon: I::History,
        action: PaletteAction::OpenPage(Page::Usage),
    },
    ActionDef {
        label: "打开产物",
        keywords: "artifacts documents studio files",
        shortcut: None,
        icon: I::Files,
        action: PaletteAction::OpenStudio(studio::Destination::Documents),
    },
    ActionDef {
        label: "打开工作流",
        keywords: "workflows studio automation",
        shortcut: Some(pages::shortcuts::Action::OpenWorkflows),
        icon: I::Diagram,
        action: PaletteAction::OpenStudio(studio::Destination::Workflows),
    },
    ActionDef {
        label: "打开定时任务",
        keywords: "automations schedules routines",
        shortcut: None,
        icon: I::Clock,
        action: PaletteAction::OpenStudio(studio::Destination::Automations),
    },
    ActionDef {
        label: "打开机器人",
        keywords: "bots bot agents robot",
        shortcut: None,
        icon: I::Cpu,
        action: PaletteAction::OpenPage(Page::Bots),
    },
    ActionDef {
        label: "打开市场",
        keywords: "market extensions plugins skills mcp",
        shortcut: None,
        icon: I::ShoppingBag,
        action: PaletteAction::OpenStudio(studio::Destination::Extensions),
    },
    ActionDef {
        label: "打开 Harness",
        keywords: "harness agents cpu",
        shortcut: None,
        icon: I::Cpu,
        action: PaletteAction::OpenPage(Page::Agents),
    },
    ActionDef {
        label: "管理主机",
        keywords: "hosts servers connect",
        shortcut: None,
        icon: I::Server,
        action: PaletteAction::OpenPage(Page::Hosts),
    },
    ActionDef {
        label: "设备与授权",
        keywords: "devices auth pairing",
        shortcut: None,
        icon: I::Shield,
        action: PaletteAction::OpenPage(Page::Devices),
    },
    ActionDef {
        label: "远程桌面",
        keywords: "remote desktop",
        shortcut: None,
        icon: I::Monitor,
        action: PaletteAction::OpenPage(Page::Remote),
    },
    ActionDef {
        label: "偏好设置",
        keywords: "settings preferences",
        shortcut: Some(pages::shortcuts::Action::Settings),
        icon: I::Settings,
        action: PaletteAction::OpenPage(Page::Settings),
    },
    ActionDef {
        label: "切换侧栏",
        keywords: "sidebar toggle",
        shortcut: Some(pages::shortcuts::Action::ToggleSidebar),
        icon: I::Sidebar,
        action: PaletteAction::ToggleSidebar,
    },
    ActionDef {
        label: "切换深浅色",
        keywords: "theme dark light appearance",
        shortcut: None,
        icon: I::Contrast,
        action: PaletteAction::ToggleTheme,
    },
    ActionDef {
        label: "分屏",
        keywords: "split pane",
        shortcut: None,
        icon: I::SplitView,
        action: PaletteAction::Split,
    },
];

pub(super) fn matches_query(label: &str, keywords: &str, hint: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let searchable = format!("{label} {keywords} {hint}").to_lowercase();
    query
        .split_whitespace()
        .all(|word| searchable.contains(word))
}

pub(super) fn action_entries(
    query: &str,
    can_run: bool,
    can_register: bool,
    can_split: bool,
    shortcut_overrides: &std::collections::BTreeMap<String, String>,
) -> Vec<PaletteEntry> {
    ACTION_DEFS
        .iter()
        .filter(|def| match &def.action {
            PaletteAction::NewSession | PaletteAction::NewUnscoped => can_run,
            PaletteAction::OpenPage(Page::Bots) => can_run,
            PaletteAction::RegisterProject => can_register,
            PaletteAction::Split => can_split,
            _ => true,
        })
        .filter(|def| {
            let hint = def
                .shortcut
                .map(|action| pages::shortcuts::display(shortcut_overrides, action))
                .unwrap_or_default();
            matches_query(def.label, def.keywords, &hint, query)
        })
        .map(|def| PaletteEntry {
            group: "操作",
            label: def.label.into(),
            hint: def
                .shortcut
                .map(|action| pages::shortcuts::display(shortcut_overrides, action))
                .unwrap_or_default(),
            detail: String::new(),
            icon: def.icon,
            action: def.action.clone(),
        })
        .collect()
}

pub(super) fn turn_matches(task: &Task, query: &str) -> bool {
    text_matches(&format!("{}\n{}", task.prompt, task.output), query)
}

pub(super) fn text_matches(text: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    !query.is_empty()
        && query
            .split_whitespace()
            .all(|word| text.to_lowercase().contains(word))
}

pub(super) fn snippet(text: &str, query: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let lower = flat.to_lowercase();
    let query = query.split_whitespace().next().unwrap_or("").to_lowercase();
    let start_char = if query.is_empty() {
        0
    } else {
        lower
            .find(&query)
            .map_or(0, |byte| lower[..byte].chars().count())
    };
    let skip = start_char.saturating_sub(max_chars / 3);
    let mut out: String = flat.chars().skip(skip).take(max_chars).collect();
    if skip > 0 {
        out.insert(0, '…');
    }
    if flat.chars().count() > skip + max_chars {
        out.push('…');
    }
    out
}

pub(super) fn move_selection(current: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if down {
        (current + 1).min(len - 1)
    } else {
        current.min(len - 1).saturating_sub(1)
    }
}

pub(super) fn clamp_selection(current: usize, len: usize) -> usize {
    if len == 0 { 0 } else { current.min(len - 1) }
}

impl Desktop {
    fn palette_entries(&self, query_raw: &str, window_width: f32) -> Vec<PaletteEntry> {
        let query = query_raw.to_lowercase();
        let scope = self.command_scope;
        let can_split = !self.split_active && self.view.active.is_some() && window_width >= 1060.;
        let shortcut_overrides = self
            .changes
            .as_ref()
            .map(|saver| &saver.last.shortcut_overrides);
        let empty_overrides = std::collections::BTreeMap::new();
        let overrides = shortcut_overrides.unwrap_or(&empty_overrides);
        let mut entries = if scope == SCOPE_ALL {
            action_entries(
                &query,
                self.view.role.can_run(),
                self.can_register(),
                can_split,
                overrides,
            )
        } else {
            Vec::new()
        };
        if in_scope(scope, SCOPE_SESSIONS) {
            for session in self.view.sessions.iter().filter(|session| {
                (self.command_archived || !session.archived)
                    && (query.is_empty() || {
                        let project = session
                            .project
                            .as_deref()
                            .and_then(|id| self.view.project(id))
                            .map_or("", |project| project.title.as_str());
                        matches_query(&session.title, &session.agent, project, &query)
                    })
            }) {
                let project = session
                    .project
                    .as_deref()
                    .and_then(|id| self.view.project(id))
                    .map(|project| project.title.as_str())
                    .unwrap_or("Agent 默认目录");
                entries.push(PaletteEntry {
                    group: "会话",
                    label: session.title.clone(),
                    hint: String::new(),
                    detail: format!(
                        "{project} · {}{}",
                        session.agent,
                        if session.archived {
                            " · 已归档"
                        } else {
                            ""
                        }
                    ),
                    icon: I::MessageSquare,
                    action: PaletteAction::SelectSession(session.id.clone()),
                });
            }
        }
        if in_scope(scope, SCOPE_WORKFLOWS) {
            for workflow in self.studio.workflows().iter().filter(|workflow| {
                let nodes = workflow
                    .nodes
                    .iter()
                    .map(|node| format!("{:?}", node.step))
                    .collect::<Vec<_>>()
                    .join(" ");
                matches_query(
                    &workflow.name,
                    &format!("{} {nodes}", workflow.id),
                    "",
                    &query,
                )
            }) {
                entries.push(PaletteEntry {
                    group: "工作流",
                    label: workflow.name.clone(),
                    hint: String::new(),
                    detail: format!(
                        "修订 {} · {} 个节点",
                        workflow.revision,
                        workflow.nodes.len()
                    ),
                    icon: I::Diagram,
                    action: PaletteAction::SelectWorkflow(workflow.id.clone()),
                });
            }
        }
        if in_scope(scope, SCOPE_ARTIFACTS) {
            for artifact in self.studio.artifacts().iter().filter(|artifact| {
                let session = self
                    .view
                    .sessions
                    .iter()
                    .find(|session| session.id == artifact.session)
                    .map_or("", |session| session.title.as_str());
                matches_query(
                    &artifact.title,
                    &format!(
                        "{} {} {}",
                        artifact.id,
                        artifact.session,
                        artifact.format.extension()
                    ),
                    session,
                    &query,
                )
            }) {
                let session = self
                    .view
                    .sessions
                    .iter()
                    .find(|session| session.id == artifact.session)
                    .map_or(artifact.session.as_str(), |session| session.title.as_str());
                entries.push(PaletteEntry {
                    group: "产物",
                    label: artifact.title.clone(),
                    hint: String::new(),
                    detail: format!(
                        "{session} · {} · v{}",
                        artifact.format.extension(),
                        artifact.version
                    ),
                    icon: I::FileText,
                    action: PaletteAction::SelectArtifact {
                        id: artifact.id.clone(),
                        version: Some(artifact.version),
                    },
                });
            }
        }
        if in_scope(scope, SCOPE_ROUTINES) {
            for routine in self.studio.routines().iter().filter(|routine| {
                let session = self
                    .view
                    .sessions
                    .iter()
                    .find(|session| session.id == routine.session)
                    .map_or("", |session| session.title.as_str());
                matches_query(
                    &routine.name,
                    &format!("{} {}", routine.id, routine.prompt),
                    session,
                    &query,
                )
            }) {
                let session = self
                    .view
                    .sessions
                    .iter()
                    .find(|session| session.id == routine.session)
                    .map_or(routine.session.as_str(), |session| session.title.as_str());
                let period = if routine.seconds == 0 {
                    "手动".to_owned()
                } else {
                    format!("每 {} 秒", routine.seconds)
                };
                entries.push(PaletteEntry {
                    group: "定时任务",
                    label: routine.name.clone(),
                    hint: String::new(),
                    detail: format!(
                        "{session} · {period} · {}",
                        if routine.enabled {
                            "已启用"
                        } else {
                            "已停用"
                        }
                    ),
                    icon: I::Clock,
                    action: PaletteAction::SelectRoutine(routine.id.clone()),
                });
            }
        }
        if in_scope(scope, SCOPE_PROJECTS) {
            for project in self.view.projects.iter().filter(|project| {
                matches_query(
                    &project.title,
                    &format!("{} {}", project.id, project.agents.join(" ")),
                    "",
                    &query,
                )
            }) {
                entries.push(PaletteEntry {
                    group: "项目",
                    label: project.title.clone(),
                    hint: String::new(),
                    detail: format!("{} 个 Agent", project.agents.len()),
                    icon: I::Folder,
                    action: PaletteAction::SelectProject(project.id.clone()),
                });
            }
        }
        if in_scope(scope, SCOPE_SETTINGS) {
            for setting in pages::settings_ui::SEARCH_ENTRIES.iter().filter(|setting| {
                matches_query(
                    setting.name,
                    &format!(
                        "{} {}",
                        setting.keywords,
                        pages::settings_ui::tab_label(setting.tab)
                    ),
                    setting.detail,
                    &query,
                )
            }) {
                entries.push(PaletteEntry {
                    group: "设置",
                    label: setting.name.into(),
                    hint: String::new(),
                    detail: format!(
                        "{} · {}",
                        pages::settings_ui::tab_label(setting.tab),
                        setting.detail
                    ),
                    icon: I::Settings,
                    action: PaletteAction::OpenSetting(setting.tab),
                });
            }
            for action in pages::shortcuts::Action::all() {
                let hint = pages::shortcuts::display(overrides, action);
                if matches_query(
                    action.label(),
                    action.keywords(),
                    &format!("{} {hint}", action.description()),
                    &query,
                ) {
                    entries.push(PaletteEntry {
                        group: "设置",
                        label: action.label().into(),
                        hint,
                        detail: action.description().into(),
                        icon: I::Keyboard,
                        action: PaletteAction::OpenSetting("shortcuts"),
                    });
                }
            }
        }
        if scope == SCOPE_ALL {
            for server in self
                .account
                .saved
                .iter()
                .filter(|server| {
                    server.address != self.address
                        && matches_query(server.label(), &server.address, "", &query)
                })
                .take(4)
            {
                entries.push(PaletteEntry {
                    group: "主机",
                    label: server.label().to_owned(),
                    hint: String::new(),
                    detail: server.address.clone(),
                    icon: I::Server,
                    action: PaletteAction::SelectHost(server.address.clone()),
                });
            }
            if !query.is_empty() {
                let active = self.view.active.as_ref();
                let session_title = active.map_or("当前会话", |session| session.title.as_str());
                let session_id = active.map(|session| session.id.clone()).unwrap_or_default();
                for task in self
                    .view
                    .history
                    .iter()
                    .filter(|task| turn_matches(task, &query))
                    .take(5)
                {
                    let (source, text) = if text_matches(&task.prompt, &query) {
                        ("提问", task.prompt.as_str())
                    } else if text_matches(&task.output, &query) {
                        ("回复", task.output.as_str())
                    } else {
                        ("消息", task.output.as_str())
                    };
                    entries.push(PaletteEntry {
                        group: "消息",
                        label: snippet(text, &query, 64),
                        hint: String::new(),
                        detail: format!("{session_title} · {source}"),
                        icon: I::Search,
                        action: PaletteAction::SelectMessage {
                            session: session_id.clone(),
                            task: task.id.clone(),
                        },
                    });
                }
                entries.push(PaletteEntry {
                    group: "消息",
                    label: format!("搜索全部消息「{query_raw}」"),
                    hint: String::new(),
                    detail: "全局搜索所有会话".into(),
                    icon: I::Search,
                    action: PaletteAction::SearchAll,
                });
            }
        }
        entries
    }

    fn run_palette_action(&mut self, ui: &mut Ui<'_>, action: PaletteAction) {
        match action {
            PaletteAction::NewSession => self.open_new_session_entry(ui),
            PaletteAction::NewUnscoped => self.open_unscoped_new_session(ui),
            PaletteAction::RegisterProject => self.open_registration(ui),
            PaletteAction::OpenPage(Page::Agents) => {
                self.open_fleet_view(crate::agents::FleetView::Harness)
            }
            PaletteAction::OpenPage(page) => self.open(page),
            PaletteAction::OpenStudio(destination) => self.open_studio(destination),
            PaletteAction::ToggleSidebar => self.collapsed = !self.collapsed,
            PaletteAction::ToggleTheme => self.toggle_theme(ui),
            PaletteAction::Split => self.add_pane(None),
            PaletteAction::SelectSession(id) => self.select(id),
            PaletteAction::SelectHost(address) => self.choose_server(address),
            PaletteAction::SelectWorkflow(id) => {
                if self.studio.reveal_workflow(&id) {
                    self.open_studio(studio::Destination::Workflows);
                }
            }
            PaletteAction::SelectArtifact { id, version } => {
                let call = self.studio.revision(&id, version);
                self.navigate_studio(call);
            }
            PaletteAction::SelectRoutine(id) => {
                if self.studio.reveal_routine(&id) {
                    self.open_studio(studio::Destination::Automations);
                }
            }
            PaletteAction::SelectProject(id) => {
                self.select_project(id);
                self.open(Page::Overview);
            }
            PaletteAction::OpenSetting(tab) => {
                self.settings_tab = tab.into();
                self.settings_query.clear();
                self.shortcut_recording = None;
                self.shortcut_feedback.clear();
                self.open(Page::Settings);
            }
            PaletteAction::SelectMessage { session, task } => {
                self.select(session.clone());
                self.reveal_turn = Some((session, task));
            }
            PaletteAction::SearchAll => {
                let query = self.command.trim().to_owned();
                self.query = query;
                self.hits = None;
                self.open(Page::Search);
                self.search_messages();
            }
        }
    }

    pub(super) fn command_palette(&mut self, ui: &mut Ui<'_>) {
        let key = ("commands", self.pane);
        if !ui.is_dialog_open(key) {
            self.command_index = 0;
            self.command_scope = SCOPE_ALL;
            self.command_archived = false;
            self.command_refreshed = false;
            return;
        }
        if !self.command_refreshed {
            self.run(Call::Workflow {
                action: aster_protocol::FlowAction::List,
            });
            self.run(Call::Artifact {
                action: aster_protocol::ArtifactAction::List { session: None },
            });
            self.run(Call::Extension {
                action: aster_protocol::ExtensionAction::Routines,
            });
            self.command_refreshed = true;
        }
        let down = ui.take_key(Key::Down);
        let up = ui.take_key(Key::Up);
        let mut chosen: Option<PaletteAction> = None;
        ui.dialog(key).title("命令面板").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let response = ui
                .text_input(&mut self.command)
                .icon(I::Search)
                .autofocus()
                .placeholder("搜索当前主机，或输入命令…")
                .w_fill()
                .response();
            let submitted = response.submitted();
            let enter = submitted || ui.take_key(Key::Enter);
            if response.changed() {
                self.command_index = 0;
            }
            let mut scope = self.command_scope;
            let mut archive_changed = false;
            ui.flow().w_fill().gap(4).items_center().children(|ui| {
                for &(value, label) in SCOPES {
                    let button = ui.button(label).small();
                    if if scope == value {
                        button.primary()
                    } else {
                        button.outline()
                    }
                    .clicked()
                    {
                        scope = value;
                    }
                }
                let mut archived = self.command_archived;
                if ui.checkbox(&mut archived, "包含已归档").changed() {
                    self.command_archived = archived;
                    self.command_index = 0;
                    archive_changed = true;
                }
            });
            let scope_changed = scope != self.command_scope;
            if scope_changed {
                self.command_scope = scope;
                self.command_index = 0;
            }
            if archive_changed || scope_changed {
                ui.focus(&response);
            }
            let query_raw = self.command.trim().to_owned();
            let entries = self.palette_entries(&query_raw, ui.window_size().0);
            self.command_index = clamp_selection(self.command_index, entries.len());
            if !entries.is_empty() {
                if up {
                    self.command_index = move_selection(self.command_index, entries.len(), false);
                }
                if down {
                    self.command_index = move_selection(self.command_index, entries.len(), true);
                }
            }
            let t = ui.theme();
            let dark = t.is_dark();
            if entries.is_empty() {
                ui.text("没有匹配结果").muted().text_sm();
                ui.text("请尝试其他关键词、搜索范围或归档开关。")
                    .muted()
                    .text_size(11.);
            } else {
                let mut clicked: Option<usize> = None;
                let mut last_group = "";
                ui.scroll().max_h(360.).w_fill().gap(2.).children(|ui| {
                    for (index, entry) in entries.iter().enumerate() {
                        if entry.group != last_group {
                            last_group = entry.group;
                            ui.column().w_fill().px(10.).pt(6.).pb(2.).children(|ui| {
                                ui.text(entry.group).text_size(11.).font_semibold().muted();
                            });
                        }
                        let selected = index == self.command_index;
                        let (_, row) = ui.key(("palette", index), |ui| {
                            ui.column()
                                .w_fill()
                                .rounded(8.)
                                .px(10.)
                                .py(6.)
                                .gap(1.)
                                .when(selected, |row| row.bg(design::active_bg(dark)))
                                .hover(|style| style.bg(design::hover_bg(dark)))
                                .children_with_response(|ui| {
                                    ui.row().w_fill().items_center().gap(8.).children(|ui| {
                                        ui.icon(entry.icon).size(15.).text_color(if selected {
                                            t.accent
                                        } else {
                                            t.muted_foreground
                                        });
                                        ui.column().w_fill().gap(1.).children(|ui| {
                                            ui.text(&entry.label).w_fill().truncate();
                                            if !entry.detail.is_empty() {
                                                ui.text(&entry.detail)
                                                    .text_size(11.)
                                                    .muted()
                                                    .truncate();
                                            }
                                        });
                                        if !entry.hint.is_empty() {
                                            ui.text(&entry.hint).text_size(11.).muted();
                                        }
                                    });
                                })
                        });
                        if selected {
                            ui.scroll_into_view(&row);
                        }
                        if row.clicked() {
                            clicked = Some(index);
                        }
                    }
                });
                if let Some(index) = clicked {
                    chosen = Some(entries[index].action.clone());
                } else if enter && let Some(entry) = entries.get(self.command_index) {
                    chosen = Some(entry.action.clone());
                }
            }
            ui.text("↑↓ 选择 · Enter 打开 · 领域结果仅来自当前主机")
                .text_size(11.)
                .muted();
        });
        if let Some(action) = chosen {
            self.run_palette_action(ui, action);
            ui.close_dialog(key);
            self.command.clear();
            self.command_index = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Shortcut;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn task(id: &str, prompt: &str, output: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "session": "s1",
            "prompt": prompt,
            "output": output,
            "state": "completed"
        }))
        .unwrap()
    }

    fn palette_app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, receiver) = mpsc::channel(12);
        app.actions = sender;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        let session = Session {
            id: "s1".into(),
            title: "Alpha".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.active = Some(session.clone());
        app.view.sessions = vec![session];
        (app, receiver)
    }

    fn search_app() -> (Desktop, mpsc::Receiver<Action>) {
        let (mut app, receiver) = palette_app();
        app.view.sessions.push(Session {
            id: "archived".into(),
            title: "Legacy archive".into(),
            agent: "cli".into(),
            archived: true,
            project: Some("lab".into()),
            worktree: None,
        });
        app.view.projects = vec![Project {
            id: "lab".into(),
            title: "Lab Project".into(),
            agents: vec!["cli".into()],
        }];
        app.studio.receive(studio::Message::prepare(
            Call::Workflow {
                action: aster_protocol::FlowAction::List,
            },
            Reply::Workflows(vec![
                aster_protocol::Workflow {
                    id: "wf-1".into(),
                    name: "Release flow".into(),
                    revision: 3,
                    nodes: vec![],
                },
                aster_protocol::Workflow {
                    id: "wf-2".into(),
                    name: "Release followup".into(),
                    revision: 1,
                    nodes: vec![],
                },
            ]),
        ));
        app.studio.receive(studio::Message::prepare(
            Call::Artifact {
                action: aster_protocol::ArtifactAction::List { session: None },
            },
            Reply::Artifacts(vec![aster_protocol::Artifact {
                id: "artifact-1".into(),
                session: "s1".into(),
                title: "Quarterly report".into(),
                format: aster_protocol::Format::Markdown,
                version: 7,
                size: 128,
                created: 1,
            }]),
        ));
        app.studio.receive(studio::Message::prepare(
            Call::Extension {
                action: aster_protocol::ExtensionAction::Routines,
            },
            Reply::Routines(vec![aster_protocol::Routine {
                id: "routine-1".into(),
                name: "Nightly sweep".into(),
                session: "s1".into(),
                prompt: "Check the release".into(),
                seconds: 86_400,
                enabled: true,
                next: None,
                last_task: None,
                last_state: None,
                webhook: false,
            }]),
        ));
        (app, receiver)
    }

    fn expect_palette_refresh(actions: &mut mpsc::Receiver<Action>) {
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workflow {
                action: aster_protocol::FlowAction::List
            }))
        ));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Artifact {
                action: aster_protocol::ArtifactAction::List { session: None }
            }))
        ));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: aster_protocol::ExtensionAction::Routines
            }))
        ));
    }

    #[test]
    fn action_filter_handles_chinese_and_english_aliases() {
        let shortcuts = std::collections::BTreeMap::new();
        let labels = |query: &str| -> Vec<String> {
            action_entries(query, true, true, true, &shortcuts)
                .into_iter()
                .map(|entry| entry.label)
                .collect()
        };
        assert!(labels("new").iter().any(|label| label == "新建会话"));
        assert!(labels("new").iter().any(|label| label == "新建无项目会话"));
        assert!(labels("新建").iter().any(|label| label == "新建会话"));
        assert_eq!(labels("settings"), vec!["偏好设置"]);
        assert_eq!(labels("usage"), vec!["打开用量"]);
        assert_eq!(labels("theme"), vec!["切换深浅色"]);
        assert_eq!(labels("dark"), vec!["切换深浅色"]);
        assert_eq!(labels("工作流"), vec!["打开工作流"]);
        assert_eq!(labels("open inbox"), vec!["打开收件箱"]);
        assert_eq!(labels("机器人"), vec!["打开机器人"]);
        assert!(
            !action_entries("", true, false, false, &shortcuts)
                .iter()
                .any(|entry| entry.label == "打开项目目录" || entry.label == "分屏")
        );
        assert!(
            !action_entries("", false, true, true, &shortcuts)
                .iter()
                .any(|entry| entry.label == "打开机器人")
        );
    }

    #[test]
    fn action_hints_follow_custom_shortcut_bindings() {
        let custom = Shortcut::new('i').alt();
        let overrides = std::collections::BTreeMap::from([(
            pages::shortcuts::Action::OpenInbox.key().to_owned(),
            pages::shortcuts::encode(custom).unwrap(),
        )]);
        let inbox = action_entries("收件箱", true, true, true, &overrides)
            .into_iter()
            .find(|entry| entry.label == "打开收件箱")
            .unwrap();
        assert_eq!(
            inbox.hint,
            pages::shortcuts::display(&overrides, pages::shortcuts::Action::OpenInbox)
        );
        assert!(inbox.hint.contains('I'));
    }

    #[test]
    fn multi_word_search_requires_every_term_but_allows_any_field() {
        assert!(matches_query(
            "打开收件箱",
            "open inbox notifications 通知",
            "",
            "通知 open"
        ));
        assert!(!matches_query(
            "打开收件箱",
            "open inbox notifications 通知",
            "",
            "通知 project"
        ));
        let task = task("1", "alpha request", "beta response");
        assert!(turn_matches(&task, "response alpha"));
        assert!(!turn_matches(&task, "response missing"));
    }

    #[test]
    fn selection_moves_across_group_boundary() {
        let entries = [
            PaletteEntry {
                group: "操作",
                label: "打开总览".into(),
                hint: String::new(),
                detail: String::new(),
                icon: I::Table,
                action: PaletteAction::OpenPage(Page::Overview),
            },
            PaletteEntry {
                group: "会话",
                label: "Alpha".into(),
                hint: String::new(),
                detail: "cli".into(),
                icon: I::MessageSquare,
                action: PaletteAction::SelectSession("s1".into()),
            },
        ];
        assert_eq!(move_selection(0, entries.len(), true), 1);
        assert_eq!(move_selection(1, entries.len(), false), 0);
        assert_eq!(move_selection(1, entries.len(), true), 1);
        assert_eq!(clamp_selection(9, entries.len()), 1);
        assert_eq!(clamp_selection(9, 0), 0);
    }

    #[test]
    fn palette_keyboard_moves_and_executes_highlighted_entry() {
        let (app, mut actions) = palette_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("打开");
        window.frame();
        window.key(cpui::Key::Down);
        window.key(cpui::Key::Enter);
        assert!(window.app.page == Page::Inbox);
        assert!(matches!(actions.try_recv(), Ok(Action::Refresh)));
        assert!(window.app.command.is_empty());
    }

    #[test]
    fn palette_enter_selects_matching_session() {
        let (app, mut actions) = palette_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("Alpha");
        window.frame();
        window.key(cpui::Key::Enter);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == "s1"
        ));
        assert!(window.find(TestRole::Label, "命令面板").is_none());
    }

    #[test]
    fn every_search_domain_uses_rpc_backed_items_and_scope_filters() {
        let (mut app, _) = search_app();
        app.command_archived = true;
        let entries = app.palette_entries("", 1240.);
        for (label, expected) in [
            ("Alpha", PaletteAction::SelectSession("s1".into())),
            ("Release flow", PaletteAction::SelectWorkflow("wf-1".into())),
            (
                "Quarterly report",
                PaletteAction::SelectArtifact {
                    id: "artifact-1".into(),
                    version: Some(7),
                },
            ),
            (
                "Nightly sweep",
                PaletteAction::SelectRoutine("routine-1".into()),
            ),
            ("Lab Project", PaletteAction::SelectProject("lab".into())),
            ("界面缩放", PaletteAction::OpenSetting("appearance")),
        ] {
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.label == label && entry.action == expected),
                "missing real {label} result"
            );
        }

        for (scope, group) in [
            (SCOPE_SESSIONS, "会话"),
            (SCOPE_WORKFLOWS, "工作流"),
            (SCOPE_ARTIFACTS, "产物"),
            (SCOPE_ROUTINES, "定时任务"),
            (SCOPE_PROJECTS, "项目"),
            (SCOPE_SETTINGS, "设置"),
        ] {
            app.command_scope = scope;
            let scoped = app.palette_entries("", 1240.);
            assert!(!scoped.is_empty(), "empty scope {group}");
            assert!(scoped.iter().all(|entry| entry.group == group));
        }
    }

    #[test]
    fn archived_sessions_require_the_explicit_toggle() {
        let (mut app, mut actions) = search_app();
        assert!(
            !app.palette_entries("Legacy", 1240.)
                .iter()
                .any(|entry| entry.action == PaletteAction::SelectSession("archived".into()))
        );
        app.command_archived = true;
        assert!(
            app.palette_entries("Legacy", 1240.)
                .iter()
                .any(|entry| entry.action == PaletteAction::SelectSession("archived".into()))
        );
        app.command_archived = false;

        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.click(TestRole::Button, "会话");
        window.type_text("Legacy");
        assert!(window.find(TestRole::Label, "没有匹配结果").is_some());
        window.click(TestRole::CheckBox, "包含已归档");
        window.frame();
        window.key(Key::Enter);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == "archived"
        ));
    }

    #[test]
    fn keyboard_opens_the_highlighted_workflow() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.click(TestRole::Button, "工作流");
        window.type_text("Release");
        window.key(Key::Down);
        window.key(Key::Up);
        window.key(Key::Enter);
        assert_eq!(window.app.page, Page::Studio);
        assert!(window.app.studio.is_active(studio::Destination::Workflows));
        assert_eq!(window.app.studio.selected_workflow(), "wf-1");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workflow {
                action: aster_protocol::FlowAction::List
            }))
        ));
    }

    #[test]
    fn enter_reads_the_selected_artifact_version() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("Quarterly report");
        window.key(Key::Enter);
        assert_eq!(window.app.page, Page::Studio);
        assert!(window.app.studio.is_active(studio::Destination::Documents));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Artifact {
                action: aster_protocol::ArtifactAction::Read { id, version }
            })) if id == "artifact-1" && version == Some(7)
        ));
    }

    #[test]
    fn enter_reveals_the_selected_routine() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("Nightly sweep");
        window.key(Key::Enter);
        window.frame();
        assert_eq!(window.app.page, Page::Studio);
        assert!(
            window
                .app
                .studio
                .is_active(studio::Destination::Automations)
        );
        assert!(window.find(TestRole::Label, "Nightly sweep").is_some());
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: aster_protocol::ExtensionAction::Routines
            }))
        ));
    }

    #[test]
    fn enter_selects_the_project_and_opens_its_overview() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("Lab Project");
        window.key(Key::Enter);
        assert_eq!(window.app.page, Page::Overview);
        assert_eq!(window.app.project, "lab");
        assert!(actions.try_recv().is_err());
    }

    #[test]
    fn enter_opens_the_real_settings_tab() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("界面缩放");
        window.key(Key::Enter);
        window.frame();
        assert!(window.app.settings_open);
        assert_eq!(window.app.settings_tab, "appearance");
        assert!(window.app.settings_query.is_empty());
        assert!(window.find(TestRole::Dialog, "设置").is_some());
    }

    #[test]
    fn scoped_empty_state_swallows_arrow_and_enter_keys() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.click(TestRole::Button, "产物");
        window.type_text("definitely missing");
        assert!(window.find(TestRole::Label, "没有匹配结果").is_some());
        window.key(Key::Down);
        window.key(Key::Up);
        window.key(Key::Enter);
        assert!(actions.try_recv().is_err());
        assert!(window.find(TestRole::Dialog, "命令面板").is_some());
        assert_eq!(window.app.command_index, 0);
    }
}
