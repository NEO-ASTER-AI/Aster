//! Command palette entries, filtering, and keyboard selection.
use super::*;
use cpui::Key;
mod conversations;
pub(crate) use conversations::{Marker, Request};

#[derive(Default)]
pub(crate) struct State {
    refreshed: bool,
    cross_host: bool,
    round: Option<conversations::Round>,
    selected: Option<(String, PaletteAction)>,
    refocus: bool,
    counts_for_query: String,
    scope_counts: std::collections::BTreeMap<usize, usize>,
    pub(crate) message_count: Option<(i64, bool)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Running,
    Waiting,
    Failed,
}

impl Filter {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "is:running" => Some(Self::Running),
            "is:waiting" => Some(Self::Waiting),
            "is:failed" => Some(Self::Failed),
            _ => None,
        }
    }

    fn present(query: &str) -> bool {
        query
            .split_whitespace()
            .any(|word| Self::parse(&word.to_ascii_lowercase()).is_some())
    }

    fn accepts(self, state: &str, pending: bool) -> bool {
        match self {
            Self::Running => {
                !pending && matches!(state, "running" | "ready" | "queued" | "cancelling")
            }
            Self::Waiting => pending || matches!(state, "approval" | "question"),
            Self::Failed => state == "failed",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PaletteAction {
    NewSession,
    NewUnscoped,
    RegisterProject,
    CloneGithub,
    OpenPage(Page),
    OpenFleet(crate::agents::FleetView),
    OpenStudio(studio::Destination),
    ToggleSidebar,
    ToggleTheme,
    Split,
    SelectSession(String),
    SelectHost(String),
    SelectMessage {
        host: Option<String>,
        session: String,
        task: Option<String>,
        reply: bool,
    },
    SelectBot(String),
    SelectRun(String),
    SelectWorkflow(String),
    SelectArtifact {
        id: String,
        version: Option<u32>,
    },
    SelectRoutine(String),
    SelectProject(String),
    OpenSetting(&'static str),
    ShowScope(usize),
    OpenImportHistory,
    OpenServerBots,
    OpenRequestsPanel,
}

const SCOPE_ALL: usize = 0;
const SCOPE_SESSIONS: usize = 1;
const SCOPE_WORKFLOWS: usize = 2;
const SCOPE_ARTIFACTS: usize = 3;
const SCOPE_ROUTINES: usize = 4;
const SCOPE_PROJECTS: usize = 5;
const SCOPE_SETTINGS: usize = 6;
const SCOPE_BOTS: usize = 7;
const SCOPE_RUNS: usize = 8;
const SCOPE_MESSAGES: usize = 9;

const SCOPES: &[(usize, &str)] = &[
    (SCOPE_ALL, "全部"),
    (SCOPE_SESSIONS, "会话"),
    (SCOPE_BOTS, "机器人"),
    (SCOPE_RUNS, "运行任务"),
    (SCOPE_MESSAGES, "消息"),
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
        label: "从 GitHub 拉取项目",
        keywords: "github clone repository pull 拉取 仓库",
        shortcut: None,
        icon: I::GitBranch,
        action: PaletteAction::CloneGithub,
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
        action: PaletteAction::OpenPage(Page::Market),
    },
    ActionDef {
        label: "打开 Harness",
        keywords: "harness agents cpu",
        shortcut: None,
        icon: I::Cpu,
        action: PaletteAction::OpenFleet(crate::agents::FleetView::Harness),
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
    ActionDef {
        label: "打开需求工作台",
        keywords: "feature 需求 features workbench 需求工作台 openfeatureworkbench",
        shortcut: None,
        icon: I::Layers,
        action: PaletteAction::OpenPage(Page::Features),
    },
    ActionDef {
        label: "打开扩展管理",
        keywords: "studio extensions 扩展管理 高级管理 openextensions",
        shortcut: None,
        icon: I::Settings,
        action: PaletteAction::OpenStudio(studio::Destination::Extensions),
    },
    ActionDef {
        label: "导入 CLI 历史会话",
        keywords: "import 导入 cli 历史会话 import opencliimport",
        shortcut: None,
        icon: I::Folder,
        action: PaletteAction::OpenImportHistory,
    },
    ActionDef {
        label: "打开 Bot 工作台",
        keywords: "bot_workbench server_bot 工作台后台",
        shortcut: None,
        icon: I::Cpu,
        action: PaletteAction::OpenServerBots,
    },
    ActionDef {
        label: "打开请求审计",
        keywords: "requests 请求 llm 审计 api audit openrequestaudit",
        shortcut: None,
        icon: I::Layers,
        action: PaletteAction::OpenRequestsPanel,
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
            PaletteAction::RegisterProject | PaletteAction::CloneGithub => can_register,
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
    let text = text.to_lowercase();
    !query.is_empty() && query.split_whitespace().all(|word| text.contains(word))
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

fn state_name(state: &str) -> &str {
    match state {
        "ready" | "idle" => "就绪",
        "running" => "执行中",
        "queued" => "排队中",
        "question" => "等待回答",
        "approval" => "待审批",
        "failed" => "失败",
        "completed" => "已完成",
        "cancelled" => "已取消",
        "cancelling" => "停止中",
        "interrupted" => "已中断",
        _ => state,
    }
}

fn relevance(entry: &PaletteEntry, query: &str) -> u8 {
    let label = entry.label.to_lowercase();
    let query = if entry.group == "机器人" {
        query.trim_start_matches('@')
    } else {
        query
    };
    if label == query {
        0
    } else if label.starts_with(query) {
        1
    } else if query.split_whitespace().all(|word| label.contains(word)) {
        2
    } else {
        3
    }
}

/// Keep related results together. An exact match takes its entire group to the
/// front. Stable ordering within a tier preserves the host's recency ordering.
fn ranked(
    mut entries: Vec<PaletteEntry>,
    query: &str,
    scope: usize,
    cap_groups: bool,
) -> Vec<PaletteEntry> {
    if query.is_empty() && scope != SCOPE_ALL {
        return entries;
    }
    let mut groups = Vec::new();
    for items in entries.chunk_by_mut(|a, b| a.group == b.group) {
        let rank = if query.is_empty() {
            match items[0].group {
                "会话" => 0,
                "操作" => 1,
                _ => 2,
            }
        } else {
            items.sort_by_cached_key(|item| relevance(item, query));
            relevance(&items[0], query)
        };
        groups.push((rank, items));
    }
    groups.sort_by_key(|(rank, _)| *rank);
    let mut visible = Vec::new();
    for (_, items) in groups {
        let group = items[0].group;
        let domain = SCOPES.iter().find(|(_, label)| *label == group);
        let limit = if !cap_groups {
            usize::MAX
        } else if query.is_empty() {
            6
        } else {
            4
        };
        if scope == SCOPE_ALL
            && items.len() > limit
            && let Some(&(target, _)) = domain
        {
            visible.extend_from_slice(&items[..limit]);
            visible.push(PaletteEntry {
                group,
                label: format!("查看全部{}条{group}", items.len()),
                hint: String::new(),
                detail: String::new(),
                icon: I::ChevronRight,
                action: PaletteAction::ShowScope(target),
            });
        } else {
            visible.extend_from_slice(items);
        }
    }
    visible
}

fn cycle_scope(scope: usize, previous: bool) -> usize {
    let index = SCOPES
        .iter()
        .position(|(value, _)| *value == scope)
        .unwrap_or(0);
    let delta = if previous { SCOPES.len() - 1 } else { 1 };
    SCOPES[(index + delta) % SCOPES.len()].0
}

impl Desktop {
    fn palette_entries(&self, query_raw: &str, window_width: f32) -> Vec<PaletteEntry> {
        self.palette_entries_mode(query_raw, window_width, true)
    }

    fn palette_entries_mode(
        &self,
        query_raw: &str,
        window_width: f32,
        cap_groups: bool,
    ) -> Vec<PaletteEntry> {
        let query = query_raw.to_lowercase();
        let scope = self.command_scope;
        let mut filters = Vec::new();
        let query = if matches!(scope, SCOPE_ALL | SCOPE_SESSIONS | SCOPE_RUNS)
            && Filter::present(&query)
        {
            query
                .split_whitespace()
                .filter(|token| {
                    if let Some(filter) = Filter::parse(token) {
                        filters.push(filter);
                        false
                    } else {
                        true
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            query
        };
        let can_split = !self.split_active && self.view.active.is_some() && window_width >= 1060.;
        let shortcut_overrides = self
            .changes
            .as_ref()
            .map(|saver| &saver.last.shortcut_overrides);
        let empty_overrides = std::collections::BTreeMap::new();
        let overrides = shortcut_overrides.unwrap_or(&empty_overrides);
        let mut entries = if scope == SCOPE_ALL && filters.is_empty() {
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
        let sessions: BTreeMap<_, _> = self
            .view
            .sessions
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();
        if in_scope(scope, SCOPE_SESSIONS) {
            let cards: BTreeMap<_, _> = self
                .view
                .cards
                .iter()
                .map(|card| (card.session.id.as_str(), card))
                .collect();
            for session in &self.view.sessions {
                if session.archived && !self.command_archived {
                    continue;
                }
                let card = cards.get(session.id.as_str());
                let state = card.map_or("idle", |c| {
                    if c.pending > 0 {
                        "approval"
                    } else if c.questions > 0 {
                        "question"
                    } else if c.active_workflows > 0 {
                        "running"
                    } else {
                        &c.state
                    }
                });
                if !filters.is_empty() && !filters.iter().any(|f| f.accepts(state, false)) {
                    continue;
                }
                let project = session
                    .project
                    .as_deref()
                    .and_then(|id| self.view.project(id))
                    .map_or("Agent 默认目录", |project| project.title.as_str());
                let parent = card
                    .and_then(|c| c.parent.as_deref())
                    .and_then(|id| sessions.get(id))
                    .map_or("", |s| s.title.as_str());
                if !query.is_empty()
                    && !matches_query(
                        &session.title,
                        &format!(
                            "{} {} {} {parent} {}",
                            session.id,
                            session.agent,
                            session.worktree.as_deref().unwrap_or_default(),
                            state_name(state)
                        ),
                        project,
                        &query,
                    )
                {
                    continue;
                }
                entries.push(PaletteEntry {
                    group: "会话",
                    label: session.title.clone(),
                    hint: if session.archived {
                        "已归档"
                    } else {
                        state_name(state)
                    }
                    .into(),
                    detail: format!(
                        "{project} · {}{}",
                        session.agent,
                        if parent.is_empty() {
                            String::new()
                        } else {
                            format!(" · 来自 {parent}")
                        }
                    ),
                    icon: I::MessageSquare,
                    action: PaletteAction::SelectSession(session.id.clone()),
                });
            }
        }
        if in_scope(scope, SCOPE_BOTS) && filters.is_empty() {
            for (name, role, target) in self.searchable_bots() {
                let session = sessions.get(target);
                let title = session.map_or("目标会话不可用", |s| s.title.as_str());
                if matches_query(name, role, &format!("@{name} {title} {target}"), &query) {
                    entries.push(PaletteEntry {
                        group: "机器人",
                        label: name.into(),
                        hint: if session.is_some_and(|s| s.archived) {
                            "目标已归档".into()
                        } else {
                            String::new()
                        },
                        detail: format!("{title} · {}", snippet(role, &query, 54)),
                        icon: I::Users,
                        action: PaletteAction::SelectBot(name.into()),
                    });
                }
            }
        }
        if in_scope(scope, SCOPE_RUNS) {
            for run in self.studio.run_history() {
                if !filters.is_empty() && !filters.iter().any(|f| f.accepts(&run.state, run.paused))
                {
                    continue;
                }
                let session = sessions.get(run.session.as_str());
                if session.is_some_and(|s| s.archived) && !self.command_archived {
                    continue;
                }
                let title = session.map_or(run.session.as_str(), |s| s.title.as_str());
                let project = session
                    .and_then(|s| s.project.as_deref())
                    .and_then(|id| self.view.project(id))
                    .map_or("", |project| project.title.as_str());
                let state = if run.paused {
                    "已暂停"
                } else {
                    state_name(&run.state)
                };
                let node = run.node.as_deref().unwrap_or("结束");
                if matches_query(
                    &run.name,
                    &format!(
                        "{} {} {} {node} {state} {project}",
                        run.id, run.flow, run.state
                    ),
                    title,
                    &query,
                ) {
                    entries.push(PaletteEntry {
                        group: "运行任务",
                        label: run.name.clone(),
                        hint: state.into(),
                        detail: format!("{title} · {node} · {}", run.id),
                        icon: I::History,
                        action: PaletteAction::SelectRun(run.id.clone()),
                    });
                }
            }
        }
        if !filters.is_empty() {
            return ranked(entries, &query, scope, cap_groups);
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
                    action: if setting.name == "Harness 目录" {
                        PaletteAction::OpenFleet(crate::agents::FleetView::Harness)
                    } else {
                        PaletteAction::OpenSetting(setting.tab)
                    },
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
        }
        if in_scope(scope, SCOPE_MESSAGES) {
            self.message_entries(query_raw, &mut entries);
        }
        ranked(entries, &query, scope, cap_groups)
    }

    fn run_palette_action(&mut self, ui: &mut Ui<'_>, action: PaletteAction) {
        match action {
            PaletteAction::NewSession => self.open_new_session_entry(ui),
            PaletteAction::NewUnscoped => self.open_unscoped_new_session(ui),
            PaletteAction::RegisterProject => self.open_registration(ui),
            PaletteAction::CloneGithub => self.open_github_registration(ui),
            PaletteAction::OpenPage(Page::Agents) => {
                self.open_fleet_view(crate::agents::FleetView::Harness)
            }
            PaletteAction::OpenPage(page) => self.open(page),
            PaletteAction::OpenImportHistory => self.open_import_dialog(),
            PaletteAction::OpenServerBots => {
                self.open(Page::Bots);
                self.bots_open_server_tab();
            }
            PaletteAction::OpenRequestsPanel => self.open_tab(crate::workspace::Tab::Requests),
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
            PaletteAction::OpenFleet(view) => {
                self.open_fleet_view(view);
            }
            PaletteAction::OpenSetting(tab) => {
                self.settings_tab = tab.into();
                self.settings_query.clear();
                self.shortcut_recording = None;
                self.shortcut_feedback.clear();
                self.open(Page::Settings);
            }
            PaletteAction::SelectMessage {
                host,
                session,
                task,
                reply,
            } => {
                self.open_search_result(host, session, task, reply);
            }
            PaletteAction::SelectBot(name) => self.reveal_bot(&name),
            PaletteAction::SelectRun(id) => {
                let call = self.studio.inspection(&id);
                self.navigate_studio(call);
            }
            PaletteAction::ShowScope(scope) => {
                self.command_scope = scope;
                self.command_index = 0;
                self.palette.selected = None;
            }
        }
    }

    pub(super) fn command_palette(&mut self, ui: &mut Ui<'_>) {
        let key = ("commands", self.pane);
        if !ui.is_dialog_open(key) {
            self.command_index = 0;
            self.command_scope = SCOPE_ALL;
            self.command_archived = false;
            self.palette = State::default();
            return;
        }
        if !self.palette.refreshed {
            self.run(Call::Workflow {
                action: aster_protocol::FlowAction::List,
            });
            self.run(Call::Artifact {
                action: aster_protocol::ArtifactAction::List { session: None },
            });
            self.run(Call::Extension {
                action: aster_protocol::ExtensionAction::Routines,
            });
            self.run(Call::Workflow {
                action: aster_protocol::FlowAction::Runs { session: None },
            });
            self.palette.refreshed = true;
        }
        let editing = !ui.input().preedit.is_empty();
        let down = !editing && ui.take_key(Key::Down);
        let up = !editing && ui.take_key(Key::Up);
        let page_down = !editing && ui.take_key(Key::PageDown);
        let page_up = !editing && ui.take_key(Key::PageUp);
        let next_scope = !editing
            && ui
                .input()
                .shortcuts
                .contains(&Shortcut::new(Key::Tab).ctrl());
        let prev_scope = !editing
            && ui
                .input()
                .shortcuts
                .contains(&Shortcut::new(Key::Tab).ctrl().shift());
        if next_scope || prev_scope {
            ui.take_key(Key::Tab);
        }
        let mut chosen: Option<PaletteAction> = None;
        ui.dialog(key).title("命令面板").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let response = ui
                .text_input(&mut self.command)
                .icon(I::Search)
                .autofocus()
                .clearable()
                .placeholder(match self.command_scope {
                    SCOPE_MESSAGES if self.palette.cross_host => "在已连接的主机中搜索消息…",
                    SCOPE_MESSAGES => "搜索当前主机的会话标题、提问和回复…",
                    SCOPE_SESSIONS | SCOPE_RUNS => "输入关键词或 is:running、is:waiting、is:failed",
                    SCOPE_BOTS => "搜索名称、角色说明或目标会话…",
                    _ => "搜索当前主机，或输入命令…",
                })
                .w_fill()
                .response();
            let enter = !editing && (response.submitted() || ui.take_key(Key::Enter));
            let mut scope = if next_scope || prev_scope {
                cycle_scope(self.command_scope, prev_scope)
            } else {
                self.command_scope
            };
            let count_input = self.command.clone();
            self.ensure_message_count(&count_input);
            if matches!(self.command_scope, SCOPE_MESSAGES | SCOPE_ALL)
                && !self.command.trim().is_empty()
                && self.palette.message_count.is_none()
            {
                ui.request_repaint_after(std::time::Duration::from_millis(250));
            }
            // Recompute per-domain counts only when the query text changes (cached between frames).
            if !self.palette.counts_for_query.eq(&self.command) {
                self.palette.counts_for_query = self.command.clone();
                let saved_scope = self.command_scope;
                let mut map = std::collections::BTreeMap::new();
                if !self.command.trim().is_empty() {
                    let width = ui.available_width().max(640.);
                    self.command_scope = SCOPE_ALL;
                    let all = self.palette_entries_mode(&self.command, width, false);
                    map.insert(SCOPE_ALL, all.len());
                    for &(s, _) in SCOPES {
                        if s == SCOPE_ALL || s == SCOPE_MESSAGES {
                            continue;
                        }
                        let label = SCOPES
                            .iter()
                            .find(|(v, _)| *v == s)
                            .map(|(_, l)| *l)
                            .unwrap_or("");
                        let n = all.iter().filter(|e| e.group == label).count();
                        map.insert(s, n);
                    }
                }
                self.command_scope = saved_scope;
                self.palette.scope_counts = map;
            }
            let show_counts = !self.command.trim().is_empty();
            ui.flow().w_fill().gap(4).items_center().children(|ui| {
                for &(value, label) in SCOPES {
                    let text = if !show_counts {
                        label.to_owned()
                    } else if value == SCOPE_MESSAGES {
                        match self.palette.message_count {
                            Some((n, true)) => format!("{label} {n}+"),
                            Some((n, false)) => format!("{label} {n}"),
                            None => format!("{label} …"),
                        }
                    } else if value == SCOPE_ALL {
                        let n = self
                            .palette
                            .scope_counts
                            .get(&SCOPE_ALL)
                            .copied()
                            .unwrap_or(0);
                        format!("{label} {n}")
                    } else {
                        let n = self.palette.scope_counts.get(&value).copied().unwrap_or(0);
                        format!("{label} {n}")
                    };
                    let button = ui.button(text).small();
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
            });
            let scope_changed = scope != self.command_scope;
            self.command_scope = scope;
            let mut options_changed = false;
            if scope != SCOPE_MESSAGES {
                self.palette.cross_host = false;
            }
            if matches!(
                scope,
                SCOPE_ALL | SCOPE_SESSIONS | SCOPE_MESSAGES | SCOPE_RUNS
            ) {
                ui.flow().w_fill().gap(10).items_center().children(|ui| {
                    options_changed |= ui
                        .checkbox(&mut self.command_archived, "包含已归档")
                        .changed();
                    let others = self.account.search_targets(&self.address).count();
                    if scope == SCOPE_MESSAGES && others > 0 {
                        options_changed |= ui
                            .checkbox(
                                &mut self.palette.cross_host,
                                format!("同时搜索其他 {others} 台已连接主机"),
                            )
                            .changed();
                    }
                });
            }
            if options_changed || scope_changed || self.palette.refocus {
                ui.focus(&response);
            }
            let reset =
                response.changed() || scope_changed || options_changed || self.palette.refocus;
            self.palette.refocus = false;
            if reset {
                self.command_index = 0;
                self.palette.selected = None;
            }
            let query_raw = self.command.trim().to_owned();
            self.sync_conversations(ui, &query_raw);
            let entries = self.palette_entries(&query_raw, ui.window_size().0);
            let before = self.command_index;
            if let Some((label, action)) = &self.palette.selected
                && let Some(index) = entries
                    .iter()
                    .position(|entry| entry.action == *action && entry.label == *label)
            {
                self.command_index = index;
            }
            self.command_index = clamp_selection(self.command_index, entries.len());
            let height = (ui.window_size().1 - 284.).clamp(112., 360.);
            let page_size = (height / 54.).floor().max(1.) as usize;
            if up || down {
                self.command_index = move_selection(self.command_index, entries.len(), down);
            }
            if page_up {
                self.command_index = self.command_index.saturating_sub(page_size);
            } else if page_down {
                self.command_index = clamp_selection(self.command_index + page_size, entries.len());
            }
            let moved = up || down || page_up || page_down;
            if moved {
                self.palette.selected = entries
                    .get(self.command_index)
                    .map(|entry| (entry.label.clone(), entry.action.clone()));
            }
            let t = ui.theme();
            let dark = t.is_dark();
            if entries.is_empty() {
                if scope == SCOPE_MESSAGES
                    && let Some(hint) = conversations::invalid_query(&query_raw)
                {
                    ui.text(hint).muted().text_sm();
                } else if !self
                    .palette
                    .round
                    .as_ref()
                    .is_some_and(conversations::Round::pending)
                {
                    ui.text("没有匹配结果").muted().text_sm();
                    ui.text("请尝试其他关键词或搜索范围。")
                        .muted()
                        .text_size(11.);
                }
            } else {
                let mut clicked = None;
                let list = ui
                    .list(entries.len())
                    .estimated_row_height(54.)
                    .h(height.min(entries.len() as f32 * 76.))
                    .show(|ui, index| {
                        ui.column().w_fill().children(|ui| {
                            let entry = &entries[index];
                            if index == 0 || entry.group != entries[index - 1].group {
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
                                                        .w_fill()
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
                            if row.clicked() {
                                clicked = Some(index);
                            }
                        });
                    });
                if reset || moved || before != self.command_index {
                    ui.scroll_to_row(&list, self.command_index);
                }
                if let Some(index) = clicked {
                    chosen = Some(entries[index].action.clone());
                } else if enter && let Some(entry) = entries.get(self.command_index) {
                    chosen = Some(entry.action.clone());
                }
            }
            self.conversation_status(ui);
            ui.text("↑↓ 选择 · Ctrl+Tab 切换范围 · Enter 打开")
                .text_size(11.)
                .muted();
        });
        if let Some(action) = chosen {
            let keep_open = matches!(action, PaletteAction::ShowScope(_));
            self.run_palette_action(ui, action);
            if keep_open {
                self.palette.refocus = true;
                return;
            }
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
                schedule: None,
                bot: None,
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
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Workflow {
                action: aster_protocol::FlowAction::Runs { session: None }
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
        ] {
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.label == label && entry.action == expected),
                "missing real {label} result"
            );
        }
        assert!(
            entries
                .iter()
                .any(|entry| { matches!(entry.action, PaletteAction::ShowScope(SCOPE_SETTINGS)) })
        );

        app.command_scope = SCOPE_SETTINGS;
        assert!(app.palette_entries("", 1240.).iter().any(|entry| {
            entry.label == "界面缩放" && entry.action == PaletteAction::OpenSetting("appearance")
        }));
        assert!(
            app.palette_entries("界面缩放", 1240.)
                .first()
                .is_some_and(|entry| {
                    entry.label == "界面缩放"
                        && entry.action == PaletteAction::OpenSetting("appearance")
                })
        );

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
    fn harness_query_enters_the_real_harness_catalog() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("harness");
        window.key(Key::Enter);
        window.frame();
        assert!(!window.app.settings_open);
        assert_eq!(window.app.page, Page::Agents);
        assert_eq!(window.app.fleet.view, crate::agents::FleetView::Harness);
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

    #[test]
    fn scope_buttons_show_counts_for_nonempty_query_and_restore_scope() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.click(TestRole::Button, "工作流");
        window.type_text("Release");
        window.frame();
        // Workflow scope has exactly 2 matching workflows; button label carries count and scope stays SCOPE_WORKFLOWS.
        assert!(
            window.find(TestRole::Button, "工作流 2").is_some(),
            "expected counted workflow scope button"
        );
        assert_eq!(window.app.command_scope, SCOPE_WORKFLOWS);
    }

    #[test]
    fn message_scope_badge_updates_from_search_count_reply() {
        let (app, mut actions) = search_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.shortcut(Shortcut::command('k'));
        window.frame();
        expect_palette_refresh(&mut actions);
        window.type_text("needle");
        window.frame();
        window.app.message_count_tracker.lock().unwrap().result = Some((7, false));
        window.frame();
        assert!(window.find(TestRole::Button, "消息 7").is_some());
        window.app.message_count_tracker.lock().unwrap().result = Some((10000, true));
        window.frame();
        assert!(window.find(TestRole::Button, "消息 10000+").is_some());
    }

    #[test]
    fn all_scope_count_includes_operation_entries() {
        let (app, _actions) = search_app();
        let mut w = app;
        w.command = "import".into();
        w.command_scope = SCOPE_ALL;
        let n = w.palette_entries_mode("import", 1240., false).len();
        assert!(
            n >= 1,
            "import query should match 导入 CLI 历史会话 operation"
        );
        assert_eq!(
            w.palette_entries("import", 1240.).len(),
            n,
            "single operation result must not be truncated"
        );
    }
}
