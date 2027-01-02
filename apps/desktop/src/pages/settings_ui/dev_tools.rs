//! Per-machine Developer Tools settings page: Git/GitHub CLI probing and in-app
//! `gh auth login`, worktree defaults, terminal Shell, and copy/paste chord policy.
//!
//! All RPCs go through the target `Desktop`'s own worker (`app.run`), so `self`
//! targets the workspace host and `settings_scope.other` targets the selected machine.

use super::{group, row, segmented};
use crate::{Desktop, design};
use aster_protocol::{
    Call, DevToolAction, DevToolsSettings, DevToolsStatus, GhLoginKind, GhLoginState, GhState,
    NewSessionWorkspace, Reply, SecretString,
};
use cpui::{FileDialog, IconName as I, Ui};
use std::time::{Duration, Instant};

const GH_INSTALL_URL: &str = "https://cli.github.com/";
const GH_LOGIN_URL: &str = "https://github.com/login/device";
const LOGIN_POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LoginTab {
    #[default]
    Web,
    Token,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathKind {
    WorktreeRoot,
    Shell,
}

#[derive(Default)]
pub(crate) struct DevToolsState {
    status: Option<DevToolsStatus>,
    draft: DevToolsSettings,
    draft_ready: bool,
    loading: bool,
    pending_saves: usize,
    logout_busy: bool,
    error: String,
    feedback: String,
    web_opened: bool,
    login_open: bool,
    login_tab: LoginTab,
    login_state: Option<GhLoginState>,
    token_input: String,
    login_error: String,
    next_poll: Option<Instant>,
    logout_confirm: bool,
    path_dialog: Option<PathKind>,
    path_input: String,
    selected_project: String,
}

fn status_of(app: &Desktop) -> Option<DevToolsStatus> {
    app.dev_tools.status.clone()
}

fn request_status(app: &mut Desktop) {
    app.dev_tools.loading = true;
    app.dev_tools.error.clear();
    app.run(Call::DevTools {
        action: DevToolAction::Status,
    });
}

fn request_save(app: &mut Desktop, settings: DevToolsSettings) {
    app.dev_tools.draft = settings.clone();
    app.dev_tools.pending_saves += 1;
    app.dev_tools.feedback.clear();
    app.dev_tools.error.clear();
    app.run(Call::DevTools {
        action: DevToolAction::Save { settings },
    });
}

fn login_is_active(login: &Option<GhLoginState>) -> bool {
    login
        .as_ref()
        .is_some_and(|l| matches!(l.kind, GhLoginKind::Starting | GhLoginKind::Waiting))
}

fn close_login<K: std::hash::Hash + Clone>(app: &mut Desktop, ui: &mut Ui<'_>, key: K) {
    if login_is_active(&app.dev_tools.login_state) {
        app.run(Call::DevTools {
            action: DevToolAction::LoginCancel,
        });
    }
    ui.close_dialog(key.clone());
    app.dev_tools.login_open = false;
    app.dev_tools.login_state = None;
    app.dev_tools.token_input.clear();
    app.dev_tools.login_error.clear();
    app.dev_tools.web_opened = false;
    app.dev_tools.next_poll = None;
}

impl Desktop {
    pub(crate) fn receive_dev_tools(
        &mut self,
        action: DevToolAction,
        result: Result<Reply, String>,
    ) {
        match &action {
            DevToolAction::Status => self.dev_tools.loading = false,
            DevToolAction::Save { .. } => {
                self.dev_tools.pending_saves = self.dev_tools.pending_saves.saturating_sub(1);
            }
            DevToolAction::Logout { .. } => self.dev_tools.logout_busy = false,
            _ => {}
        }
        let Ok(reply) = result else {
            let message = result.unwrap_err();
            match action {
                DevToolAction::Status => self.dev_tools.error = message,
                DevToolAction::Save { .. } => {
                    self.dev_tools.error = format!("保存失败：{message}");
                    if let Some(status) = &self.dev_tools.status {
                        self.dev_tools.draft = status.settings.clone();
                    }
                }
                DevToolAction::Logout { .. } => self.dev_tools.error = message,
                _ => self.dev_tools.login_error = message,
            }
            return;
        };
        match reply {
            Reply::DevToolsStatus(status) => {
                let from_save = matches!(action, DevToolAction::Save { .. });
                let save_ok = from_save && status.error.is_none();
                self.dev_tools.error = status.error.clone().unwrap_or_default();
                self.view.terminal_ctrl_copy_paste = status.settings.ctrl_copy_paste;
                self.dev_tools.draft = status.settings.clone();
                self.dev_tools.draft_ready = true;
                self.dev_tools.status = Some(status);
                if save_ok {
                    self.dev_tools.path_dialog = None;
                    self.dev_tools.path_input.clear();
                    self.dev_tools.feedback = "设置已保存到目标电脑。".into();
                }
            }
            Reply::GhLogin(login) => {
                if !self.dev_tools.login_open {
                    return;
                }
                self.dev_tools.login_error.clear();
                if login.kind == GhLoginKind::Idle {
                    // Server forgot a previously tracked attempt; show restart action.
                    if self
                        .dev_tools
                        .login_state
                        .as_ref()
                        .is_some_and(|s| !s.id.is_empty())
                    {
                        self.dev_tools.login_state = Some(login);
                    }
                    return;
                }
                if let Some(current) = &self.dev_tools.login_state
                    && !current.id.is_empty()
                    && !login.id.is_empty()
                    && current.id != login.id
                    && matches!(login.kind, GhLoginKind::Cancelled)
                {
                    // Ignore late cancel confirmations from a superseded attempt.
                    return;
                }
                if login.kind == GhLoginKind::Succeeded {
                    self.dev_tools.login_open = false;
                    self.dev_tools.token_input.clear();
                    self.dev_tools.login_state = Some(login.clone());
                    self.dev_tools.next_poll = None;
                    self.dev_tools.feedback = "GitHub CLI 已登录授权。".into();
                    if let Some(status) = &mut self.dev_tools.status {
                        status.gh.state = GhState::Ready;
                        status.gh.account = login.account.clone();
                        status.gh.detail = None;
                    }
                    request_status(self);
                    return;
                }
                self.dev_tools.login_state = Some(login);
            }
            _ => {}
        }
    }
}

fn open_https_url(raw: &str) -> Result<(), String> {
    let url = url::Url::parse(raw).map_err(|_| "无效的链接地址".to_owned())?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err("仅允许打开 HTTPS 链接".into());
    }
    #[cfg(target_os = "macos")]
    let mut opener = std::process::Command::new("open");
    #[cfg(windows)]
    let mut opener = {
        let mut command = std::process::Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut opener = std::process::Command::new("xdg-open");
    let child = opener.arg(url.as_str()).spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(error) => Err(format!("无法打开系统浏览器：{error}")),
    }
}

fn machine_label(app: &Desktop) -> String {
    if app.managed_address.as_deref() == Some(app.address.as_str()) {
        "本机".to_owned()
    } else {
        app.account
            .name(&app.address)
            .map(str::to_owned)
            .unwrap_or_else(|| app.address.clone())
    }
}

fn is_local_target(app: &Desktop) -> bool {
    app.managed_address.as_deref() == Some(app.address.as_str())
}

fn workspace_mode_label(mode: NewSessionWorkspace) -> &'static str {
    match mode {
        NewSessionWorkspace::Local => "本地文件夹",
        NewSessionWorkspace::Worktree => "新工作树",
        NewSessionWorkspace::Remember => "记住各项目上次选择",
    }
}

fn shell_label(app: &Desktop, draft: &DevToolsSettings) -> String {
    if let Some(path) = &draft.shell_path {
        return path.clone();
    }
    status_of(app)
        .map(|status| status.default_shell)
        .unwrap_or_else(|| "系统默认".into())
}

pub(in crate::pages) fn devtools_tab(app: &mut Desktop, ui: &mut Ui<'_>) {
    if !app.dev_tools.draft_ready && !app.dev_tools.loading && app.dev_tools.error.is_empty() {
        request_status(app);
    }

    // Sync cpui dialog map to state flags on programmatic close.
    let login_key = ("gh-login", app.pane, app.address.clone());
    if !app.dev_tools.login_open && ui.is_dialog_open(login_key.clone()) {
        ui.close_dialog(login_key.clone());
    }
    let path_key = ("devtools-path", app.pane, app.address.clone());
    if app.dev_tools.path_dialog.is_none() && ui.is_dialog_open(path_key.clone()) {
        ui.close_dialog(path_key.clone());
    }

    // Native file dialog result for local target browsing.
    if let Some([path]) = ui.file_dialog_result(("devtools-browse", app.pane, app.address.clone()))
        && let Some(text) = path.to_str()
    {
        app.dev_tools.path_input = text.to_owned();
    }

    ui.scroll().fill().children(|ui| {
        ui.column()
            .w_fill()
            .p(20.)
            .pt(4.)
            .items_center()
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .max_w(576.)
                    .gap(18.)
                    .children(|ui| {
                        header(ui, app);
                        render_banners(ui, app);

                        let mut draft = app.dev_tools.draft.clone();
                        let can_edit = status_of(app).is_some_and(|status| status.can_edit);

                        group(ui, "Git 与 GitHub", |ui| {
                            render_git_tools_group(app, ui, &mut draft, can_edit);
                        });
                        group(ui, "工作树", |ui| {
                            render_worktrees_group(app, ui, &mut draft, can_edit);
                        });
                        group(ui, "终端", |ui| {
                            let mut first = true;
                            let detail = match status_of(app) {
                                Some(status) if status.platform == "windows" => {
                                    "未指定时使用系统默认 Shell；可选择 pwsh、PowerShell 或其他程序。"
                                        .to_owned()
                                }
                                _ => {
                                    "默认使用主机 Shell，也可以选择其他程序。".to_owned()
                                }
                            };
                            row(ui, &mut first, "Shell", &detail, |ui| {
                                ui.row().gap(6.).items_center().children(|ui| {
                                    let label = shell_label(app, &draft);
                                    ui.text(label.clone())
                                        .text_size(12.)
                                        .mono()
                                        .muted()
                                        .w(140.)
                                        .truncate()
                                        .tooltip(label);
                                    if can_edit {
                                        if ui.button("选择…").outline().small().clicked() {
                                            open_path_dialog(app, ui, PathKind::Shell);
                                        }
                                        if draft.shell_path.is_some()
                                            && ui.button("重置").ghost().small().clicked()
                                        {
                                            draft.shell_path = None;
                                        }
                                    }
                                });
                            });
                        });
                        group(ui, "快捷键", |ui| {
                            let mut first = true;
                            row(
                                ui,
                                &mut first,
                                "使用 Ctrl+C / Ctrl+V 复制和粘贴",
                                "选中文本时按 Ctrl+C 复制（发送中断用下方 Ctrl+C 按键），按 Ctrl+V 直接粘贴到终端。",
                                |ui| {
                                    if can_edit {
                                        ui.switch(&mut draft.ctrl_copy_paste, "")
                                            .aria_label("使用 Ctrl+C / Ctrl+V 复制和粘贴")
                                            .response();
                                    } else {
                                        ui.text(if draft.ctrl_copy_paste { "开启" } else { "关闭" })
                                            .text_size(12.)
                                            .muted();
                                    }
                                },
                            );
                        });

                        if draft != app.dev_tools.draft && can_edit {
                            request_save(app, draft);
                        }
                    });
            });
    });

    render_gh_login_dialog(app, ui, login_key.clone());
    render_logout_dialog(app, ui);
    render_path_dialog(app, ui, path_key.clone());
}

fn header(ui: &mut Ui<'_>, app: &mut Desktop) {
    ui.row().w_fill().items_center().gap(10.).children(|ui| {
        ui.column().w_fill().gap(4.).children(|ui| {
            ui.text("开发工具").text_size(22.).font_medium();
            ui.text("智能体用到的 Git、工作树和终端。")
                .muted()
                .text_sm()
                .w_fill()
                .line_height(18.);
        });
        if ui
            .button("刷新")
            .icon(I::Refresh)
            .small()
            .outline()
            .disabled(app.dev_tools.loading)
            .clicked()
        {
            app.dev_tools.feedback.clear();
            request_status(app);
        }
    });
}

fn render_banners(ui: &mut Ui<'_>, app: &mut Desktop) {
    let t = ui.theme();
    let status = status_of(app);
    if let Some(status) = &status
        && !status.can_edit
    {
        ui.text("当前仅有只读权限：修改设置和 GitHub 登录授权需要这台电脑的管理员权限。")
            .text_size(12.)
            .muted()
            .w_fill();
    }
    if !app.dev_tools.error.is_empty() && app.dev_tools.path_dialog.is_none() {
        ui.column()
            .w_fill()
            .p(10.)
            .rounded(8.)
            .bg(design::chip_bg(t.is_dark()))
            .border(1., t.danger)
            .gap(6.)
            .children(|ui| {
                ui.text(&app.dev_tools.error)
                    .text_size(12.)
                    .text_color(t.danger)
                    .w_fill();
                if app.dev_tools.status.is_none() && ui.button("重试").small().outline().clicked()
                {
                    request_status(app);
                }
            });
    }
    if !app.dev_tools.feedback.is_empty() {
        ui.text(&app.dev_tools.feedback)
            .text_size(12.)
            .text_color(t.success)
            .w_fill();
    }
}

fn render_git_tools_group(
    app: &mut Desktop,
    ui: &mut Ui<'_>,
    draft: &mut DevToolsSettings,
    can_edit: bool,
) {
    let t = ui.theme();
    let status = status_of(app);
    let loading = status.is_none() || app.dev_tools.loading && !app.dev_tools.draft_ready;
    let mut first = true;

    row(
        ui,
        &mut first,
        "Git",
        "会话中的分支、更改和提交。",
        |ui| match &status {
            None if loading => {
                ui.text("正在检测…").text_size(12.).muted();
            }
            None => {
                ui.text("状态未读取").text_size(12.).muted();
            }
            Some(status) if status.git.found => {
                ui.row().gap(6.).items_center().children(|ui| {
                    if let Some(version) = &status.git.version {
                        ui.text(version).mono().text_size(12.).muted().truncate();
                    }
                    design::badge(ui, "● 已找到", t.success);
                });
            }
            Some(_) => {
                design::badge(ui, "在 PATH 中未找到", t.warning);
            }
        },
    );

    let gh_detail = status
        .as_ref()
        .and_then(|s| s.gh.detail.clone())
        .filter(|d| !d.is_empty());
    let mut gh_desc = "通过 gh 查看 PR 及其检查结果。".to_owned();
    if let Some(source) = status.as_ref().and_then(|s| s.gh.token_source.as_deref())
        && matches!(source, "GH_TOKEN" | "GITHUB_TOKEN")
    {
        gh_desc.push_str(&format!(" 当前凭据来自环境变量 {source}。"));
    }
    if status
        .as_ref()
        .is_some_and(|s| s.gh.state == GhState::Unavailable)
        && let Some(detail) = &gh_detail
    {
        gh_desc = format!("{detail}（可重试或重新登录）");
    }
    row(ui, &mut first, "GitHub CLI", &gh_desc, |ui| {
        let Some(status) = &status else {
            ui.text("正在检测…").text_size(12.).muted();
            return;
        };
        let can_login = status.can_login;
        match status.gh.state {
            GhState::NotInstalled => {
                ui.row().gap(8.).items_center().children(|ui| {
                    design::badge(ui, "未安装", t.muted_foreground);
                    if ui.button("安装 GitHub CLI").outline().small().clicked()
                        && let Err(message) = open_https_url(GH_INSTALL_URL)
                    {
                        app.dev_tools.error = message;
                    }
                });
            }
            GhState::SignedOut => {
                ui.row().gap(6.).items_center().children(|ui| {
                    design::badge(ui, "● 未登录", t.warning);
                    if design::icon(ui, "复制 gh auth login 命令", I::Copy) {
                        ui.copy_text("gh auth login");
                    }
                    let clicked = ui
                        .button("登录 GitHub")
                        .icon(I::LogIn)
                        .primary()
                        .small()
                        .disabled(!can_login)
                        .tooltip("在这台电脑上直接进行 gh 登录授权")
                        .clicked();
                    if clicked && can_login {
                        open_login_dialog(app, ui);
                    }
                });
            }
            GhState::Ready => {
                ui.row().gap(6.).items_center().children(|ui| {
                    let label = status
                        .gh
                        .account
                        .as_ref()
                        .map(|account| format!("已登录为 {account}"))
                        .unwrap_or_else(|| "已登录".into());
                    ui.text(label).text_size(12.).truncate();
                    design::badge(ui, "● 就绪", t.success);
                    if ui
                        .button("退出")
                        .ghost()
                        .small()
                        .disabled(!can_login || app.dev_tools.logout_busy)
                        .tooltip("退出该账号在这台电脑上的 gh 登录")
                        .clicked()
                    {
                        app.dev_tools.logout_confirm = true;
                        ui.open_dialog(("gh-logout", app.pane, app.address.clone()));
                    }
                });
            }
            GhState::Unavailable => {
                ui.row().gap(6.).items_center().children(|ui| {
                    design::badge(ui, "状态不可用", t.warning);
                    if ui
                        .button("登录 GitHub")
                        .small()
                        .outline()
                        .disabled(!can_login)
                        .clicked()
                        && can_login
                    {
                        open_login_dialog(app, ui);
                    }
                });
            }
        }
    });

    row(
        ui,
        &mut first,
        "在后台抓取",
        "每 5 分钟一次，让领先和落后的提交数保持最新。",
        |ui| {
            if can_edit {
                ui.switch(&mut draft.background_fetch, "")
                    .aria_label("在后台抓取")
                    .response();
            } else {
                ui.text(if draft.background_fetch {
                    "开启"
                } else {
                    "关闭"
                })
                .text_size(12.)
                .muted();
            }
        },
    );
}

fn render_worktrees_group(
    app: &mut Desktop,
    ui: &mut Ui<'_>,
    draft: &mut DevToolsSettings,
    can_edit: bool,
) {
    let mut first = true;
    row(
        ui,
        &mut first,
        "新建项目会话默认工作区",
        "在 Git 仓库新建会话的默认工作区；非 Git 或空仓库用本地目录，项目可单独覆盖。",
        |ui| {
            if can_edit {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(
                        &mut draft.new_session_workspace,
                        &[
                            (NewSessionWorkspace::Local, "本地文件夹"),
                            (NewSessionWorkspace::Worktree, "新工作树"),
                            (NewSessionWorkspace::Remember, "记住各项目上次选择"),
                        ],
                    )
                    .w(185.)
                );
            } else {
                ui.text(workspace_mode_label(draft.new_session_workspace))
                    .text_size(12.)
                    .muted();
            }
        },
    );

    let root_label = draft
        .worktree_root
        .clone()
        .unwrap_or_else(|| "放在每个项目旁边".into());
    row(
        ui,
        &mut first,
        "工作树存放位置",
        "这台电脑上会话的新工作树放在哪里。",
        |ui| {
            ui.row().gap(6.).items_center().children(|ui| {
                ui.text(&root_label)
                    .text_size(12.)
                    .muted()
                    .w(140.)
                    .truncate()
                    .tooltip(&root_label);
                if can_edit {
                    if ui.button("选择…").outline().small().clicked() {
                        open_path_dialog(app, ui, PathKind::WorktreeRoot);
                    }
                    if draft.worktree_root.is_some() && ui.button("重置").ghost().small().clicked()
                    {
                        draft.worktree_root = None;
                    }
                }
            });
        },
    );

    let projects = app.view.projects.clone();
    let selected = {
        let valid = projects
            .iter()
            .any(|project| project.id == app.dev_tools.selected_project);
        if !valid {
            app.dev_tools.selected_project = app
                .view
                .active
                .as_ref()
                .and_then(|s| s.project.clone())
                .filter(|id| projects.iter().any(|project| project.id == *id))
                .or_else(|| projects.first().map(|project| project.id.clone()))
                .unwrap_or_default();
        }
        app.dev_tools.selected_project.clone()
    };
    row(
        ui,
        &mut first,
        "项目工作树与当前分支",
        "按项目覆盖默认工作区、分支模板和初始化脚本。",
        |ui| {
            if projects.is_empty() {
                ui.text("暂无项目").text_size(12.).muted();
                return;
            }
            ui.row().gap(6.).items_center().children(|ui| {
                if projects.len() > 1 {
                    let options: Vec<(String, String)> = projects
                        .iter()
                        .map(|project| (project.id.clone(), project.title.clone()))
                        .collect();
                    let mut picked = selected.clone();
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut picked, &options).w(130.)
                    );
                    if picked != selected {
                        app.dev_tools.selected_project = picked;
                    }
                }
                if ui.button("项目设置 › 工作树").outline().small().clicked() {
                    app.open_settings(
                        ui,
                        app.dev_tools.selected_project.clone(),
                        crate::projects::SettingsTab::Worktrees,
                    );
                }
            });
        },
    );
}

fn open_path_dialog(app: &mut Desktop, ui: &mut Ui<'_>, kind: PathKind) {
    app.dev_tools.error.clear();
    app.dev_tools.path_input = match kind {
        PathKind::WorktreeRoot => app
            .dev_tools
            .draft
            .worktree_root
            .clone()
            .unwrap_or_default(),
        PathKind::Shell => app.dev_tools.draft.shell_path.clone().unwrap_or_default(),
    };
    app.dev_tools.path_dialog = Some(kind);
    ui.open_dialog(("devtools-path", app.pane, app.address.clone()));
}

fn render_path_dialog<K: std::hash::Hash + Clone>(app: &mut Desktop, ui: &mut Ui<'_>, key: K) {
    let Some(kind) = app.dev_tools.path_dialog else {
        return;
    };
    let title = match kind {
        PathKind::WorktreeRoot => "工作树存放位置",
        PathKind::Shell => "选择 Shell 程序",
    };
    let target = machine_label(app);
    let placeholder = match kind {
        PathKind::WorktreeRoot => "例如 /srv/aster-worktrees（留空恢复默认）",
        PathKind::Shell => "例如 /bin/zsh 或 C:\\Program Files\\PowerShell\\7\\pwsh.exe",
    };
    let candidates = status_of(app)
        .map(|status| status.shell_candidates)
        .unwrap_or_default();
    let saving = app.dev_tools.pending_saves > 0;
    let error = app.dev_tools.error.clone();
    let local = is_local_target(app);
    let mut close_only = false;

    ui.dialog(key.clone()).title(title).children(|ui| {
        ui.text(format!(
            "路径位于目标电脑「{target}」上；请填写该电脑上的绝对路径。"
        ))
        .text_sm()
        .muted()
        .w_fill();
        let input = ui
            .text_input(&mut app.dev_tools.path_input)
            .placeholder(placeholder)
            .w_fill()
            .submitted();
        if kind == PathKind::Shell && !candidates.is_empty() {
            ui.row().w_fill().gap(6.).children(|ui| {
                for candidate in &candidates {
                    if ui.button(&candidate.label).small().outline().clicked() {
                        app.dev_tools.path_input = candidate.path.clone();
                    }
                }
            });
        }
        if local {
            ui.row().w_fill().children(|ui| {
                let label = match kind {
                    PathKind::WorktreeRoot => "浏览本机文件夹…",
                    PathKind::Shell => "浏览本机程序…",
                };
                if ui.button(label).small().ghost().clicked() {
                    let dialog = match kind {
                        PathKind::WorktreeRoot => FileDialog::open_folder().title("选择工作树目录"),
                        PathKind::Shell => FileDialog::open_file().title("选择 Shell 可执行程序"),
                    };
                    ui.show_file_dialog(("devtools-browse", app.pane, app.address.clone()), dialog);
                }
            });
        }
        if !error.is_empty() {
            let danger = ui.theme().danger;
            ui.text(error).text_sm().text_color(danger).w_fill();
        }
        ui.row().w_fill().justify_end().gap(8.).children(|ui| {
            if ui.button("取消").ghost().clicked() {
                close_only = true;
            }
            let label = if saving { "正在保存…" } else { "保存" };
            if ui.button(label).primary().disabled(saving).clicked() || input {
                submit_path_dialog(app, kind);
            }
        });
    });

    if close_only {
        ui.close_dialog(key.clone());
        app.dev_tools.path_dialog = None;
        app.dev_tools.path_input.clear();
    } else if ui.dialog_dismissed(key.clone()) || !ui.is_dialog_open(key.clone()) {
        app.dev_tools.path_dialog = None;
        app.dev_tools.path_input.clear();
        ui.take_key(cpui::Key::Escape);
    }
}

fn submit_path_dialog(app: &mut Desktop, kind: PathKind) {
    let text = app.dev_tools.path_input.trim().to_owned();
    let value = (!text.is_empty()).then_some(text);
    let mut next = app.dev_tools.draft.clone();
    match kind {
        PathKind::WorktreeRoot => next.worktree_root = value,
        PathKind::Shell => next.shell_path = value,
    }
    request_save(app, next);
}

fn open_login_dialog(app: &mut Desktop, ui: &mut Ui<'_>) {
    app.dev_tools.login_open = true;
    app.dev_tools.login_tab = LoginTab::Web;
    app.dev_tools.login_state = None;
    app.dev_tools.login_error.clear();
    app.dev_tools.token_input.clear();
    app.dev_tools.web_opened = false;
    app.dev_tools.next_poll = Some(Instant::now() + Duration::from_secs(1));
    ui.open_dialog(("gh-login", app.pane, app.address.clone()));
    app.run(Call::DevTools {
        action: DevToolAction::LoginStart,
    });
}

fn render_gh_login_dialog<K: std::hash::Hash + Clone>(app: &mut Desktop, ui: &mut Ui<'_>, key: K) {
    if !app.dev_tools.login_open {
        return;
    }
    let target = machine_label(app);
    let tab = app.dev_tools.login_tab;
    let state = app.dev_tools.login_state.clone();
    let login_error = app.dev_tools.login_error.clone();
    let web_opened = app.dev_tools.web_opened;
    let mut close_clicked = false;
    let mut start_web = false;
    let mut start_token = false;
    let mut switch_tab = None;

    ui.dialog(key.clone()).title("登录 GitHub CLI").children(|ui| {
        let danger = ui.theme().danger;
        ui.text(format!("在「{target}」上登录 gh；授权网页可在本机浏览器打开。"))
            .text_sm()
            .muted()
            .w_fill();
        if let Some(chosen) = segmented(
            ui,
            tab,
            &[(LoginTab::Web, "浏览器授权"), (LoginTab::Token, "Token 登录")],
        ) {
            switch_tab = Some(chosen);
        }

        match tab {
            LoginTab::Web => {
                match &state {
                    None => {
                        ui.text("正在启动 gh 设备授权…").text_sm().muted().w_fill();
                    }
                    Some(login) => match login.kind {
                        GhLoginKind::Starting => {
                            ui.text("正在获取一次性授权码…").text_sm().muted().w_fill();
                        }
                        GhLoginKind::Waiting => {
                            let chip_bg = design::chip_bg(ui.theme().is_dark());
                            ui.column()
                                .w_fill()
                                .p(12.)
                                .rounded(10.)
                                .bg(chip_bg)
                                .gap(6.)
                                .children(|ui| {
                                    ui.text("一次性授权代码").text_size(11.).muted();
                                    ui.text(login.code.as_deref().unwrap_or("…"))
                                        .text_size(24.)
                                        .font_semibold()
                                        .mono()
                                        .selectable()
                                        .w_fill();
                                    ui.text(login.url.as_deref().unwrap_or(GH_LOGIN_URL))
                                        .text_size(12.)
                                        .muted()
                                        .w_fill();
                                });
                            if ui
                                .button("复制代码并打开 GitHub")
                                .icon(I::Copy)
                                .primary()
                                .w_fill()
                                .clicked()
                            {
                                if let Some(code) = &login.code {
                                    ui.copy_text(code.clone());
                                }
                                let url = login
                                    .url
                                    .clone()
                                    .unwrap_or_else(|| GH_LOGIN_URL.to_owned());
                                match open_https_url(&url) {
                                    Ok(()) => app.dev_tools.web_opened = true,
                                    Err(message) => app.dev_tools.login_error = message,
                                }
                            }
                            ui.row().w_fill().gap(8.).children(|ui| {
                                if ui.button("仅复制代码").small().outline().clicked()
                                    && let Some(code) = &login.code
                                {
                                    ui.copy_text(code.clone());
                                }
                                if ui.button("打开链接").small().outline().clicked() {
                                    let url = login
                                        .url
                                        .clone()
                                        .unwrap_or_else(|| GH_LOGIN_URL.to_owned());
                                    if let Err(message) = open_https_url(&url) {
                                        app.dev_tools.login_error = message;
                                    }
                                }
                            });
                            ui.text(if web_opened {
                                "已复制代码并打开授权页；完成授权后此处会自动完成登录。"
                            } else {
                                "代码有效期 15 分钟，授权成功后本窗口会自动关闭。"
                            })
                            .text_size(12.)
                            .muted()
                            .w_fill();
                        }
                        GhLoginKind::Succeeded => {
                            ui.text("授权成功。").text_sm().w_fill();
                        }
                        GhLoginKind::Cancelled => {
                            ui.text("已取消授权。").text_sm().muted().w_fill();
                            if ui.button("重新授权").primary().clicked() {
                                start_web = true;
                            }
                        }
                        GhLoginKind::Failed | GhLoginKind::Idle => {
                            let detail = login.message.as_deref().unwrap_or("授权未开始，请重试。");
                            ui.text(detail)
                                .text_sm()
                                .text_color(danger)
                                .w_fill();
                            if ui.button("重新发起授权").primary().clicked() {
                                start_web = true;
                            }
                        }
                    },
                }
            }
            LoginTab::Token => {
                ui.text("Token 仅通过标准输入传给目标电脑上的 gh，不会写入命令行参数或日志。需要 repo 和 read:org 权限。")
                    .text_size(12.)
                    .muted()
                    .w_fill();
                let verifying = state
                    .as_ref()
                    .is_some_and(|l| l.kind == GhLoginKind::Starting);
                ui.text_input(&mut app.dev_tools.token_input)
                    .password()
                    .revealable()
                    .placeholder("粘贴 Personal Access Token")
                    .w_fill();
                if verifying {
                    ui.text("正在验证 Token…").text_size(12.).muted().w_fill();
                } else if let Some(login) = &state
                    && login.kind == GhLoginKind::Failed
                    && let Some(message) = &login.message
                {
                    ui.text(message)
                        .text_sm()
                        .text_color(danger)
                        .w_fill();
                }

            }
        }

        if !login_error.is_empty() {
            ui.text(login_error)
                .text_sm()
                .text_color(danger)
                .w_fill();
        }
        ui.row().w_fill().justify_end().gap(8.).children(|ui| {
            if ui.button("取消").ghost().clicked() {
                close_clicked = true;
            }
            if tab == LoginTab::Token {
                let verifying = app
                    .dev_tools
                    .login_state
                    .as_ref()
                    .is_some_and(|l| l.kind == GhLoginKind::Starting);
                let empty = app.dev_tools.token_input.trim().is_empty();
                if ui
                    .button(if verifying { "正在登录…" } else { "使用 Token 登录" })
                    .primary()
                    .disabled(empty || verifying)
                    .clicked()
                    && !empty
                    && !verifying
                {
                    start_token = true;
                }
            }
        });
    });

    if close_clicked || ui.dialog_dismissed(key.clone()) || !ui.is_dialog_open(key.clone()) {
        let take_escape = !close_clicked;
        close_login(app, ui, key.clone());
        if take_escape {
            ui.take_key(cpui::Key::Escape);
        }
        return;
    }

    if let Some(next_tab) = switch_tab {
        app.dev_tools.login_tab = next_tab;
        app.dev_tools.login_error.clear();
        if next_tab == LoginTab::Token && login_is_active(&app.dev_tools.login_state) {
            app.run(Call::DevTools {
                action: DevToolAction::LoginCancel,
            });
            app.dev_tools.login_state = None;
        }
        if next_tab == LoginTab::Web && app.dev_tools.login_state.is_none() {
            start_web = true;
        }
    }

    if start_web {
        app.dev_tools.login_state = None;
        app.dev_tools.login_error.clear();
        app.dev_tools.web_opened = false;
        app.run(Call::DevTools {
            action: DevToolAction::LoginStart,
        });
    }
    if start_token {
        let token = std::mem::take(&mut app.dev_tools.token_input);
        app.dev_tools.token_input.clear();
        app.dev_tools.login_error.clear();
        app.dev_tools.login_state = Some(GhLoginState {
            kind: GhLoginKind::Starting,
            message: Some("正在验证 Token…".into()),
            ..Default::default()
        });
        app.run(Call::DevTools {
            action: DevToolAction::LoginToken {
                token: SecretString::new(token),
            },
        });
    }

    // Polling keeps UI updated while gh waits on GitHub's device authorization endpoint.
    let active = match app.dev_tools.login_tab {
        LoginTab::Web => {
            app.dev_tools.login_state.is_none() || login_is_active(&app.dev_tools.login_state)
        }
        LoginTab::Token => app.dev_tools.login_state.as_ref().is_some_and(|l| {
            l.kind == GhLoginKind::Starting && l.message.as_deref() == Some("正在验证 Token…")
        }),
    };
    if active {
        let now = Instant::now();
        let due = app.dev_tools.next_poll.is_none_or(|at| now >= at);
        if due {
            let id = app
                .dev_tools
                .login_state
                .as_ref()
                .map(|l| l.id.clone())
                .filter(|id| !id.is_empty());
            app.run(Call::DevTools {
                action: DevToolAction::LoginStatus { id },
            });
            app.dev_tools.next_poll = Some(now + LOGIN_POLL_INTERVAL);
        }
        ui.request_repaint_after(Duration::from_millis(300));
    }
}

fn render_logout_dialog(app: &mut Desktop, ui: &mut Ui<'_>) {
    let key = ("gh-logout", app.pane, app.address.clone());
    if !app.dev_tools.logout_confirm && ui.is_dialog_open(key.clone()) {
        ui.close_dialog(key.clone());
    }
    if !app.dev_tools.logout_confirm {
        return;
    }
    let confirmed = ui
        .alert_dialog(key.clone(), "退出这台电脑上的 GitHub 登录？")
        .description("将清除目标电脑上当前账号的 gh 凭据，不影响其他账号或 GitHub 网站登录。")
        .cancel("取消")
        .confirm("退出登录")
        .danger()
        .confirmed();
    if confirmed {
        let account = status_of(app).and_then(|s| s.gh.account);
        app.dev_tools.logout_confirm = false;
        app.dev_tools.logout_busy = true;
        app.run(Call::DevTools {
            action: DevToolAction::Logout { account },
        });
    } else if ui.dialog_dismissed(key.clone()) {
        app.dev_tools.logout_confirm = false;
        ui.take_key(cpui::Key::Escape);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::{Action, Update};
    use crate::preferences::{Preferences, Saver};
    use aster_host::Host;
    use cpui_test::{Harness, Role as TestRole, Setup};
    use std::{cell::RefCell, rc::Rc};
    use tokio::sync::mpsc;

    type SharedRx = Rc<RefCell<mpsc::Receiver<Action>>>;

    fn test_status(bg_fetch: bool) -> DevToolsStatus {
        DevToolsStatus {
            settings: DevToolsSettings {
                background_fetch: bg_fetch,
                ..Default::default()
            },
            git: aster_protocol::ToolProbe {
                found: true,
                version: Some("2.56.1".into()),
            },
            gh: aster_protocol::GhStatus {
                state: GhState::SignedOut,
                version: Some("2.104.0".into()),
                account: None,
                token_source: None,
                detail: None,
            },
            default_shell: "/bin/sh".into(),
            platform: "linux".into(),
            can_edit: true,
            can_login: true,
            shell_candidates: vec![aster_protocol::ShellCandidate {
                label: "bash".into(),
                path: "/bin/bash".into(),
            }],
            error: None,
        }
    }

    fn local_app() -> (Desktop, SharedRx, mpsc::Sender<Update>) {
        let url = "http://127.0.0.1:18791";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (actions, local_actions) = mpsc::channel(64);
        let (local_updates, updates) = mpsc::channel(64);
        app.actions = actions;
        app.updates = updates;
        app.view.role = aster_protocol::Role::Admin;
        app.view.version = "0.2.1".into();
        app.managed_address = Some(app.address.clone());
        app.changes = Some(Saver::detached(Preferences::default()));
        app.settings_open = true;
        app.settings_tab = "devtools".into();
        (app, Rc::new(RefCell::new(local_actions)), local_updates)
    }

    fn attach_remote(app: &mut Desktop) -> (SharedRx, mpsc::Sender<Update>) {
        let url = "http://127.0.0.1:19777";
        let mut other = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        other.host = None;
        let (actions, remote_actions) = mpsc::channel(64);
        let (remote_updates, updates) = mpsc::channel(64);
        other.actions = actions;
        other.updates = updates;
        other.managed_address = app.managed_address.clone();
        other.view.role = aster_protocol::Role::Admin;
        other.view.version = "0.2.1".into();
        other.settings_open = true;
        app.account.remember(url, &other.current);
        app.settings_scope.other = Some(Box::new(other));
        (Rc::new(RefCell::new(remote_actions)), remote_updates)
    }

    fn drain(rx: &SharedRx) -> Vec<DevToolAction> {
        let mut calls = Vec::new();
        while let Ok(action) = rx.borrow_mut().try_recv() {
            if let Action::Run(Call::DevTools { action }) = action {
                calls.push(action);
            }
        }
        calls
    }

    #[test]
    fn devtools_sidebar_opens_page_and_renders_probed_tools() {
        let (mut app, local_rx, _local_tx) = local_app();
        app.settings_tab = "general".into();
        let mut window = Harness::with(Setup::new().size(1500, 1800), app);
        window.frame();
        window.click(TestRole::Link, "开发工具");
        window.frame();
        assert_eq!(window.app.settings_tab, "devtools");
        let calls = drain(&local_rx);
        assert!(calls.iter().any(|c| matches!(c, DevToolAction::Status)));

        window.app.receive_dev_tools(
            DevToolAction::Status,
            Ok(Reply::DevToolsStatus(test_status(false))),
        );
        window.frame();

        for label in [
            "Git",
            "GitHub CLI",
            "在后台抓取",
            "新建项目会话默认工作区",
            "工作树存放位置",
            "Shell",
            "快捷键",
        ] {
            assert!(
                window.find(TestRole::Label, label).is_some(),
                "missing label {label}"
            );
        }
        assert!(window.find(TestRole::Button, "登录 GitHub").is_some());
        assert!(window.find(TestRole::Switch, "在后台抓取").is_some());
    }

    #[test]
    fn devtools_settings_and_reads_route_to_the_selected_machine_only() {
        let (app, local_rx, _local_tx) = local_app();
        let mut window = Harness::with(Setup::new().size(1500, 1800), app);
        window.frame();
        window.app.receive_dev_tools(
            DevToolAction::Status,
            Ok(Reply::DevToolsStatus(test_status(false))),
        );
        window.frame();
        let _ = drain(&local_rx);

        // Local toggle save goes to local channel only.
        window.click(TestRole::Switch, "在后台抓取");
        window.frame();
        let local_saves = drain(&local_rx);
        assert!(local_saves.iter().any(|action| matches!(
            action,
            DevToolAction::Save { settings } if settings.background_fetch
        )));

        // Switch settings target to remote machine.
        let (remote_rx, remote_updates) = attach_remote(&mut window.app);
        window.app.settings_tab = "devtools".into();
        window.frame();
        assert!(drain(&local_rx).is_empty());
        let remote_initial = drain(&remote_rx);
        assert!(
            remote_initial
                .iter()
                .any(|a| matches!(a, DevToolAction::Status))
        );

        let mut remote_status = test_status(false);
        remote_status.git.version = Some("9.9.9".into());
        remote_status.gh.state = GhState::Ready;
        remote_status.gh.account = Some("remote-account".into());
        remote_updates
            .try_send(Update::DevTools(
                DevToolAction::Status,
                Ok(Reply::DevToolsStatus(remote_status)),
            ))
            .unwrap();
        window.frame();
        window.frame();

        assert!(
            window
                .find(TestRole::Label, "已登录为 remote-account")
                .is_some()
        );
        assert!(window.find(TestRole::Label, "9.9.9").is_some());
        assert!(window.find(TestRole::Label, "● 未登录").is_none());

        window.click(TestRole::Switch, "在后台抓取");
        window.frame();
        assert!(drain(&local_rx).is_empty());
        let remote_saves = drain(&remote_rx);
        assert!(remote_saves.iter().any(|action| matches!(
            action,
            DevToolAction::Save { settings } if settings.background_fetch
        )));
    }

    #[test]
    fn gh_web_login_dialog_handles_code_escape_layering_and_success() {
        let (app, local_rx, _local_tx) = local_app();
        let mut window = Harness::with(Setup::new().size(1500, 1800), app);
        window.frame();
        window.app.receive_dev_tools(
            DevToolAction::Status,
            Ok(Reply::DevToolsStatus(test_status(false))),
        );
        window.frame();
        let _ = drain(&local_rx);

        window.click(TestRole::Button, "登录 GitHub");
        window.frame();
        assert!(window.app.dev_tools.login_open);
        assert!(window.find(TestRole::Dialog, "登录 GitHub CLI").is_some());
        let calls = drain(&local_rx);
        assert!(calls.iter().any(|a| matches!(a, DevToolAction::LoginStart)));

        let waiting = GhLoginState {
            kind: GhLoginKind::Waiting,
            id: "attempt-1".into(),
            code: Some("D760-69EF".into()),
            url: Some("https://github.com/login/device".into()),
            account: None,
            message: None,
        };
        window
            .app
            .receive_dev_tools(DevToolAction::LoginStart, Ok(Reply::GhLogin(waiting)));
        window.frame();
        assert!(window.find(TestRole::Label, "D760-69EF").is_some());
        assert!(
            window
                .find(TestRole::Button, "复制代码并打开 GitHub")
                .is_some()
        );

        // Escape closes inner login dialog and cancels attempt, keeping settings open.
        window.key(cpui::Key::Escape);
        window.frame();
        assert!(
            !window.app.dev_tools.login_open,
            "Esc should close login dialog"
        );
        assert!(window.app.settings_open, "Esc must not close settings");
        let cancel_calls = drain(&local_rx);
        assert!(
            cancel_calls
                .iter()
                .any(|a| matches!(a, DevToolAction::LoginCancel))
        );

        // Re-open and complete via Succeeded state.
        window.click(TestRole::Button, "登录 GitHub");
        window.frame();
        let _ = drain(&local_rx);
        window.app.receive_dev_tools(
            DevToolAction::LoginStart,
            Ok(Reply::GhLogin(GhLoginState {
                kind: GhLoginKind::Waiting,
                id: "attempt-2".into(),
                code: Some("AAAA-BBBB".into()),
                url: Some("https://github.com/login/device".into()),
                account: None,
                message: None,
            })),
        );
        window.frame();
        window.app.receive_dev_tools(
            DevToolAction::LoginStatus {
                id: Some("attempt-2".into()),
            },
            Ok(Reply::GhLogin(GhLoginState {
                kind: GhLoginKind::Succeeded,
                id: "attempt-2".into(),
                code: None,
                url: None,
                account: Some("octocat-new".into()),
                message: None,
            })),
        );
        window.frame();
        assert!(!window.app.dev_tools.login_open);
        assert!(
            window
                .find(TestRole::Label, "已登录为 octocat-new")
                .is_some()
        );
    }

    #[test]
    fn gh_token_login_clears_input_and_path_dialog_handles_validation_error() {
        let (app, local_rx, _local_tx) = local_app();
        let mut window = Harness::with(Setup::new().size(1500, 1800), app);
        window.frame();
        window.app.receive_dev_tools(
            DevToolAction::Status,
            Ok(Reply::DevToolsStatus(test_status(false))),
        );
        window.frame();
        let _ = drain(&local_rx);

        window.click(TestRole::Button, "登录 GitHub");
        window.frame();
        let _ = drain(&local_rx);
        window.click(TestRole::Button, "Token 登录");
        window.frame();
        let input_at = window.only(TestRole::PasswordInput).center();
        window.click_at(input_at);
        window.type_text("token-secret-xyz");
        window.frame();
        assert_eq!(window.app.dev_tools.token_input, "token-secret-xyz");
        window.click(TestRole::Button, "使用 Token 登录");
        window.frame();
        let calls = drain(&local_rx);
        assert!(calls.iter().any(|action| matches!(
            action,
            DevToolAction::LoginToken { token } if token.as_str() == "token-secret-xyz"
        )));
        assert!(window.app.dev_tools.token_input.is_empty());

        // Close login cleanly, then open worktree path dialog and save.
        window.app.dev_tools.login_open = false;
        window.app.dev_tools.login_state = None;
        window.frame();
        let choose_buttons: Vec<_> = window
            .all(TestRole::Button)
            .into_iter()
            .filter(|b| b.name() == Some("选择…"))
            .collect();
        assert_eq!(choose_buttons.len(), 2);
        let first_at = choose_buttons[0].center();
        window.click_at(first_at);
        window.frame();
        window.app.dev_tools.path_input = "/srv/worktrees".into();
        window.click(TestRole::Button, "保存");
        window.frame();
        let saves = drain(&local_rx);
        assert!(saves.iter().any(|action| matches!(
            action,
            DevToolAction::Save { settings } if settings.worktree_root.as_deref() == Some("/srv/worktrees")
        )));

        let mut failed = test_status(false);
        failed.error = Some("工作树目录不能放在项目目录内：/srv".into());
        window.app.receive_dev_tools(
            DevToolAction::Save {
                settings: DevToolsSettings::default(),
            },
            Ok(Reply::DevToolsStatus(failed)),
        );
        window.frame();
        assert!(window.app.dev_tools.path_dialog.is_some());
        assert!(
            window
                .find(TestRole::Label, "工作树目录不能放在项目目录内：/srv")
                .is_some()
        );

        let mut ok = test_status(false);
        ok.settings.worktree_root = Some("/srv/worktrees".into());
        window.app.receive_dev_tools(
            DevToolAction::Save {
                settings: ok.settings.clone(),
            },
            Ok(Reply::DevToolsStatus(ok)),
        );
        window.frame();
        assert!(window.app.dev_tools.path_dialog.is_none());
    }
}
