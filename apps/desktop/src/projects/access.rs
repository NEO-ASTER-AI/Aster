//! The form only edits the host's grant for one registered project. It
//! doesn't change the agent's tool sandbox, executable or default directory.
use super::*;
use aster_protocol::ProjectAccess;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Reading,
    Ready,
    Saving,
    Failed,
}

pub struct AccessEditor {
    id: String,
    phase: Phase,
    original: ProjectAccess,
    value: ProjectAccess,
    message: String,
    terminal_confirmed: bool,
    return_to_new: bool,
}

impl AccessEditor {
    fn can_apply(&self) -> bool {
        self.phase == Phase::Ready
            && self.value != self.original
            && (self.value.read_files || !self.value.write_files)
            && (self.value.git_read || !self.value.git_write)
            && (!self.value.terminal || self.original.terminal || self.terminal_confirmed)
    }

    fn form(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let data = &mut self.value;
        ui.column().gap(7).w_fill().disabled(self.phase != Phase::Ready).children(|ui| {
            if ui.checkbox(&mut data.read_files, "读取项目文件").changed() && !data.read_files {
                data.write_files = false;
            }
            ui.checkbox(&mut data.write_files, "申请写入文件").disabled(!data.read_files);
            if ui.checkbox(&mut data.git_read, "查看 Git 状态、差异和历史").changed() && !data.git_read {
                data.git_write = false;
            }
            ui.checkbox(&mut data.git_write, "申请 Git 变更").disabled(!data.git_read);
            if ui.checkbox(&mut data.terminal, "开启交互式终端").changed() {
                self.terminal_confirmed = false;
            }
            if data.terminal {
                ui.text("终端使用主机账户运行，可访问项目外的文件。管理员和维护者可以直接执行命令，无需逐条审批。")
                    .text_sm().w_fill().text_color(t.warning);
                if !self.original.terminal {
                    ui.checkbox(&mut self.terminal_confirmed, "我了解终端会授予主机命令执行权限");
                }
            }
        });
    }
}

impl View {
    pub(crate) fn can_edit_access(&self, id: &str) -> bool {
        self.role == Role::Admin
            && self.managed_project_access
            && self.project(id).is_some()
            && self.project_access.contains_key(id)
    }
}

impl Desktop {
    pub(crate) fn can_edit_access(&self, id: &str) -> bool {
        !self.offline && self.view.can_edit_access(id)
    }

    pub(crate) fn edit_access(&mut self, ui: &mut Ui<'_>, id: String, return_to_new: bool) {
        if !self.can_edit_access(&id) {
            return;
        }
        self.run(Call::ProjectAccess {
            project: id.clone(),
        });
        if !self.error.is_empty() {
            return;
        }
        self.access_editor = Some(AccessEditor {
            id,
            return_to_new,
            phase: Phase::Reading,
            original: ProjectAccess::default(),
            value: ProjectAccess::default(),
            message: String::new(),
            terminal_confirmed: false,
        });
        if return_to_new {
            ui.close_dialog(("new", self.pane));
        }
        ui.open_dialog(("project-access", self.pane));
    }

    pub(crate) fn receive_access(
        &mut self,
        ui: &mut Ui<'_>,
        id: &str,
        saving: bool,
        result: Option<ProjectAccess>,
    ) {
        if !self.can_edit_access(id) {
            return;
        }
        let Some(editor) = self.access_editor.as_mut().filter(|f| {
            f.id == id
                && f.phase
                    == if saving {
                        Phase::Saving
                    } else {
                        Phase::Reading
                    }
        }) else {
            return;
        };
        match result {
            Some(value) if saving && value == editor.value => {
                self.notice = "项目权限已更新。".into();
                self.close_access(ui);
            }
            Some(value) => {
                editor.original = value;
                editor.value = value;
                editor.message.clear();
                editor.phase = Phase::Ready;
            }
            None if saving => {
                editor.phase = Phase::Ready;
                editor.message =
                    "未能保存。请确认主机允许这些操作，关闭项目中仍在运行的终端后重试。".into();
            }
            None => {
                editor.phase = Phase::Failed;
                editor.message = "无法读取此项目的权限。请检查主机连接与管理员授权。".into();
            }
        }
    }

    fn close_access(&mut self, ui: &mut Ui<'_>) {
        ui.close_dialog(("project-access", self.pane));
        if self.access_editor.take().is_some_and(|e| e.return_to_new) {
            ui.open_dialog(("new", self.pane));
        }
    }

    pub(crate) fn project_access_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("project-access", self.pane);
        if !ui.is_dialog_open(key) {
            self.access_editor = None;
            return;
        }
        let Some(id) = self
            .access_editor
            .as_ref()
            .map(|f| f.id.clone())
            .filter(|id| self.can_edit_access(id))
        else {
            self.access_editor = None;
            ui.close_dialog(key);
            return;
        };
        // Keep the chat submission chord from toggling the focused grant or
        // activating a confirmation control in this modal.
        if ui
            .input()
            .shortcuts
            .contains(&Shortcut::command(cpui::Key::Enter))
        {
            ui.take_key(cpui::Key::Enter);
        }
        let title = &self.view.project(&id).unwrap().title;
        let configured = self.view.configured_projects.contains(&id);
        let mut close = false;
        let editor = self.access_editor.as_mut().unwrap();
        ui.dialog(key).title("项目权限").children(|ui| {
            let t=ui.theme();
            ui.text(title).font_semibold().truncate().tooltip(title);
            if !configured {
                ui.text("此项目沿用各 Agent 的主机配置。下方显示所有 Agent 都具备的权限，保存后将改用统一的项目设置。").w_fill().text_sm().muted();
            }
            ui.text("这些权限适用于主机上访问此项目的用户，仍受各自角色限制。文件与 Git 变更需要审批。Agent 自身的工具权限保持不变。")
                .muted().text_sm().w_fill();
            match editor.phase {
                Phase::Reading => { ui.text("正在读取当前权限…").muted(); }
                Phase::Ready | Phase::Saving => editor.form(ui),
                Phase::Failed => (),
            }
            if !editor.message.is_empty() {
                ui.text(&editor.message).text_sm().text_color(t.danger).w_fill();
            }
            ui.row().gap(8).w_fill().items_center().justify_end().children(|ui|{
                if ui.button("取消").small().ghost().disabled(editor.phase==Phase::Saving).clicked() {
                    close = true;
                }
                if editor.phase==Phase::Failed {
                    if ui.button("重试").primary().clicked() && self.actions.try_send(Action::Run(Call::ProjectAccess {project: id.clone()})).is_ok() {
                        editor.phase = Phase::Reading;
                        editor.message.clear();
                    }
                } else if ui.button(if editor.phase==Phase::Saving {"正在保存…"} else {"保存项目权限"})
                    .primary().disabled(!editor.can_apply()).clicked() {
                    if self.actions.try_send(Action::Run(Call::SetProjectAccess {
                        project: id.clone(),access:editor.value
                    })).is_ok() {
                        editor.phase = Phase::Saving;
                        editor.message.clear();
                    } else {
                        editor.message = "请求队列繁忙，请稍后重试。".into();
                    }
                }
            });
        });
        if close {
            self.close_access(ui);
        }
    }
}
