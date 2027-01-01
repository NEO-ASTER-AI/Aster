//! Persisting a directory is a host administration action. An SSH tunnel
//! looks like loopback, so only a server started here gets a local picker.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Registration {
    id: String,
    title: String,
    root: String,
    agents: BTreeSet<String>,
    pending: bool,
    error: String,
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
    fn allowed(&self) -> bool {
        !self.pending
            && !self.root.trim().is_empty()
            && !self.title.trim().is_empty()
            && self.title.trim().len() <= 128
            && !self.title.chars().any(char::is_control)
            && !self.agents.is_empty()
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
        if self.registration.id.is_empty() {
            let active = self.view.active.as_ref().map_or(&self.agent, |s| &s.agent);
            let agent = self
                .view
                .agents
                .iter()
                .find(|a| a == &active)
                .or_else(|| self.view.agents.iter().find(|a| *a == "codex-app"))
                .or_else(|| self.view.agents.first());
            self.registration = Registration {
                id: format!("project-{}", Uuid::new_v4().simple()),
                agents: agent.cloned().into_iter().collect(),
                ..Default::default()
            };
        }
        if self.local_picker() && self.registration.root.is_empty() {
            self.choose_folder(ui);
        }
        ui.open_dialog(("register-project", self.pane));
    }
    fn choose_folder(&self, ui: &mut Ui<'_>) {
        ui.show_file_dialog(
            ("project-folder", self.pane, &self.address),
            cpui::FileDialog::open_folder().title("选择项目目录"),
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
                ui.file_dialog_result(("project-folder", self.pane, &self.address))
        {
            if let Some(value) = path.to_str() {
                self.registration.path(value.to_owned());
            } else {
                self.registration.error = "请选择名称为 UTF-8 的目录。".into();
            }
        }
        let mut browse = false;
        ui.dialog(key).title("打开项目目录").children(|ui| {
            crate::navigation::PopupScope::open(ui);
            let t = ui.theme();
            ui.text(format!("目标主机 · {}", self.host_name())).muted().text_sm().w_fill().truncate();
            let form = &mut self.registration;
            form.agents.retain(|a| self.view.agents.contains(a));
            ui.column().w_fill().gap(8).disabled(form.pending).children(|ui| {
                label(ui, if local { "本机目录" } else { "主机上的绝对路径" });
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let mut path = form.root.clone();
                    if ui.text_input(&mut path).w_fill().placeholder("输入项目目录的完整路径").changed() {
                        form.path(path);
                    }
                    if local && icon(ui, "选择目录", I::FolderOpen) { browse = true; }
                });
                label(ui, "项目名称");
                ui.text_input(&mut form.title).w_fill().placeholder("在侧栏显示的名称");
                label(ui, "允许使用该目录的 Agent");
                ui.scroll().max_h(112).w_fill().children(|ui| {
                    for agent in &self.view.agents {
                        let mut selected = form.agents.contains(agent);
                        if ui.checkbox(&mut selected, agent).changed() {
                            if selected { form.agents.insert(agent.clone()); }
                            else { form.agents.remove(agent); }
                        }
                    }
                });
                ui.text("已登记目录会沿用原名称和权限。新目录将保存在主机上，主机上的用户可按已有授权创建会话。")
                    .muted().text_sm().w_fill();
                if !form.error.is_empty() {
                    ui.text(&form.error).text_sm().text_color(t.danger).w_fill();
                }
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        *form = Default::default();
                        ui.close_dialog(key);
                    }
                    if ui.button(if form.pending { "正在打开…" } else { "打开项目" })
                        .primary().disabled(!form.allowed()).clicked() {
                        let call = Call::RegisterProject {
                            id: form.id.clone(), title: form.title.trim().into(),
                            root: form.root.clone(), agents: form.agents.iter().cloned().collect(),
                        };
                        if self.actions.try_send(Action::Run(call)).is_ok() {
                            form.pending = true;
                            form.error.clear();
                        } else {
                            form.error = "主机请求队列繁忙，请稍后重试。".into();
                        }
                    }
                });
            });
        });
        if browse {
            self.choose_folder(ui);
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
        self.registration = Default::default();
        let key = ("register-project", self.pane);
        if ui.is_dialog_open(key) {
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
}
