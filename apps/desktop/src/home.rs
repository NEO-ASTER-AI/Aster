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
        let agent = Self::agent_name(agent);
        let offset = if self.dense {
            0.
        } else {
            (ui.window_size().1 * 0.08).min(80.)
        };
        ui.column()
            .fill()
            .items_center()
            .justify_center()
            .pb(offset)
            .children(|ui| {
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
                ui.column()
                    .fill()
                    .max_w(max)
                    .gap(if self.dense { 3 } else { 9 })
                    .children(|ui| {
                        self.prompt_hint(ui, &self.agent);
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
