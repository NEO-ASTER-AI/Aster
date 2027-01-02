use super::*;
use aster_protocol::{BotAction, BotWorkspaceBrowse};
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_millis(150);

pub(crate) struct WorkspacePicker {
    /// `None` targets the New Bot draft; `Some(id)` targets that Bot's settings draft.
    pub(crate) bot_id: Option<String>,
    pub(crate) input: String,
    pub(crate) last_requested: String,
    pub(crate) debounce: Option<(String, Instant)>,
    pub(crate) browsing: bool,
    pub(crate) result: Option<BotWorkspaceBrowse>,
    pub(crate) error: Option<String>,
}

impl Desktop {
    pub(crate) fn open_bot_workspace_picker(&mut self, bot_id: Option<String>, initial: &str) {
        let trimmed = initial.trim();
        let input = if trimmed.is_empty() {
            "~".to_string()
        } else {
            trimmed.to_string()
        };
        self.bots.server.workspace_picker = Some(WorkspacePicker {
            bot_id,
            input: input.clone(),
            last_requested: String::new(),
            debounce: None,
            browsing: false,
            result: None,
            error: None,
        });
        self.send_workspace_browse(input);
    }

    fn send_workspace_browse(&mut self, path: String) {
        if let Some(picker) = self.bots.server.workspace_picker.as_mut() {
            if self.offline {
                picker.browsing = false;
                picker.debounce = None;
                picker.error = Some("当前离线，恢复连接后才能浏览远程目录".into());
                return;
            }
            picker.last_requested = path.clone();
            picker.browsing = true;
            picker.debounce = None;
            picker.error = None;
        }
        self.run(Call::Bot {
            action: BotAction::BrowseWorkspace { path },
        });
    }

    pub(crate) fn bot_workspace_picker_receive(&mut self, browse: &BotWorkspaceBrowse) {
        let Some(picker) = self.bots.server.workspace_picker.as_mut() else {
            return;
        };
        if picker.last_requested == browse.request {
            picker.browsing = false;
        }
        // Ignore late answers for an older input string.
        if picker.input == browse.request {
            picker.debounce = None;
            picker.error = None;
            picker.result = Some(browse.clone());
        }
    }

    pub(crate) fn bot_workspace_picker_transport_error(&mut self, message: &str) {
        if let Some(picker) = self.bots.server.workspace_picker.as_mut() {
            picker.browsing = false;
            picker.debounce = None;
            picker.error = Some(message.to_string());
        }
    }

    pub(crate) fn bot_workspace_picker_dialog(&mut self, ui: &mut Ui<'_>) {
        let key = ("bot-workspace-picker", self.pane);
        let stale = match self.bots.server.workspace_picker.as_ref() {
            Some(picker) if picker.bot_id.is_none() => !self.bots.server.creating,
            Some(picker) => {
                self.bots.server.page != 1
                    || picker.bot_id.as_deref() != self.bots.server.selected.as_deref()
            }
            None => false,
        };
        if stale {
            self.bots.server.workspace_picker = None;
        }
        if self.bots.server.workspace_picker.is_none() {
            if ui.is_dialog_open(key) {
                ui.close_dialog(key);
            }
            return;
        }
        if !ui.is_dialog_open(key) {
            ui.open_dialog(key);
        }

        let host_name = self.host_name().to_string();
        let can_choose_base = !self.offline && self.view.role == Role::Admin;
        let mut close_picker = false;
        let mut navigate_to: Option<String> = None;
        let mut refresh = false;
        let mut choose_target: Option<String> = None;
        let mut input_changed = false;
        let mut input_submitted = false;

        ui.dialog(key)
            .w(580.)
            .title(format!("选择 {host_name} 上的工作区目录"))
            .children(|ui| {
                let picker = self.bots.server.workspace_picker.as_mut().unwrap();
                ui.text(format!(
                    "目录位于 Bot 所在电脑「{host_name}」。输入绝对路径或 ~ 会自动匹配子目录；点击目录行进入下一级，也可以输入新目录名直接选择。"
                ))
                .text_sm()
                .muted()
                .w_fill();

                let response = ui
                    .text_input(&mut picker.input)
                    .w_fill()
                    .mono()
                    .placeholder("/ 或 ~ 开头的服务器路径")
                    .max_length(4096)
                    .reject_multiline_paste()
                    .aria_label("远程工作区路径")
                    .response();
                if response.changed() {
                    input_changed = true;
                }
                if response.submitted() {
                    input_submitted = true;
                }

                let snapshot = picker.result.clone();
                let parent_path = snapshot.as_ref().and_then(|r| r.parent.clone());
                ui.row().w_fill().items_center().gap(6.).children(|ui| {
                    if ui
                        .button("上级")
                        .small()
                        .outline()
                        .disabled(parent_path.is_none())
                        .clicked()
                    {
                        navigate_to = parent_path.clone();
                    }
                    if ui.button("主目录").small().outline().clicked() {
                        navigate_to = Some("~".into());
                    }
                    if ui.button("刷新").small().ghost().clicked() {
                        refresh = true;
                    }
                    ui.spacer();
                    if picker.browsing {
                        ui.text("正在读取…").text_sm().muted();
                    }
                });

                let message = picker
                    .error
                    .clone()
                    .or_else(|| snapshot.as_ref().and_then(|r| r.error.clone()));
                if let Some(message) = message {
                    let danger = ui.theme().danger;
                    ui.text(message).text_sm().text_color(danger).w_fill();
                }

                let entries = snapshot
                    .as_ref()
                    .map(|r| r.entries.clone())
                    .unwrap_or_default();
                let t = ui.theme();
                ui.column()
                    .w_fill()
                    .h(230.)
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded(8.)
                    .children(|ui| {
                        if entries.is_empty() {
                            ui.column()
                                .w_fill()
                                .h(230.)
                                .items_center()
                                .justify_center()
                                .children(|ui| {
                                    ui.text(if picker.browsing {
                                        "正在读取目录…"
                                    } else {
                                        "没有匹配的子目录；可直接使用下方目标路径。"
                                    })
                                    .text_sm()
                                    .muted();
                                });
                        } else {
                            ui.scroll().w_fill().fill().p(4.).gap(2.).children(|ui| {
                                for entry in &entries {
                                    let aria = format!("进入目录 {}", entry.name);
                                    if ui
                                        .button(&entry.name)
                                        .small()
                                        .ghost()
                                        .w_fill()
                                        .icon(I::Folder)
                                        .icon_end(I::ChevronRight)
                                        .aria_label(aria)
                                        .clicked()
                                    {
                                        navigate_to = Some(entry.path.clone());
                                    }
                                }
                            });
                        }
                    });
                if snapshot.as_ref().is_some_and(|r| r.truncated) {
                    ui.text("目录内容较多，仅显示前 200 项；输入更多名称可缩小范围。")
                        .text_size(11.)
                        .muted()
                        .w_fill();
                }

                let target = snapshot.as_ref().and_then(|r| r.target.clone());
                let exact_dir = snapshot.as_ref().is_some_and(|r| r.exact_dir);
                if let Some(target) = &target {
                    ui.column().w_fill().gap(2.).children(|ui| {
                        ui.text(format!("将选择：{target}"))
                            .text_size(12.)
                            .mono()
                            .muted()
                            .w_fill()
                            .line_clamp(1);
                        ui.text(if exact_dir {
                            "目录已存在"
                        } else {
                            "目录尚不存在，保存设置时会自动创建"
                        })
                        .text_size(11.)
                        .muted();
                    });
                }

                let can_choose =
                    can_choose_base && target.is_some() && picker.error.is_none();
                ui.row()
                    .w_fill()
                    .justify_end()
                    .gap(8.)
                    .items_center()
                    .children(|ui| {
                        if ui.button("取消").outline().clicked() {
                            close_picker = true;
                        }
                        if ui
                            .button("选择此目录")
                            .primary()
                            .disabled(!can_choose)
                            .clicked()
                        {
                            choose_target = target.clone();
                        }
                    });
            });

        if close_picker {
            ui.close_dialog(key);
            self.bots.server.workspace_picker = None;
            return;
        }
        if ui.dialog_dismissed(key) || !ui.is_dialog_open(key) {
            self.bots.server.workspace_picker = None;
            ui.take_key(cpui::Key::Escape);
            return;
        }

        if let Some(target) = choose_target {
            if let Some(issue) = super::workbench::custom_workspace_input_issue(&target) {
                if let Some(picker) = self.bots.server.workspace_picker.as_mut() {
                    picker.error = Some(issue);
                }
            } else {
                let bot_id = self
                    .bots
                    .server
                    .workspace_picker
                    .as_ref()
                    .and_then(|picker| picker.bot_id.clone());
                match bot_id {
                    None => {
                        self.bots.server.new_workspace_custom = true;
                        self.bots.server.new_workspace_path = target;
                        self.bots.server.create_error.clear();
                    }
                    Some(id) if self.bots.server.selected.as_deref() == Some(id.as_str()) => {
                        self.bots.server.settings_draft.workspace_path = Some(target);
                        self.bots.server.settings_message.clear();
                    }
                    Some(_) => {}
                }
                ui.close_dialog(key);
                self.bots.server.workspace_picker = None;
                return;
            }
        }

        let navigate_or_refresh = if let Some(path) = navigate_to {
            Some(path)
        } else if refresh || input_submitted {
            self.bots
                .server
                .workspace_picker
                .as_ref()
                .map(|picker| picker.input.clone())
        } else {
            None
        };
        if let Some(path) = navigate_or_refresh {
            if let Some(picker) = self.bots.server.workspace_picker.as_mut() {
                picker.input = path.clone();
            }
            self.send_workspace_browse(path);
        } else if input_changed && let Some(picker) = self.bots.server.workspace_picker.as_mut() {
            let input = picker.input.clone();
            picker.debounce = Some((input, Instant::now()));
        }

        let mut due = None;
        let mut wait = false;
        if let Some(picker) = self.bots.server.workspace_picker.as_mut()
            && let Some((pending, since)) = &picker.debounce
        {
            if since.elapsed() >= DEBOUNCE {
                let pending = pending.clone();
                picker.debounce = None;
                if pending != picker.last_requested {
                    due = Some(pending);
                }
            } else {
                wait = true;
            }
        }
        if let Some(path) = due {
            self.send_workspace_browse(path);
        } else if wait {
            ui.request_repaint_after(Duration::from_millis(80));
        }
    }
}
