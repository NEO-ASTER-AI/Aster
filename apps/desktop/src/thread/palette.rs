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
    SearchAll,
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
    shortcut: Option<&'static str>,
    icon: I,
    action: PaletteAction,
}

const ACTION_DEFS: &[ActionDef] = &[
    ActionDef {
        label: "新建会话",
        keywords: "new session chat",
        shortcut: Some("N"),
        icon: I::Edit,
        action: PaletteAction::NewSession,
    },
    ActionDef {
        label: "新建无项目会话",
        keywords: "new unscoped session global",
        shortcut: Some("Shift+N"),
        icon: I::PlusCircle,
        action: PaletteAction::NewUnscoped,
    },
    ActionDef {
        label: "打开项目目录",
        keywords: "open project directory folder register",
        shortcut: Some("O"),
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
        keywords: "inbox notifications",
        shortcut: Some("Shift+I"),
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
        shortcut: Some("Shift+W"),
        icon: I::Diagram,
        action: PaletteAction::OpenStudio(studio::Destination::Workflows),
    },
    ActionDef {
        label: "打开定时任务",
        keywords: "automations schedules routines bots",
        shortcut: None,
        icon: I::Clock,
        action: PaletteAction::OpenStudio(studio::Destination::Automations),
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
        shortcut: Some(","),
        icon: I::Settings,
        action: PaletteAction::OpenPage(Page::Settings),
    },
    ActionDef {
        label: "切换侧栏",
        keywords: "sidebar toggle",
        shortcut: Some("B"),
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
        shortcut: Some("Shift+D"),
        icon: I::SplitView,
        action: PaletteAction::Split,
    },
];

fn shortcut_label(key: &str) -> String {
    if cfg!(target_os = "macos") {
        let mut out = String::from("⌘");
        for part in key.split('+') {
            match part {
                "Shift" => out.push('⇧'),
                "Ctrl" => (),
                other => out.push_str(other),
            }
        }
        out
    } else {
        format!("Ctrl+{key}")
    }
}

pub(super) fn matches_query(label: &str, keywords: &str, hint: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    label.to_lowercase().contains(&query)
        || keywords.to_lowercase().contains(&query)
        || hint.to_lowercase().contains(&query)
}

pub(super) fn action_entries(
    query: &str,
    can_run: bool,
    can_register: bool,
    can_split: bool,
) -> Vec<PaletteEntry> {
    ACTION_DEFS
        .iter()
        .filter(|def| match &def.action {
            PaletteAction::NewSession | PaletteAction::NewUnscoped => can_run,
            PaletteAction::RegisterProject => can_register,
            PaletteAction::Split => can_split,
            _ => true,
        })
        .filter(|def| {
            let hint = def.shortcut.map(shortcut_label).unwrap_or_default();
            matches_query(def.label, def.keywords, &hint, query)
        })
        .map(|def| PaletteEntry {
            group: "操作",
            label: def.label.into(),
            hint: def.shortcut.map(shortcut_label).unwrap_or_default(),
            detail: String::new(),
            icon: def.icon,
            action: def.action.clone(),
        })
        .collect()
}

pub(super) fn turn_matches(task: &Task, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    !query.is_empty()
        && (task.prompt.to_lowercase().contains(&query)
            || task.output.to_lowercase().contains(&query))
}

pub(super) fn snippet(text: &str, query: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let lower = flat.to_lowercase();
    let query = query.trim().to_lowercase();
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
        let can_split = !self.split_active && self.view.active.is_some() && window_width >= 1060.;
        let mut entries = action_entries(
            &query,
            self.view.role.can_run(),
            self.can_register(),
            can_split,
        );
        for session in self
            .view
            .sessions
            .iter()
            .filter(|session| {
                !session.archived
                    && crate::projects::includes(&self.project, session)
                    && (query.is_empty()
                        || session.title.to_lowercase().contains(&query)
                        || session.agent.to_lowercase().contains(&query)
                        || session
                            .project
                            .as_deref()
                            .and_then(|id| self.view.project(id))
                            .is_some_and(|project| project.title.to_lowercase().contains(&query)))
            })
            .take(8)
        {
            entries.push(PaletteEntry {
                group: "会话",
                label: session.title.clone(),
                hint: String::new(),
                detail: session.agent.clone(),
                icon: I::MessageSquare,
                action: PaletteAction::SelectSession(session.id.clone()),
            });
        }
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
                let (source, text) = if task.prompt.to_lowercase().contains(&query) {
                    ("提问", task.prompt.as_str())
                } else {
                    ("回复", task.output.as_str())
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
        entries
    }

    fn run_palette_action(&mut self, ui: &mut Ui<'_>, action: PaletteAction) {
        match action {
            PaletteAction::NewSession => self.open_new_session_entry(ui),
            PaletteAction::NewUnscoped => self.open_unscoped_new_session(ui),
            PaletteAction::RegisterProject => self.open_registration(ui),
            PaletteAction::OpenPage(page) => self.open(page),
            PaletteAction::OpenStudio(destination) => self.open_studio(destination),
            PaletteAction::ToggleSidebar => self.collapsed = !self.collapsed,
            PaletteAction::ToggleTheme => self.toggle_theme(ui),
            PaletteAction::Split => self.add_pane(None),
            PaletteAction::SelectSession(id) => self.select(id),
            PaletteAction::SelectHost(address) => self.choose_server(address),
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
            return;
        }
        let down = ui.take_key(Key::Down);
        let up = ui.take_key(Key::Up);
        let mut chosen: Option<PaletteAction> = None;
        ui.dialog(key).title("命令面板").children(|ui| {
            let response = ui
                .text_input(&mut self.command)
                .icon(I::Search)
                .autofocus()
                .placeholder("搜索会话、消息、命令…")
                .w_fill()
                .response();
            let submitted = response.submitted();
            let enter = submitted || ui.take_key(Key::Enter);
            if response.changed() {
                self.command_index = 0;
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
                ui.text("没有匹配的命令或会话").muted().text_sm();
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

    #[test]
    fn action_filter_handles_chinese_and_english_aliases() {
        let labels = |query: &str| -> Vec<String> {
            action_entries(query, true, true, true)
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
        assert!(
            !action_entries("", true, false, false)
                .iter()
                .any(|entry| entry.label == "打开项目目录" || entry.label == "分屏")
        );
    }

    #[test]
    fn selection_moves_across_group_boundary() {
        let entries = vec![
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
        window.type_text("Alpha");
        window.frame();
        window.key(cpui::Key::Enter);
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == "s1"
        ));
        assert!(window.find(TestRole::Label, "命令面板").is_none());
    }
}
