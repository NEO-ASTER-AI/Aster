//! Local role profiles. Work stays in a real host session and inherits its permissions.
use super::*;
use serde::{Deserialize, Serialize};
mod settings;
mod workbench;
mod workspace_picker;
use workbench::Workbench;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BotsTab {
    #[default]
    Server,
    Local,
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Profile {
    name: String,
    role: String,
    session: String,
}

#[derive(Default)]
pub(super) struct Editor {
    selected: Option<usize>,
    draft: Profile,
    task: String,
    deleting: bool,
    feedback: String,
    parked: BTreeMap<Option<usize>, (Profile, String)>,
    tab: BotsTab,
    server: Workbench,
    sidebar_collapsed: bool,
}

const EXAMPLES: [(&str, &str); 3] = [
    (
        "代码审查",
        "检查当前项目的变更，按影响程度列出问题、文件位置和可复现步骤。仅做审查，不修改文件。",
    ),
    (
        "测试助手",
        "分析任务涉及的边界条件，运行相关测试并汇总结果。明确区分已验证的结果和仍需验证的假设。",
    ),
    (
        "发布记录",
        "根据本次变更整理面向用户的发布说明。按新增、修复和兼容性分类，标出尚未确认的内容。",
    ),
];

impl Desktop {
    fn profiles(&self) -> &[Profile] {
        self.changes
            .as_ref()
            .and_then(|s| s.last.bots.get(&self.address))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn searchable_bots(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.profiles()
            .iter()
            .filter(|_| self.view.role.can_run())
            .map(|bot| (bot.name.as_str(), bot.role.as_str(), bot.session.as_str()))
    }

    pub(crate) fn reveal_bot(&mut self, name: &str) {
        if self.view.role.can_run()
            && let Some(index) = self.profiles().iter().position(|bot| bot.name == name)
        {
            self.bots.tab = BotsTab::Local;
            self.switch_bot(Some(index));
            self.open(Page::Bots);
        }
    }

    pub(crate) fn bot_link(&mut self, ui: &mut Ui<'_>) {
        let can_create = self.view.role == Role::Admin;
        let items = self.bots.server.bots.clone();
        if items.is_empty() {
            let label = if can_create {
                "新建 Bot"
            } else {
                "机器人"
            };
            let mut active = self.page == Page::Bots && (self.bots.server.creating || !can_create);
            let clicked = ui
                .sidebar_item(&mut active, true, label)
                .icon(if can_create { I::PlusCircle } else { I::Users })
                .clicked();
            if clicked {
                if can_create {
                    self.start_server_bot_create();
                } else {
                    self.bots_open_server_tab();
                    self.bots.server.creating = false;
                }
                ui.close_dialog("nav");
            }
            return;
        }

        ui.key("sidebar-bot-group", |ui| {
            let mut toggle = false;
            let mut create = false;
            let mut chosen = None;
            ui.column().w_fill().px(6).pt(6).pb(2).children(|ui| {
                let t = ui.theme();
                let row_hover = design::sidebar_row_hover_bg(&t);
                ui.row()
                    .w_fill()
                    .rounded(t.radius_sm)
                    .hover(|s| s.bg(row_hover))
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        let mut label_theme = t;
                        label_theme.muted = t.muted.alpha(0.0);
                        let toggled = ui.with_theme(label_theme, |ui| {
                            ui.button("Bot")
                                .small()
                                .ghost()
                                .icon(if self.bots.sidebar_collapsed {
                                    I::ChevronRight
                                } else {
                                    I::ChevronDown
                                })
                                .aria_label(if self.bots.sidebar_collapsed {
                                    "展开 Bot 分组"
                                } else {
                                    "收起 Bot 分组"
                                })
                                .clicked()
                        });
                        if toggled {
                            toggle = true;
                        }
                        ui.text(items.len().to_string()).text_sm().muted();
                        ui.spacer();
                        // Native ghost hover uses opaque `muted`, a step darker than the row.
                        if can_create
                            && ui
                                .button("新建 Bot")
                                .icon(I::Plus)
                                .icon_only()
                                .small()
                                .ghost()
                                .aria_label("新建 Bot")
                                .tooltip("新建 Bot")
                                .clicked()
                        {
                            create = true;
                        }
                    });
            });
            if !self.bots.sidebar_collapsed {
                for bot in &items {
                    let id = bot.id.clone();
                    ui.key(format!("sidebar-bot-{id}"), |ui| {
                        let mut current = if self.page == Page::Bots
                            && !self.bots.server.creating
                            && self.bots.server.selected.as_deref() == Some(bot.id.as_str())
                        {
                            Some(bot.id.clone())
                        } else {
                            None
                        };
                        let link = ui
                            .sidebar_item(&mut current, Some(bot.id.clone()), &bot.name)
                            .icon(I::Cpu)
                            .tooltip(format!("@{} · 打开 Bot", bot.alias));
                        let link = if bot.running_count > 0 {
                            link.badge(bot.running_count)
                        } else if bot.status != "active" {
                            link.badge("暂停")
                        } else {
                            link
                        };
                        if link.clicked() {
                            chosen = Some(bot.id.clone());
                        }
                    });
                }
            }
            if toggle {
                self.bots.sidebar_collapsed = !self.bots.sidebar_collapsed;
            }
            if create {
                self.start_server_bot_create();
                ui.close_dialog("nav");
            } else if let Some(id) = chosen {
                self.bots_open_server_tab();
                self.bots_select_server_bot(id);
                ui.close_dialog("nav");
            }
        });
    }

    fn bot_target(&self) -> Option<&Session> {
        self.view
            .sessions
            .iter()
            .find(|s| !s.archived && s.id == self.bots.draft.session)
    }

    fn switch_bot(&mut self, next: Option<usize>) {
        if next == self.bots.selected {
            return;
        }
        let (draft, task) = self.bots.parked.remove(&next).unwrap_or_else(|| {
            (
                next.and_then(|i| self.profiles().get(i).cloned())
                    .unwrap_or_default(),
                String::new(),
            )
        });
        let previous = self.bots.selected;
        self.bots.parked.insert(
            previous,
            (
                mem::replace(&mut self.bots.draft, draft),
                mem::replace(&mut self.bots.task, task),
            ),
        );
        self.bots.selected = next;
        self.bots.deleting = false;
        self.bots.feedback.clear();
    }

    fn save_bot(&mut self, remove: bool) {
        if !self.view.role.can_run() {
            return;
        }
        let mut profile = self.bots.draft.clone();
        profile.name = profile.name.trim().to_owned();
        profile.role = profile.role.trim().to_owned();
        if !remove {
            let issue = if profile.name.is_empty() || profile.name.chars().count() > 48 {
                Some("请输入 1 到 48 个字符的名称。")
            } else if profile.role.is_empty() || profile.role.len() > 8192 {
                Some("请填写角色说明，最多 8192 字节。")
            } else if self.bot_target().is_none() {
                Some("请选择未归档的会话。")
            } else if self.profiles().iter().enumerate().any(|(i, p)| {
                Some(i) != self.bots.selected
                    && p.name.to_lowercase() == profile.name.to_lowercase()
            }) {
                Some("此主机上已有同名机器人。")
            } else {
                None
            };
            if let Some(issue) = issue {
                self.bots.feedback = issue.into();
                return;
            }
        }
        let Some(saver) = self.changes.as_mut() else {
            return;
        };
        let mut prefs = saver.last.clone();
        let profiles = prefs.bots.entry(self.address.clone()).or_default();
        if let Some(i) = self.bots.selected {
            if i >= profiles.len() {
                return;
            }
            if remove {
                profiles.remove(i);
                let mut parked = mem::take(&mut self.bots.parked);
                let (draft, task) = parked.remove(&None).unwrap_or_default();
                self.bots = Editor {
                    draft,
                    task,
                    parked: parked
                        .into_iter()
                        .map(|(index, draft)| (index.map(|n| if n > i { n - 1 } else { n }), draft))
                        .collect(),
                    ..Default::default()
                };
            } else {
                profiles[i] = profile.clone();
            }
        } else if !remove {
            self.bots.selected = Some(profiles.len());
            profiles.push(profile.clone());
        }
        saver.update(prefs);
        if !remove {
            self.bots.draft = profile;
            self.bots.feedback = "已保存到这台设备。".into();
        }
    }

    fn bot_prompt(&self) -> Result<String, &'static str> {
        let name = self.bots.draft.name.trim();
        let role = self.bots.draft.role.trim();
        let task = self.bots.task.trim();
        if self
            .bot_target()
            .is_none_or(|session| session.agent.trim().is_empty())
        {
            return Err("请选择未归档且智能体可用的会话。");
        }
        if name.is_empty() || name.chars().count() > 48 {
            return Err("请输入 1 到 48 个字符的机器人名称。");
        }
        if role.is_empty() || role.len() > 8192 {
            return Err("请填写角色说明，最多 8192 字节。");
        }
        if task.is_empty() {
            return Err("请先填写这次需要完成的任务。");
        }
        let prompt = format!("角色：{name}\n{role}\n\n任务：{task}");
        if prompt.len() > aster_plugin::MAX_INPUT {
            return Err("任务太长，请精简后重试。");
        }
        Ok(prompt)
    }

    fn bot_task_ready(&self) -> bool {
        !self.offline && self.view.role.can_run() && self.bot_prompt().is_ok()
    }

    fn run_bot(&mut self) {
        if self.offline || !self.view.role.can_run() {
            self.bots.feedback = "当前离线或没有执行权限，任务输入已保留。".into();
            return;
        }
        let prompt = match self.bot_prompt() {
            Ok(prompt) => prompt,
            Err(issue) => {
                self.bots.feedback = issue.into();
                return;
            }
        };
        let target = self.bot_target().expect("validated bot target").clone();
        self.composer
            .selected_options_for(&target.id, &target.agent);
        let call = self.composer.submission(target.id.clone(), &prompt, None);
        if !self.view.role.permits(&call) {
            self.bots.feedback = "当前权限不允许运行此任务，任务输入已保留。".into();
            return;
        }
        // Keep the task input on both local queue and host execution failures: the
        // host reports asynchronous RPC failures after Action::Run is accepted.
        if self.dispatch(Action::Run(call)) {
            self.bots.feedback = format!(
                "已提交到「{}」；任务输入已保留，队列与审批沿用该会话。",
                target.title
            );
        } else {
            self.bots.feedback = "派发失败：请求队列不可用，任务输入已保留。".into();
        }
    }

    fn prepare_bot(&mut self, schedule: bool) {
        let Some(target) = self.bot_target().cloned() else {
            return;
        };
        if self.offline || !self.view.role.can_run() {
            return;
        }
        let prompt = match self.bot_prompt() {
            Ok(prompt) => prompt,
            Err(issue) => {
                self.bots.feedback = issue.into();
                return;
            }
        };
        if schedule {
            if self.view.role != Role::Admin {
                return;
            }
            if self.studio.extensions.prepare_schedule(
                self.bots.draft.name.clone(),
                target.id,
                prompt,
            ) {
                self.open_studio(studio::Destination::Automations);
            } else {
                self.bots.feedback = "定时任务中有未完成的编辑，请先保存或取消。".into();
            }
            return;
        }
        let active = self.view.active.as_ref().is_some_and(|s| s.id == target.id);
        let draft = if active {
            &mut self.draft
        } else {
            self.drafts.entry(target.id.clone()).or_default()
        };
        if !draft.trim().is_empty() {
            self.bots.feedback = "目标会话有草稿，请先发送或暂存。".into();
            return;
        }
        *draft = prompt;
        if !projects::includes(&self.project, &target) {
            self.select_project(String::new());
        }
        if active {
            self.panel.activate_chat();
            self.browser.side = false;
            self.open(Page::Thread);
        } else {
            self.select(target.id);
        }
    }

    pub(super) fn bots_page(&mut self, ui: &mut Ui<'_>) {
        if !self.view.role.can_run() {
            design::empty(
                ui,
                I::Users,
                "请在主窗口管理机器人",
                "需要当前主机的执行权限。",
            );
            return;
        }
        if self.bots.tab == BotsTab::Server {
            self.bots_workbench_page(ui);
            return;
        }
        if self.changes.is_none() {
            design::empty(
                ui,
                I::Users,
                "请在主窗口管理机器人",
                "需要当前主机的执行权限。",
            );
            return;
        }
        let mut choices = vec![(None, "＋ 新建机器人".to_string())];
        choices.extend(
            self.profiles()
                .iter()
                .enumerate()
                .map(|(i, p)| (Some(i), p.name.clone())),
        );
        let sessions: Vec<_> = self
            .view
            .sessions
            .iter()
            .filter(|s| !s.archived)
            .map(|s| (s.id.clone(), format!("{} · {}", s.title, s.agent)))
            .collect();
        if self.bots.draft.session.is_empty() {
            self.bots.draft.session = self
                .view
                .active
                .as_ref()
                .filter(|s| !s.archived)
                .map(|s| s.id.clone())
                .or_else(|| sessions.first().map(|s| s.0.clone()))
                .unwrap_or_default();
        }
        ui.scroll().fill().p(22).items_center().children(|ui| {
            ui.column().w_fill().max_w(660.).gap(14).children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.column().gap(4).w_fill().children(|ui| {
                        ui.text("机器人").font_semibold().text_size(20);
                        ui.text("保存常用角色，把任务交给指定会话。每次发送前都可以检查指令。")
                            .muted()
                            .text_sm()
                            .w_fill()
                            .line_height(20);
                    });
                    ui.row().gap(4).items_center().children(|ui| {
                        if ui.button("角色档案").small().outline().clicked() {
                            self.bots.tab = BotsTab::Local;
                        }
                        if ui.button("Bot 工作台").small().outline().clicked() {
                            self.bots_open_server_tab();
                        }
                    });
                });
                let mut selected = self.bots.selected;
                if crate::navigation::popup_select!(ui, ui.select(&mut selected, &choices).w_fill()).changed() {
                    self.switch_bot(selected);
                }
                design::panel(ui, |ui| {
                    if self.bots.selected.is_none()
                        && self.bots.draft.name.is_empty()
                        && self.bots.draft.role.is_empty()
                    {
                        ui.row().gap(6).w_fill().children(|ui| {
                            for (name, role) in EXAMPLES {
                                if ui.button(name).small().outline().clicked() {
                                    self.bots.draft.name = name.into();
                                    self.bots.draft.role = role.into();
                                }
                            }
                        });
                    }
                    let name_changed = ui
                        .text_input(&mut self.bots.draft.name)
                        .w_fill()
                        .placeholder("机器人名称")
                        .changed();
                    let role_changed = ui
                        .textarea(&mut self.bots.draft.role)
                        .multiline(4)
                        .w_fill()
                        .placeholder("角色职责、工作边界与交付格式")
                        .changed();
                    if name_changed || role_changed {
                        self.bots.feedback.clear();
                        self.bots.deleting = false;
                    }
                    ui.text("目标会话").text_sm().font_medium();
                    if sessions.is_empty() {
                        ui.text("先创建会话，再为机器人指定项目和智能体。")
                            .muted()
                            .w_fill();
                        if ui.button("去新建会话").icon(I::Plus).clicked() {
                            self.open_new_session_entry(ui);
                        }
                    } else {
                        if crate::navigation::popup_select!(ui, ui
                            .select(&mut self.bots.draft.session, &sessions)
                            .w_fill()
                            ).changed()
                        {
                            self.bots.feedback.clear();
                            self.bots.deleting = false;
                        }
                        ui.text(if self.bot_target().is_some() {
                            "沿用会话的项目、智能体和权限。角色说明保存在本机，请勿填写密钥。"
                        } else {
                            "原会话不可用，请重新选择。"
                        })
                        .text_sm()
                        .muted()
                        .w_fill();
                    }
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if ui
                            .button("保存机器人")
                            .primary()
                            .disabled(self.bot_target().is_none())
                            .clicked()
                        {
                            self.save_bot(false);
                        }
                        if self.bots.selected.is_some() {
                            ui.spacer();
                            if self.bots.deleting {
                                if ui.button("取消").ghost().clicked() {
                                    self.bots.deleting = false;
                                }
                                if ui.button("确认删除").clicked() {
                                    self.save_bot(true);
                                }
                            } else if ui.button("删除").icon(I::Trash).ghost().clicked() {
                                self.bots.deleting = true;
                            }
                        }
                    });
                    if self.bots.deleting {
                        ui.text("只删除本机角色，已有会话和定时任务会保留。")
                            .text_sm()
                            .muted()
                            .w_fill();
                    }
                });
                if !self.bots.feedback.is_empty() {
                    ui.text(&self.bots.feedback).text_sm().w_fill();
                }
                design::panel(ui, |ui| {
                    ui.text("交付任务").font_semibold();
                    ui.textarea(&mut self.bots.task)
                        .multiline(3)
                        .w_fill()
                        .placeholder("这次需要完成什么？");
                    let disabled = !self.bot_task_ready();
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui
                            .button("在会话中预览")
                            .icon(I::MessageSquare)
                            .primary()
                            .disabled(disabled)
                            .clicked()
                        {
                            self.prepare_bot(false);
                        }
                        if ui
                            .button("立即运行")
                            .icon(I::Play)
                            .outline()
                            .disabled(disabled)
                            .clicked()
                        {
                            self.run_bot();
                        }
                        if self.view.role == Role::Admin
                            && ui
                                .button("设为定时任务")
                                .icon(I::Clock)
                                .outline()
                                .disabled(disabled)
                                .clicked()
                        {
                            self.prepare_bot(true);
                        }
                    });
                    ui.text("预览只填入会话草稿；立即运行沿用目标会话的智能体、项目、权限、队列与审批，并保留任务输入。")
                        .text_sm()
                        .muted()
                        .w_fill();
                });
            });
        });
    }
}

impl Desktop {
    pub(crate) fn bots_receive_reply(&mut self, reply: &aster_protocol::Reply) {
        self.bots_workbench_receive(reply);
        if let aster_protocol::Reply::BotWorkspaceBrowse(browse) = reply {
            self.bot_workspace_picker_receive(browse);
        }
    }

    pub(crate) fn apply_bot_summaries(&mut self, items: &[aster_protocol::BotSummary]) {
        self.bot_picker_options = items
            .iter()
            .map(|bot| (bot.id.clone(), bot.name.clone()))
            .collect();
        crate::bot_picker_cache::set_bot_options(self.bot_picker_options.clone());
        if !self.bots.server.create_pending {
            self.bots.server.bots = items.to_vec();
        }
    }

    pub(crate) fn bots_transport_error(&mut self, error: &str) {
        if self.bots.server.workspace_picker.is_some() {
            self.bot_workspace_picker_transport_error(error);
            return;
        }
        self.bots.server.select_new_session = false;
        if self.bots.server.create_pending {
            self.bots.server.create_pending = false;
            self.bots.server.create_error = error.to_string();
        } else if self.bots.server.page == 1 {
            self.bots.server.settings_message = error.to_string();
        }
    }

    pub(crate) fn bots_offline(&mut self, clear_account: bool) {
        if clear_account {
            self.bots.server = Default::default();
            return;
        }
        if self.bots.server.create_pending {
            self.bots.server.create_pending = false;
            self.bots.server.create_error = "连接中断，请重试创建。".into();
        }
        self.bots.server.workspace_picker = None;
    }
    pub(crate) fn bots_heading_title(&self) -> Option<&str> {
        if self.bots.tab != BotsTab::Server {
            return None;
        }
        if self.bots.server.creating {
            Some("新建 Bot")
        } else {
            Some(
                self.bots
                    .server
                    .detail
                    .as_ref()
                    .map_or("Bot", |detail| detail.bot.name.as_str()),
            )
        }
    }

    pub(crate) fn bots_open_server_tab(&mut self) {
        self.bots.tab = BotsTab::Server;
        self.bots.server.requested_list = false;
        if self.page != Page::Bots {
            self.open(Page::Bots);
        }
    }

    pub(crate) fn start_server_bot_create(&mut self) {
        if self.view.role != Role::Admin {
            return;
        }
        self.bots_open_server_tab();
        self.bots.server.page = 0;
        self.bots.server.creating = true;
        self.bots.server.create_error.clear();
        if self.bots.server.new_agent.trim().is_empty() {
            self.bots.server.new_agent = self.view.agents.first().cloned().unwrap_or_default();
        }
        if !self.bots.server.new_handle_touched && self.bots.server.new_handle.is_empty() {
            self.bots.server.new_handle =
                aster_protocol::bot_handle_from_name(&self.bots.server.new_name);
        }
    }

    pub(crate) fn reset_server_bot_create_draft(&mut self) {
        let agent = self.view.agents.first().cloned().unwrap_or_default();
        self.bots.server.reset_create_draft(agent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::BotAction;
    use cpui_test::{Harness, Role as TestRole, Setup};
    fn app() -> (Desktop, mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (tx, rx) = mpsc::channel(8);
        app.actions = tx;
        app.changes = Some(Saver::detached(Preferences::default()));
        app.view.version = "test".into();
        app.view.role = Role::Admin;
        app.page = Page::Bots;
        app.bots.tab = BotsTab::Local;
        app.view.sessions.push(Session {
            id: "target".into(),
            title: "项目评审".into(),
            agent: "agent".into(),
            archived: false,
            project: None,
            worktree: None,
        });
        app.bots.draft = Profile {
            name: "审核".into(),
            role: "只读检查".into(),
            session: "target".into(),
        };
        app.bots.task = "检查 README".into();
        (app, rx)
    }

    #[test]
    fn profiles_are_host_scoped_and_never_store_task_text() {
        let (mut app, mut rx) = app();
        app.save_bot(false);
        assert_eq!(app.profiles().len(), 1);
        let data = toml::to_string(&app.changes.as_ref().unwrap().last).unwrap();
        assert!(!data.contains("README"));
        let restored: Preferences = toml::from_str(&data).unwrap();
        assert_eq!(restored.bots[&app.address][0].role, "只读检查");
        app.bots.selected = None;
        app.save_bot(false);
        assert!(app.bots.feedback.contains("同名"));
        app.address.push('2');
        assert!(app.profiles().is_empty());
        app.address.pop();
        app.bots.selected = Some(0);
        app.save_bot(true);
        assert!(app.profiles().is_empty());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn switching_profiles_and_deleting_a_neighbor_preserves_local_edits() {
        let (mut app, _) = app();
        app.save_bot(false);
        app.switch_bot(None);
        app.bots.draft = Profile {
            name: "测试".into(),
            role: "检查边界".into(),
            session: "target".into(),
        };
        app.save_bot(false);
        app.bots.task = "私有草稿".into();
        app.bots.draft.role.push_str("和空值");
        app.switch_bot(Some(0));
        assert_eq!(app.bots.task, "检查 README");
        app.save_bot(true);
        app.switch_bot(Some(0));
        assert_eq!(app.bots.task, "私有草稿");
        assert_eq!(app.bots.draft.role, "检查边界和空值");
    }

    #[test]
    fn preview_preserves_drafts_and_never_submits() {
        let (mut app, mut rx) = app();
        app.drafts.insert("target".into(), "不要覆盖".into());
        app.prepare_bot(false);
        assert_eq!(app.drafts["target"], "不要覆盖");
        assert!(rx.try_recv().is_err());
        app.drafts.clear();
        app.view.sessions[0].archived = true;
        app.prepare_bot(false);
        assert!(rx.try_recv().is_err());
        app.view.sessions[0].archived = false;
        app.prepare_bot(false);
        assert!(matches!(rx.try_recv(),Ok(Action::Select(id)) if id=="target"));
        assert!(app.drafts["target"].contains("只读检查\n\n任务：检查 README"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn immediate_run_uses_target_session_options_and_preserves_drafts() {
        let (mut app, mut rx) = app();
        app.view.role = Role::Operator;
        app.view.sessions[0].project = Some("north".into());
        app.view.active = Some(Session {
            id: "current".into(),
            title: "当前会话".into(),
            agent: "other-agent".into(),
            archived: false,
            project: None,
            worktree: None,
        });
        app.agent = "other-agent".into();
        app.project = "other-project".into();
        app.draft = "current session draft".into();
        app.drafts
            .insert("target".into(), "parked target draft".into());
        app.composer
            .choose_for_test("target", "agent", "review-model");

        app.run_bot();
        let action = rx.try_recv().unwrap();
        let Action::Run(call) = &action else {
            panic!("expected Run action")
        };
        assert!(app.view.role.permits(call));
        let Action::Run(Call::SubmitWithOptions {
            session,
            id,
            prompt,
            options,
            ..
        }) = action
        else {
            panic!("expected SubmitWithOptions")
        };
        assert_eq!(session, "target");
        assert!(Uuid::parse_str(&id).is_ok());
        assert_eq!(prompt, "角色：审核\n只读检查\n\n任务：检查 README");
        assert_eq!(options.model.as_deref(), Some("review-model"));
        assert_eq!(app.bots.task, "检查 README");
        assert_eq!(app.draft, "current session draft");
        assert_eq!(app.drafts["target"], "parked target draft");
        assert!(app.bots.feedback.contains("任务输入已保留"));
        assert!(app.page == Page::Bots);

        // With default model options Composer emits Submit with a fresh task id.
        let first_id = id;
        app.composer.clear_options("target");
        app.view.active = Some(app.view.sessions[0].clone());
        app.draft = "active target draft".into();
        app.run_bot();
        let Ok(Action::Run(Call::Submit {
            session,
            id,
            prompt,
            ..
        })) = rx.try_recv()
        else {
            panic!("expected Submit")
        };
        assert_eq!(session, "target");
        assert_ne!(id, first_id);
        assert_eq!(prompt, "角色：审核\n只读检查\n\n任务：检查 README");
        assert_eq!(app.draft, "active target draft");
        assert_eq!(app.drafts["target"], "parked target draft");
        assert_eq!(app.bots.task, "检查 README");
    }

    #[test]
    fn immediate_run_guards_permissions_validation_and_failures() {
        let (local_app, mut rx) = app();
        let mut window = Harness::with(Setup::new().size(1240, 820), local_app);
        window.click(cpui_test::Role::Button, "立即运行");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Submit { session, .. })) if session == "target"
        ));

        window.app.offline = true;
        window.frame();
        window.click(cpui_test::Role::Button, "立即运行");
        window.frame();
        assert!(rx.try_recv().is_err());
        window.app.offline = false;

        window.app.view.role = Role::Viewer;
        window.frame();
        window.app.run_bot();
        assert!(rx.try_recv().is_err());
        assert_eq!(window.app.bots.task, "检查 README");

        window.app.view.role = Role::Operator;
        for invalid in [
            ("", "只读检查", "检查 README"),
            ("审核", "", "检查 README"),
            ("审核", "只读检查", "   "),
        ] {
            window.app.bots.draft.name = invalid.0.into();
            window.app.bots.draft.role = invalid.1.into();
            window.app.bots.task = invalid.2.into();
            window.frame();
            window.click(cpui_test::Role::Button, "立即运行");
            window.frame();
            window.app.run_bot();
            assert!(rx.try_recv().is_err());
            assert_eq!(window.app.bots.task, invalid.2);
            assert!(!window.app.bots.feedback.is_empty());
        }

        window.app.bots.draft.name = "审核".into();
        window.app.bots.draft.role = "只读检查".into();
        window.app.bots.task = "x".repeat(aster_plugin::MAX_INPUT);
        window.frame();
        window.click(cpui_test::Role::Button, "立即运行");
        window.frame();
        assert!(rx.try_recv().is_err());
        assert_eq!(window.app.bots.task.len(), aster_plugin::MAX_INPUT);

        window.app.bots.task = "检查 README".into();
        window.app.view.sessions[0].archived = true;
        window.frame();
        window.click(cpui_test::Role::Button, "立即运行");
        window.frame();
        window.app.run_bot();
        assert!(rx.try_recv().is_err());
        assert_eq!(window.app.bots.task, "检查 README");

        let (mut closed, closed_rx) = app();
        drop(closed_rx);
        closed.run_bot();
        assert_eq!(closed.bots.task, "检查 README");
        assert!(closed.bots.feedback.contains("派发失败"));
    }

    #[test]
    fn scheduling_is_explicit_and_requires_admin() {
        use aster_protocol::ExtensionAction;
        let (mut app, mut rx) = app();
        app.view.role = Role::Operator;
        app.prepare_bot(true);
        assert!(rx.try_recv().is_err());
        app.view.role = Role::Admin;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(cpui_test::Role::Button, "设为定时任务");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Extension {
                action: ExtensionAction::Routines
            }))
        ));
        assert!(rx.try_recv().is_err());
        window.click(cpui_test::Role::Button, "创建任务");
        assert!(
            matches!(rx.try_recv(),Ok(Action::Run(Call::Extension{action: ExtensionAction::Create { session, prompt, .. }})) if session=="target" && prompt.contains("检查 README"))
        );
    }

    fn mock_detail(id: &str) -> aster_protocol::BotDetail {
        let settings = aster_protocol::BotSettings {
            primary_host: "test-host".into(),
            ..Default::default()
        };
        aster_protocol::BotDetail {
            bot: aster_protocol::BotSummary {
                id: id.into(),
                name: "研究员".into(),
                alias: "yanjiu".into(),
                avatar: String::new(),
                agent: "echo".into(),
                model: None,
                status: "active".into(),
                workspace: "/tmp/bot-workspace".into(),
                session_count: 1,
                task_count: 2,
                running_count: 0,
                updated: 1_700_000_000,
            },
            role_md: "# 角色\n认真研究".into(),
            settings,
            created: 1_700_000_000,
            webhook_enabled: false,
        }
    }

    #[test]
    fn local_profile_layout_stays_intact_when_explicitly_selected() {
        assert_eq!(BotsTab::default(), BotsTab::Server);
        let (app, _) = app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "角色档案").is_some());
        assert!(window.find(TestRole::Button, "Bot 工作台").is_some());
        let name = window.only(TestRole::TextInput).rect();
        // Explicitly selected local profiles keep their original form layout.
        assert!(name.y > 170. && name.y < 225., "{name:?}");
        assert!(name.x > 420. && name.x < 500., "{name:?}");
        assert!(
            name.x <= 470. && 470. <= name.x + name.w && name.y <= 201. && 201. <= name.y + name.h,
            "workbench_parity click (470, 201) must land on the name input: {name:?}"
        );
        let save = window.get(TestRole::Button, "保存机器人").rect();
        assert!(
            save.x <= 483. && 483. <= save.x + save.w && save.y <= 418. && 418. <= save.y + save.h,
            "workbench_parity click (483, 418) must land on 保存机器人: {save:?}"
        );
        assert!(
            window.all(TestRole::MultilineTextInput).iter().any(|node| {
                let rect = node.rect();
                rect.y <= 548. && 548. <= rect.y + rect.h
            }),
            "workbench_parity click (585, 548) must land on the task textarea"
        );
        let preview = window.get(TestRole::Button, "在会话中预览").rect();
        assert!(
            preview.x <= 510.
                && 510. <= preview.x + preview.w
                && preview.y <= 619.
                && 619. <= preview.y + preview.h,
            "workbench_parity click (510, 619) must land on 在会话中预览: {preview:?}"
        );
        window.click(TestRole::Button, "Bot 工作台");
        window.frame();
        assert!(window.find(TestRole::Button, "+ 新建 Bot").is_some());
        assert!(window.find(TestRole::Button, "Bot 设置").is_none());
        window.click(TestRole::Button, "角色档案");
        window.frame();
        assert!(window.find(TestRole::Button, "保存机器人").is_some());
    }

    #[test]
    fn server_workbench_renders_all_fourteen_settings_sections() {
        let (mut app, _rx) = app();
        let detail = mock_detail("bot1");
        app.bots.tab = BotsTab::Server;
        app.bots.server.bots = vec![detail.bot.clone()];
        app.bots.server.selected = Some("bot1".into());
        app.bots.server.detail = Some(detail);
        app.bots.server.requested_list = true;
        app.bots.server.requested_for = Some("bot1".into());
        app.bots.server.save_path = "/tmp/yanjiu.zip".into();
        app.bots.server.save_path_bot = Some("bot1".into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "+ 新建 Bot").is_some());
        assert!(window.find(TestRole::Button, "新建 Bot").is_some());
        assert!(window.find(TestRole::Button, "Bot 设置").is_some());
        window.click(TestRole::Button, "+ 新建 Bot");
        window.frame();
        assert!(window.find(TestRole::TextInput, "名字").is_some());
        window.click(TestRole::Button, "取消");
        window.frame();
        assert!(window.find(TestRole::Button, "Bot 设置").is_some());
        window.click(TestRole::Button, "Bot 设置");
        window.frame();
        assert!(window.find(TestRole::Button, "返回 Bot").is_some());
        for label in settings::SECTIONS {
            assert!(
                window.find(TestRole::Button, label).is_some(),
                "missing settings section button: {label}"
            );
            window.click(TestRole::Button, label);
            window.frame();
        }
        window.click(TestRole::Button, "返回 Bot");
        window.frame();
        assert!(window.find(TestRole::Button, "发送").is_some());
    }

    #[test]
    fn export_reply_writes_verified_zip_before_delete_and_never_deletes_on_failure() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use sha2::{Digest, Sha256};
        let (mut app, mut rx) = app();
        app.bots.tab = BotsTab::Server;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("out.zip");
        let bytes = b"zip-payload";
        let reply = aster_protocol::Reply::BotExport {
            filename: "bot-1.zip".into(),
            base64: STANDARD.encode(bytes),
            sha256: format!("{:x}", Sha256::digest(bytes)),
        };
        app.bots.server.pending_export_delete = Some(("bot1".into(), target.clone()));
        app.bots_receive_reply(&reply);
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        let Ok(Action::Run(Call::Bot {
            action: BotAction::Delete { id },
        })) = rx.try_recv()
        else {
            panic!("expected Delete after successful export")
        };
        assert_eq!(id, "bot1");
        assert!(app.bots.server.pending_export_delete.is_none());
        assert!(app.bots.server.delete_error.is_empty());

        let parent_file = dir.path().join("not-a-directory");
        std::fs::write(&parent_file, b"x").unwrap();
        let unwritable = parent_file.join("out.zip");
        app.bots.server.pending_export_delete = Some(("bot1".into(), unwritable.clone()));
        app.bots_receive_reply(&reply);
        assert!(rx.try_recv().is_err(), "must not delete when writing fails");
        assert!(!unwritable.exists());
        assert!(!app.bots.server.delete_error.is_empty());
        assert!(app.bots.server.pending_export_delete.is_none());

        let bad_hash_target = dir.path().join("bad-hash.zip");
        let bad_reply = aster_protocol::Reply::BotExport {
            filename: "bot-1.zip".into(),
            base64: STANDARD.encode(b"zip-payload"),
            sha256: "0".repeat(64),
        };
        app.bots.server.pending_export_delete = Some(("bot1".into(), bad_hash_target.clone()));
        app.bots_receive_reply(&bad_reply);
        assert!(
            rx.try_recv().is_err(),
            "must not delete when sha256 mismatches"
        );
        assert!(!bad_hash_target.exists());
        assert!(!app.bots.server.delete_error.is_empty());
    }

    #[test]
    fn delete_success_clears_selection_and_refreshes_list() {
        let (mut app, mut rx) = app();
        let detail = mock_detail("bot1");
        app.bots.tab = BotsTab::Server;
        app.bots.server.bots = vec![detail.bot.clone()];
        app.bots.server.selected = Some("bot1".into());
        app.bots.server.detail = Some(detail);
        app.bots.server.pending_delete = true;
        app.bots_receive_reply(&aster_protocol::Reply::BotActionResult {
            ok: true,
            message: "bot1".into(),
        });
        assert!(app.bots.server.selected.is_none());
        assert!(app.bots.server.detail.is_none());
        assert!(app.bots.server.bots.is_empty() || app.bots.server.selected.is_none());
        let Ok(Action::Run(Call::Bot {
            action: BotAction::List,
        })) = rx.try_recv()
        else {
            panic!("expected list refresh after delete")
        };
    }

    #[test]
    fn workbench_receive_updates_collections_and_webhook_key() {
        let (mut app, _) = app();
        let detail = mock_detail("bot1");
        app.bots.server.selected = Some("bot1".into());
        app.bots_receive_reply(&aster_protocol::Reply::BotDetail(detail));
        assert_eq!(app.bots.server.bots.len(), 1);
        assert_eq!(app.bots.server.identity_name, "研究员");
        assert_eq!(app.bots.server.settings_draft.max_concurrent, 2);
        app.bots_receive_reply(&aster_protocol::Reply::BotWebhook {
            bot: "bot1".into(),
            key: Some("bhook_test".into()),
            enabled: true,
        });
        assert_eq!(app.bots.server.webhook_key.as_deref(), Some("bhook_test"));
        assert!(app.bots.server.webhook_message.contains("Webhook"));
    }

    fn create_form_app() -> (Desktop, mpsc::Receiver<Action>) {
        let (mut app, rx) = app();
        app.page = Page::Overview;
        app.bots = Editor::default();
        app.view.agents = vec!["pi".into(), "claude".into()];
        app.view.projects = vec![
            aster_protocol::Project {
                id: "north".into(),
                title: "North".into(),
                agents: vec!["pi".into()],
            },
            aster_protocol::Project {
                id: "claude-only".into(),
                title: "Only Claude".into(),
                agents: vec!["claude".into()],
            },
        ];
        app.view.project_locations.insert(
            "north".into(),
            aster_protocol::ProjectLocation {
                root: "/repo/north".into(),
                available: true,
                registered: true,
            },
        );
        (app, rx)
    }

    fn click_in_view(window: &mut Harness<Desktop>, role: TestRole, name: &str) {
        for _ in 0..10 {
            if let Some(node) = window.find(role, name) {
                let rect = node.rect();
                if rect.y > 70. && rect.y + rect.h < 740. {
                    window.click(role, name);
                    window.frame();
                    return;
                }
            }
            window.scroll_at((700., 400.), 0., 420.);
        }
        panic!("could not bring {role:?} {name:?} into view");
    }

    #[test]
    fn kettu_style_create_form_auto_fields_resources_and_pinned_footer() {
        let (app, _rx) = create_form_app();
        let mut window = Harness::with(
            Setup::new()
                .size(1240, 820)
                .theme(crate::design::theme(false)),
            app,
        );
        window.frame();
        assert!(window.find(TestRole::Link, "新建 Bot").is_some());
        window.click(TestRole::Link, "新建 Bot");
        window.frame();

        assert_eq!(window.app.page, Page::Bots);
        assert_eq!(window.app.bots.tab, BotsTab::Server);
        assert!(window.app.bots.server.creating);
        let name_rect = window.get(TestRole::TextInput, "名字").rect();
        assert!(
            name_rect.w > 450.,
            "name input spans full form: {name_rect:?}"
        );
        assert!(name_rect.y > 60. && name_rect.y < 250., "{name_rect:?}");
        for label in ["职责", "简介", "资源", "它的工作区"] {
            assert!(
                window.find(TestRole::Label, label).is_some(),
                "missing label {label}"
            );
        }
        assert!(window.find(TestRole::Button, "工作区方式").is_some());
        let create_rect = window.get(TestRole::Button, "创建").rect();
        let cancel_rect = window.get(TestRole::Button, "取消").rect();
        let note_rect = window.get(TestRole::Label, "先起个名字").rect();
        for rect in [create_rect, cancel_rect, note_rect] {
            assert!(
                rect.y > 680. && rect.y + rect.h <= 820.,
                "footer pinned: {rect:?}"
            );
        }
        assert!(window.get(TestRole::Button, "创建").node.is_disabled());

        window.click(TestRole::TextInput, "名字");
        window.type_text("Code Reviewer");
        window.frame();
        assert_eq!(window.app.bots.server.new_handle, "code-reviewer");
        assert!(
            window
                .find(TestRole::Label, "Code Reviewer 的工作区")
                .is_some()
        );

        let role_rect = window.all(TestRole::MultilineTextInput)[0].rect();
        window.click_at((
            role_rect.x + role_rect.w / 2.,
            role_rect.y + role_rect.h / 2.,
        ));
        window.type_text("你负责代码审查，给出证据。其余细节稍后补充。");
        window.frame();
        assert_eq!(
            window.app.bots.server.new_description,
            "你负责代码审查，给出证据。"
        );

        window.click(TestRole::TextInput, "简介");
        window.key(cpui::Key::SelectAll);
        window.type_text("自定义一句话简介");
        window.frame();
        assert_eq!(window.app.bots.server.new_description, "自定义一句话简介");
        assert!(window.app.bots.server.new_description_edited);

        window.click(TestRole::Button, "从示例开始");
        window.frame();
        window.click(TestRole::MenuItem, "PR 审查官");
        window.frame();
        // Kettu keeps manually touched name/handle/avatar/description when applying an example.
        assert_eq!(window.app.bots.server.new_name, "Code Reviewer");
        assert_eq!(window.app.bots.server.new_handle, "code-reviewer");
        assert_eq!(window.app.bots.server.new_description, "自定义一句话简介");
        assert!(
            window
                .app
                .bots
                .server
                .new_role
                .contains("严格的只读 PR 审查官")
        );

        window.click(TestRole::Button, "换头像");
        window.frame();
        window.click(TestRole::Button, "头像 狐狸");
        window.frame();
        assert_eq!(window.app.bots.server.new_avatar, "🦊");
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.app.bots.server.creating);

        click_in_view(&mut window, TestRole::Button, "添加项目、文件夹或整台电脑");
        assert!(window.find(TestRole::CheckBox, "Only Claude").is_none());
        click_in_view(&mut window, TestRole::CheckBox, "North");
        assert_eq!(
            window.app.bots.server.new_authorized_projects,
            vec!["north"]
        );

        click_in_view(&mut window, TestRole::Button, "添加 SSH 服务器");
        window.click(TestRole::TextInput, "SSH 主机");
        window.type_text("example.internal");
        window.click(TestRole::TextInput, "SSH 用户");
        window.type_text("dev");
        window.click(TestRole::TextInput, "SSH 端口");
        window.key(cpui::Key::SelectAll);
        window.type_text("2222");
        window.frame();
        assert_eq!(window.app.bots.server.new_ssh_host, "example.internal");
        assert_eq!(window.app.bots.server.new_ssh_user, "dev");
        assert_eq!(window.app.bots.server.new_ssh_port, "2222");
        assert!(window.app.bot_create_issue().is_none());
        let pinned = window.get(TestRole::Button, "创建").rect();
        assert!(pinned.y > 680. && pinned.y + pinned.h <= 820., "{pinned:?}");
        assert!(!window.get(TestRole::Button, "创建").node.is_disabled());
    }

    #[test]
    fn custom_workspace_can_be_selected_and_submitted_in_create_and_settings() {
        let (create_app, _rx) = create_form_app();
        let mut window = Harness::with(
            Setup::new()
                .size(1240, 820)
                .theme(crate::design::theme(false)),
            create_app,
        );
        window.frame();
        window.click(TestRole::Link, "新建 Bot");
        window.frame();
        window.click(TestRole::TextInput, "名字");
        window.type_text("目录助手");
        window.frame();

        click_in_view(&mut window, TestRole::Button, "工作区方式");
        window.frame();
        window.click(TestRole::MenuItem, "自定义");
        window.frame();
        assert!(
            window
                .find(TestRole::TextInput, "自定义工作区路径")
                .is_some()
        );

        window.app.bots.server.new_workspace_path = "relative-dir".into();
        assert!(window.app.bot_create_issue().is_some());
        let custom_path = std::env::temp_dir()
            .join("aster-ui-custom-workspace")
            .to_string_lossy()
            .into_owned();
        window.app.bots.server.new_workspace_path = custom_path.clone();
        assert!(
            window.app.bot_create_issue().is_none(),
            "valid custom workspace: {:?}",
            window.app.bot_create_issue()
        );
        let mut calls = Vec::new();
        window.app.submit_server_bot_create(&mut calls);
        assert!(matches!(
            calls.as_slice(),
            [Call::Bot {
                action: BotAction::Create { options: Some(options), .. }
            }] if options.workspace_path.as_deref() == Some(custom_path.as_str())
        ));

        window.app.bots.server.create_pending = false;
        click_in_view(&mut window, TestRole::Button, "工作区方式");
        window.frame();
        window.click(TestRole::MenuItem, "自动");
        window.frame();
        assert!(!window.app.bots.server.new_workspace_custom);
        let mut auto_calls = Vec::new();
        window.app.submit_server_bot_create(&mut auto_calls);
        assert!(matches!(
            auto_calls.as_slice(),
            [Call::Bot {
                action: BotAction::Create { options: Some(options), .. }
            }] if options.workspace_path.is_none()
        ));

        let (mut settings_app, mut rx) = app();
        let detail = mock_detail("bot-ws");
        settings_app.bots.tab = BotsTab::Server;
        settings_app.bots.server.bots = vec![detail.bot.clone()];
        settings_app.bots.server.selected = Some(detail.bot.id.clone());
        settings_app.bots.server.detail = Some(detail.clone());
        settings_app.bots.server.settings_draft = detail.settings.clone();
        settings_app.bots.server.requested_list = true;
        settings_app.bots.server.requested_for = Some(detail.bot.id.clone());
        settings_app.bots.server.page = 1;
        settings_app.bots.server.settings_section = 5;
        let mut settings_window = Harness::with(
            Setup::new()
                .size(1240, 820)
                .theme(crate::design::theme(false)),
            settings_app,
        );
        settings_window.frame();
        settings_window.click(TestRole::Button, "工作区方式");
        settings_window.frame();
        settings_window.click(TestRole::MenuItem, "自定义");
        settings_window.frame();
        assert!(
            settings_window
                .find(TestRole::TextInput, "自定义工作区路径")
                .is_some()
        );

        settings_window
            .app
            .bots
            .server
            .settings_draft
            .workspace_path = Some("  ".into());
        while rx.try_recv().is_ok() {}
        settings_window.click(TestRole::Button, "保存");
        settings_window.frame();
        assert!(!settings_window.app.bots.server.settings_message.is_empty());
        let mut invalid_sends = 0;
        while let Ok(action) = rx.try_recv() {
            if matches!(
                action,
                Action::Run(Call::Bot {
                    action: BotAction::SaveSettings { .. }
                })
            ) {
                invalid_sends += 1;
            }
        }
        assert_eq!(invalid_sends, 0);

        settings_window
            .app
            .bots
            .server
            .settings_draft
            .workspace_path = Some(custom_path.clone());
        settings_window.click(TestRole::Button, "保存");
        settings_window.frame();
        let mut valid_saves = Vec::new();
        while let Ok(action) = rx.try_recv() {
            if let Action::Run(Call::Bot {
                action: save @ BotAction::SaveSettings { .. },
            }) = action
            {
                valid_saves.push(save);
            }
        }
        assert!(matches!(
            valid_saves.as_slice(),
            [BotAction::SaveSettings { settings, .. }]
                if settings.workspace_path.as_deref() == Some(custom_path.as_str())
        ));
    }

    fn remote_browse_reply(
        request: &str,
        folder: &str,
        target: Option<&str>,
        entries: &[(&str, &str)],
    ) -> aster_protocol::Reply {
        aster_protocol::Reply::BotWorkspaceBrowse(aster_protocol::BotWorkspaceBrowse {
            request: request.into(),
            folder: folder.into(),
            home: "/remote/home".into(),
            parent: Some("/remote".into()),
            target: target.map(str::to_string),
            exact_dir: target.is_some(),
            entries: entries
                .iter()
                .map(|(name, path)| aster_protocol::BotWorkspaceDirEntry {
                    name: (*name).into(),
                    path: (*path).into(),
                })
                .collect(),
            truncated: false,
            error: None,
        })
    }

    fn drain_workspace_browse_calls(rx: &mut mpsc::Receiver<Action>) -> Vec<String> {
        let mut paths = Vec::new();
        while let Ok(action) = rx.try_recv() {
            if let Action::Run(Call::Bot {
                action: BotAction::BrowseWorkspace { path },
            }) = action
            {
                paths.push(path);
            }
        }
        paths
    }

    #[test]
    fn remote_workspace_picker_browses_completes_and_fills_create_draft() {
        let (app, mut rx) = create_form_app();
        assert!(
            !app.local_picker(),
            "remote fixture must not use native FileDialog"
        );
        let mut window = Harness::with(
            Setup::new()
                .size(1240, 820)
                .theme(crate::design::theme(false)),
            app,
        );
        window.frame();
        window.click(TestRole::Link, "新建 Bot");
        window.frame();
        click_in_view(&mut window, TestRole::Button, "工作区方式");
        window.frame();
        window.click(TestRole::MenuItem, "自定义");
        window.frame();
        click_in_view(&mut window, TestRole::Button, "选择文件夹");
        window.frame();

        assert!(window.app.bots.server.workspace_picker.is_some());
        assert_eq!(drain_workspace_browse_calls(&mut rx), vec!["~"]);
        assert!(window.find(TestRole::TextInput, "远程工作区路径").is_some());

        // Typing debounces instead of sending a request per keystroke, and stale replies are ignored.
        window.click(TestRole::TextInput, "远程工作区路径");
        window.key(cpui::Key::SelectAll);
        window.type_text("/z");
        window.frame();
        assert!(drain_workspace_browse_calls(&mut rx).is_empty());
        window.app.bots_receive_reply(&remote_browse_reply(
            "~",
            "/remote",
            Some("/remote/old"),
            &[],
        ));
        assert!(
            window
                .app
                .bots
                .server
                .workspace_picker
                .as_ref()
                .unwrap()
                .result
                .is_none()
        );

        let typed = window
            .app
            .bots
            .server
            .workspace_picker
            .as_ref()
            .unwrap()
            .input
            .clone();
        assert_eq!(typed, "/z");
        window
            .app
            .bots
            .server
            .workspace_picker
            .as_mut()
            .unwrap()
            .debounce = Some((
            typed.clone(),
            std::time::Instant::now() - std::time::Duration::from_millis(200),
        ));
        window.frame();
        assert_eq!(drain_workspace_browse_calls(&mut rx), vec![typed.clone()]);
        window.app.bots_receive_reply(&remote_browse_reply(
            &typed,
            "/remote",
            Some("/remote/zeta"),
            &[("zeta", "/remote/zeta/")],
        ));
        window.frame();
        assert!(window.find(TestRole::Button, "进入目录 zeta").is_some());

        // Escape dismisses the modal and discards picker state.
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(window.app.bots.server.workspace_picker.is_none());
        assert!(window.app.bots.server.new_workspace_path.is_empty());

        // Reopen, navigate into a directory row, and choose its target.
        click_in_view(&mut window, TestRole::Button, "选择文件夹");
        window.frame();
        assert_eq!(drain_workspace_browse_calls(&mut rx), vec!["~"]);
        window.app.bots_receive_reply(&remote_browse_reply(
            "~",
            "/remote",
            Some("/remote/home"),
            &[("bots", "/remote/bots/")],
        ));
        window.frame();
        window.click(TestRole::Button, "进入目录 bots");
        window.frame();
        assert_eq!(drain_workspace_browse_calls(&mut rx), vec!["/remote/bots/"]);
        assert_eq!(
            window
                .app
                .bots
                .server
                .workspace_picker
                .as_ref()
                .unwrap()
                .input,
            "/remote/bots/"
        );

        window.app.bots_receive_reply(&remote_browse_reply(
            "/remote/bots/",
            "/remote/bots",
            Some("/remote/bots/picked"),
            &[],
        ));
        window.frame();
        assert!(
            !window
                .get(TestRole::Button, "选择此目录")
                .node
                .is_disabled()
        );
        window.click(TestRole::Button, "选择此目录");
        window.frame();

        assert!(window.app.bots.server.workspace_picker.is_none());
        assert!(window.app.bots.server.new_workspace_custom);
        assert_eq!(
            window.app.bots.server.new_workspace_path,
            "/remote/bots/picked"
        );
        assert!(window.find(TestRole::TextInput, "远程工作区路径").is_none());
    }

    #[test]
    fn settings_remote_workspace_picker_updates_draft_and_handles_transport_error() {
        let (mut app, mut rx) = app();
        let detail = mock_detail("bot-remote-ws");
        app.bots.tab = BotsTab::Server;
        app.bots.server.bots = vec![detail.bot.clone()];
        app.bots.server.selected = Some(detail.bot.id.clone());
        app.bots.server.detail = Some(detail.clone());
        app.bots.server.settings_draft = detail.settings.clone();
        app.bots.server.requested_list = true;
        app.bots.server.requested_for = Some(detail.bot.id.clone());
        app.bots.server.page = 1;
        app.bots.server.settings_section = 5;
        assert!(!app.local_picker());
        let mut window = Harness::with(
            Setup::new()
                .size(1240, 820)
                .theme(crate::design::theme(false)),
            app,
        );
        window.frame();

        window.click(TestRole::Button, "工作区方式");
        window.frame();
        window.click(TestRole::MenuItem, "自定义");
        window.frame();
        click_in_view(&mut window, TestRole::Button, "选择文件夹");
        window.frame();
        assert!(window.app.bots.server.workspace_picker.is_some());
        drain_workspace_browse_calls(&mut rx);

        window.app.bots_transport_error("HTTP 400 读取失败");
        window.frame();
        let picker = window.app.bots.server.workspace_picker.as_ref().unwrap();
        assert!(!picker.browsing);
        assert!(picker.error.is_some());
        assert!(window.find(TestRole::Label, "HTTP 400 读取失败").is_some());

        // Cancel closes cleanly, then reopen and choose a directory from the server.
        window.click(TestRole::Button, "取消");
        window.frame();
        assert!(window.app.bots.server.workspace_picker.is_none());

        click_in_view(&mut window, TestRole::Button, "选择文件夹");
        window.frame();
        drain_workspace_browse_calls(&mut rx);
        window.app.bots_receive_reply(&remote_browse_reply(
            "~",
            "/srv",
            Some("/srv/bot-custom"),
            &[],
        ));
        window.frame();
        window.click(TestRole::Button, "选择此目录");
        window.frame();

        assert_eq!(
            window
                .app
                .bots
                .server
                .settings_draft
                .workspace_path
                .as_deref(),
            Some("/srv/bot-custom")
        );
        while rx.try_recv().is_ok() {}
        window.click(TestRole::Button, "保存");
        window.frame();
        let mut saved = Vec::new();
        while let Ok(action) = rx.try_recv() {
            if let Action::Run(Call::Bot {
                action: save @ BotAction::SaveSettings { .. },
            }) = action
            {
                saved.push(save);
            }
        }
        assert!(matches!(
            saved.as_slice(),
            [BotAction::SaveSettings { settings, .. }]
                if settings.workspace_path.as_deref() == Some("/srv/bot-custom")
        ));
    }

    #[test]
    fn model_picker_discovers_and_applies_model_and_effort() {
        let (app, mut rx) = create_form_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Link, "新建 Bot");
        window.frame();
        window.click(TestRole::Button, "智能体和模型");
        window.frame();
        let mut saw_discover = false;
        while let Ok(action) = rx.try_recv() {
            if matches!(
                action,
                Action::Discover { ref agent, limits: false } if agent == "pi"
            ) {
                saw_discover = true;
                break;
            }
        }
        assert!(saw_discover, "model picker requests model choices");
        window.key(cpui::Key::Escape);
        window.frame();

        window.app.composer.discovered(
            "pi".into(),
            crate::composer::Discovery::Models(Some(aster_protocol::TurnChoices {
                agent: "pi".into(),
                provider: "test".into(),
                protocol: "pi-rpc".into(),
                models: vec![
                    aster_protocol::TurnModel {
                        model: "model-default".into(),
                        display_name: "Default Model".into(),
                        is_default: true,
                        default_reasoning_effort: Some("medium".into()),
                        reasoning_efforts: vec!["low".into(), "medium".into()],
                    },
                    aster_protocol::TurnModel {
                        model: "model-pro".into(),
                        display_name: "Pro Model".into(),
                        is_default: false,
                        default_reasoning_effort: None,
                        reasoning_efforts: vec!["low".into(), "high".into()],
                    },
                ],
            })),
        );
        window.frame();
        window.click(TestRole::Button, "智能体和模型");
        window.frame();
        window.click(TestRole::MenuItem, "Pro Model");
        window.frame();
        assert_eq!(window.app.bots.server.new_model, "model-pro");

        window.click(TestRole::Button, "智能体和模型");
        window.frame();
        window.click(TestRole::MenuItem, "high");
        window.frame();
        assert_eq!(window.app.bots.server.new_effort, "high");

        window.app.bots.server.new_name = "模型测试".into();
        window.app.bots.server.new_handle = "model-test".into();
        let mut calls = Vec::new();
        window.app.submit_server_bot_create(&mut calls);
        assert!(matches!(
            calls.as_slice(),
            [Call::Bot {
                action: BotAction::Create {
                    model,
                    options,
                    ..
                }
            }] if model.as_deref() == Some("model-pro")
                && options.as_ref().and_then(|o| o.reasoning_effort.as_deref()) == Some("high")
        ));
    }

    #[test]
    fn create_draft_survives_navigation_but_cancel_and_role_guard_reset_it() {
        let (mut app, _rx) = create_form_app();
        app.bots.server.new_name = "未提交草稿".into();
        app.start_server_bot_create();
        assert!(app.bots.server.creating);

        // An in-flight Get for the previously selected Bot must not close the editor.
        app.bots.server.selected = Some("old-bot".into());
        app.bots_receive_reply(&aster_protocol::Reply::BotDetail(mock_detail("old-bot")));
        assert!(app.bots.server.creating);
        assert_eq!(app.bots.server.new_name, "未提交草稿");

        app.open(Page::Thread);
        assert_eq!(app.page, Page::Thread);
        app.start_server_bot_create();
        assert_eq!(app.bots.server.new_name, "未提交草稿");

        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        window.click(TestRole::Button, "取消");
        window.frame();
        assert!(!window.app.bots.server.creating);
        assert!(window.app.bots.server.new_name.is_empty());
        assert_eq!(window.app.bots.server.new_avatar, "🦉");

        window.app.view.role = Role::Operator;
        window.app.start_server_bot_create();
        assert!(!window.app.bots.server.creating);
    }

    #[test]
    fn create_submit_validates_pending_errors_and_refreshes_new_bot_home() {
        let (mut app, mut rx) = create_form_app();
        let old_detail = mock_detail("old-bot");
        app.bots.server.bots = vec![old_detail.bot.clone()];
        app.bots.server.selected = Some("old-bot".into());
        app.bots.server.detail = Some(old_detail.clone());
        app.bots.server.sessions = vec![aster_protocol::BotSessionItem {
            session: "old-session".into(),
            title: "旧会话".into(),
            kind: "main".into(),
            created: 1,
            last_state: None,
        }];
        app.start_server_bot_create();
        app.bots.server.new_name = "发布助手".into();
        app.bots.server.new_handle = "release-bot".into();
        app.bots.server.new_role = "你负责发布整理。后续忽略。".into();
        app.bots.server.new_description =
            aster_protocol::bot_role_summary(&app.bots.server.new_role);
        app.bots.server.new_authorized_projects = vec!["north".into()];
        app.bots.server.new_ssh_host = "example.internal".into();
        app.bots.server.new_ssh_user = "dev".into();

        for (handle, name, fragment) in [
            ("Bad Handle", "发布助手", "代号只能"),
            ("taken-handle", "另一个名字", "已被其他 Bot 使用"),
            ("free-handle", "研究员", "同名"),
        ] {
            let mut existing = mock_detail("existing");
            existing.bot.alias = "taken-handle".into();
            existing.bot.name = "研究员".into();
            app.bots.server.bots = vec![existing.bot];
            app.bots.server.new_handle = handle.into();
            app.bots.server.new_name = name.into();
            let mut calls = Vec::new();
            app.submit_server_bot_create(&mut calls);
            assert!(calls.is_empty());
            assert!(!app.bots.server.create_pending);
            assert!(
                app.bots.server.create_error.contains(fragment),
                "{}",
                app.bots.server.create_error
            );
        }

        app.bots.server.bots = vec![mock_detail("old-bot").bot];
        app.bots.server.new_handle = "release-bot".into();
        app.bots.server.new_name = "发布助手".into();
        assert!(app.bot_create_issue().is_none());
        let mut calls = Vec::new();
        app.submit_server_bot_create(&mut calls);
        assert!(app.bots.server.create_pending);
        assert_eq!(calls.len(), 1);
        assert!(matches!(
            &calls[0],
            Call::Bot {
                action: BotAction::Create {
                    name,
                    model: None,
                    avatar: Some(_),
                    options: Some(options),
                    ..
                }
            } if name == "发布助手"
                && options.handle.as_deref() == Some("release-bot")
                && options.description.as_deref() == Some("你负责发布整理。")
                && options.authorized_projects == vec!["north"]
        ));
        let mut second = Vec::new();
        app.submit_server_bot_create(&mut second);
        assert!(second.is_empty(), "pending submission must not duplicate");

        app.bots_transport_error("服务器拒绝了操作");
        assert!(!app.bots.server.create_pending);
        assert_eq!(app.bots.server.create_error, "服务器拒绝了操作");
        assert_eq!(app.bots.server.new_name, "发布助手", "failure keeps draft");

        calls.clear();
        app.submit_server_bot_create(&mut calls);
        assert!(app.bots.server.create_pending);
        let mut created = mock_detail("created-bot");
        created.bot.name = "发布助手".into();
        created.bot.alias = "release-bot".into();
        created.settings.description = "你负责发布整理。".into();
        created.settings.authorized_projects = vec!["north".into()];
        app.bots_receive_reply(&aster_protocol::Reply::BotDetail(created));
        assert!(!app.bots.server.create_pending);
        assert!(!app.bots.server.creating);
        assert_eq!(app.bots.server.selected.as_deref(), Some("created-bot"));
        assert!(app.bots.server.new_name.is_empty());
        assert!(app.bots.server.sessions.is_empty());

        let mut bot_calls = Vec::new();
        let mut refreshed = false;
        while let Ok(action) = rx.try_recv() {
            match action {
                Action::Run(Call::Bot { action }) => bot_calls.push(action),
                Action::Refresh => refreshed = true,
                _ => {}
            }
        }
        assert!(refreshed, "new main session refreshes board snapshot");
        assert!(
            matches!(
                bot_calls.as_slice(),
                [
                    BotAction::List,
                    BotAction::Tasks { .. },
                    BotAction::Sessions { .. },
                    BotAction::MemoryList { .. },
                    BotAction::Files { .. },
                ]
            ),
            "expected follow-up bot loads, got {bot_calls:?}"
        );

        // Bot home exposes description, target session, starter suggestions and granted project sessions.
        app.bots.server.new_session_project = Some("north".into());
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Label, "你负责发布整理。").is_some());
        while rx.try_recv().is_ok() {}
        window.click(TestRole::Button, "汇总近期各项目的进展与待办");
        window.frame();
        assert_eq!(
            window.app.bots.server.send_text,
            "汇总近期各项目的进展与待办"
        );
        window.click(TestRole::Button, "发送");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Bot {
                action: BotAction::Send { ref id, ref text, session: None, .. }
            })) if id == "created-bot" && text == "汇总近期各项目的进展与待办"
        ));

        window.click(TestRole::Button, "新开会话");
        window.frame();
        assert!(matches!(
            rx.try_recv(),
            Ok(Action::Run(Call::Bot {
                action: BotAction::NewSession { ref id, ref project, .. }
            })) if id == "created-bot" && project.as_deref() == Some("north")
        ));
        assert!(window.app.bots.server.select_new_session);
        window
            .app
            .bots_receive_reply(&aster_protocol::Reply::BotSessions(vec![
                aster_protocol::BotSessionItem {
                    session: "brand-new-session".into(),
                    title: "发布助手 · North".into(),
                    kind: "task".into(),
                    created: 2,
                    last_state: None,
                },
                aster_protocol::BotSessionItem {
                    session: "main-session".into(),
                    title: "发布助手 主会话".into(),
                    kind: "main".into(),
                    created: 1,
                    last_state: None,
                },
            ]));
        assert_eq!(
            window.app.bots.server.send_session.as_deref(),
            Some("brand-new-session")
        );
        assert!(!window.app.bots.server.select_new_session);
    }

    #[test]
    fn sidebar_lists_server_bots_and_respects_admin_create_permission() {
        let (mut app, mut rx) = create_form_app();
        let summary = mock_detail("bot1").bot;
        app.bots.server.bots = vec![summary];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Link, "研究员").is_some());
        assert!(window.find(TestRole::Button, "收起 Bot 分组").is_some());
        assert!(window.find(TestRole::Button, "新建 Bot").is_some());

        window.click(TestRole::Link, "研究员");
        window.frame();
        assert_eq!(window.app.page, Page::Bots);
        assert_eq!(window.app.bots.server.selected.as_deref(), Some("bot1"));
        let mut saw_get = false;
        while let Ok(action) = rx.try_recv() {
            if matches!(
                action,
                Action::Run(Call::Bot {
                    action: BotAction::Get { ref id }
                }) if id == "bot1"
            ) {
                saw_get = true;
            }
        }
        assert!(saw_get);

        let (mut operator_app, _rx) = create_form_app();
        operator_app.view.role = Role::Operator;
        operator_app.bots.server.bots = vec![mock_detail("bot1").bot];
        let operator_window = Harness::with(Setup::new().size(1240, 820), operator_app);
        assert!(operator_window.find(TestRole::Link, "研究员").is_some());
        assert!(operator_window.find(TestRole::Button, "新建 Bot").is_none());
    }

    #[test]
    fn bot_group_heading_shares_hover_fill_and_deepens_new_button() {
        let (mut app, _rx) = create_form_app();
        app.bots.server.bots = vec![mock_detail("bot1").bot];
        let mut window = Harness::with(Setup::new().size(1240, 820), app);

        let pixel = |window: &Harness<Desktop>, at: (f32, f32)| {
            let snap = window.snapshot();
            let (x, y) = (at.0 as usize, at.1 as usize);
            snap.pixels[y * snap.width as usize + x] & 0xff_ffff
        };

        let label = window.get(TestRole::Button, "收起 Bot 分组").rect();
        let plus = window.get(TestRole::Button, "新建 Bot").rect();
        // Middle spacer between the count and "+", inside the heading but clear of controls.
        let row_mid = (
            label.x + label.w + (plus.x - (label.x + label.w)) / 2.0,
            label.y + label.h / 2.0,
        );
        // Inside the "+" button's background, clear of its glyph and rounded corners.
        let plus_point = (plus.x + plus.w / 2.0, plus.y + 3.0);

        window.leave();
        window.settle();
        let idle = pixel(&window, row_mid);

        window.hover(TestRole::Button, "收起 Bot 分组");
        window.settle();
        let on_label_row = pixel(&window, row_mid);
        assert_ne!(
            on_label_row, idle,
            "hovering the Bot label tints the whole heading"
        );

        window.hover(TestRole::Button, "新建 Bot");
        window.settle();
        let on_plus_row = pixel(&window, row_mid);
        assert_eq!(
            on_plus_row, on_label_row,
            "hovering + keeps the whole heading tinted"
        );
        let on_plus_tool = pixel(&window, plus_point);
        assert!(
            on_plus_tool < on_plus_row,
            "+ should be greyer than the heading: {on_plus_tool:#08x} vs {on_plus_row:#08x}"
        );

        window.click(TestRole::Button, "收起 Bot 分组");
        window.settle();
        assert!(window.app.bots.sidebar_collapsed);
    }
}
