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
    fn path(&mut self, root: String) {
        if self.title.is_empty() {
            self.title = root
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_owned();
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
    pub fn failed(&mut self) {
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
    fn local_picker(&self) -> bool {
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
            let t = ui.theme();
            ui.text(format!("目标主机 · {}", self.host_name())).muted().text_sm().w_fill().truncate();
            let form = &mut self.registration;
            form.agents.retain(|a| self.view.agents.contains(a));
            ui.column().w_fill().gap(8).disabled(form.pending).children(|ui| {
                label(ui, if local { "本机目录" } else { "主机上的绝对路径" });
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let input = ui.text_input(&mut form.root).w_fill().placeholder("输入项目目录的完整路径");
                    if input.changed() && form.title.is_empty() {
                        form.error.clear();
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
                ui.text("登记后，主机上的用户可按已有授权在此目录创建会话。项目和目录的绑定将保存在主机上。")
                    .muted().text_sm().w_fill();
                if !form.error.is_empty() {
                    ui.text(&form.error).text_sm().text_color(t.danger).w_fill();
                }
                ui.row().w_fill().gap(8).justify_end().children(|ui| {
                    if ui.button("取消").ghost().clicked() {
                        *form = Default::default();
                        ui.close_dialog(key);
                    }
                    if ui.button(if form.pending { "正在登记…" } else { "登记并打开" })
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
    pub(crate) fn registered(&mut self, ui: &mut Ui<'_>, project: Project) {
        if !self.can_register() || self.registration.id != project.id {
            return;
        }
        let id = project.id.clone();
        if self.view.project(&id).is_none() {
            self.view.projects.push(project);
        }
        self.registration = Default::default();
        let key = ("register-project", self.pane);
        if ui.is_dialog_open(key) {
            ui.close_dialog(key);
            self.open_new_session(ui, None);
            self.new_project = id;
        } else {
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
        assert_eq!(form.title, "Aster");
        form.pending = true;
        assert!(!form.allowed());
        form.failed();
        assert!(form.allowed());
    }
}
