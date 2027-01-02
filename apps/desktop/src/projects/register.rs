//! Persisting a directory is a host administration action. An SSH tunnel
//! looks like loopback, so only a server started here gets a local picker.
use super::*;
use aster_protocol::{RepoAction, RepoCandidate, RepoCloneKind, RepoReply};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegSource {
    #[default]
    Local,
    Github,
}

#[derive(Default)]
pub struct Registration {
    id: String,
    title: String,
    root: String,
    agents: BTreeSet<String>,
    pending: bool,
    direct: bool,
    error: String,
    source: RegSource,
    repo_url: String,
    search_query: String,
    searching: bool,
    search_note: String,
    candidates: Vec<RepoCandidate>,
    clone_parent: String,
    clone_id: String,
    clone_kind: RepoCloneKind,
    clone_message: String,
    clone_register_sent: bool,
    last_clone_poll: Option<Instant>,
    search_dirty: bool,
    last_search_edit: Option<Instant>,
}

fn short_repo_name(input: &str) -> String {
    let s = input.trim().trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let last = s.rsplit(['/', ':']).next().unwrap_or_default().trim();
    last.chars().take(100).collect()
}

fn target_preview(parent: &str, url: &str) -> String {
    let parent = parent.trim().trim_end_matches(['/', '\\']);
    let name = short_repo_name(url);
    if parent.is_empty() || name.is_empty() {
        return String::new();
    }
    format!("{parent}/{name}")
}

impl Registration {
    fn folder_name(root: &str) -> &str {
        root.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
    }
    fn path(&mut self, root: String) {
        if self.title.is_empty() || self.title == Self::folder_name(&self.root) {
            self.title = Self::folder_name(&root).to_owned();
        }
        self.root = root;
        self.error.clear();
    }
    fn set_repo_url(&mut self, value: String) {
        let old_default = short_repo_name(&self.repo_url);
        if self.title.is_empty() || self.title == old_default {
            self.title = short_repo_name(&value);
        }
        self.repo_url = value;
        self.clone_kind = RepoCloneKind::Idle;
        self.clone_register_sent = false;
        self.root.clear();
        self.error.clear();
    }
    fn set_clone_parent(&mut self, value: String) {
        self.clone_parent = value;
        self.clone_kind = RepoCloneKind::Idle;
        self.clone_register_sent = false;
        self.root.clear();
        self.error.clear();
    }
    fn busy(&self) -> bool {
        self.pending || self.clone_kind == RepoCloneKind::Running
    }
    fn title_valid(&self) -> bool {
        !self.title.trim().is_empty()
            && self.title.trim().len() <= 128
            && !self.title.chars().any(char::is_control)
            && !self.agents.is_empty()
    }
    fn allowed(&self) -> bool {
        !self.busy()
            && self.source == RegSource::Local
            && !self.root.trim().is_empty()
            && self.title_valid()
    }
    fn github_allowed(&self) -> bool {
        !self.busy()
            && self.source == RegSource::Github
            && self.title_valid()
            && if self.clone_kind == RepoCloneKind::Cloned && !self.root.is_empty() {
                true
            } else {
                !self.repo_url.trim().is_empty()
                    && self.repo_url.trim().len() <= 300
                    && !self.clone_parent.trim().is_empty()
            }
    }
    pub fn failed(&mut self, id: &str) {
        if self.id != id {
            return;
        }
        self.pending = false;
        self.error =
            "主机未能登记目录。请检查目录是否已登记、路径是否可用，以及所选 Agent 是否有权访问。"
                .into();
    }
}

impl Desktop {
    pub(crate) fn can_register(&self) -> bool {
        self.view.project_registration
            && self.view.role == Role::Admin
            && !self.offline
            && !self.view.agents.is_empty()
    }
    pub(crate) fn local_picker(&self) -> bool {
        self.managed_address.as_deref() == Some(&self.address)
    }
    pub(crate) fn open_registration(&mut self, ui: &mut Ui<'_>) {
        if !self.can_register() {
            return;
        }
        if self.local_picker() {
            if !self.registration.busy() {
                self.choose_open_folder(ui);
            }
        } else {
            self.open_registration_with_source(ui, RegSource::Local);
        }
    }
    pub(crate) fn open_github_registration(&mut self, ui: &mut Ui<'_>) {
        self.open_registration_with_source(ui, RegSource::Github);
    }
    pub(crate) fn open_registration_with_source(&mut self, ui: &mut Ui<'_>, source: RegSource) {
        if !self.can_register() || self.registration.busy() {
            return;
        }
        let was_open = ui.is_dialog_open(("register-project", self.pane));
        if self.registration.id.is_empty() {
            self.registration = Registration {
                id: format!("project-{}", Uuid::new_v4().simple()),
                agents: self.view.agents.iter().cloned().collect(),
                source,
                ..Default::default()
            };
        }
        self.registration.source = source;
        if self.registration.source == RegSource::Github
            && !was_open
            && self.registration.candidates.is_empty()
            && !self.registration.searching
        {
            self.registration.searching = true;
            self.run(Call::Repo {
                action: RepoAction::Search {
                    query: self.registration.search_query.trim().to_owned(),
                },
            });
        }
        ui.open_dialog(("register-project", self.pane));
    }
    fn choose_open_folder(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            ("open-project-folder", self.pane, &self.address),
            cpui::FileDialog::open_folder().title("打开项目"),
        );
    }
    fn choose_folder(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            ("project-folder", self.pane, &self.address),
            cpui::FileDialog::open_folder().title("选择项目目录"),
        );
    }
    fn choose_clone_parent(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            ("clone-parent-folder", self.pane, &self.address),
            cpui::FileDialog::open_folder().title("选择仓库保存父目录"),
        );
    }

    pub(crate) fn registration_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("register-project", self.pane);
        if !self.can_register() {
            if self.view.role != Role::Admin {
                self.registration = Default::default();
            }
            if ui.is_dialog_open(key) {
                ui.close_dialog(key);
            }
            return;
        }
        let local = self.local_picker();
        if local
            && let Some([path]) =
                ui.file_dialog_result(("open-project-folder", self.pane, &self.address))
        {
            self.register_picked_folder(path.clone());
        }
        if local
            && let Some([path]) =
                ui.file_dialog_result(("project-folder", self.pane, &self.address))
        {
            if let Some(value) = path.to_str() {
                self.registration.path(value.to_owned());
            } else {
                self.registration.error = "请选择名称为 UTF-8 的目录。".into();
            }
        }
        if local
            && let Some([path]) =
                ui.file_dialog_result(("clone-parent-folder", self.pane, &self.address))
        {
            if let Some(value) = path.to_str() {
                self.registration.set_clone_parent(value.to_owned());
            } else {
                self.registration.error = "请选择名称为 UTF-8 的目录。".into();
            }
        }

        let mut outgoing: Vec<Call> = Vec::new();
        // Poll active clone job while dialog is visible.
        if self.registration.clone_kind == RepoCloneKind::Running {
            ui.request_repaint_after(Duration::from_millis(500));
            let due = self
                .registration
                .last_clone_poll
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(800));
            if due {
                self.registration.last_clone_poll = Some(Instant::now());
                outgoing.push(Call::Repo {
                    action: RepoAction::CloneStatus {
                        id: Some(self.registration.clone_id.clone()),
                    },
                });
            }
        }

        let mut browse_root = false;
        let mut browse_parent = false;
        let host_label = self.host_name().to_owned();
        let agents = self.view.agents.clone();
        let t = ui.theme();
        if self.registration.search_dirty && !self.registration.busy() {
            ui.request_repaint_after(Duration::from_millis(80));
            let due = self
                .registration
                .last_search_edit
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(300));
            if due {
                self.registration.search_dirty = false;
                self.registration.last_search_edit = None;
                self.registration.searching = true;
                outgoing.push(Call::Repo {
                    action: RepoAction::Search {
                        query: self.registration.search_query.trim().to_owned(),
                    },
                });
            }
        }
        ui.dialog(key).title("打开项目目录").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            ui.text(format!("目标主机 · {host_label}")).muted().text_sm().w_fill().truncate();
            self.registration.agents = agents.iter().cloned().collect();

            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let form = &mut self.registration;
                let mut local_tab = ui.button("本地目录").small().w_fill().disabled(form.busy());
                local_tab = if form.source == RegSource::Local {
                    local_tab.primary()
                } else {
                    local_tab.ghost()
                };
                if local_tab.clicked() {
                    form.source = RegSource::Local;
                    form.error.clear();
                }
                let mut github_tab = ui.button("GitHub 拉取").small().w_fill().disabled(form.busy());
                github_tab = if form.source == RegSource::Github {
                    github_tab.primary()
                } else {
                    github_tab.ghost()
                };
                if github_tab.clicked() {
                    let first_visit = form.source != RegSource::Github;
                    form.source = RegSource::Github;
                    form.error.clear();
                    if first_visit && form.candidates.is_empty() && !form.searching {
                        form.searching = true;
                        outgoing.push(Call::Repo {
                            action: RepoAction::Search {
                                query: form.search_query.trim().to_owned(),
                            },
                        });
                    }
                }
            });
            let form = &mut self.registration;
            ui.column().w_fill().gap(8).disabled(form.busy()).children(|ui| {
                if form.source == RegSource::Local {
                    label(ui, if local { "本机目录" } else { "主机上的绝对路径" });
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        let mut path = form.root.clone();
                        if ui.text_input(&mut path).w_fill().placeholder("输入项目目录的完整路径").changed() {
                            form.path(path);
                        }
                        if local && icon(ui, "选择目录", I::FolderOpen) { browse_root = true; }
                    });
                } else {
                    label(ui, "GitHub 仓库（搜索或直接填写地址）");
                    let response = ui.text_input(&mut form.search_query).w_fill().placeholder("输入关键词自动搜索，留空列出自己的仓库").response();
                    if response.changed() {
                        form.search_dirty = true;
                        form.last_search_edit = Some(Instant::now());
                    }
                    if response.submitted() {
                        form.search_dirty = false;
                        form.last_search_edit = None;
                        form.searching = true;
                        outgoing.push(Call::Repo {
                            action: RepoAction::Search { query: form.search_query.trim().to_owned() },
                        });
                    }
                    let candidates = form.candidates.clone();
                    ui.scroll().max_h(140).w_fill().children(|ui| {
                        if form.searching {
                            ui.text("正在查询 GitHub 仓库…").text_sm().muted().w_fill();
                        } else if candidates.is_empty() {
                            let note = if form.search_note.is_empty() {
                                "暂无候选仓库，可直接在下方输入 owner/repo 或仓库地址。".to_owned()
                            } else {
                                form.search_note.clone()
                            };
                            ui.text(note).text_sm().muted().w_fill();
                        } else {
                            for item in candidates {
                                let label_text = if item.private {
                                    format!("{} · 私有", item.full_name)
                                } else {
                                    item.full_name.clone()
                                };
                                let btn = ui.button(&label_text).small().outline().tooltip(item.description.as_str());
                                if btn.clicked() {
                                    form.set_repo_url(item.url.clone());
                                }
                            }
                        }
                    });
                    label(ui, "仓库地址（owner/repo 或 GitHub URL）");
                    if ui.text_input(&mut form.repo_url).w_fill().placeholder("owner/repo 或 https://github.com/owner/repo").changed() {
                        let value = form.repo_url.clone();
                        form.set_repo_url(value);
                    }
                    label(ui, if local { "本地保存父目录（仓库将存为其子目录）" } else { "主机上的保存父目录绝对路径" });
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        if ui.text_input(&mut form.clone_parent).w_fill().placeholder("选择或输入已存在的目录路径").changed() {
                            let value = form.clone_parent.clone();
                            form.set_clone_parent(value);
                        }
                        if local && icon(ui, "选择保存父目录", I::FolderOpen) { browse_parent = true; }
                    });
                    let preview = target_preview(&form.clone_parent, &form.repo_url);
                    if !preview.is_empty() {
                        ui.text(format!("拉取目标目录：{preview}")).text_sm().muted().w_fill();
                    }
                    if form.clone_kind == RepoCloneKind::Running {
                        ui.text(form.clone_message.clone()).text_sm().w_fill();
                    }
                }

                label(ui, "项目名称");
                ui.text_input(&mut form.title).w_fill().placeholder("在侧栏显示的名称");
                if !form.error.is_empty() {
                    ui.text(&form.error).text_sm().text_color(t.danger).w_fill();
                }
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if form.clone_kind == RepoCloneKind::Running
                        && ui.button("取消拉取").danger().clicked()
                    {
                        outgoing.push(Call::Repo { action: RepoAction::CloneCancel });
                        form.clone_kind = RepoCloneKind::Cancelled;
                        form.clone_message.clear();
                    }
                    if ui.button("取消").ghost().clicked() {
                        if form.clone_kind == RepoCloneKind::Running {
                            outgoing.push(Call::Repo { action: RepoAction::CloneCancel });
                        }
                        *form = Default::default();
                        ui.close_dialog(key);
                    }
                    if form.source == RegSource::Local {
                        if ui.button(if form.pending { "正在打开…" } else { "打开项目" })
                            .primary().disabled(!form.allowed()).clicked() {
                            outgoing.push(Call::RegisterProject {
                                id: form.id.clone(), title: form.title.trim().into(),
                                root: form.root.clone(), agents: form.agents.iter().cloned().collect(),
                            });
                            form.pending = true;
                            form.error.clear();
                        }
                    } else {
                        let label_text = if form.clone_kind == RepoCloneKind::Cloned {
                            "登记并打开"
                        } else if form.clone_kind == RepoCloneKind::Running {
                            "正在拉取…"
                        } else {
                            "拉取并打开"
                        };
                        if ui.button(label_text).primary().disabled(!form.github_allowed()).clicked() {
                            if form.clone_kind == RepoCloneKind::Cloned && !form.root.is_empty() {
                                outgoing.push(Call::RegisterProject {
                                    id: form.id.clone(),
                                    title: form.title.trim().into(),
                                    root: form.root.clone(),
                                    agents: form.agents.iter().cloned().collect(),
                                });
                                form.pending = true;
                            } else {
                                form.clone_id = form.id.clone();
                                form.clone_kind = RepoCloneKind::Running;
                                form.clone_message = "正在启动仓库拉取…".into();
                                form.clone_register_sent = false;
                                form.last_clone_poll = Some(Instant::now());
                                outgoing.push(Call::Repo {
                                    action: RepoAction::CloneStart {
                                        id: form.clone_id.clone(),
                                        url: form.repo_url.trim().to_owned(),
                                        parent_dir: form.clone_parent.trim().to_owned(),
                                    },
                                });
                            }
                            form.error.clear();
                        }
                    }
                });
            });
        });
        if browse_root {
            self.choose_folder(ui);
        }
        if browse_parent {
            self.choose_clone_parent(ui);
        }
        if ui.dialog_dismissed(key) {
            if self.registration.clone_kind == RepoCloneKind::Running {
                self.run(Call::Repo {
                    action: RepoAction::CloneCancel,
                });
            }
            self.registration = Default::default();
            ui.close_dialog(key);
        }
        for call in outgoing {
            if self.actions.try_send(Action::Run(call)).is_err() {
                self.registration.pending = false;
                if self.registration.clone_kind == RepoCloneKind::Running {
                    self.registration.clone_kind = RepoCloneKind::Failed;
                }
                self.registration.error = "主机请求队列繁忙，请稍后重试。".into();
            }
        }
    }

    fn register_picked_folder(&mut self, path: std::path::PathBuf) {
        let Some(value) = path.to_str() else {
            self.error = "请选择名称为 UTF-8 的目录。".into();
            return;
        };
        let root = value.to_owned();
        let title = Registration::folder_name(&root).to_owned();
        if title.is_empty() {
            self.error = "请选择一个具体的项目目录，而不是磁盘根目录。".into();
            return;
        }
        let form = Registration {
            id: format!("project-{}", Uuid::new_v4().simple()),
            title,
            root,
            agents: self.view.agents.iter().cloned().collect(),
            pending: true,
            direct: true,
            ..Default::default()
        };
        let call = Call::RegisterProject {
            id: form.id.clone(),
            title: form.title.clone(),
            root: form.root.clone(),
            agents: form.agents.iter().cloned().collect(),
        };
        self.registration = form;
        self.error.clear();
        self.notice.clear();
        if self.actions.try_send(Action::Run(call)).is_err() {
            self.registration = Default::default();
            self.error = "主机请求队列繁忙，请稍后重试。".into();
        }
    }

    pub(crate) fn registration_failed(&mut self, id: &str) {
        let direct = self.registration.direct && self.registration.id == id;
        self.registration.failed(id);
        if direct {
            let message = std::mem::take(&mut self.registration.error);
            self.registration = Default::default();
            self.error = message;
        }
    }

    pub(crate) fn repo_dialog_receive(
        &mut self,
        action: RepoAction,
        result: Result<Reply, String>,
    ) {
        let form = &mut self.registration;
        let reply = match result {
            Ok(reply) => reply,
            Err(message) => {
                match action {
                    RepoAction::CloneStatus { .. } => {
                        // Transient poll failure: server clone keeps running; next poll retries.
                    }
                    RepoAction::CloneStart { .. } => {
                        form.clone_kind = RepoCloneKind::Failed;
                        form.error = format!("无法启动拉取：{message}");
                    }
                    RepoAction::Search { .. } => {
                        form.searching = false;
                        form.search_note =
                            format!("搜索未完成（{message}），可直接输入仓库地址拉取。");
                    }
                    RepoAction::CloneCancel => {}
                }
                return;
            }
        };
        let Reply::Repo(reply) = reply else { return };
        match reply {
            RepoReply::Search(res) => {
                if form.search_dirty && res.query != form.search_query.trim() {
                    // User typed newer text; debounced search will issue the fresh query.
                    return;
                }
                form.searching = false;
                form.candidates = res.items;
                form.search_note = res.note.unwrap_or_default();
            }
            RepoReply::Clone(st) => {
                if form.clone_id.is_empty() || st.id != form.clone_id {
                    return;
                }
                match st.kind {
                    RepoCloneKind::Running => {
                        form.clone_kind = RepoCloneKind::Running;
                        if let Some(msg) = st.message {
                            form.clone_message = msg;
                        }
                    }
                    RepoCloneKind::Cloned => {
                        form.clone_kind = RepoCloneKind::Cloned;
                        if !form.clone_register_sent
                            && let Some(root) = st.root.filter(|r| !r.trim().is_empty())
                        {
                            form.clone_register_sent = true;
                            form.root = root.clone();
                            form.error.clear();
                            form.pending = true;
                            let call = Call::RegisterProject {
                                id: form.id.clone(),
                                title: form.title.trim().to_owned(),
                                root,
                                agents: form.agents.iter().cloned().collect(),
                            };
                            let _ = self.actions.try_send(Action::Run(call));
                        }
                    }
                    RepoCloneKind::Failed => {
                        form.clone_kind = RepoCloneKind::Failed;
                        form.error = st
                            .message
                            .unwrap_or_else(|| "仓库拉取失败，请检查地址或网络。".into());
                    }
                    RepoCloneKind::Cancelled => {
                        form.clone_kind = RepoCloneKind::Cancelled;
                        form.error.clear();
                    }
                    RepoCloneKind::Idle => {}
                }
            }
        }
    }

    pub(crate) fn registered(
        &mut self,
        ui: &mut Ui<'_>,
        request: &str,
        project: Project,
        reopened: bool,
    ) {
        if !self.can_register() || self.registration.id != request || !self.registration.pending {
            return;
        }
        let id = project.id.clone();
        if reopened {
            self.notice = format!("已打开已有项目「{}」，名称和权限保持不变。", project.title);
        }
        if let Some(existing) = self.view.projects.iter_mut().find(|p| p.id == id) {
            *existing = project;
        } else {
            self.view.projects.push(project);
        }
        let direct = self.registration.direct;
        self.registration = Default::default();
        let key = ("register-project", self.pane);
        if direct || ui.is_dialog_open(key) {
            ui.close_dialog(key);
            if self.page == Page::Thread && self.view.active.is_none() {
                self.select_project(id);
            } else {
                self.open_new_session(ui, None);
                self.new_project = id;
            }
        } else if !reopened {
            self.notice = "项目已登记，可在侧栏打开。".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_names_and_permissions_are_explicit() {
        let mut form = Registration::default();
        form.path(r"C:\src\Aster\".to_owned());
        assert_eq!(form.title, "Aster");
        assert!(!form.allowed());
        form.agents.insert("agent".into());
        assert!(form.allowed());
        form.path("/tmp/new-root".into());
        assert_eq!(form.title, "new-root");
        form.title = "Custom".into();
        form.path("/tmp/renamed".into());
        assert_eq!(form.title, "Custom");
        form.pending = true;
        assert!(!form.allowed());
        form.failed("stale");
        assert!(!form.allowed());
        form.failed("");
        assert!(form.allowed());
    }

    #[test]
    fn github_helpers_and_clone_then_register_flow() {
        assert_eq!(
            short_repo_name("https://github.com/getpaseo/paseo.git"),
            "paseo"
        );
        assert_eq!(short_repo_name("git@github.com:owner/repo.git"), "repo");
        assert_eq!(
            target_preview(r"C:\work\", "getpaseo/paseo"),
            r"C:\work/paseo"
        );
        assert!(target_preview("", "owner/repo").is_empty());

        use cpui_test::{Harness, Role, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, mut actions) = mpsc::channel(8);
        app.actions = sender;
        let (updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.agent = "cli".into();
        app.view.project_registration = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        window.click(Role::Button, "主机菜单");
        window.frame();
        let output = window.click(Role::MenuItem, "从 GitHub 拉取...");
        assert!(output.file_dialog.is_none());
        window.frame();
        assert_eq!(window.app.registration.source, RegSource::Github);
        while actions.try_recv().is_ok() {}

        // Fill URL and parent via state + frame (and exercise set_repo_url title default).
        window
            .app
            .registration
            .set_repo_url("getpaseo/paseo".into());
        window.app.registration.set_clone_parent("/tmp".into());
        window.frame();
        assert_eq!(window.app.registration.title, "paseo");
        window.click(Role::Button, "拉取并打开");
        window.frame();
        let started = actions.try_recv().unwrap();
        let job_id = match started {
            Action::Run(Call::Repo {
                action:
                    RepoAction::CloneStart {
                        id,
                        url,
                        parent_dir,
                    },
            }) => {
                assert_eq!(url, "getpaseo/paseo");
                assert_eq!(parent_dir, "/tmp");
                id
            }
            _ => panic!("expected CloneStart call"),
        };

        // Simulate clone completion via the real Update::Repo path.
        let form_id = window.app.registration.id.clone();
        updates
            .try_send(Update::Repo(
                RepoAction::CloneStatus {
                    id: Some(job_id.clone()),
                },
                Ok(Reply::Repo(RepoReply::Clone(
                    aster_protocol::RepoCloneState {
                        kind: RepoCloneKind::Cloned,
                        id: job_id,
                        root: Some("/tmp/paseo".into()),
                        message: Some("done".into()),
                    },
                ))),
            ))
            .unwrap();
        window.frame();
        window.frame();
        let register = actions.try_recv().unwrap();
        assert!(matches!(
            register,
            Action::Run(Call::RegisterProject { id, ref root, .. })
                if id == form_id && root == "/tmp/paseo"
        ));

        // Reuse existing RegisterProject completion path to open project.
        updates
            .try_send(Update::Reopened(
                form_id,
                Project {
                    id: "proj-paseo".into(),
                    title: "paseo".into(),
                    agents: vec!["cli".into()],
                },
            ))
            .unwrap();
        window.frame();
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_none());
        assert_eq!(window.app.new_project, "proj-paseo");
    }

    #[test]
    fn reopen_project_preserves_home_prompt_and_original_permissions() {
        use cpui_test::{Harness, Role, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, mut actions) = mpsc::channel(8);
        app.actions = sender;
        let (updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into(), "restricted".into()];
        app.agent = "cli".into();
        app.view.project_registration = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        let editor = window.only(Role::MultilineTextInput).center();
        window.click_at(editor);
        window.type_text("Review existing project");
        window.click(Role::Button, "主机菜单");
        window.click(Role::MenuItem, "打开项目目录");
        window.app.registration.path("/srv/work".into());
        window.frame();
        window.click(Role::Button, "打开项目");
        let Action::Run(Call::RegisterProject { id, .. }) = actions.try_recv().unwrap() else {
            panic!()
        };
        updates
            .try_send(Update::Reopened(
                id,
                Project {
                    id: "existing".into(),
                    title: "Original".into(),
                    agents: vec!["restricted".into()],
                },
            ))
            .unwrap();
        window.frame();
        window.frame();
        assert_eq!(window.app.new_project, "existing");
        assert_eq!(window.app.project, "existing");
        window.click(Role::Button, "发送");
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Create { agent, title, project }))
                if agent == "restricted" && title == "Review existing project"
                    && project.as_deref() == Some("existing")
        ));
    }

    #[test]
    fn search_debounces_ignores_stale_results_and_hides_agent_and_note() {
        use cpui_test::{Harness, Role, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, mut actions) = mpsc::channel(8);
        app.actions = sender;
        let (_updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.view.project_registration = true;
        app.managed_address = Some(url.into()); // local_picker() == true
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();

        // Explicit GitHub entry opens the form on GitHub tab without native folder picker.
        window.click(Role::Button, "主机菜单");
        window.frame();
        let output = window.click(Role::MenuItem, "从 GitHub 拉取...");
        assert!(output.file_dialog.is_none());
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_some());
        assert_eq!(window.app.registration.source, RegSource::Github);
        assert!(window.find(Role::Label, "允许使用该目录的 Agent").is_none());
        assert!(window
            .find(Role::Label, "已登记目录会沿用原名称和权限。新目录将保存在主机上，主机上的用户可按已有授权创建会话。")
            .is_none());

        window.click(Role::Button, "GitHub 拉取");
        window.frame();
        assert!(window.find(Role::Button, "搜索").is_none());
        assert!(window.find(Role::Label, "允许使用该目录的 Agent").is_none());
        assert!(
            window.app.registration.agents.contains("cli"),
            "all agents auto-selected for backend"
        );
        while actions.try_recv().is_ok() {}

        // Debounced search: not fired immediately, fires after 300ms idle.
        window.app.registration.search_query = "dsa".into();
        window.app.registration.search_dirty = true;
        window.app.registration.last_search_edit = Some(Instant::now());
        window.frame();
        assert!(
            actions.try_recv().is_err(),
            "debounce must not fire immediately"
        );

        // A stale search response for another query must be ignored while editing.
        window.app.repo_dialog_receive(
            RepoAction::Search {
                query: "dsa".into(),
            },
            Ok(Reply::Repo(RepoReply::Search(
                aster_protocol::RepoSearchResult {
                    query: "older".into(),
                    items: vec![RepoCandidate {
                        full_name: "stale/repo".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ))),
        );
        assert!(
            window.app.registration.candidates.is_empty(),
            "stale result ignored"
        );

        std::thread::sleep(Duration::from_millis(320));
        window.frame();
        assert!(matches!(
            actions.try_recv(),
            Ok(Action::Run(Call::Repo { action: RepoAction::Search { ref query } })) if query == "dsa"
        ));

        // Fresh response matching current query applies.
        window.app.repo_dialog_receive(
            RepoAction::Search {
                query: "dsa".into(),
            },
            Ok(Reply::Repo(RepoReply::Search(
                aster_protocol::RepoSearchResult {
                    query: "dsa".into(),
                    items: vec![RepoCandidate {
                        full_name: "owner/dsa".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ))),
        );
        assert_eq!(window.app.registration.candidates.len(), 1);
    }

    #[test]
    fn local_managed_open_project_picks_folder_natively_and_registers() {
        use cpui_test::{Harness, Role, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, mut actions) = mpsc::channel(8);
        app.actions = sender;
        let (updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["other".into(), "cli".into()];
        app.view.project_registration = true;
        app.managed_address = Some(url.into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        let output = window.shortcut(cpui::Shortcut::command('o'));
        let (native_id, dialog) = output.file_dialog.expect("native open folder dialog");
        assert_eq!(dialog.kind, cpui::FileDialogKind::OpenFolder);
        assert_eq!(dialog.title.as_deref(), Some("打开项目"));
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_none());

        window.ctx.input.file_dialog = Some((native_id, Vec::new()));
        window.frame();
        assert!(actions.try_recv().is_err());

        let output = window.shortcut(cpui::Shortcut::command('o'));
        let (native_id, _) = output.file_dialog.expect("native open folder dialog");
        window.ctx.input.file_dialog =
            Some((native_id, vec![std::path::PathBuf::from("/srv/aster-demo")]));
        window.frame();
        let Some(Action::Run(Call::RegisterProject {
            id,
            title,
            root,
            agents,
        })) = actions.try_recv().ok()
        else {
            panic!("expected RegisterProject call");
        };
        assert_eq!(title, "aster-demo");
        assert_eq!(root, "/srv/aster-demo");
        assert_eq!(agents, vec!["cli".to_owned(), "other".to_owned()]);
        assert!(window.app.registration.pending);
        assert!(window.find(Role::Dialog, "打开项目目录").is_none());

        updates
            .try_send(Update::Data(Reply::ProjectRegistered(Project {
                id: id.clone(),
                title: "aster-demo".into(),
                agents: vec!["cli".into()],
            })))
            .unwrap();
        window.frame();
        assert_eq!(window.app.project, id);
        assert!(!window.app.registration.pending);

        // Failures on a dialog-less registration surface in the top error banner.
        let output = window.shortcut(cpui::Shortcut::command('o'));
        let (native_id, _) = output.file_dialog.expect("native open folder dialog");
        window.ctx.input.file_dialog = Some((
            native_id,
            vec![std::path::PathBuf::from("/srv/unavailable")],
        ));
        window.frame();
        let Some(Action::Run(Call::RegisterProject { id: fail_id, .. })) = actions.try_recv().ok()
        else {
            panic!("expected second RegisterProject call");
        };
        updates
            .try_send(Update::RegistrationFailed(fail_id))
            .unwrap();
        window.frame();
        assert!(!window.app.error.is_empty());
        assert!(!window.app.registration.pending);
        assert!(window.find(Role::Dialog, "打开项目目录").is_none());

        // Non-admin never opens the native picker.
        window.app.view.role = aster_protocol::Role::Operator;
        window.app.error.clear();
        let output = window.shortcut(cpui::Shortcut::command('o'));
        assert!(output.file_dialog.is_none());
    }

    #[test]
    fn remote_host_open_project_keeps_manual_path_dialog() {
        use cpui_test::{Harness, Role, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (sender, _actions) = mpsc::channel(8);
        app.actions = sender;
        let (_updates, receiver) = mpsc::channel(8);
        app.updates = receiver;
        app.view.role = aster_protocol::Role::Admin;
        app.view.agents = vec!["cli".into()];
        app.view.project_registration = true;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        let output = window.shortcut(cpui::Shortcut::command('o'));
        assert!(output.file_dialog.is_none());
        window.frame();
        assert!(window.find(Role::Dialog, "打开项目目录").is_some());
        assert_eq!(window.app.registration.source, RegSource::Local);
    }
}
