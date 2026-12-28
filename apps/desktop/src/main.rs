#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod background;
mod workspace;
use aster_host::Host;
use aster_protocol::{Approval, Call, Session, Task};
use background::{Action, Update};
use cpui::{App, Options, Theme, Ui};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Default)]
struct View {
    access: aster_protocol::Capabilities,
    agents: Vec<String>,
    sessions: Vec<Session>,
    active: Option<Session>,
    history: Vec<Task>,
    approvals: Vec<Approval>,
}
struct Desktop {
    panel: workspace::Panel,
    host: Option<Host>,
    address: String,
    actions: mpsc::Sender<Action>,
    updates: mpsc::Receiver<Update>,
    view: View,
    width: f32,
    title: String,
    filter: String,
    draft: String,
    agent: usize,
    pending: Option<Call>,
    error: String,
    dark: bool,
}
impl Desktop {
    fn new(host: Host, address: String) -> Self {
        let (actions, _) = mpsc::channel(1);
        let (_, updates) = mpsc::channel(1);
        Self {
            panel: workspace::Panel::default(),
            host: Some(host),
            address,
            actions,
            updates,
            view: View::default(),
            width: 268.,
            title: String::new(),
            filter: String::new(),
            draft: String::new(),
            agent: 0,
            pending: None,
            error: String::new(),
            dark: false,
        }
    }
    fn dispatch(&mut self, action: Action) {
        if self.actions.try_send(action).is_err() {
            self.error = "Action queue unavailable".into();
        }
    }
    fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.column()
            .fill()
            .p(16)
            .gap(12)
            .bg(t.background.mix(t.accent, 0.055))
            .children(|ui| {
                ui.row().w_fill().children(|ui| {
                    ui.text("Aster").text_size(23).font_bold().w_fill();
                    if ui
                        .button(if self.dark { "Light" } else { "Dark" })
                        .ghost()
                        .small()
                        .clicked()
                    {
                        self.dark = !self.dark;
                        ui.set_theme(if self.dark {
                            Theme::dark()
                        } else {
                            Theme::light()
                        });
                    }
                });
                ui.text(&self.address).muted().text_sm().w_fill();
                if !self.view.agents.is_empty() {
                    let options: Vec<_> = self.view.agents.iter().enumerate().collect();
                    ui.select(&mut self.agent, &options).w_fill();
                    let enter = ui
                        .text_input(&mut self.title)
                        .placeholder("Session title")
                        .w_fill()
                        .submitted();
                    if (ui.button("New session").primary().w_fill().clicked() || enter)
                        && !self.title.trim().is_empty()
                    {
                        let agent = self.view.agents[self.agent].clone();
                        self.dispatch(Action::Run(Call::Create {
                            agent,
                            title: self.title.clone(),
                        }));
                    }
                }
                ui.text("Sessions").font_semibold();
                ui.text_input(&mut self.filter)
                    .placeholder("Find by title")
                    .w_fill();
                let filter = self.filter.to_lowercase();
                let visible: Vec<_> = self
                    .view
                    .sessions
                    .iter()
                    .filter(|s| !s.archived && s.title.to_lowercase().contains(&filter))
                    .collect();
                let mut pick = None;
                ui.list(visible.len()).row_height(36).fill().show(|ui, i| {
                    let s = visible[i];
                    let selected = self.view.active.as_ref().is_some_and(|a| a.id == s.id);
                    let button = ui.button(&s.title).w_fill();
                    if (if selected { button } else { button.ghost() }).clicked() {
                        pick = Some(s.id.clone());
                    }
                });
                if let Some(id) = pick {
                    self.dispatch(Action::Select(id));
                }
            });
    }
    fn submission(&self, session: String) -> Call {
        if let Some(
            call @ Call::Submit {
                session: s, prompt, ..
            },
        ) = &self.pending
            && s == &session
            && prompt == &self.draft
        {
            return call.clone();
        }
        Call::Submit {
            session,
            id: Uuid::new_v4().to_string(),
            prompt: self.draft.clone(),
        }
    }
    fn thread(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().p(22).gap(16).children(|ui| {
            if !self.error.is_empty() {
                ui.text(&self.error).w_fill();
            }
            let Some(session) = self.view.active.clone() else {
                ui.heading(if self.view.agents.is_empty() {
                    "Connecting to server"
                } else {
                    "Create or select a session"
                });
                return;
            };
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text(&session.title)
                    .text_size(19)
                    .font_semibold()
                    .w_fill();
                ui.text(&session.agent).muted();
                if ui.button("Fork").small().clicked() {
                    let title = format!("{} · fork", session.title);
                    self.dispatch(Action::Run(Call::Fork {
                        session: session.id.clone(),
                        title,
                    }));
                }
            });
            let (chat, request) = self.panel.show(ui, &session.id, self.view.access);
            if let Some(request) = request {
                self.dispatch(request);
            }
            let mut action = None;
            for approval in self.view.approvals.iter().take(5) {
                if let Some(call) = workspace_approval(ui, approval) {
                    action = Some(call);
                }
            }
            if !chat {
                if let Some(call) = action {
                    self.dispatch(Action::Run(call));
                }
                return;
            }
            ui.key(&session.id, |ui| {
                ui.scroll().fill().gap(18).children(|ui| {
                    for task in &self.view.history {
                        ui.key(&task.id, |ui| {
                            if let Some(call) = turn(ui, task, &session.agent) {
                                action = Some(call);
                            }
                        });
                    }
                });
            });
            if let Some(call) = action {
                self.dispatch(Action::Run(call));
            }
            ui.row().w_fill().gap(10).children(|ui| {
                let enter = ui
                    .text_input(&mut self.draft)
                    .placeholder("Message the agent")
                    .w_fill()
                    .submitted();
                if (ui.button("Send").primary().clicked() || enter) && !self.draft.trim().is_empty()
                {
                    let call = self.submission(session.id);
                    self.pending = Some(call.clone());
                    self.dispatch(Action::Run(call));
                }
            });
        });
    }
}
fn workspace_approval(ui: &mut Ui<'_>, approval: &Approval) -> Option<Call> {
    let mut action = None;
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(format!("File write: {}", approval.state))
            .font_semibold();
        if approval.state == "pending" {
            ui.text(&approval.details).selectable().w_fill();
            ui.row().gap(10).children(|ui| {
                for (label, allow) in [("Deny write", false), ("Approve write", true)] {
                    if ui.button(label).clicked() {
                        action = Some(Call::Decide {
                            id: approval.id.clone(),
                            allow,
                        });
                    }
                }
            });
        }
    });
    action
}

fn turn(ui: &mut Ui<'_>, task: &Task, agent: &str) -> Option<Call> {
    let mut action = None;

    let surface = ui.theme().background.mix(ui.theme().foreground, 0.05);
    ui.column()
        .p(14)
        .w_fill()
        .rounded(10)
        .bg(surface)
        .children(|ui| {
            ui.text(&task.prompt).selectable().w_fill();
        });
    ui.row().w_fill().gap(8).children(|ui| {
        ui.text(agent).font_semibold();
        ui.text(&task.state).muted().w_fill();
        if matches!(task.state.as_str(), "running" | "queued")
            && ui.button("Stop").small().clicked()
        {
            action = Some(Call::Cancel {
                id: task.id.clone(),
            });
        }
    });
    ui.text(&task.output).selectable().w_fill();
    if let Some(error) = &task.error {
        ui.text(error).w_fill();
    }
    if let (Some(id), Some(details)) = (&task.approval, &task.approval_details) {
        ui.text(details).selectable().w_fill();
        ui.row().gap(10).children(|ui| {
            for (label, allow) in [("Deny", false), ("Allow once", true)] {
                if ui.button(label).clicked() {
                    action = Some(Call::Decide {
                        id: id.clone(),
                        allow,
                    });
                }
            }
        });
    }

    action
}
impl App for Desktop {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(host) = self.host.take() {
            (self.actions, self.updates) = background::start(host, ui.waker());
        }
        while let Ok(update) = self.updates.try_recv() {
            match update {
                Update::Snapshot(view) => {
                    if view.active.as_ref().map(|s| &s.id)
                        != self.view.active.as_ref().map(|s| &s.id)
                    {
                        self.draft.clear();
                        self.pending = None;
                        self.panel = workspace::Panel::default();
                    }
                    self.agent = self.agent.min(view.agents.len().saturating_sub(1));
                    self.view = view;
                }
                Update::Workspace(op, reply) => self.panel.receive(op, reply),
                Update::Screen(id, text) => {
                    if self.panel.terminal == id {
                        self.panel.screen = text;
                    }
                }
                Update::Sent(prompt) => {
                    if self.draft == prompt {
                        self.draft.clear();
                        self.pending = None;
                    }
                }
                Update::Created => self.title.clear(),
                Update::Error(message) => self.error = message,
            }
        }
        let mut width = self.width;
        ui.resizable(&mut width)
            .min(200)
            .max(440)
            .first(|ui| self.sidebar(ui))
            .second(|ui| self.thread(ui));
        self.width = width;
    }
}
fn main() -> anyhow::Result<()> {
    let address = std::env::var("ASTER_URL").unwrap_or_else(|_| "http://127.0.0.1:8787".into());
    let token = std::env::var("ASTER_TOKEN")?;
    let host = match (
        std::env::var_os("ASTER_CA"),
        std::env::var_os("ASTER_IDENTITY"),
    ) {
        (Some(ca), Some(identity)) => Host::paired(
            &address,
            token,
            &std::fs::read(ca)?,
            &std::fs::read(identity)?,
        )?,
        (None, None) => Host::new(&address, token)?,
        _ => anyhow::bail!("configure ASTER_CA and ASTER_IDENTITY together"),
    };
    cpui::run(
        Options::new("Aster").size(1080, 740),
        Desktop::new(host, address),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_test::{Harness, Role, Setup};

    #[test]
    fn workspace_tabs_dispatch_session_scoped_requests() {
        use aster_protocol::{Capabilities, WorkspaceAction as Op};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.view.active = Some(Session {
            id: "remote".into(),
            title: "Workspace".into(),
            agent: "CLI".into(),
            archived: false,
        });
        app.view.access = Capabilities {
            files: true,
            write_files: true,
            git: true,
            terminal: true,
            ..Default::default()
        };
        let mut window = Harness::with(Setup::new().size(1080, 740), app);
        for name in ["Files", "Git", "Terminal", "New terminal"] {
            window.click(Role::Button, name);
            let Action::Run(Call::Workspace { session, action }) = actions.try_recv().unwrap()
            else {
                panic!()
            };
            assert_eq!(session, "remote");
            match name {
                "Files" => assert!(matches!(action,Op::List{path} if path==".")),
                "Git" => assert!(matches!(action, Op::GitStatus)),
                "Terminal" => assert!(matches!(action, Op::Terminals)),
                _ => assert!(matches!(action, Op::OpenTerminal { rows: 24, cols: 80 })),
            }
        }
    }

    #[test]
    fn file_editor_requests_save_and_dispatches_current_approval() {
        use aster_protocol::{Capabilities, FileEntry, Reply, WorkspaceAction as Op};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.view.active = Some(Session {
            id: "remote".into(),
            title: "Workspace".into(),
            agent: "CLI".into(),
            archived: false,
        });
        app.view.access = Capabilities {
            files: true,
            write_files: true,
            git: false,
            terminal: false,
            ..Default::default()
        };
        app.panel.receive(
            Op::List { path: ".".into() },
            Reply::Files(vec![FileEntry {
                name: "file.txt".into(),
                directory: false,
            }]),
        );
        let mut window = Harness::with(Setup::new().size(1080, 740), app);
        window.click(Role::Button, "Files");
        actions.try_recv().unwrap();
        window.click(Role::Button, "file.txt");
        let Action::Run(Call::Workspace { action, .. }) = actions.try_recv().unwrap() else {
            panic!()
        };
        window
            .app
            .panel
            .receive(action, Reply::Text("before\n".into()));
        window.frame();
        window.click(Role::Button, "Edit");
        let editor = window.only(Role::MultilineTextInput).center();
        window.click_at(editor);
        window.type_text("!");
        window.click(Role::Button, "Request save");
        let Action::Run(Call::Workspace { action, .. }) = actions.try_recv().unwrap() else {
            panic!()
        };
        let Op::Write {
            path,
            content,
            expected,
        } = action
        else {
            panic!()
        };
        assert_eq!(path, "./file.txt");
        assert_eq!(expected, "before\n");
        assert!(content.contains('!'));
        window.app.view.approvals = vec![Approval {
            id: "approval-1".into(),
            session: "remote".into(),
            kind: "file_write".into(),
            details: "{}".into(),
            state: "pending".into(),
            decision: None,
        }];
        window.frame();
        window.click(Role::Button, "Approve write");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Decide { id, allow: true })) if id == "approval-1"
        ));
    }

    #[test]
    fn theme_virtual_sessions_and_prompt_dispatch() {
        let url = "http://127.0.0.1:8787";
        let mut desktop = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        desktop.host = None;
        let (tx, mut actions) = mpsc::channel(4);
        desktop.actions = tx;
        desktop.view.agents.push("CLI".into());
        desktop.view.sessions = (0..10000)
            .map(|i| Session {
                id: i.to_string(),
                title: format!("Session {i}"),
                agent: "CLI".into(),
                archived: false,
            })
            .collect();
        desktop.view.active = Some(desktop.view.sessions[0].clone());
        desktop.draft = "test message".into();
        let mut window = Harness::with(Setup::new().size(1080, 740), desktop);
        window.click(Role::Button, "Dark");
        assert!(window.app.dark);
        assert!(window.find(Role::Button, "Session 9999").is_none());
        window.click(Role::Button, "Session 1");
        assert!(matches!(actions.try_recv(),Ok(Action::Select(id)) if id=="1"));
        window.resize(800, 600);
        window.click(Role::Button, "Send");
        assert!(
            matches!(actions.try_recv(),Ok(Action::Run(Call::Submit{session,prompt,..})) if session=="0" && prompt=="test message")
        );
    }
}
