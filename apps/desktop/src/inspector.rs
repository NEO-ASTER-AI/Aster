//! Session-scoped, single-row tools. Side-thread requests are separate from
//! the primary reply path so they never select a session or empty its draft.
use super::*;
use crate::{
    content::Document,
    design::{empty, panel, state},
    workspace::Tab,
};
use aster_protocol::{Artifact, ArtifactAction as Doc, BranchKind, Format, Revision};
mod artifacts;
mod side;
mod tasks;

pub(crate) struct Request {
    pub parent: String,
    id: Uuid,
    call: Call,
}
pub(crate) struct Response {
    parent: String,
    id: Uuid,
    value: Result<Answer, String>,
}

enum Answer {
    Child(String),
    Accepted,
    History(String, Vec<(Task, Document)>),
    Artifacts(Vec<Artifact>),
    Document(Revision, studio::Preview, bool),
}

impl Request {
    pub async fn execute(self, host: &Host) -> (Response, bool) {
        let Self { parent, id, call } = self;
        let changed = matches!(
            call,
            Call::Branch { .. }
                | Call::Submit { .. }
                | Call::Artifact {
                    action: Doc::Save { .. }
                }
        );
        let value = match host.call(call.clone()).await {
            Ok(reply) => match (call, reply) {
                (
                    Call::Branch {
                        kind: BranchKind::Side,
                        session,
                        ..
                    },
                    Reply::Session(s),
                ) if session == parent && s.id != parent => Ok(Answer::Child(s.id)),
                (Call::Submit { session, id, .. }, Reply::Task(task))
                    if task.session == session && task.id == id =>
                {
                    Ok(Answer::Accepted)
                }
                (Call::History { session }, Reply::History(tasks))
                    if tasks.iter().all(|t| t.session == session) =>
                {
                    Ok(Answer::History(
                        session,
                        tasks
                            .into_iter()
                            .map(|t| {
                                let output = Document::parse(&t.output);
                                (t, output)
                            })
                            .collect(),
                    ))
                }
                (
                    Call::Artifact {
                        action: Doc::List { .. },
                    },
                    Reply::Artifacts(mut docs),
                ) => {
                    docs.retain(|doc| doc.session == parent);
                    Ok(Answer::Artifacts(docs))
                }
                (Call::Artifact { action }, Reply::Revision(rev))
                    if rev.artifact.session == parent
                        && match action {
                            Doc::Read { ref id, .. } => rev.artifact.id == *id,
                            Doc::Save { .. } => true,
                            _ => false,
                        } =>
                {
                    let preview = studio::Preview::new(&rev);
                    Ok(Answer::Document(
                        rev,
                        preview,
                        matches!(action, Doc::Save { .. }),
                    ))
                }
                _ => Err("主机返回的内容与当前会话不匹配。".into()),
            },
            Err(e) => Err(connection::user_error(&e.to_string())),
        };
        (Response { parent, id, value }, changed)
    }
}

#[derive(Default)]
pub(crate) struct Shelf {
    parent: String,
    pending: Option<Uuid>,
    problem: String,
    pub drafts: BTreeMap<String, String>,
    child: String,
    agent: String,
    turns: Vec<(Task, Document)>,
    loaded_cursor: Option<i64>,
    artifacts: Option<Vec<Artifact>>,
    revision: Option<(Revision, studio::Preview)>,
    draft: Option<artifacts::Draft>,
    slide: usize,
    column: usize,
    anchor: String,
    raw: bool,
    dirty: bool,
    tab: Option<Tab>,
}

impl Shelf {
    pub fn has_drafts(&self) -> bool {
        self.drafts.values().any(|text| !text.is_empty())
            || self
                .draft
                .as_ref()
                .is_some_and(|draft| !draft.title.is_empty() || !draft.body.is_empty())
    }
    pub fn sync(&mut self, view: &View) {
        let parent = view.active.as_ref().map_or("", |s| s.id.as_str());
        if self.parent != parent {
            *self = Self {
                parent: parent.to_owned(),
                drafts: mem::take(&mut self.drafts),
                ..Self::default()
            };
        }
        if !view.role.can_run() {
            self.drafts.clear();
            self.child.clear();
            self.turns.clear();
            self.draft = None;
        }
    }
    pub fn invalidate_artifacts(&mut self) {
        self.dirty = true;
    }
    fn side_key(&self) -> String {
        if self.child.is_empty() {
            format!("new:{}", self.parent)
        } else {
            self.child.clone()
        }
    }
    fn choose_child(&mut self, id: String) {
        self.child = id;
        self.turns.clear();
        self.loaded_cursor = None;
        self.problem.clear();
    }
    pub fn receive(&mut self, reply: Response) {
        if self.parent != reply.parent || self.pending != Some(reply.id) {
            return;
        }
        self.pending = None;
        match reply.value {
            Err(s) => self.problem = s,
            Ok(Answer::Child(id)) => {
                self.drafts.remove(&self.side_key());
                self.choose_child(id);
            }
            Ok(Answer::Accepted) => {
                self.drafts.remove(&self.side_key());
                self.loaded_cursor = None;
            }
            Ok(Answer::History(id, turns)) if self.child == id => self.turns = turns,
            Ok(Answer::History(..)) => (),
            Ok(Answer::Artifacts(list)) => {
                if let Some((rev, _)) = self.revision.as_ref() {
                    if let Some(current) = list.iter().find(|a| a.id == rev.artifact.id) {
                        if current.version > rev.artifact.version {
                            self.dirty = true;
                        }
                    } else {
                        self.revision = None;
                    }
                }
                self.artifacts = Some(list);
            }
            Ok(Answer::Document(rev, preview, saved)) => {
                if saved {
                    self.draft = None;
                }
                if let Some(items) = self.artifacts.as_mut() {
                    items.retain(|doc| doc.id != rev.artifact.id);
                    items.insert(0, rev.artifact.clone());
                }
                if self.revision.as_ref().is_none_or(|(prev, _)| {
                    prev.artifact.id != rev.artifact.id
                        || prev.artifact.version != rev.artifact.version
                }) {
                    self.anchor.clear();
                    self.raw = false;
                    self.slide = 0;
                    self.column = 0;
                }
                self.revision = Some((rev, preview));
            }
        }
    }
}
impl Desktop {
    pub(crate) fn open_tab(&mut self, tab: Tab) {
        let Some(active) = self.view.active.as_ref() else {
            return;
        };
        self.browser.side = false;
        if matches!(tab, Tab::Tasks | Tab::Side | Tab::Artifacts) {
            self.shelf.tab = Some(tab);
        }
        if let Some(action) = self.panel.activate(tab, &active.id) {
            self.dispatch(action);
        }
    }
    pub(crate) fn toggle_inspector(&mut self) {
        let tab = if self.panel.chat() && !self.browser.side {
            self.shelf.tab.unwrap_or(Tab::Tasks)
        } else {
            Tab::Chat
        };
        self.open_tab(tab);
    }

    pub(crate) fn inspector_tabs(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let access = self.view.access;
        let width = ui.available_width();
        let tab = self.panel.tab();
        let mut chosen = None;
        let mut web = false;
        ui.row()
            .w_fill()
            .items_center()
            .gap(3)
            .p(4)
            .bg(t.background)
            .border(1, t.border)
            .rounded(11)
            .children(|ui| {
                for (id, name, symbol, enabled) in [
                    (Tab::Chat, "对话", I::ArrowLeft, true),
                    (Tab::Files, "文件", I::Folder, access.files),
                    (Tab::Git, "Git", I::GitBranch, access.git),
                    (Tab::Terminal, "终端", I::Terminal, access.terminal),
                    (Tab::Tasks, "任务", I::Layers, true),
                    (
                        Tab::Side,
                        "侧聊",
                        I::MessageSquare,
                        self.view.role.can_run(),
                    ),
                    (Tab::Artifacts, "产物", I::Files, true),
                ] {
                    if !enabled {
                        continue;
                    }
                    let active = tab == id && !self.browser.side;
                    let b = ui.button(name).small().icon(symbol).tooltip(name);
                    let b = if width < 275. || (width < 530. && !active) {
                        b.icon_only()
                    } else {
                        b
                    };
                    if (if active { b } else { b.ghost() }).clicked() {
                        chosen = Some(id)
                    }
                }
                if !self.split_active {
                    let b = ui.button("浏览器").small().icon(I::Globe).tooltip("浏览器");
                    let b = if width < 275. || (width < 530. && !self.browser.side) {
                        b.icon_only()
                    } else {
                        b
                    };
                    web = (if self.browser.side { b } else { b.ghost() }).clicked();
                }
            });
        if let Some(tab) = chosen {
            self.open_tab(tab);
        }
        if web {
            self.open_browser();
        }
    }

    fn inspect(&mut self, call: Call) {
        if self.shelf.pending.is_some() || self.offline {
            return;
        }
        let id = Uuid::new_v4();
        let request = Request {
            parent: self.shelf.parent.clone(),
            id,
            call,
        };
        if self
            .actions
            .try_send(Action::Inspect(Box::new(request)))
            .is_ok()
        {
            self.shelf.pending = Some(id);
            self.shelf.problem.clear();
        } else {
            self.shelf.problem = "请求队列繁忙，请稍后重试。".into();
        }
    }

    pub(crate) fn show_shelf(&mut self, ui: &mut Ui<'_>, session: &Session) -> bool {
        let tab = self.panel.tab();
        if !matches!(tab, Tab::Side | Tab::Tasks | Tab::Artifacts) {
            return false;
        }
        self.shelf.sync(&self.view);
        if tab == Tab::Side && !self.view.role.can_run() {
            self.panel.activate_chat();
            return true;
        }
        if !self.shelf.problem.is_empty() {
            let t = ui.theme();
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(&self.shelf.problem)
                    .text_sm()
                    .w_fill()
                    .line_clamp(3)
                    .text_color(t.danger);
                if icon(ui, "关闭面板提示", I::Close) {
                    self.shelf.problem.clear();
                }
            });
        }
        ui.key(tab as u8, |ui| match tab {
            Tab::Tasks => self.inspector_tasks(ui, session),
            Tab::Side => self.inspector_side(ui, session),
            Tab::Artifacts => self.inspector_artifacts(ui, session),
            _ => (),
        });
        true
    }
}
