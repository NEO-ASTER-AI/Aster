//! Local role profiles. Work stays in a real host session and inherits its permissions.
use super::*;
use serde::{Deserialize, Serialize};
mod settings;
mod workbench;
use workbench::Workbench;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BotsTab {
    #[default]
    Local,
    Server,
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
            self.switch_bot(Some(index));
            self.open(Page::Bots);
        }
    }

    pub(crate) fn bot_link(&mut self, ui: &mut Ui<'_>) {
        let count = self.profiles().len();
        let mut active = self.page == Page::Bots;
        let link = ui
            .sidebar_item(
                &mut active,
                true,
                if count == 0 {
                    "新建机器人"
                } else {
                    "机器人"
                },
            )
            .icon(if count == 0 { I::PlusCircle } else { I::Users });
        let link = if count > 0 {
            link.badge(count.to_string())
        } else {
            link
        };
        if link.clicked() {
            self.open(Page::Bots);
            ui.close_dialog("nav");
        }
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
    }
    pub(crate) fn bots_open_server_tab(&mut self) {
        self.bots.tab = BotsTab::Server;
        self.bots.server.requested_list = false;
        if self.page != Page::Bots {
            self.open(Page::Bots);
        }
    }

    pub(crate) fn start_server_bot_create(&mut self) {
        self.bots_open_server_tab();
        self.bots.server.creating = true;
        self.bots.server.create_error.clear();
        self.bots.server.new_name.clear();
        self.bots.server.new_role.clear();
        self.bots.server.new_model.clear();
        if self.bots.server.new_agent.is_empty() {
            self.bots.server.new_agent = self
                .view
                .agents
                .first()
                .cloned()
                .unwrap_or_else(|| self.agent.clone());
        }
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
    fn local_form_stays_default_and_toggle_switches_to_server_workbench() {
        let (app, _) = app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.frame();
        assert!(window.find(TestRole::Button, "角色档案").is_some());
        assert!(window.find(TestRole::Button, "Bot 工作台").is_some());
        let name = window.only(TestRole::TextInput).rect();
        // The old local profile form is still the default page and its first input
        // remains in the original first-screen region (workbench_parity clicks it).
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
}
