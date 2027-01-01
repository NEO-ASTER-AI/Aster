use super::*;

fn recent_symbol(card: Option<&Card>) -> I {
    match card {
        Some(card) if card.pending > 0 => I::Shield,
        Some(card) if card.questions > 0 => I::Help,
        Some(card) if card.state == "running" => I::Play,
        Some(card) if card.state == "cancelling" => I::Stop,
        Some(card) if card.queued > 0 => I::Clock,
        Some(card) if card.paused => I::Pause,
        Some(card) if card.state == "failed" => I::Alert,
        _ => I::MessageSquare,
    }
}

impl Desktop {
    pub(crate) fn conversation_width(ui: &mut Ui<'_>) -> f32 {
        let w = ui.available_width();
        if w < 760. {
            (w - 24.).clamp(240., 672.)
        } else {
            672.
        }
    }

    pub(crate) fn prompt_hint(&self, ui: &mut Ui<'_>, agent: &str) {
        self.prompt_hint_layout(ui, agent, true);
    }

    fn prompt_hint_layout(&self, ui: &mut Ui<'_>, agent: &str, fill_remaining: bool) {
        let agent = Self::agent_name(agent);
        let offset = if self.dense {
            0.
        } else {
            (ui.window_size().1 * 0.08).min(80.)
        };
        let hint = ui.column().items_center().justify_center();
        let hint = if fill_remaining {
            hint.fill().pb(offset)
        } else {
            hint
        };
        hint.children(|ui| {
            ui.text(format!("想让 {agent} 做什么？"))
                .text_size(15)
                .muted()
                .truncate();
        });
    }

    fn recent_sessions(&mut self, ui: &mut Ui<'_>, compact: bool) {
        let now = metrics::now();
        let mut recent: Vec<(&Session, Option<&Card>)> = self
            .view
            .sessions
            .iter()
            .filter(|session| !session.archived)
            .map(|session| {
                let card = self
                    .view
                    .cards
                    .iter()
                    .find(|card| card.session.id == session.id);
                (session, card)
            })
            .collect();
        if recent.is_empty() {
            return;
        }
        recent.sort_by(|left, right| {
            let left = left.1.map_or(0, |card| card.updated);
            let right = right.1.map_or(0, |card| card.updated);
            right.cmp(&left)
        });
        recent.truncate(2);
        let rows: Vec<(String, String, I, String)> = recent
            .into_iter()
            .map(|(session, card)| {
                let stamp = card.map(|card| navigation::age(card.updated, now));
                let project = session
                    .project
                    .as_deref()
                    .and_then(|id| self.view.project(id))
                    .map(|project| project.title.clone());
                let meta = stamp
                    .filter(|stamp| !stamp.is_empty())
                    .or(project)
                    .unwrap_or_default();
                (
                    session.id.clone(),
                    session.title.clone(),
                    recent_symbol(card),
                    meta,
                )
            })
            .collect();
        let mut open = None;
        let mut theme = ui.theme();
        if compact {
            theme.row_height = 26.;
        }
        ui.column()
            .w_fill()
            .max_w(640.)
            .pt(if compact { 10. } else { 24. })
            .gap(if compact { 2. } else { 4. })
            .children(|ui| {
                ui.text("接着上次继续")
                    .text_size(if compact { 12. } else { 13. })
                    .font_medium()
                    .muted()
                    .w_fill();
                ui.with_theme(theme, |ui| {
                    let mut selected: Option<&str> = None;
                    for (id, title, symbol, meta) in &rows {
                        let row = ui
                            .sidebar_item(&mut selected, Some(id.as_str()), title)
                            .icon(*symbol)
                            .badge(meta)
                            .tooltip(title)
                            .response();
                        if row.clicked() {
                            open = Some(id.clone());
                        }
                    }
                });
            });
        if let Some(id) = open {
            self.select(id);
        }
    }

    fn prompt_starters(&mut self, ui: &mut Ui<'_>) {
        if self.dense || self.launch_prompt.is_some() || !self.draft.trim().is_empty() {
            return;
        }
        let starters = [
            (
                "了解这个工作区",
                "先浏览当前工作区，概括项目结构、主要技术栈和入口。",
                I::Folder,
            ),
            (
                "审查代码改动",
                "检查当前工作区的未提交改动，优先指出可能导致错误的地方。",
                I::Search,
            ),
            (
                "定位并修复问题",
                "先查看最近失败的测试或明显错误，定位原因并修复。",
                I::Wrench,
            ),
            (
                "补充测试",
                "检查关键逻辑的测试覆盖，补上最有价值的缺失测试。",
                I::Check,
            ),
        ];
        let mut selected = None;
        ui.column()
            .w_fill()
            .pt(12.)
            .gap(7.)
            .items_center()
            .children(|ui| {
                ui.text("从一个方向开始").text_size(12.).muted();
                ui.row()
                    .w_fill()
                    .items_center()
                    .justify_center()
                    .gap(7.)
                    .children(|ui| {
                        for (label, prompt, icon) in starters {
                            let mut theme = ui.theme();
                            theme.radius = 999.;
                            theme.radius_sm = 999.;
                            theme.control_height_sm = 30.;
                            if ui.with_theme(theme, |ui| {
                                ui.button(label)
                                    .icon(icon)
                                    .small()
                                    .outline()
                                    .tooltip(prompt)
                                    .clicked()
                            }) {
                                selected = Some(prompt.to_owned());
                            }
                        }
                    });
            });
        if let Some(prompt) = selected {
            self.draft = prompt;
        }
    }

    pub fn home(&mut self, ui: &mut Ui<'_>) {
        if !self.view.role.can_run() {
            design::empty(
                ui,
                I::Eye,
                "只读工作台",
                "在侧栏选择会话，或打开总览查看任务进度。",
            );
            return;
        }
        if !self.new_project.is_empty() && self.view.project(&self.new_project).is_none() {
            self.new_project.clear();
        }
        let agents = self.view.project_agents(&self.new_project);
        if !agents.contains(&self.agent) {
            self.agent = agents
                .iter()
                .find(|name| *name == "codex-app")
                .or_else(|| agents.first())
                .cloned()
                .unwrap_or_default();
        }
        let narrow = self.pane != 0 || ui.available_width() < 650.;
        let centered = !self.dense && !narrow && !self.split_active;
        let dark = ui.theme().is_dark();
        let top = if centered {
            (ui.window_size().1 * 0.22 - 8.).max(56.)
        } else if self.dense {
            5.
        } else {
            12.
        };
        ui.column()
            .fill()
            .when(centered, |style| style.bg(design::app_bg(dark)))
            .px(if narrow { 12. } else { 18. })
            .pt(top)
            .pb(if self.dense {
                5.
            } else if narrow {
                12.
            } else {
                22.
            })
            .items_center()
            .children(|ui| {
                let max = Self::conversation_width(ui);
                let content = ui
                    .column()
                    .w_fill()
                    .max_w(max)
                    .items_center()
                    .gap(if centered {
                        26.
                    } else if self.dense {
                        3.
                    } else {
                        9.
                    });
                content.children(|ui| {
                    if centered {
                        ui.text("你好，我是 Aster")
                            .text_size(28.)
                            .font_medium()
                            .letter_spacing(-0.5);
                    } else {
                        ui.text("你好，我是 Aster")
                            .text_size(if self.dense { 15. } else { 18. })
                            .font_medium();
                    }
                    self.compose(ui, None, narrow);
                    if centered {
                        self.prompt_starters(ui);
                    }
                    if centered || narrow {
                        self.recent_sessions(ui, narrow);
                    }
                });
            });
    }

    pub(crate) fn agent_name(name: &str) -> &str {
        match name {
            "codex" | "codex-cli" | "codex-app" => "Codex",
            "claude" | "claude-cli" => "Claude Code",
            "gemini" => "Gemini",
            "" => "Agent",
            name => name,
        }
    }

    pub(crate) fn start_first_task(&mut self) {
        if self.launch_prompt.is_some() || self.offline || !self.view.role.can_run() {
            return;
        }
        if !self.composer.compose_workflow {
            self.composer.launch_workflow = None;
        }
        self.sync_draft_memory();
        let prompt = self.draft.trim();
        if prompt.is_empty() || prompt.len() > 65536 || self.agent.is_empty() {
            return;
        }
        if inspector::is_side_command(prompt) {
            self.error = "侧聊需要依附于已有会话。请先发送当前任务，再使用 /side 或 /btw。".into();
            return;
        }
        if self.composer.compose_workflow {
            if self.composer.selected_workflow.is_none() {
                self.error = "请先选择要运行的工作流。".into();
                return;
            }
            self.composer.launch_workflow = self.composer.selected_workflow.clone();
        }
        let title: String = prompt
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(64)
            .collect();
        let prompt = prompt.to_owned();
        self.launch_prompt = Some(prompt);
        self.launch_session = None;
        self.run(Call::Create {
            agent: self.agent.clone(),
            title,
            project: (!self.new_project.is_empty()).then(|| self.new_project.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role as TestRole, Setup};

    fn home_desktop() -> (Desktop, mpsc::Receiver<Action>, mpsc::Sender<Update>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, receiver) = mpsc::channel(8);
        app.actions = actions;
        let (updates, inbox) = mpsc::channel(8);
        app.updates = inbox;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.view.agent_details.push(aster_protocol::AgentInfo {
            name: "cli".into(),
            protocol: "pi-rpc".into(),
            discovered: true,
            runtime: None,
            model: String::new(),
            provider: String::new(),
        });
        app.view.permissions.insert(
            "cli".into(),
            Capabilities {
                files: true,
                write_files: true,
                ..Default::default()
            },
        );
        app.agent = "cli".into();
        (app, receiver, updates)
    }

    struct HomeOnly(Desktop);

    impl cpui::App for HomeOnly {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.home(ui);
        }
    }

    #[test]
    fn home_wide_places_greeting_above_composer_with_kettu_margins() {
        let (app, _actions, _updates) = home_desktop();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        let greeting = window.get(TestRole::Label, "你好，我是 Aster").rect();
        let editor = window.only(TestRole::MultilineTextInput).rect();
        let gap = editor.y - (greeting.y + greeting.h);
        assert!(
            (0.0..=40.0).contains(&gap),
            "greeting and composer should be adjacent: greeting={greeting:?}, editor={editor:?}"
        );
        assert!(
            greeting.y >= 820.0 * 0.12,
            "home should leave generous top whitespace, greeting={greeting:?}"
        );
        assert!(
            editor.y < 820.0 * 0.55,
            "composer should sit in the upper content column, editor={editor:?}"
        );
        assert!(
            (greeting.x + greeting.w / 2.0 - (editor.x + editor.w / 2.0)).abs() < 6.0,
            "greeting and composer should share the centered column: greeting={greeting:?}, editor={editor:?}"
        );
        let card_width = editor.w + 28.0;
        assert!(
            (card_width - 672.0).abs() <= 2.0,
            "composer column should be about 672 wide, editor={editor:?}"
        );
        assert!(
            window.find(TestRole::Label, "接着上次继续").is_none(),
            "empty history should not render a recent block"
        );
    }

    #[test]
    fn home_wide_lists_recent_sessions_and_selects_one() {
        let (mut app, mut actions, _updates) = home_desktop();
        let old = Session {
            id: "old".into(),
            title: "Old task".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        let fresh = Session {
            id: "fresh".into(),
            title: "Fresh task".into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        };
        app.view.cards = vec![recent_card(&old, 10), recent_card(&fresh, 20)];
        app.view.sessions = vec![old, fresh];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Label, "接着上次继续").is_some());
        assert!(
            window
                .all(TestRole::Link)
                .iter()
                .any(|element| element.name() == Some("Old task"))
        );
        let fresh = window
            .all(TestRole::Link)
            .into_iter()
            .filter(|element| element.name() == Some("Fresh task"))
            .max_by(|left, right| left.rect().x.total_cmp(&right.rect().x))
            .expect("recent session row");
        window.click_at(fresh.center());
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == "fresh"
        ));
    }

    #[test]
    fn home_quick_start_prefills_the_composer() {
        let (app, _actions, _updates) = home_desktop();
        let mut window = Harness::with(Setup::new().size(1240, 820), HomeOnly(app));
        window.frame();
        let starter = window.get(TestRole::Button, "了解这个工作区").rect();
        window.click_at((starter.x + starter.w / 2.0, starter.y + starter.h / 2.0));
        assert_eq!(
            window.app.0.draft,
            "先浏览当前工作区，概括项目结构、主要技术栈和入口。"
        );
    }

    fn populate_recent(app: &mut Desktop) {
        let entries: Vec<_> = [
            ("old", "Old task", 10),
            ("fresh", "Fresh task", 30),
            ("middle", "Middle task", 20),
        ]
        .into_iter()
        .map(|(id, title, updated)| {
            let session = Session {
                id: id.into(),
                title: title.into(),
                agent: "cli".into(),
                archived: false,
                project: None,
                worktree: None,
            };
            let card = recent_card(&session, updated);
            (session, card)
        })
        .collect();
        let (sessions, cards): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        app.view.sessions = sessions;
        app.view.cards = cards;
    }

    fn recent_card(session: &Session, updated: i64) -> Card {
        Card {
            session: session.clone(),
            parent: None,
            origin: "chat".into(),
            state: "completed".into(),
            queued: 0,
            pending: 0,
            turns: 1,
            paused: false,
            pinned: false,
            questions: 0,
            question_run: None,
            artifacts: 0,
            active_workflows: 0,
            idle: true,
            current_task: None,
            updated,
            preview: String::new(),
        }
    }

    #[test]
    fn home_narrow_keeps_composer_controls_visible() {
        assert_home_controls_visible(560, 720, false);
    }

    #[test]
    fn home_dense_keeps_compact_composer_controls_visible() {
        assert_home_controls_visible(1240, 820, true);
    }

    #[test]
    fn home_narrow_shows_compact_recent_links_below_composer() {
        let (mut app, mut actions, _updates) = home_desktop();
        populate_recent(&mut app);
        let mut window = Harness::with(Setup::new().size(560, 700), app);
        window.frame();

        assert!(window.find(TestRole::Label, "接着上次继续").is_some());
        let fresh = window.get(TestRole::Link, "Fresh task").rect();
        let middle = window.get(TestRole::Link, "Middle task").rect();
        let send = window.get(TestRole::Button, "发送").rect();
        assert!(
            fresh.y >= send.y + send.h,
            "recent links belong below the composer"
        );
        assert!(fresh.y < middle.y);
        assert!(window.find(TestRole::Link, "Old task").is_none());

        window.click_at(window.get(TestRole::Link, "Middle task").center());
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Select(id)) if id == "middle"
        ));

        let (empty_app, _actions, _updates) = home_desktop();
        let mut empty_window = Harness::with(Setup::new().size(560, 700), empty_app);
        empty_window.frame();
        assert!(empty_window.find(TestRole::Label, "接着上次继续").is_none());
    }

    #[test]
    fn home_minimum_window_with_recent_history_keeps_controls_visible() {
        for dense in [false, true] {
            let (mut app, _actions, _updates) = home_desktop();
            app.dense = dense;
            populate_recent(&mut app);
            let bounds = cpui::Rect::new(0.0, 0.0, 560.0, 480.0);
            if dense {
                let mut window = Harness::with(Setup::new().size(560, 480), HomeOnly(app));
                window.frame();
                assert_controls_visible(&window, bounds, true);
            } else {
                let mut window = Harness::with(Setup::new().size(560, 480), app);
                window.frame();
                assert_controls_visible(&window, bounds, true);
            }
        }
    }

    #[test]
    fn home_minimum_window_keeps_composer_controls_visible() {
        assert_home_controls_visible(560, 480, false);
        assert_home_controls_visible(560, 480, true);
    }

    #[test]
    fn home_narrow_split_keeps_both_composers_visible() {
        let (mut primary, _actions, _updates) = home_desktop();
        let (mut companion, _companion_actions, _companion_updates) = home_desktop();
        companion.pane = 1;
        primary.companions.push(companion);
        let mut window = Harness::with(Setup::new().size(700, 720), primary);
        window.frame();

        let primary_bounds = window.app.pane_rect.expect("primary pane bounds");
        let companion_bounds = window.app.companions[0]
            .pane_rect
            .expect("companion pane bounds");
        assert_pane_controls_visible(&window, primary_bounds);
        assert_pane_controls_visible(&window, companion_bounds);
    }

    #[test]
    fn workflow_mode_requires_a_selected_workflow_before_creating_a_session() {
        let (mut app, mut actions, _updates) = home_desktop();
        app.composer.compose_workflow = true;
        app.draft = "run the flow".into();
        app.start_first_task();
        assert_eq!(app.error, "请先选择要运行的工作流。");
        assert!(app.launch_prompt.is_none());
        assert!(actions.try_recv().is_err());

        app.composer.selected_workflow = Some("flow-1".into());
        app.start_first_task();
        assert_eq!(app.composer.launch_workflow.as_deref(), Some("flow-1"));
        assert_eq!(app.launch_prompt.as_deref(), Some("run the flow"));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Create { .. }))
        ));
        assert_eq!(
            app.composer.take_launch_workflow().as_deref(),
            Some("flow-1")
        );
        assert!(app.composer.take_launch_workflow().is_none());
    }

    #[test]
    fn dialogue_mode_clears_stale_launch_workflow() {
        let (mut app, mut actions, _updates) = home_desktop();
        app.composer.compose_workflow = false;
        app.composer.selected_workflow = Some("flow-1".into());
        app.composer.launch_workflow = Some("flow-1".into());
        app.draft = "plain task".into();
        app.start_first_task();
        assert!(app.composer.launch_workflow.is_none());
        assert_eq!(app.launch_prompt.as_deref(), Some("plain task"));
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Create { .. }))
        ));
    }

    fn assert_home_controls_visible(width: u32, height: u32, dense: bool) {
        let (mut app, _actions, _updates) = home_desktop();
        app.dense = dense;
        let bounds = cpui::Rect::new(0.0, 0.0, width as f32, height as f32);
        if dense {
            let mut window = Harness::with(Setup::new().size(width, height), HomeOnly(app));
            window.frame();
            let editor = assert_controls_visible(&window, bounds, width < 650);
            let editor_center = editor.y + editor.h / 2.0;
            assert!(
                editor_center < height as f32 * 0.5,
                "dense home should keep the compact composer near the top, center={editor_center}"
            );
        } else {
            let mut window = Harness::with(Setup::new().size(width, height), app);
            window.frame();
            assert_controls_visible(&window, bounds, width < 650);
        }
    }

    fn assert_controls_visible<A: cpui::App>(
        window: &Harness<A>,
        bounds: cpui::Rect,
        narrow: bool,
    ) -> cpui::Rect {
        let editor = window.only(TestRole::MultilineTextInput).rect();
        assert_in_bounds(editor, "任务输入", bounds);
        for name in composer_control_names(narrow) {
            let control = button_rect(window, name, bounds);
            assert_in_bounds(control, name, bounds);
        }
        editor
    }

    fn assert_pane_controls_visible(window: &Harness<Desktop>, bounds: cpui::Rect) {
        let editor = window
            .all(TestRole::MultilineTextInput)
            .into_iter()
            .find(|element| {
                let (x, y) = element.center();
                bounds.contains(x, y)
            })
            .expect("pane task input");
        assert_in_bounds(editor.rect(), "分屏任务输入", bounds);
        for name in composer_control_names(true) {
            let control = button_rect(window, name, bounds);
            assert_in_bounds(control, name, bounds);
        }
    }

    fn button_rect<A: cpui::App>(
        window: &Harness<A>,
        name: &str,
        bounds: cpui::Rect,
    ) -> cpui::Rect {
        window
            .all(TestRole::Button)
            .into_iter()
            .filter(|element| {
                let (x, y) = element.center();
                element.name() == Some(name) && bounds.contains(x, y)
            })
            .max_by(|left, right| left.rect().x.total_cmp(&right.rect().x))
            .map(|element| element.rect())
            .unwrap_or_else(|| panic!("missing control {name}"))
    }

    fn composer_control_names(narrow: bool) -> Vec<&'static str> {
        let mut names = vec![
            "添加文件、记忆或引用",
            "自动",
            "暂存",
            "发送",
            "对话",
            "工作流",
            "本机",
            "选择项目",
            "会话在哪里工作",
        ];
        names.push(if narrow { "cli" } else { "cli · 默认" });
        names
    }

    fn assert_in_bounds(rect: cpui::Rect, name: &str, bounds: cpui::Rect) {
        assert!(rect.w > 0.0 && rect.h > 0.0, "{name} collapsed: {rect:?}");
        assert!(
            rect.x >= bounds.x - 0.5
                && rect.y >= bounds.y - 0.5
                && rect.x + rect.w <= bounds.x + bounds.w + 0.5
                && rect.y + rect.h <= bounds.y + bounds.h + 0.5,
            "{name} outside bounds {bounds:?}: {rect:?}"
        );
    }
}
