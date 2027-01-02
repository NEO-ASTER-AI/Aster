//! Unified Kettu-style marketplace: title-bar places, discovery, details and add/publish flows.
mod detail;
mod dialogs;
mod model;
mod pages;

use self::model::{AddMode, InstalledTab, MarketEntry, MarketKind, MarketSort, MarketTab};
use super::*;
use crate::design::panel;
use aster_plugin::Entry as PluginEntry;
use aster_protocol::{
    BotAction, BotCreateOptions, ExtensionAction as Op, FlowAction as Flow, McpEndpointInput,
    McpService, Package, PackageSource, RemoteCatalogInfo, Role, Skill, Tool, Workflow,
};
use cpui::Response;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};

const SKILL_FILE_DIALOG: &str = "market-skill-import";
const PLUGIN_FILE_DIALOG: &str = "market-plugin-import";
const EXPORT_DIALOGS: [(&str, &str); 4] = [
    ("market-export-skill", "SKILL.md"),
    ("market-export-catalog", "catalog.json"),
    ("market-export-workflow", "workflow.yaml"),
    ("market-export-role", "ROLE.md"),
];

#[derive(Clone)]
pub(crate) struct BotDraft {
    slug: String,
    name: String,
    handle: String,
    role_md: String,
    agent: String,
    model: String,
    avatar: String,
}

struct PendingBot {
    name: String,
    role_md: String,
    skills: Vec<String>,
    mcp: Vec<String>,
}

#[derive(Default)]
struct OAuthDraft {
    name: String,
    url: String,
    auth_url: String,
    callback: String,
    status: String,
    error: String,
    completed: bool,
}

pub(crate) struct MarketState {
    pub(crate) tab: MarketTab,
    pub(crate) selected: Option<String>,
    pub(crate) query: String,
    pub(crate) search_open: bool,
    pub(crate) focus_search: bool,
    pub(crate) filter: String,
    pub(crate) sort: MarketSort,
    pub(crate) installed_tab: InstalledTab,
    pub(crate) installed_query: String,
    pub(crate) message: String,
    pub(crate) message_error: bool,
    pub(crate) busy: bool,
    pub(crate) busy_since: Option<Instant>,
    pub(crate) catalog_info: Option<RemoteCatalogInfo>,
    pub(crate) catalog_url_draft: String,
    pub(crate) opened_once: bool,
    pub(crate) open_add_dialog: bool,
    pub(crate) close_add_dialog: bool,
    pub(crate) open_catalog_dialog: bool,
    pub(crate) open_bot_dialog: bool,
    pub(crate) close_oauth_dialog: bool,
    pub(crate) add_mode: AddMode,
    pub(crate) mcp_name: String,
    pub(crate) mcp_endpoint: String,
    pub(crate) mcp_secret: String,
    pub(crate) mcp_headers: String,
    pub(crate) mcp_env: String,
    pub(crate) mcp_env_hint: String,
    pub(crate) mcp_preset_note: String,
    pub(crate) mcp_show_advanced: bool,
    pub(crate) remove_mcp: Option<String>,
    pub(crate) remove_skill: Option<String>,
    pub(crate) skill_source: u8,
    pub(crate) github_url: String,
    github_receiver: Option<Receiver<Result<Skill, String>>>,
    pub(crate) github_loading: bool,
    pub(crate) import_skill: Option<Skill>,
    pub(crate) import_source: String,
    import_pending: Option<(String, String)>,
    pub(crate) workflow_source: String,
    pub(crate) workflow_preview: Option<Workflow>,
    pub(crate) workflow_error: String,
    pub(crate) registry_items: Vec<model::RegistryItem>,
    registry_receiver: Option<Receiver<Result<Vec<model::RegistryItem>, String>>>,
    pub(crate) registry_loading: bool,
    pub(crate) registry_last_query: String,
    pub(crate) registry_error: String,
    pub(crate) selected_session: String,
    pub(crate) skill_input: String,
    pub(crate) tools_server: String,
    pub(crate) tools: Vec<Tool>,
    pub(crate) tools_loading: bool,
    requested_tools: BTreeSet<String>,
    pub(crate) plugin_input: String,
    pub(crate) plugin_remove: Option<String>,
    pub(crate) bot_draft: Option<BotDraft>,
    pending_bot: Option<PendingBot>,
    pub(crate) bot_error: String,
    oauth: OAuthDraft,
    pub(crate) publish_skill: String,
    pub(crate) publish_workflow: String,
    pub(crate) publish_template: String,
    pub(crate) pending_exports: BTreeMap<&'static str, Vec<u8>>,
}

impl Default for MarketState {
    fn default() -> Self {
        Self {
            tab: MarketTab::Discover,
            selected: None,
            query: String::new(),
            search_open: false,
            focus_search: false,
            filter: String::new(),
            sort: MarketSort::Default,
            installed_tab: InstalledTab::Overview,
            installed_query: String::new(),
            message: String::new(),
            message_error: false,
            busy: false,
            busy_since: None,
            catalog_info: None,
            catalog_url_draft: String::new(),
            opened_once: false,
            open_add_dialog: false,
            close_add_dialog: false,
            open_catalog_dialog: false,
            open_bot_dialog: false,
            close_oauth_dialog: false,
            add_mode: AddMode::Mcp,
            mcp_name: String::new(),
            mcp_endpoint: String::new(),
            mcp_secret: String::new(),
            mcp_headers: String::new(),
            mcp_env: String::new(),
            mcp_env_hint: String::new(),
            mcp_preset_note: String::new(),
            mcp_show_advanced: false,
            remove_mcp: None,
            remove_skill: None,
            skill_source: 0,
            github_url: String::new(),
            github_receiver: None,
            github_loading: false,
            import_skill: None,
            import_source: String::new(),
            import_pending: None,
            workflow_source: String::new(),
            workflow_preview: None,
            workflow_error: String::new(),
            registry_items: Vec::new(),
            registry_receiver: None,
            registry_loading: false,
            registry_last_query: String::new(),
            registry_error: String::new(),
            selected_session: String::new(),
            skill_input: String::new(),
            tools_server: String::new(),
            tools: Vec::new(),
            tools_loading: false,
            requested_tools: BTreeSet::new(),
            plugin_input: String::new(),
            plugin_remove: None,
            bot_draft: None,
            pending_bot: None,
            bot_error: String::new(),
            oauth: OAuthDraft::default(),
            publish_skill: String::new(),
            publish_workflow: String::new(),
            publish_template: model::role_templates()
                .first()
                .map_or_else(String::new, |role| role.slug.to_owned()),
            pending_exports: BTreeMap::new(),
        }
    }
}

impl MarketState {
    fn clear_busy(&mut self) {
        self.busy = false;
        self.busy_since = None;
    }

    fn note(&mut self, message: impl Into<String>, is_error: bool) {
        self.message = message.into();
        self.message_error = is_error;
    }

    fn switch_tab(&mut self, tab: MarketTab) {
        self.tab = tab;
        self.selected = None;
        self.query.clear();
        self.search_open = false;
        self.filter.clear();
        self.sort = MarketSort::Default;
    }

    fn open_detail(&mut self, key: String) {
        self.selected = Some(key);
        self.query.clear();
        self.skill_input.clear();
        self.plugin_input.clear();
        self.tools_server.clear();
        self.tools.clear();
    }

    fn prepare_add(&mut self, mode: AddMode) {
        self.add_mode = mode;
        self.open_add_dialog = true;
        self.workflow_error.clear();
        if mode == AddMode::Mcp && self.mcp_name.is_empty() {
            self.mcp_preset_note.clear();
            self.mcp_env_hint.clear();
        }
    }

    fn prefill_mcp(&mut self, name: &str, endpoint: &str, note: &str, env: &[(String, bool)]) {
        self.mcp_name = name.to_owned();
        self.mcp_endpoint = endpoint.to_owned();
        self.mcp_secret.clear();
        self.mcp_headers.clear();
        self.mcp_env = env
            .iter()
            .map(|(key, _)| format!("{key}="))
            .collect::<Vec<_>>()
            .join("\n");
        self.mcp_env_hint = env
            .iter()
            .filter(|(_, required)| *required)
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        self.mcp_preset_note = note.to_owned();
        self.mcp_show_advanced = !env.is_empty();
        self.add_mode = AddMode::Mcp;
        self.open_add_dialog = true;
    }
}

pub(crate) enum MarketPluginAction {
    ReviewExample,
    ConfirmReview,
    CancelReview,
    Remove(PluginEntry),
    Run(PluginEntry, String),
    ClearOutput,
}

#[derive(Default)]
pub(crate) struct MarketIntents {
    pub(crate) calls: Vec<Call>,
    pub(crate) open_studio_workflow: Option<String>,
    pub(crate) open_studio_workflows: bool,
    pub(crate) open_studio_mcp: Option<String>,
    pub(crate) open_studio_skills: bool,
    pub(crate) open_bots: bool,
    pub(crate) draft_text: Option<String>,
    pub(crate) select_session: Option<String>,
    pub(crate) appearance: Option<cpui::Appearance>,
    pub(crate) zoom: Option<u16>,
    pub(crate) plugin: Option<MarketPluginAction>,
    pub(crate) fetch_github: Option<String>,
    pub(crate) fetch_registry: Option<String>,
}

impl MarketIntents {
    pub(crate) fn call(&mut self, call: Call) {
        self.calls.push(call);
    }

    pub(crate) fn busy_call(&mut self, market: &mut MarketState, call: Call) {
        market.busy = true;
        market.busy_since = Some(Instant::now());
        self.calls.push(call);
    }
}

pub(crate) struct MarketData<'a> {
    pub(crate) skills: &'a [Package],
    pub(crate) mcp: &'a [McpService],
    pub(crate) workflows: &'a [Workflow],
    pub(crate) plugins: &'a [PluginEntry],
    pub(crate) plugin_review: Option<&'a aster_plugin::Package>,
    pub(crate) plugin_problem: &'a str,
    pub(crate) plugin_busy: bool,
    pub(crate) plugin_output: Option<&'a str>,
    pub(crate) agents: &'a [String],
    pub(crate) sessions: Vec<(String, String)>,
    pub(crate) active_session: Option<String>,
    pub(crate) active_agent: String,
    pub(crate) role: Role,
    pub(crate) dark: bool,
    pub(crate) follow_system: bool,
    pub(crate) zoom: u16,
    pub(crate) offline: bool,
    pub(crate) inline_search: bool,
}

fn ext_call(action: Op) -> Call {
    Call::Extension { action }
}

fn flow_call(action: Flow) -> Call {
    Call::Workflow { action }
}

fn open_external_url(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = std::process::Command::new("open");
        cmd.arg(url);
        cmd
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", ""]);
        cmd.arg(url);
        cmd
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(url);
        cmd
    };
    command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn nav_button(
    ui: &mut Ui<'_>,
    label: &str,
    symbol: Option<I>,
    active: bool,
    show_text: bool,
) -> Response {
    let t = ui.theme();
    let mut style = t;
    style.radius = 8.;
    style.radius_sm = 8.;
    style.radius_lg = 8.;
    style.control_height_sm = 28.;
    style.muted = t
        .surface
        .mix(t.foreground, if t.is_dark() { 0.10 } else { 0.06 });
    if active {
        style.accent = style.muted;
        style.accent_hover = style.muted;
        style.accent_active = style.muted;
        style.accent_foreground = t.foreground;
    }
    let text = if show_text { label } else { "" };
    let element = ui.with_theme(style, |ui| {
        let button = ui.button(text).small();
        let button = match symbol {
            Some(icon) => button.icon(icon),
            None => button,
        };
        let button = if !show_text {
            button.icon_only()
        } else {
            button
        };
        let button = if active {
            button.primary()
        } else {
            button.ghost()
        };
        button.tooltip(label).aria_label(label).response()
    });
    if active {
        let _ = t;
    }
    element
}

fn clear_secret_drafts(market: &mut MarketState) {
    market.mcp_secret.clear();
    market.mcp_headers.clear();
    market.mcp_env.clear();
}

impl Desktop {
    fn ensure_market_loaded(&mut self) {
        if self.market.opened_once {
            return;
        }
        self.market.opened_once = true;
        for call in [
            ext_call(Op::RemoteCatalogStatus),
            ext_call(Op::Catalog),
            ext_call(Op::Services),
            flow_call(Flow::List),
            Call::Bot {
                action: BotAction::List,
            },
        ] {
            self.run(call);
        }
    }

    pub(crate) fn market_focus_search(&mut self) {
        self.market.search_open = true;
        self.market.focus_search = true;
    }

    pub(crate) fn market_opened(&mut self, reopening: bool) {
        if reopening {
            self.market.switch_tab(MarketTab::Discover);
        }
        self.market.opened_once = false;
        self.ensure_market_loaded();
    }

    pub(crate) fn market_action_failed(&mut self, message: &str) {
        if self.market.pending_bot.is_some() || self.market.bot_draft.is_some() {
            self.market.bot_error = message.to_owned();
            self.market.pending_bot = None;
        }
        if self.market.busy {
            self.market.clear_busy();
            self.market.note(message, true);
        }
        self.market.tools_loading = false;
        self.market.pending_bot = None;
    }

    pub(crate) fn market_receive(&mut self, call: &Call, reply: &Reply) -> Vec<Call> {
        let mut follow = Vec::new();
        match reply {
            Reply::RemoteCatalogState(info) => {
                self.market.catalog_info = Some(info.clone());
                if let Some(url) = &info.url {
                    self.market.catalog_url_draft = url.clone();
                }
                self.market.clear_busy();
                if info.enabled {
                    follow.push(ext_call(Op::Catalog));
                }
            }
            Reply::Catalog(_) => {
                self.market.clear_busy();
                if let Some((name, digest)) = self.market.import_pending.clone()
                    && let Some(pkg) = self
                        .studio
                        .skills()
                        .iter()
                        .find(|pkg| pkg.skill.name == name && pkg.digest == digest)
                        .filter(|pkg| pkg.installed.is_some())
                {
                    self.market.import_pending = None;
                    self.market.import_skill = None;
                    self.market.close_add_dialog = true;
                    self.market.note(
                        format!("已安装技能「{}」v{}。", pkg.skill.name, pkg.skill.version),
                        false,
                    );
                } else if let Call::Extension { action } = call {
                    match action {
                        Op::Install { name, .. } => {
                            self.market
                                .note(format!("已安装或更新技能「{name}」。"), false);
                        }
                        Op::Uninstall { name } => {
                            self.market.note(format!("已卸载技能「{name}」。"), false);
                        }
                        _ => {}
                    }
                }
            }
            Reply::Services(services) if matches!(call, Call::Extension { action } if matches!(action, Op::AddServer { .. } | Op::AddServerAdvanced { .. } | Op::RemoveServer { .. })) =>
            {
                self.market.clear_busy();
                if let Op::AddServer { name, .. } | Op::AddServerAdvanced { name, .. } =
                    (if let Call::Extension { action } = call {
                        action
                    } else {
                        unreachable!()
                    })
                    && services.iter().any(|service| &service.name == name)
                {
                    self.market.close_add_dialog = true;
                    self.market.tab = MarketTab::Mcp;
                    self.market.selected = Some(pages::mcp_key(name));
                    self.market
                        .note(format!("已添加 MCP 服务「{name}」。"), false);
                    clear_secret_drafts(&mut self.market);
                }
                if let Call::Extension {
                    action: Op::RemoveServer { name },
                } = call
                    && !services.iter().any(|service| &service.name == name)
                {
                    self.market.remove_mcp = None;
                    self.market
                        .note(format!("已移除 MCP 服务「{name}」。"), false);
                    if self.market.selected.as_deref() == Some(pages::mcp_key(name).as_str()) {
                        self.market.selected = None;
                    }
                }
            }
            Reply::Tools(tools) => {
                if let Call::Extension {
                    action: Op::Tools { server },
                } = call
                {
                    self.market.tools_server = server.clone();
                    self.market.tools = tools.clone();
                    self.market.tools_loading = false;
                }
            }
            Reply::McpOAuthStart(start)
                if matches!(
                    call,
                    Call::Extension {
                        action: Op::StartMcpOAuth { .. }
                    }
                ) =>
            {
                self.market.oauth.name = start.name.clone();
                if let Call::Extension {
                    action: Op::StartMcpOAuth { url, .. },
                } = call
                {
                    self.market.oauth.url = url.clone();
                }
                self.market.oauth.auth_url = start.auth_url.clone();
                self.market.oauth.callback.clear();
                self.market.oauth.error.clear();
                self.market.oauth.completed = false;
                self.market.oauth.status = match open_external_url(&start.auth_url) {
                    Ok(()) => "已尝试打开系统浏览器；若未弹出，请复制授权链接手动打开。".into(),
                    Err(_) => "请复制授权链接并在浏览器中打开。".into(),
                };
            }
            Reply::McpOAuthState(state) => {
                self.market.oauth.name = state.name.clone();
                if state.completed || state.authenticated {
                    self.market.oauth.completed = true;
                    self.market.oauth.error.clear();
                    self.market.oauth.status = "授权已完成，MCP 服务已保存到 Server。".into();
                    self.market.close_oauth_dialog = true;
                    self.market.tab = MarketTab::Mcp;
                    self.market.selected = Some(pages::mcp_key(&state.name));
                    self.market
                        .note(format!("已授权并连接「{}」。", state.name), false);
                    follow.push(ext_call(Op::Services));
                } else if let Some(error) = &state.error {
                    self.market.oauth.error = error.clone();
                } else {
                    self.market.oauth.status = "等待浏览器授权完成…".into();
                }
            }
            Reply::Workflow(workflow)
                if matches!(
                    call,
                    Call::Workflow {
                        action: Flow::Save { .. }
                    }
                ) =>
            {
                self.market.clear_busy();
                self.market.close_add_dialog = true;
                self.market.tab = MarketTab::Workflows;
                self.market.selected = Some(pages::workflow_key(&workflow.id));
                self.market.workflow_preview = None;
                self.market.workflow_source.clear();
                self.market
                    .note(format!("已添加工作流「{}」。", workflow.name), false);
            }
            _ => {}
        }
        follow
    }

    pub(crate) fn market_receive_data(&mut self, reply: &Reply) {
        match reply {
            Reply::BotDetail(detail) => {
                let matches = self.market.pending_bot.as_ref().is_some_and(|pending| {
                    pending.name == detail.bot.name && pending.role_md == detail.role_md
                });
                if !matches {
                    return;
                }
                if let Some(pending) = self.market.pending_bot.take() {
                    let mut settings = detail.settings.clone();
                    let recommended_skills: Vec<String> = pending
                        .skills
                        .iter()
                        .filter(|name| {
                            self.studio
                                .skills()
                                .iter()
                                .any(|pkg| &pkg.skill.name == *name)
                        })
                        .cloned()
                        .collect();
                    if !recommended_skills.is_empty() {
                        settings.skill_names = recommended_skills;
                    }
                    let recommended_mcp: Vec<String> = pending
                        .mcp
                        .iter()
                        .filter(|name| {
                            self.studio
                                .mcp_services()
                                .iter()
                                .any(|service| &service.name == *name)
                        })
                        .cloned()
                        .collect();
                    if !recommended_mcp.is_empty() {
                        settings.mcp_servers = recommended_mcp;
                    }
                    if settings != detail.settings {
                        self.run(Call::Bot {
                            action: BotAction::SaveSettings {
                                id: detail.bot.id.clone(),
                                settings,
                            },
                        });
                    }
                    self.market.bot_draft = None;
                    self.market.bot_error.clear();
                    self.market.clear_busy();
                    self.market.note(
                        format!("已使用模板创建 Bot「{}」。", detail.bot.name),
                        false,
                    );
                    self.bots_select_server_bot(detail.bot.id.clone());
                    self.open(Page::Bots);
                }
            }
            Reply::BotActionResult { ok, message } if self.market.pending_bot.is_some() => {
                self.market.pending_bot = None;
                self.market.clear_busy();
                self.market.bot_error = if *ok {
                    format!("Bot 已提交：{message}")
                } else {
                    format!("创建 Bot 失败：{message}")
                };
            }
            _ => {}
        }
    }

    pub(crate) fn market_heading(&mut self, ui: &mut Ui<'_>, small: bool) {
        let t = ui.theme();
        let insets = ui.title_bar_insets();
        let pad = if small { insets.left } else { 0. };
        let sidebar = if self.collapsed { 0. } else { self.width };
        let room = (ui.window_size().0 - sidebar - insets.left - insets.right - 24.).max(0.);
        let show_anchor_text = room >= 780.;
        let show_kind_text = room >= 560.;
        let inline_search = market_inline_search(ui, self);

        if self.market.close_add_dialog {
            ui.close_dialog("market-add");
            self.market.close_add_dialog = false;
        }

        ui.row()
            .w_fill()
            .h(insets.height.max(44.))
            .pl(pad + 10.)
            .pr(insets.right + 10.)
            .gap(5)
            .bg(design::sidebar_bg(t.is_dark()))
            .items_center()
            .drag_window()
            .children(|ui| {
                if small && self.pane == 0 {
                    self.sidebar_trigger(ui);
                }
                for tab in MarketTab::ALL {
                    if tab == MarketTab::Installed {
                        ui.row().w(11.).justify_center().children(|ui| {
                            ui.row().w(1.).h(16.).bg(t.border).children(|_| {});
                        });
                    }
                    let active = self.market.tab == tab;
                    let symbol = match tab {
                        MarketTab::Discover => Some(I::Compass),
                        MarketTab::Installed => Some(I::Package),
                        MarketTab::Publish => Some(I::UploadLine),
                        _ => None,
                    };
                    let show_text = if matches!(
                        tab,
                        MarketTab::Discover | MarketTab::Installed | MarketTab::Publish
                    ) {
                        show_anchor_text || tab == MarketTab::Discover && room >= 620.
                    } else {
                        show_kind_text
                    };
                    let response = nav_button(ui, tab.label(), symbol, active, show_text);
                    if response.clicked() {
                        self.market.switch_tab(tab);
                        self.market.open_add_dialog = false;
                    }
                }
                ui.spacer();
                if inline_search {
                    let response = ui
                        .text_input(&mut self.market.query)
                        .icon(I::Search)
                        .w(178.)
                        .placeholder("搜索市场")
                        .aria_label("搜索市场")
                        .response();
                    if self.market.focus_search {
                        ui.focus(&response);
                        self.market.focus_search = false;
                    }
                    if response.changed() {
                        self.market.selected = None;
                    }
                    if icon(ui, "关闭搜索", I::Close) {
                        self.market.query.clear();
                        self.market.search_open = false;
                    }
                } else {
                    let response = ui
                        .button("搜索市场")
                        .icon(I::Search)
                        .small()
                        .ghost()
                        .icon_only()
                        .tooltip("搜索市场 (Ctrl+F)")
                        .aria_label("搜索市场")
                        .response();
                    if response.clicked() {
                        self.market.search_open = !self.market.search_open;
                        self.market.focus_search = self.market.search_open;
                    }
                }
                let trigger = ui
                    .button("添加")
                    .icon(I::Plus)
                    .small()
                    .ghost()
                    .icon_only()
                    .tooltip("从外面添加")
                    .aria_label("添加")
                    .response();
                ui.popover(&trigger).w(250).children(|ui| {
                    crate::navigation::PopupScope::open(ui);
                    if ui.menu_item("添加 MCP 服务器").icon(I::Plug).clicked() {
                        self.market.mcp_name.clear();
                        self.market.mcp_endpoint.clear();
                        self.market.mcp_preset_note.clear();
                        self.market.mcp_env_hint.clear();
                        clear_secret_drafts(&mut self.market);
                        self.market.prepare_add(AddMode::Mcp);
                    }
                    if ui.menu_item("导入本地 SKILL.md").icon(I::Upload).clicked() {
                        self.market.skill_source = 0;
                        self.market.prepare_add(AddMode::Skill);
                    }
                    if ui
                        .menu_item("从 GitHub 添加技能")
                        .icon(I::GitBranch)
                        .clicked()
                    {
                        self.market.skill_source = 1;
                        self.market.prepare_add(AddMode::Skill);
                    }
                    if ui
                        .menu_item("导入工作流（JSON / YAML）")
                        .icon(I::Diagram)
                        .clicked()
                    {
                        self.market.prepare_add(AddMode::Workflow);
                    }
                    ui.menu_separator();
                    if ui.menu_item("导入本地插件包").icon(I::Package).clicked() {
                        self.market.tab = MarketTab::Plugins;
                        self.market.selected = None;
                        ui.show_file_dialog(
                            PLUGIN_FILE_DIALOG,
                            cpui::FileDialog::open_file().title("选择 Aster 插件包 · .json"),
                        );
                    }
                });
            });
    }

    pub(crate) fn market_page(&mut self, ui: &mut Ui<'_>) {
        self.ensure_market_loaded();
        if self.market.busy
            && self
                .market
                .busy_since
                .is_some_and(|since| since.elapsed().as_secs() >= 20)
        {
            self.market.clear_busy();
        }

        self.poll_market_workers(ui);
        self.handle_market_files(ui);

        self.studio.plugin_manager_mut().market_sync(ui);
        if self.market.close_add_dialog {
            ui.close_dialog("market-add");
            self.market.close_add_dialog = false;
        }
        if self.market.close_oauth_dialog {
            ui.close_dialog("market-oauth");
            self.market.close_oauth_dialog = false;
        }
        if self.market.open_add_dialog {
            ui.open_dialog("market-add");
            self.market.open_add_dialog = false;
            self.market.focus_search = false;
        }
        if self.market.open_catalog_dialog {
            ui.open_dialog("market-catalog-settings");
            self.market.open_catalog_dialog = false;
        }
        if self.market.open_bot_dialog {
            ui.open_dialog("market-bot-template");
            self.market.open_bot_dialog = false;
        }

        let mut out = MarketIntents::default();
        {
            let plugins = self.studio.plugin_manager();
            let mut sessions: Vec<(String, String)> = self
                .view
                .sessions
                .iter()
                .filter(|session| !session.archived)
                .map(|session| (session.id.clone(), session.title.clone()))
                .collect();
            if sessions.is_empty()
                && let Some(active) = self.view.active.as_ref().filter(|s| !s.archived)
            {
                sessions.push((active.id.clone(), active.title.clone()));
            }
            let active_session = self
                .view
                .active
                .as_ref()
                .filter(|s| !s.archived)
                .map(|session| session.id.clone())
                .or_else(|| sessions.first().map(|item| item.0.clone()));
            if !sessions.is_empty()
                && !sessions
                    .iter()
                    .any(|(id, _)| id == &self.market.selected_session)
            {
                self.market.selected_session = active_session.clone().unwrap_or_default();
            }
            let inline_search = market_inline_search(ui, self);
            let data = MarketData {
                skills: self.studio.skills(),
                mcp: self.studio.mcp_services(),
                workflows: self.studio.workflows(),
                plugins: plugins.market_entries(),
                plugin_review: plugins.market_review(),
                plugin_problem: plugins.market_problem(),
                plugin_busy: plugins.market_busy(),
                plugin_output: plugins.market_output(),
                agents: &self.view.agents,
                sessions,
                active_session,
                active_agent: self
                    .view
                    .active
                    .as_ref()
                    .map(|session| session.agent.clone())
                    .or_else(|| self.view.agents.first().cloned())
                    .unwrap_or_default(),
                role: self.view.role,
                dark: self.dark,
                follow_system: self.follow_system,
                zoom: self.zoom,
                offline: self.offline,
                inline_search,
            };
            pages::render_market(ui, &mut self.market, &data, &mut out);
        }
        self.apply_market_intents(ui, out);
    }

    fn apply_market_intents(&mut self, ui: &mut Ui<'_>, out: MarketIntents) {
        if let Some(choice) = out.appearance {
            self.apply_appearance(ui, choice);
        }
        if let Some(zoom) = out.zoom {
            self.zoom = zoom;
        }
        if let Some(action) = out.plugin {
            match action {
                MarketPluginAction::ReviewExample => {
                    self.studio.plugin_manager_mut().market_review_example();
                    self.market.selected = None;
                    self.market.tab = MarketTab::Plugins;
                }
                MarketPluginAction::ConfirmReview => {
                    self.studio.plugin_manager_mut().market_confirm_review(ui);
                }
                MarketPluginAction::CancelReview => {
                    self.studio.plugin_manager_mut().market_cancel_review();
                }
                MarketPluginAction::Remove(entry) => {
                    let removed_key = pages::plugin_key(&entry.id);
                    self.studio.plugin_manager_mut().market_remove(ui, entry);
                    self.market.plugin_remove = None;
                    if self.market.selected.as_deref() == Some(removed_key.as_str()) {
                        self.market.selected = None;
                    }
                }
                MarketPluginAction::Run(entry, input) => {
                    self.studio
                        .plugin_manager_mut()
                        .market_run(ui, entry, input);
                }
                MarketPluginAction::ClearOutput => {
                    self.studio.plugin_manager_mut().market_clear_output();
                }
            }
        }
        if let Some(text) = out.draft_text {
            self.append_draft(&text);
            self.open(Page::Thread);
        }
        for call in out.calls {
            self.run(call);
        }
        if let Some(session) = out.select_session {
            self.select(session);
        }
        if let Some(id) = out.open_studio_workflow {
            self.studio.open_market_workflow(&id);
            self.open(Page::Studio);
        } else if out.open_studio_workflows {
            self.studio.open(studio::Destination::Workflows);
            self.open(Page::Studio);
        } else if let Some(name) = out.open_studio_mcp {
            self.studio.open_market_mcp_service(&name);
            self.open(Page::Studio);
            if !name.is_empty() {
                self.run(ext_call(Op::Tools { server: name }));
            }
        } else if out.open_studio_skills {
            self.studio.open(studio::Destination::Extensions);
            self.studio.open_market_skills();
            self.open(Page::Studio);
            self.run(ext_call(Op::Catalog));
        }
        if out.open_bots {
            self.bots_open_server_tab();
            self.open(Page::Bots);
        }
        if let Some(url) = out.fetch_github {
            self.spawn_github_fetch(ui, url);
        }
        if let Some(query) = out.fetch_registry {
            self.spawn_registry_fetch(ui, query);
        }
    }

    fn spawn_github_fetch(&mut self, ui: &mut Ui<'_>, url: String) {
        if self.market.github_loading {
            return;
        }
        if let Err(error) = model::github_raw_url(&url) {
            self.market.note(error, true);
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let waker = ui.waker();
        let spawn = std::thread::Builder::new()
            .name("aster-market-skill".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| format!("无法启动下载任务：{error}"))
                    .and_then(|runtime| runtime.block_on(model::fetch_github_skill(&url)));
                let _ = tx.send(result);
                waker.wake();
            });
        if spawn.is_ok() {
            self.market.github_receiver = Some(rx);
            self.market.github_loading = true;
            self.market.note("正在从 GitHub 读取 SKILL.md…", false);
        } else {
            self.market.note("无法启动 GitHub 读取任务。", true);
        }
    }

    fn spawn_registry_fetch(&mut self, ui: &mut Ui<'_>, query: String) {
        if self.market.registry_loading {
            return;
        }
        if let Err(error) = model::registry_search_url(&query) {
            self.market.registry_error = error;
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let waker = ui.waker();
        self.market.registry_last_query = query.clone();
        let spawn = std::thread::Builder::new()
            .name("aster-mcp-registry".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| format!("无法启动 Registry 查询：{error}"))
                    .and_then(|runtime| runtime.block_on(model::fetch_registry(&query)));
                let _ = tx.send(result);
                waker.wake();
            });
        if spawn.is_ok() {
            self.market.registry_receiver = Some(rx);
            self.market.registry_loading = true;
            self.market.registry_error.clear();
        } else {
            self.market.registry_error = "无法启动 MCP Registry 查询任务。".into();
        }
    }

    fn poll_market_workers(&mut self, ui: &mut Ui<'_>) {
        if let Some(rx) = self.market.github_receiver.as_ref() {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.market.github_receiver = None;
                    self.market.github_loading = false;
                    self.market.note("GitHub 下载任务意外中断。", true);
                }
                Ok(result) => {
                    self.market.github_receiver = None;
                    self.market.github_loading = false;
                    match result {
                        Ok(skill) => {
                            self.market.import_source =
                                format!("GitHub · {}", self.market.github_url.trim());
                            self.market.import_skill = Some(skill);
                            self.market.skill_source = 1;
                            self.market.add_mode = AddMode::Skill;
                            self.market.open_add_dialog = true;
                            self.market
                                .note("已读取 GitHub SKILL.md，请核对指令后确认安装。", false);
                        }
                        Err(error) => self.market.note(error, true),
                    }
                    ui.waker().wake();
                }
            }
        }
        if let Some(rx) = self.market.registry_receiver.as_ref() {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.market.registry_receiver = None;
                    self.market.registry_loading = false;
                    self.market.registry_error = "MCP Registry 查询意外中断。".into();
                }
                Ok(result) => {
                    self.market.registry_receiver = None;
                    self.market.registry_loading = false;
                    match result {
                        Ok(items) => {
                            self.market.registry_items = items;
                            self.market.registry_error.clear();
                        }
                        Err(error) => self.market.registry_error = error,
                    }
                }
            }
        }
    }

    fn handle_market_files(&mut self, ui: &mut Ui<'_>) {
        if let Some(paths) = ui.file_dialog_result(SKILL_FILE_DIALOG)
            && let Some(path) = paths.first()
        {
            let result = (|| {
                if !path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
                {
                    return Err("请选择名为 SKILL.md 的文件。".into());
                }
                let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
                if metadata.len() > 64 * 1024 {
                    return Err("SKILL.md 超过 64 KiB 限制。".into());
                }
                let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
                crate::studio::extensions::skill_file::parse(&bytes)
            })();
            self.market.skill_source = 0;
            self.market.add_mode = AddMode::Skill;
            match result {
                Ok(skill) => {
                    self.market.import_source = format!("本地文件 · {}", path.display());
                    self.market.import_skill = Some(skill);
                    self.market.open_add_dialog = true;
                }
                Err(error) => self.market.note(error, true),
            }
        }
        if let Some(paths) = ui.file_dialog_result(PLUGIN_FILE_DIALOG)
            && let Some(path) = paths.first()
        {
            self.market.tab = MarketTab::Plugins;
            self.market.selected = None;
            self.studio
                .plugin_manager_mut()
                .market_inspect(ui, PathBuf::from(path));
        }
        for (key, _) in EXPORT_DIALOGS {
            if let Some(paths) = ui.file_dialog_result(key)
                && let Some(path) = paths.first()
                && let Some(bytes) = self.market.pending_exports.remove(key)
            {
                self.dispatch(Action::Export(PathBuf::from(path), bytes));
                self.market
                    .note(format!("已导出到 {}", path.display()), false);
            }
        }
    }
}

fn market_inline_search(ui: &Ui<'_>, app: &Desktop) -> bool {
    let insets = ui.title_bar_insets();
    let sidebar = if app.collapsed { 0. } else { app.width };
    let room = ui.window_size().0 - sidebar - insets.left - insets.right - 24.;
    room >= 880. && (app.market.search_open || !app.market.query.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{Format, McpService, Node, Skill, Step};
    use cpui_test::{Harness, Role as TestRole, Setup};
    use sha2::{Digest, Sha256};

    fn package(name: &str, source: PackageSource, installed: Option<u32>) -> Package {
        let skill = Skill {
            name: name.into(),
            version: 1,
            description: format!("{name} description"),
            instructions: "Review carefully.\n{{input}}".into(),
        };
        Package {
            digest: model::skill_digest(&skill),
            skill,
            installed,
            source,
            category: "开发".into(),
            installed_matches_catalog: true,
        }
    }

    fn seed_studio(app: &mut Desktop, packages: Vec<Package>, services: Vec<McpService>) {
        let call = Call::Extension {
            action: Op::Catalog,
        };
        let _ = app
            .studio
            .receive(studio::Message::prepare(call, Reply::Catalog(packages)));
        let call = Call::Extension {
            action: Op::Services,
        };
        let _ = app
            .studio
            .receive(studio::Message::prepare(call, Reply::Services(services)));
    }

    fn market_app(role: Role) -> (Desktop, tokio::sync::mpsc::Receiver<Action>) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = role;
        app.view.agents = vec!["local".into()];
        app.page = Page::Market;
        let (tx, rx) = tokio::sync::mpsc::channel(128);
        app.actions = tx;
        (app, rx)
    }

    fn has(window: &Harness<Desktop>, role: TestRole, name: &str) -> bool {
        window
            .all(role)
            .iter()
            .any(|element| element.name() == Some(name))
    }

    fn drain(rx: &mut tokio::sync::mpsc::Receiver<Action>) -> Vec<Action> {
        let mut out = Vec::new();
        while let Ok(action) = rx.try_recv() {
            out.push(action);
        }
        out
    }

    fn has_run(actions: &[Action], predicate: impl Fn(&Call) -> bool) -> bool {
        actions
            .iter()
            .any(|action| matches!(action, Action::Run(call) if predicate(call)))
    }

    fn sample_workflow(id: &str, name: &str) -> Workflow {
        Workflow {
            id: id.into(),
            name: name.into(),
            revision: 2,
            nodes: vec![Node {
                key: "N1".into(),
                next: None,
                step: Step::Artifact {
                    title: "报告".into(),
                    format: Format::Markdown,
                },
            }],
        }
    }

    #[test]
    fn discover_shows_all_places_six_kinds_and_privacy_banner() {
        let (mut app, _rx) = market_app(Role::Admin);
        app.market.catalog_info = Some(RemoteCatalogInfo {
            url: None,
            enabled: false,
            last_sync: None,
            error: None,
            count: 0,
        });
        seed_studio(
            &mut app,
            vec![package("code-review", PackageSource::BuiltIn, None)],
            Vec::new(),
        );
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        for tab in MarketTab::ALL {
            assert!(
                has(&window, TestRole::Button, tab.label()),
                "missing nav {}",
                tab.label()
            );
        }
        for kind in MarketKind::ALL {
            assert!(
                has(&window, TestRole::Label, kind.line()),
                "missing kind card {}",
                kind.label()
            );
        }
        assert!(has(
            &window,
            TestRole::Label,
            "本地模式下，公共目录是关着的"
        ));
        assert!(has(&window, TestRole::Label, "热门"));
        assert!(has(&window, TestRole::Label, "最近更新"));

        window.click(TestRole::Button, "模板");
        assert_eq!(window.app.market.tab, MarketTab::Templates);
        assert!(has(&window, TestRole::Label, "代码审查员"));
        assert!(has(&window, TestRole::Label, "安全审计角色"));
    }

    #[test]
    fn offline_error_banner_preserves_skills_and_retry_calls_sync() {
        let (mut app, mut rx) = market_app(Role::Admin);
        app.market.catalog_info = Some(RemoteCatalogInfo {
            url: Some("https://catalog.example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(1_700_000_000),
            error: Some("HTTP 503".into()),
            count: 1,
        });
        seed_studio(
            &mut app,
            vec![package("remote-review", PackageSource::Remote, None)],
            Vec::new(),
        );
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        drain(&mut rx);
        assert!(has(&window, TestRole::Label, "连不上市场"));
        assert!(has(&window, TestRole::Label, "装好的东西照常能用。"));
        window.click(TestRole::Button, "重试");
        let actions = drain(&mut rx);
        assert!(has_run(&actions, |call| matches!(
            call,
            Call::Extension {
                action: Op::SyncRemoteCatalog
            }
        )));
    }

    #[test]
    fn skill_detail_installs_and_search_filters_across_kinds() {
        let (mut app, mut rx) = market_app(Role::Admin);
        seed_studio(
            &mut app,
            vec![package("code-review", PackageSource::BuiltIn, None)],
            vec![McpService {
                name: "github".into(),
                transport: "http".into(),
                origin: "https://api.githubcopilot.com/mcp/".into(),
                protocol: "streamable-http".into(),
                authenticated: false,
            }],
        );
        app.market.open_detail(pages::skill_key("code-review"));
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        drain(&mut rx);
        assert!(has(&window, TestRole::Label, "完整指令"));
        window.click(TestRole::Button, "安装");
        let actions = drain(&mut rx);
        assert!(has_run(&actions, |call| matches!(
            call,
            Call::Extension { action: Op::Install { name, .. } } if name == "code-review"
        )));

        window.app.market.open_detail(pages::mcp_key("github"));
        window.frame();
        assert!(has(&window, TestRole::Button, "管理工具与调用"));

        window.app.market.switch_tab(MarketTab::Discover);
        window.app.market.query = "github review".into();
        window.frame();
        assert_eq!(
            window
                .all(TestRole::Label)
                .iter()
                .filter(|element| element.name() == Some("「github review」"))
                .count(),
            1
        );
    }

    #[test]
    fn bot_template_dialog_prefills_and_submits_real_bot_create() {
        let (mut app, mut rx) = market_app(Role::Admin);
        app.market
            .open_detail("bot-template:refactor-partner".into());
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        window.click(TestRole::Button, "使用此模板创建 Bot");
        window.frame();
        drain(&mut rx);
        assert!(has(&window, TestRole::Button, "创建 Bot"));

        window.app.market.bot_draft.as_mut().unwrap().name.clear();
        window.frame();
        window.click(TestRole::Button, "创建 Bot");
        let actions = drain(&mut rx);
        assert!(!has_run(&actions, |call| matches!(
            call,
            Call::Bot {
                action: BotAction::Create { .. }
            }
        )));

        window.app.market.bot_draft.as_mut().unwrap().name = "重构小搭档".into();
        window.frame();
        window.click(TestRole::Button, "创建 Bot");
        let actions = drain(&mut rx);
        assert!(has_run(&actions, |call| matches!(
            call,
            Call::Bot { action: BotAction::Create { name, role_md, .. } }
                if name == "重构小搭档" && role_md.contains("重构搭档")
        )));
        assert!(window.app.market.pending_bot.is_some());
    }

    #[test]
    fn add_mcp_dialog_validates_and_receive_selects_created_service() {
        let (mut app, mut rx) = market_app(Role::Admin);
        app.market.mcp_name = " bad-name".into();
        app.market.mcp_endpoint = "https://mcp.example.test/mcp".into();
        app.market.prepare_add(AddMode::Mcp);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        drain(&mut rx);
        assert!(has(&window, TestRole::Button, "添加服务"));
        window.click(TestRole::Button, "添加服务");
        assert!(!has_run(&drain(&mut rx), |call| matches!(
            call,
            Call::Extension {
                action: Op::AddServer { .. }
            }
        )));

        window.app.market.mcp_name = "demo".into();
        window.frame();
        window.click(TestRole::Button, "添加服务");
        assert!(has_run(&drain(&mut rx), |call| matches!(
            call,
            Call::Extension { action: Op::AddServer { name, .. } } if name == "demo"
        )));

        let call = Call::Extension {
            action: Op::AddServer {
                name: "demo".into(),
                endpoint: McpEndpointInput::Http {
                    url: "https://mcp.example.test/mcp".into(),
                },
                secret: None,
            },
        };
        let reply = Reply::Services(vec![McpService {
            name: "demo".into(),
            transport: "http".into(),
            origin: "https://mcp.example.test/mcp".into(),
            protocol: "streamable-http".into(),
            authenticated: false,
        }]);
        let _ = window
            .app
            .studio
            .receive(studio::Message::prepare(call.clone(), reply.clone()));
        window.app.market_receive(&call, &reply);
        assert_eq!(window.app.market.selected.as_deref(), Some("mcp:demo"));
        assert!(window.app.market.close_add_dialog);
        assert!(!window.app.market.busy);
    }

    #[test]
    fn enabled_catalog_setting_schedules_post_sync_refresh_and_installed_publishes_local_data() {
        let (mut app, _rx) = market_app(Role::Admin);
        seed_studio(
            &mut app,
            vec![package("code-review", PackageSource::BuiltIn, Some(1))],
            Vec::new(),
        );
        let call = Call::Extension {
            action: Op::SetRemoteCatalog {
                url: Some("https://catalog.example.test/catalog.json".into()),
                enabled: true,
            },
        };
        let info = RemoteCatalogInfo {
            url: Some("https://catalog.example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(1_700_000_000),
            error: None,
            count: 2,
        };
        let follow = app.market_receive(&call, &Reply::RemoteCatalogState(info));
        assert!(follow.iter().any(|call| matches!(
            call,
            Call::Extension {
                action: Op::Catalog
            }
        )));
        assert_eq!(
            app.market.catalog_info.as_ref().map(|info| info.count),
            Some(2)
        );

        app.studio.receive(studio::Message::prepare(
            flow_call(Flow::List),
            Reply::Workflows(vec![sample_workflow("w-1", "评审发布")]),
        ));
        app.market.switch_tab(MarketTab::Installed);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        assert!(has(&window, TestRole::Label, "已安装"));
        assert!(has(
            &window,
            TestRole::Label,
            "集中管理这台电脑和当前 Server 上已经具备的能力。"
        ));

        window.click(TestRole::Button, "发布");
        assert!(has(
            &window,
            TestRole::Label,
            "Aster 当前使用开放目录发布链路"
        ));
        assert!(has(&window, TestRole::Button, "导出全部技能目录 JSON"));
        assert!(has(&window, TestRole::Button, "导出 YAML"));
    }

    #[test]
    fn ctrl_f_on_market_searches_market_instead_of_opening_message_search() {
        let (app, _rx) = market_app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        window.shortcut(Shortcut::command('f'));
        window.frame();
        window.frame();
        assert_eq!(window.app.page, Page::Market);
        assert!(window.app.market.search_open);
        assert!(has(&window, TestRole::Button, "关闭搜索"));
    }

    #[test]
    fn search_icon_expands_and_close_button_collapses_inline_search() {
        let (app, _rx) = market_app(Role::Admin);
        let mut window = Harness::with(Setup::new().size(1440, 960), app);
        window.frame();
        assert!(!window.app.market.search_open);
        assert!(!has(&window, TestRole::Button, "关闭搜索"));
        window.click(TestRole::Button, "搜索市场");
        window.frame();
        assert!(window.app.market.search_open);
        assert!(has(&window, TestRole::Button, "关闭搜索"));
        window.click(TestRole::Button, "关闭搜索");
        assert!(!window.app.market.search_open);
    }

    #[test]
    fn sha_digest_helper_matches_sha256_of_manifest() {
        let pkg = package("check-digest", PackageSource::BuiltIn, None);
        assert_eq!(
            pkg.digest,
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&pkg.skill).unwrap())
            )
        );
        assert_eq!(pkg.digest.len(), 64);
    }
}
