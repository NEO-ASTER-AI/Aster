use super::background::Action;
use aster_protocol::{Call, Capabilities, Event, FileEntry, Reply, WorkspaceAction as Op};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::Ui;

// Owned by the network worker. Only the current terminal is decoded.
#[derive(Default)]
pub struct Screen {
    pub id: String,
    parser: vt100::Parser,
}
impl Screen {
    pub fn consume(&mut self, events: &[Event]) -> Option<String> {
        let mut changed = false;
        for event in events {
            if event.kind != "TerminalOutput" && event.kind != "TerminalClosed" {
                continue;
            }
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(&event.text) else {
                continue;
            };
            if payload["id"] != self.id {
                continue;
            }
            if event.kind == "TerminalClosed" {
                self.parser.process(b"\r\n[Terminal closed]");
                changed = true;
            } else if let Some(data) = payload["base64"].as_str()
                && let Ok(bytes) = STANDARD.decode(data)
            {
                self.parser.process(&bytes);
                changed = true;
            }
        }
        changed.then(|| self.parser.screen().contents())
    }
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
    #[default]
    Chat,
    Files,
    Git,
    Terminal,
}

struct Edit {
    path: String,
    original: String,
    draft: String,
}

#[derive(Default)]
pub struct Panel {
    tab: Tab,
    path: String,
    files: Vec<FileEntry>,
    preview: Option<String>,
    edit: Option<Edit>,
    notice: String,
    git: Option<String>,
    terminals: Vec<String>,
    pub terminal: String,
    pub screen: String,
    input: String,
}

impl Panel {
    pub fn receive(&mut self, op: Op, result: Reply) {
        match (op, result) {
            (Op::List { path }, Reply::Files(items)) => {
                self.path = path;
                self.files = items;
                self.preview = None;
                self.edit = None;
                self.notice.clear();
            }
            (Op::Read { .. }, Reply::Text(text)) => {
                self.preview = Some(text);
                self.edit = None;
                self.notice.clear();
            }
            (Op::Write { .. }, Reply::Approval(_)) => {
                self.edit = None;
                self.notice =
                    "Write is waiting for approval; reopen the file after completion.".into();
            }
            (_, Reply::Text(text)) => self.git = Some(text),
            (_, Reply::Terminals(ids)) => self.terminals = ids,
            (_, Reply::Terminal(id)) => {
                if !self.terminals.contains(&id) {
                    self.terminals.push(id.clone());
                }
                self.terminal = id;
                self.screen.clear();
                self.input.clear();
            }
            (Op::CloseTerminal { id }, Reply::Ok) => {
                self.terminals.retain(|item| item != &id);
                self.terminal.clear();
                self.screen.clear();
                self.input.clear();
            }
            _ => (),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        session: &str,
        access: Capabilities,
    ) -> (bool, Option<Action>) {
        if !access.files && !access.git && !access.terminal {
            return (true, None);
        }
        let mut operation = None;
        ui.row().w_fill().gap(8).children(|ui| {
            for (tab, label, enabled) in [
                (Tab::Chat, "Chat", true),
                (Tab::Files, "Files", access.files),
                (Tab::Git, "Git", access.git),
                (Tab::Terminal, "Terminal", access.terminal),
            ] {
                if !enabled {
                    continue;
                }
                let button = ui.button(label).small();
                if (if tab == self.tab {
                    button.primary()
                } else {
                    button.ghost()
                })
                .clicked()
                {
                    self.tab = tab;
                    operation = match tab {
                        Tab::Chat => None,
                        Tab::Files => Some(Op::List { path: ".".into() }),
                        Tab::Git => Some(Op::GitStatus),
                        Tab::Terminal => Some(Op::Terminals),
                    };
                }
            }
        });
        let mut attach = None;
        match self.tab {
            Tab::Chat => (),
            Tab::Files => self.files(ui, &mut operation, access.write_files),
            Tab::Git => self.git(ui, &mut operation),
            Tab::Terminal => self.terminal(ui, &mut operation, &mut attach),
        }
        let action = if let Some(id) = attach {
            Some(Action::Attach(id))
        } else {
            operation.map(|action| {
                Action::Run(Call::Workspace {
                    session: session.into(),
                    action,
                })
            })
        };
        (self.tab == Tab::Chat, action)
    }
    fn files(&mut self, ui: &mut Ui<'_>, op: &mut Option<Op>, write: bool) {
        ui.row().gap(8).children(|ui| {
            if ui.button("Back").small().clicked() {
                if self.preview.is_some() {
                    self.preview = None;
                    self.edit = None;
                    self.path = self
                        .path
                        .rsplit_once('/')
                        .map_or(".", |(dir, _)| dir)
                        .into();
                } else {
                    let parent = self.path.rsplit_once('/').map_or(".", |(dir, _)| dir);
                    *op = Some(Op::List {
                        path: parent.into(),
                    });
                }
            }
            ui.text(&self.path).muted();
        });
        if !self.notice.is_empty() {
            ui.text(&self.notice).w_fill();
        }
        if self.edit.is_some() {
            let mut save = false;
            let mut cancel = false;
            if let Some(edit) = &mut self.edit {
                ui.textarea(&mut edit.draft).multiline(16).mono().w_fill();
                ui.row().gap(8).children(|ui| {
                    if ui.button("Cancel").small().clicked() {
                        cancel = true;
                    }
                    if ui.button("Request save").primary().small().clicked() {
                        save = true;
                    }
                });
            }
            if cancel {
                self.edit = None;
            } else if save {
                let edit = self.edit.take().unwrap();
                *op = Some(Op::Write {
                    path: edit.path,
                    content: edit.draft,
                    expected: edit.original,
                });
            }
            return;
        }
        if let Some(text) = &self.preview {
            let text = text.clone();
            if write && ui.button("Edit").small().clicked() {
                self.edit = Some(Edit {
                    path: self.path.clone(),
                    original: text.clone(),
                    draft: text,
                });
            }
            code(ui, self.preview.as_ref().unwrap());
            return;
        }
        ui.list(self.files.len())
            .row_height(32)
            .fill()
            .show(|ui, i| {
                let entry = &self.files[i];
                let label = if entry.directory {
                    format!("{}/", entry.name)
                } else {
                    entry.name.clone()
                };
                if ui.button(label).ghost().small().clicked() {
                    let path = format!("{}/{}", self.path, entry.name);
                    if entry.directory {
                        *op = Some(Op::List { path });
                    } else {
                        self.path = path.clone();
                        *op = Some(Op::Read { path });
                    }
                }
            });
    }
    fn git(&self, ui: &mut Ui<'_>, op: &mut Option<Op>) {
        ui.row().gap(6).children(|ui| {
            for (name, query) in [
                ("Status", Op::GitStatus),
                ("Diff", Op::GitDiff { staged: false }),
                ("Staged", Op::GitDiff { staged: true }),
                ("Branches", Op::GitBranches),
                ("Worktrees", Op::Worktrees),
            ] {
                if ui.button(name).small().clicked() {
                    *op = Some(query);
                }
            }
        });
        if let Some(text) = &self.git {
            code(ui, if text.is_empty() { "No output" } else { text });
        }
    }
    fn terminal(&mut self, ui: &mut Ui<'_>, op: &mut Option<Op>, attach: &mut Option<String>) {
        ui.row().gap(6).children(|ui| {
            if ui.button("New terminal").small().clicked() {
                *op = Some(Op::OpenTerminal { rows: 24, cols: 80 });
            }
            for id in &self.terminals {
                let button = ui.button(id.chars().take(6).collect::<String>()).small();
                if (if id == &self.terminal {
                    button.primary()
                } else {
                    button.ghost()
                })
                .clicked()
                {
                    *attach = Some(id.clone());
                }
            }
        });
        if self.terminal.is_empty() {
            return;
        }
        code(ui, &self.screen);
        let id = self.terminal.clone();
        ui.row().w_fill().gap(6).children(|ui| {
            let send = ui
                .text_input(&mut self.input)
                .placeholder("Command")
                .w_fill()
                .submitted();
            if ui.button("Enter").clicked() || send {
                let data = format!("{}\r", self.input);
                self.input.clear();
                *op = Some(Op::Input { id, data });
            } else if ui.button("Ctrl+C").clicked() {
                *op = Some(Op::Input {
                    id,
                    data: "\x03".into(),
                });
            } else if ui.button("Close").clicked() {
                *op = Some(Op::CloseTerminal { id });
            }
        });
    }
}
fn code(ui: &mut Ui<'_>, text: &str) {
    ui.scroll().fill().children(|ui| {
        ui.text(text).mono().selectable().w_fill();
    });
}
