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

enum SideCommand {
    Open,
    Empty,
    Send(String),
}

pub(crate) fn is_side_command(input: &str) -> bool {
    parse_side_command(input).is_some()
}

fn parse_side_command(input: &str) -> Option<SideCommand> {
    let trimmed = input.trim_start();
    let (open_only, rest) = match trimmed.strip_prefix("/side") {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix("/btw")?),
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let content = rest.trim();
    if content.is_empty() {
        Some(if open_only {
            SideCommand::Open
        } else {
            SideCommand::Empty
        })
    } else {
        Some(SideCommand::Send(content.to_owned()))
    }
}

fn side_title(prompt: &str) -> String {
    format!(
        "侧聊 · {}",
        prompt
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(48)
            .collect::<String>()
    )
}

pub(crate) struct Request {
    pub parent: String,
    pub(crate) id: Uuid,
    pub(crate) call: Call,
}
pub(crate) struct Response {
    parent: String,
    id: Uuid,
    value: Result<Answer, String>,
}

enum Answer {
    Child(String),
    Accepted,
    Rebound(Session, String),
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
                | Call::SetSideAgent { .. }
                | Call::Submit { .. }
                | Call::SubmitWithOptions { .. }
                | Call::Artifact {
                    action: Doc::Save { .. }
                }
        );
        let value = match host.call(call.clone()).await {
            Ok(reply) => Self::accept(&parent, call, reply),
            Err(e) => Err(connection::user_error(&e.to_string())),
        };
        (Response { parent, id, value }, changed)
    }

    fn accept(parent: &str, call: Call, reply: Reply) -> Result<Answer, String> {
        match (call, reply) {
            (
                Call::Branch {
                    kind: BranchKind::Side,
                    session,
                    ..
                },
                Reply::Session(s),
            ) if session == parent && s.id != parent => Ok(Answer::Child(s.id)),
            (
                Call::SetSideAgent {
                    session,
                    agent,
                    expected_agent,
                },
                Reply::Session(s),
            ) if s.id == session && s.agent == agent && s.id != parent => {
                Ok(Answer::Rebound(s, expected_agent))
            }
            (Call::Submit { session, id, .. }, Reply::Task(task))
                if task.session == session && task.id == id =>
            {
                Ok(Answer::Accepted)
            }
            (Call::SubmitWithOptions { session, id, .. }, Reply::Task(task))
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
        }
    }
}

#[derive(Default)]
pub(crate) struct Shelf {
    parent: String,
    pending: Option<Uuid>,
    problem: String,
    pub drafts: BTreeMap<String, String>,
    previous_agents: BTreeMap<String, String>,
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
                previous_agents: mem::take(&mut self.previous_agents),
                ..Self::default()
            };
        }
        if !view.role.can_run() {
            self.drafts.clear();
            self.child.clear();
            self.turns.clear();
            self.draft = None;
            self.previous_agents.clear();
        }
    }
    pub fn invalidate_artifacts(&mut self) {
        self.dirty = true;
    }
    fn new_side_key(&self) -> String {
        format!("new:{}", self.parent)
    }
    fn side_key(&self) -> String {
        if self.child.is_empty() {
            self.new_side_key()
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
    pub fn receive(&mut self, reply: Response) -> Option<(String, String)> {
        if self.parent != reply.parent || self.pending != Some(reply.id) {
            return None;
        }
        self.pending = None;
        match reply.value {
            Err(s) => {
                self.problem = s;
                None
            }
            Ok(Answer::Child(id)) => {
                self.drafts.remove(&self.new_side_key());
                self.choose_child(id);
                None
            }
            Ok(Answer::Accepted) => {
                self.drafts.remove(&self.side_key());
                self.loaded_cursor = None;
                None
            }
            Ok(Answer::Rebound(session, previous)) if self.child == session.id => {
                self.problem.clear();
                if previous != session.agent {
                    self.previous_agents.insert(session.id.clone(), previous);
                } else {
                    self.previous_agents.remove(&session.id);
                }
                Some((session.id, session.agent))
            }
            Ok(Answer::Rebound(..)) => None,
            Ok(Answer::History(id, turns)) if self.child == id => {
                self.turns = turns;
                None
            }
            Ok(Answer::History(..)) => None,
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
                None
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
                None
            }
        }
    }
    pub(crate) fn previous_agent(&self, child: &str) -> Option<&str> {
        self.previous_agents.get(child).map(String::as_str)
    }
}
#[cfg(test)]
pub(crate) fn error_response(parent: &str, id: Uuid, message: &str) -> Response {
    Response {
        parent: parent.to_owned(),
        id,
        value: Err(message.to_owned()),
    }
}

#[cfg(test)]
pub(crate) fn rebound_response(
    parent: &str,
    id: Uuid,
    session: Session,
    previous: &str,
) -> Response {
    Response {
        parent: parent.to_owned(),
        id,
        value: Ok(Answer::Rebound(session, previous.to_owned())),
    }
}

#[cfg(test)]
impl Shelf {
    pub(crate) fn queue_pending(&mut self, id: Uuid) {
        self.pending = Some(id);
    }
    pub(crate) fn receive_error(&mut self, message: &str) {
        let id = self.pending.expect("pending side request");
        let _ = self.receive(Response {
            parent: self.parent.clone(),
            id,
            value: Err(message.into()),
        });
    }
    pub(crate) fn receive_child(&mut self, child: &str) {
        let id = self.pending.expect("pending side request");
        let _ = self.receive(Response {
            parent: self.parent.clone(),
            id,
            value: Ok(Answer::Child(child.into())),
        });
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

    fn inspect(&mut self, call: Call) -> bool {
        self.shelf.sync(&self.view);
        if self.shelf.pending.is_some() || self.offline {
            return false;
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
            true
        } else {
            self.shelf.problem = "请求队列繁忙，请稍后重试。".into();
            false
        }
    }

    pub(crate) fn handle_side_slash(&mut self, session: &Session) -> bool {
        let Some(command) = parse_side_command(&self.draft) else {
            return false;
        };
        if !self.view.role.can_run()
            || session.archived
            || session.agent.is_empty()
            || self.offline
            || !self.view.workspace_available(session)
        {
            return true;
        }
        self.shelf.sync(&self.view);
        if self.shelf.pending.is_some() {
            return true;
        }
        match command {
            SideCommand::Open => {
                self.open_tab(Tab::Side);
                self.shelf.choose_child(String::new());
                self.draft.clear();
                self.error.clear();
            }
            SideCommand::Empty => {
                self.error = "侧聊命令需要内容。".into();
            }
            SideCommand::Send(content) => {
                if content.len() > 65536 {
                    self.error = "侧聊内容超过 64 KiB，请缩短后发送。".into();
                    return true;
                }
                let key = self.shelf.new_side_key();
                let existing = self.shelf.drafts.get(&key).cloned().unwrap_or_default();
                if !existing.trim().is_empty() && existing.trim() != content {
                    self.open_tab(Tab::Side);
                    self.shelf.choose_child(String::new());
                    self.error = "侧聊已有未发送草稿，请先发送或清空后再试。".into();
                    return true;
                }
                if existing.trim().is_empty() {
                    self.shelf.drafts.insert(key, content.clone());
                }
                let call = Call::Branch {
                    session: session.id.clone(),
                    agent: session.agent.clone(),
                    title: side_title(&content),
                    kind: BranchKind::Side,
                    prompt: Some(content),
                };
                if self.inspect(call) {
                    self.open_tab(Tab::Side);
                    self.shelf.choose_child(String::new());
                    self.draft.clear();
                    self.error.clear();
                    self.notice.clear();
                } else {
                    self.error = "侧聊请求尚未派发，请检查连接并稍后重试；输入内容已保留。".into();
                }
            }
        }
        true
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

    #[cfg(test)]
    pub(crate) fn select_side_child(&mut self, child: &str) {
        self.shelf.sync(&self.view);
        self.shelf.choose_child(child.to_owned());
        self.shelf.loaded_cursor = Some(self.view.cursor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(session: &str, id: &str) -> Task {
        Task {
            id: id.into(),
            steerable: false,
            steering: Vec::new(),
            questions: Vec::new(),
            progress: Default::default(),
            session: session.into(),
            prompt: "prompt".into(),
            output: String::new(),
            state: "queued".into(),
            error: None,
            approval: None,
            approval_details: None,
            decision: None,
            files: Vec::new(),
            memories: Vec::new(),
        }
    }

    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: "cli".into(),
            archived: false,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn side_command_prefixes_are_not_silent_aliases() {
        assert!(is_side_command("/side"));
        assert!(is_side_command(" /btw details"));
        assert!(!is_side_command("/sidebar"));
        assert!(!is_side_command("/btwfoo"));
        assert!(!is_side_command("ordinary /side text"));
    }

    #[test]
    fn request_checks_submit_with_options_and_side_branch_replies() {
        let call = Call::SubmitWithOptions {
            session: "side".into(),
            id: "task-1".into(),
            prompt: "hello".into(),
            files: Vec::new(),
            memories: Vec::new(),
            options: aster_protocol::TurnOptions {
                model: Some("demo".into()),
                reasoning_effort: Some("high".into()),
            },
        };
        assert!(matches!(
            Request::accept("main", call.clone(), Reply::Task(task("side", "task-1"))),
            Ok(Answer::Accepted)
        ));
        assert!(
            Request::accept("main", call.clone(), Reply::Task(task("other", "task-1"))).is_err()
        );
        assert!(Request::accept("main", call, Reply::Task(task("side", "other"))).is_err());
        assert!(matches!(
            Request::accept(
                "main",
                Call::SubmitWithOptions {
                    session: "side".into(),
                    id: "task-2".into(),
                    prompt: "hello".into(),
                    files: Vec::new(),
                    memories: Vec::new(),
                    options: Default::default(),
                },
                Reply::Task(task("side", "task-2"))
            ),
            Ok(Answer::Accepted)
        ));
        let branch = Call::Branch {
            session: "main".into(),
            agent: "cli".into(),
            title: "侧聊".into(),
            kind: BranchKind::Side,
            prompt: Some("hello".into()),
        };
        assert!(matches!(
            Request::accept("main", branch.clone(), Reply::Session(session("side"))),
            Ok(Answer::Child(id)) if id == "side"
        ));
        assert!(Request::accept("main", branch.clone(), Reply::Session(session("main"))).is_err());
        assert!(Request::accept("main", branch, Reply::Ok).is_err());
    }

    #[test]
    fn side_branch_reply_clears_new_draft_and_preserves_child_draft() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf.child = "old-side".into();
        shelf
            .drafts
            .insert("new:main".into(), "new side draft".into());
        shelf
            .drafts
            .insert("old-side".into(), "old side draft".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Ok(Answer::Child("new-side".into())),
        });
        assert_eq!(shelf.child, "new-side");
        assert!(!shelf.drafts.contains_key("new:main"));
        assert_eq!(
            shelf.drafts.get("old-side").map(String::as_str),
            Some("old side draft")
        );
    }

    #[test]
    fn side_branch_error_preserves_new_draft_for_retry() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf
            .drafts
            .insert("new:main".into(), "side question".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Err("server failed".into()),
        });
        assert_eq!(shelf.problem, "server failed");
        assert_eq!(
            shelf.drafts.get("new:main").map(String::as_str),
            Some("side question")
        );
    }

    #[test]
    fn side_panel_branch_reply_clears_its_own_draft() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf
            .drafts
            .insert("new:main".into(), "side question".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let _ = shelf.receive(Response {
            parent: "main".into(),
            id,
            value: Ok(Answer::Child("new-side".into())),
        });
        assert_eq!(shelf.child, "new-side");
        assert!(!shelf.drafts.contains_key("new:main"));
    }
}

#[cfg(test)]
mod side_rebind_tests {
    use super::*;

    fn session(id: &str, agent: &str) -> Session {
        Session {
            id: id.into(),
            title: id.into(),
            agent: agent.into(),
            archived: false,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn request_checks_side_agent_rebind_replies() {
        let call = Call::SetSideAgent {
            session: "side".into(),
            agent: "new".into(),
            expected_agent: "old".into(),
        };
        assert!(matches!(
            Request::accept("main", call.clone(), Reply::Session(session("side", "new"))),
            Ok(Answer::Rebound(s, previous)) if s.agent == "new" && previous == "old"
        ));
        assert!(
            Request::accept(
                "main",
                call.clone(),
                Reply::Session(session("other", "new"))
            )
            .is_err()
        );
        assert!(
            Request::accept("main", call.clone(), Reply::Session(session("side", "old"))).is_err()
        );
        assert!(
            Request::accept("side", call.clone(), Reply::Session(session("side", "new"))).is_err()
        );
        assert!(Request::accept("main", call, Reply::Ok).is_err());
    }

    #[test]
    fn shelf_rebound_keeps_draft_and_history_and_tracks_previous_agent() {
        let mut shelf = Shelf::default();
        let view = View {
            active: Some(session("main", "cli")),
            ..Default::default()
        };
        shelf.sync(&view);
        shelf.choose_child("side".into());
        shelf.drafts.insert("side".into(), "keep draft".into());
        shelf
            .drafts
            .insert("new:main".into(), "keep new draft".into());
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let changed = shelf.receive(rebound_response("main", id, session("side", "new"), "old"));
        assert_eq!(changed, Some(("side".into(), "new".into())));
        assert_eq!(shelf.child, "side");
        assert_eq!(
            shelf.drafts.get("side").map(String::as_str),
            Some("keep draft")
        );
        assert_eq!(
            shelf.drafts.get("new:main").map(String::as_str),
            Some("keep new draft")
        );
        assert_eq!(shelf.previous_agent("side"), Some("old"));
        // A stale reply for another child is ignored.
        let id = Uuid::new_v4();
        shelf.pending = Some(id);
        let changed = shelf.receive(rebound_response(
            "main",
            id,
            session("other", "third"),
            "old",
        ));
        assert_eq!(changed, None);
        assert_eq!(shelf.previous_agent("other"), None);
        shelf.sync(&View {
            role: crate::Role::Viewer,
            active: Some(session("main", "cli")),
            ..Default::default()
        });
        assert_eq!(shelf.previous_agent("side"), None);
    }
}
