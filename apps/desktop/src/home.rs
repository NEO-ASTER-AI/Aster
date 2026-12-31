use super::*;

impl Desktop {
    pub(crate) fn conversation_width(ui: &mut Ui<'_>) -> f32 {
        let w = ui.available_width();
        if w < 760. {
            w.max(240.)
        } else {
            (w * 0.88).clamp(680., 1350.)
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
        ui.column()
            .fill()
            .px(if narrow { 12 } else { 18 })
            .pt(if self.dense { 5 } else { 12 })
            .pb(if self.dense {
                5
            } else if narrow {
                12
            } else {
                22
            })
            .items_center()
            .children(|ui| {
                let max = Self::conversation_width(ui);
                let content = ui
                    .column()
                    .fill()
                    .max_w(max)
                    .gap(if self.dense { 3 } else { 9 });
                let content = if centered {
                    content.justify_center()
                } else {
                    content
                };
                content.children(|ui| {
                    self.prompt_hint_layout(ui, &self.agent, !centered);
                    self.compose(ui, None, narrow);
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
        self.sync_draft_memory();
        let prompt = self.draft.trim();
        if prompt.is_empty() || prompt.len() > 65536 || self.agent.is_empty() {
            return;
        }
        if inspector::is_side_command(prompt) {
            self.error = "侧聊需要依附于已有会话。请先发送当前任务，再使用 /side 或 /btw。".into();
            return;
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
    fn home_wide_centers_the_adjacent_greeting_and_composer() {
        let (app, _actions, _updates) = home_desktop();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        let greeting = window.get(TestRole::Label, "想让 cli 做什么？").rect();
        let editor = window.only(TestRole::MultilineTextInput).rect();
        let send = window.get(TestRole::Button, "发送").rect();
        let gap = editor.y - (greeting.y + greeting.h);
        assert!(
            (-0.5..=40.0).contains(&gap),
            "greeting and composer should be adjacent: greeting={greeting:?}, editor={editor:?}"
        );

        let group_center = (greeting.y + send.y + send.h) / 2.0;
        assert!(
            (820.0 * 0.38..=820.0 * 0.62).contains(&group_center),
            "task group should be vertically centered, center={group_center}"
        );
        let editor_center = editor.y + editor.h / 2.0;
        assert!(
            (820.0 * 0.35..=820.0 * 0.65).contains(&editor_center),
            "composer should remain in the central area, center={editor_center}"
        );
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

    fn assert_home_controls_visible(width: u32, height: u32, dense: bool) {
        let (mut app, _actions, _updates) = home_desktop();
        app.dense = dense;
        let bounds = cpui::Rect::new(0.0, 0.0, width as f32, height as f32);
        if dense {
            let mut window = Harness::with(Setup::new().size(width, height), HomeOnly(app));
            window.frame();
            let editor = assert_controls_visible(&window, bounds);
            if width >= 650 {
                let editor_center = editor.y + editor.h / 2.0;
                assert!(
                    editor_center > height as f32 * 0.65,
                    "dense home should keep the composer compact at the bottom, center={editor_center}"
                );
            }
        } else {
            let mut window = Harness::with(Setup::new().size(width, height), app);
            window.frame();
            assert_controls_visible(&window, bounds);
        }
    }

    fn assert_controls_visible<A: cpui::App>(
        window: &Harness<A>,
        bounds: cpui::Rect,
    ) -> cpui::Rect {
        let editor = window.only(TestRole::MultilineTextInput).rect();
        assert_in_bounds(editor, "任务输入", bounds);
        for name in composer_control_names() {
            let control = window.get(TestRole::Button, name).rect();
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
        for name in composer_control_names() {
            let control = window
                .all(TestRole::Button)
                .into_iter()
                .find(|element| {
                    let (x, y) = element.center();
                    element.name() == Some(name) && bounds.contains(x, y)
                })
                .unwrap_or_else(|| panic!("missing pane control {name}"));
            assert_in_bounds(control.rect(), name, bounds);
        }
    }

    fn composer_control_names() -> [&'static str; 6] {
        ["附件", "记忆库", "管理员", "默认", "cli", "发送"]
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
