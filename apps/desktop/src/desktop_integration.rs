//! System desktop integration (`cpui-desktop`): one running instance that later launches
//! hand their arguments to, a tray/menu bar icon and a global hotkey that summons or hides
//! Aster, plus what closing the main window does. Follows Kettu's defaults: tray icon on,
//! closing quits unless the user picks background/hide, global shortcut off until set.
use super::*;
use cpui::AppControl;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    sync::{Arc, Mutex},
};

pub(crate) const SINGLE_INSTANCE_ID: &str = "io.github.neo-aster-ai.aster";
pub(crate) const GLOBAL_RECORDING_KEY: &str = "global-toggle";
pub(crate) const TRAY_ICON_LABEL: &str = if cfg!(target_os = "macos") {
    "显示菜单栏图标"
} else if cfg!(target_os = "windows") {
    "显示通知区域图标"
} else {
    "显示系统托盘图标"
};

/// Wayland's global-shortcut portal identifies the app by its `.desktop` file stem
/// (`aster-desktop.desktop`); elsewhere the bundle/application id is used.
pub(crate) fn desktop_app_id() -> &'static str {
    if cfg!(any(target_os = "linux", target_os = "windows")) {
        "aster-desktop"
    } else {
        SINGLE_INSTANCE_ID
    }
}

pub(crate) fn wayland_from_env(xdg: Option<&str>, wayland_display: Option<&str>) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    if let Some(xdg) = xdg {
        let xdg = xdg.to_ascii_lowercase();
        if xdg == "wayland" {
            return true;
        }
        if xdg == "x11" {
            return false;
        }
    }
    wayland_display.is_some_and(|d| !d.is_empty())
}

pub(crate) fn is_wayland_session() -> bool {
    wayland_from_env(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CloseBehavior {
    #[default]
    Quit,
    Hide,
    Minimize,
}

/// Like Kettu's `closeBehavior`/`closeBehaviorAvailable`: hiding needs a working tray icon
/// to bring the window back, and CPUI's `hide_window` is a no-op on Wayland once shown.
pub(crate) fn effective_close_behavior(
    choice: CloseBehavior,
    tray_active: bool,
    wayland: bool,
) -> CloseBehavior {
    match choice {
        CloseBehavior::Quit => CloseBehavior::Quit,
        CloseBehavior::Hide if tray_active && !wayland => CloseBehavior::Hide,
        CloseBehavior::Hide | CloseBehavior::Minimize => CloseBehavior::Minimize,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum GlobalShortcutStatus {
    #[default]
    Disabled,
    Registered,
    Conflict,
    Unsupported,
    Unavailable(String),
    Rejected,
}

impl GlobalShortcutStatus {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Disabled => "未设置",
            Self::Registered => "已生效",
            Self::Conflict => "注册冲突",
            Self::Unsupported => "按键不支持",
            Self::Unavailable(_) => "不可用",
            Self::Rejected => "系统已拒绝",
        }
    }

    pub(crate) fn hint(&self, wayland: bool) -> String {
        match self {
            Self::Disabled => {
                "在任意应用下生效，默认关闭以避免抢占系统或其他工具热键。点击右侧键位录制。"
                    .to_owned()
            }
            Self::Registered if wayland => {
                "已注册；Wayland 桌面通过门户管理快捷键，可能被桌面再次确认或修改。".to_owned()
            }
            Self::Registered => "已在系统中生效；按此组合可唤出或收起主窗口。".to_owned(),
            Self::Conflict => "该组合已被其他应用占用，请录制其他组合或点击重试。".to_owned(),
            Self::Unsupported => {
                "该组合包含当前系统全局热键不支持的按键，请更换其他组合。".to_owned()
            }
            Self::Unavailable(reason) => format!("无法使用全局快捷键：{reason}"),
            Self::Rejected => {
                "桌面拒绝了该全局快捷键（Wayland 门户），请在系统设置中检查或重试。".to_owned()
            }
        }
    }

    pub(crate) fn can_retry(&self) -> bool {
        !matches!(self, Self::Disabled | Self::Registered)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DesktopIntegrationStatus {
    pub tray_active: bool,
    pub tray_error: Option<String>,
    pub global: GlobalShortcutStatus,
    pub retry_nonce: u64,
}

impl DesktopIntegrationStatus {
    pub(crate) fn request_retry(&mut self) {
        self.retry_nonce = self.retry_nonce.wrapping_add(1);
    }
}

fn tray_error_text(error: &cpui_desktop::Error) -> String {
    match error {
        cpui_desktop::Error::Unavailable(reason) => {
            format!("当前桌面没有可放置托盘图标的位置：{reason}")
        }
        other => format!("无法创建托盘图标：{other}"),
    }
}

fn global_error_text(error: &cpui_desktop::Error) -> String {
    error.to_string()
}

pub(crate) trait TrayHandle {
    fn set_tooltip(&self, text: &str);
    fn set_menu(&self, menu: &cpui_desktop::TrayMenu);
    fn wake_with(&self, waker: cpui::Waker);
    fn events(&self) -> Vec<cpui_desktop::TrayEvent>;
}

impl TrayHandle for cpui_desktop::Tray {
    fn set_tooltip(&self, text: &str) {
        self.set_tooltip(text);
    }
    fn set_menu(&self, menu: &cpui_desktop::TrayMenu) {
        self.set_menu(menu);
    }
    fn wake_with(&self, waker: cpui::Waker) {
        self.wake_with(waker);
    }
    fn events(&self) -> Vec<cpui_desktop::TrayEvent> {
        cpui_desktop::Tray::events(self).collect()
    }
}

pub(crate) trait ShortcutHandle {
    fn register(&self, shortcut: Shortcut, description: &str) -> Result<(), cpui_desktop::Error>;
    fn unregister(&self, shortcut: Shortcut);
    fn wake_with(&self, waker: cpui::Waker);
    fn events(&self) -> Vec<cpui_desktop::Event>;
}

impl ShortcutHandle for cpui_desktop::GlobalShortcuts {
    fn register(&self, shortcut: Shortcut, description: &str) -> Result<(), cpui_desktop::Error> {
        self.register(shortcut, description)
    }
    fn unregister(&self, shortcut: Shortcut) {
        self.unregister(shortcut);
    }
    fn wake_with(&self, waker: cpui::Waker) {
        self.wake_with(waker);
    }
    fn events(&self) -> Vec<cpui_desktop::Event> {
        cpui_desktop::GlobalShortcuts::events(self).collect()
    }
}

type TrayFactory = dyn Fn() -> Result<Box<dyn TrayHandle>, cpui_desktop::Error> + Send + Sync;
type ShortcutFactory =
    dyn Fn() -> Result<Box<dyn ShortcutHandle>, cpui_desktop::Error> + Send + Sync;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopUiAction {
    NewSession,
}

fn tray_menu() -> cpui_desktop::TrayMenu {
    // Like Kettu's tray and CPUI's guidance, "open" is in the menu because macOS and GNOME
    // open the menu on a left click instead of emitting `Clicked`.
    cpui_desktop::TrayMenu::new()
        .item(cpui_desktop::TrayItem::new("open", "打开 Aster"))
        .item(cpui_desktop::TrayItem::new("new-session", "新建会话"))
        .item(cpui_desktop::TrayItem::new("inbox", "打开收件箱"))
        .separator()
        .item(cpui_desktop::TrayItem::new("quit", "退出 Aster"))
}

pub(crate) struct DesktopIntegration {
    instance: Option<cpui_desktop::SingleInstance>,
    status: Arc<Mutex<DesktopIntegrationStatus>>,
    tray_factory: Arc<TrayFactory>,
    shortcut_factory: Arc<ShortcutFactory>,

    waker: Option<cpui::Waker>,
    main_focused: bool,
    appearance: (bool, bool),
    pending_close: Option<CloseBehavior>,

    tray: Option<Box<dyn TrayHandle>>,
    tray_attempted: bool,
    shortcuts: Option<Box<dyn ShortcutHandle>>,
    registered_shortcut: Option<Shortcut>,
    shortcut_attempted_for: Option<String>,
    seen_retry_nonce: u64,
}

impl DesktopIntegration {
    pub(crate) fn new(
        instance: Option<cpui_desktop::SingleInstance>,
        status: Arc<Mutex<DesktopIntegrationStatus>>,
    ) -> Self {
        Self::with_factories(
            instance,
            status,
            Arc::new(|| {
                cpui_desktop::Tray::new(desktop_app_id(), design::logo())
                    .map(|t| Box::new(t) as Box<dyn TrayHandle>)
            }),
            Arc::new(|| {
                cpui_desktop::GlobalShortcuts::new(desktop_app_id())
                    .map(|s| Box::new(s) as Box<dyn ShortcutHandle>)
            }),
        )
    }

    pub(crate) fn with_factories(
        instance: Option<cpui_desktop::SingleInstance>,
        status: Arc<Mutex<DesktopIntegrationStatus>>,
        tray_factory: Arc<TrayFactory>,
        shortcut_factory: Arc<ShortcutFactory>,
    ) -> Self {
        Self {
            instance,
            status,
            tray_factory,
            shortcut_factory,
            waker: None,
            main_focused: false,
            appearance: (false, false),
            pending_close: None,
            tray: None,
            tray_attempted: false,
            shortcuts: None,
            registered_shortcut: None,
            shortcut_attempted_for: None,
            seen_retry_nonce: 0,
        }
    }

    pub(crate) fn tray_active(&self) -> bool {
        self.tray.is_some()
    }

    pub(crate) fn note_main_focus(&mut self, focused: bool) {
        self.main_focused = focused;
    }

    pub(crate) fn request_close(&mut self, behavior: CloseBehavior) {
        self.pending_close = Some(behavior);
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }

    pub(crate) fn update(&mut self, app: &mut AppControl<'_>, desktop: &mut Desktop) {
        self.waker = Some(app.waker());
        self.appearance = (desktop.dark, desktop.follow_system);
        let prefs = desktop
            .changes
            .as_ref()
            .map(|s| s.last.clone())
            .unwrap_or_default();
        let wayland = is_wayland_session();

        let retry_nonce = self
            .status
            .lock()
            .map(|s| s.retry_nonce)
            .unwrap_or_default();
        if retry_nonce != self.seen_retry_nonce {
            self.seen_retry_nonce = retry_nonce;
            self.tray_attempted = false;
            self.shortcut_attempted_for = None;
        }

        self.sync_tray(app, desktop, &prefs);
        self.sync_shortcut(app, &prefs);
        self.sync_instance(app, desktop);

        if app.reopened() {
            bring_main_forward(app, None, self.appearance);
        }

        if let Some(action) = self.pending_close.take() {
            match action {
                CloseBehavior::Hide if self.tray.is_some() && !wayland => {
                    app.hide_window(Window::MAIN);
                }
                _ => app.minimize_window(Window::MAIN),
            }
            self.main_focused = false;
        }
    }

    fn sync_tray(&mut self, app: &mut AppControl<'_>, desktop: &mut Desktop, prefs: &Preferences) {
        if prefs.tray_icon {
            if self.tray.is_none() && !self.tray_attempted {
                self.tray_attempted = true;
                match (self.tray_factory)() {
                    Ok(tray) => {
                        tray.wake_with(app.waker());
                        tray.set_tooltip("Aster");
                        tray.set_menu(&tray_menu());
                        self.tray = Some(tray);
                    }
                    Err(error) => {
                        if let Ok(mut status) = self.status.lock() {
                            status.tray_error = Some(tray_error_text(&error));
                        }
                    }
                }
            }
        } else {
            self.tray = None;
            self.tray_attempted = false;
        }
        let active = self.tray.is_some();
        if let Ok(mut status) = self.status.lock() {
            status.tray_active = active;
            if active {
                status.tray_error = None;
            }
        }

        let Some(tray) = &self.tray else {
            return;
        };
        tray.wake_with(app.waker());
        for event in tray.events() {
            match event {
                cpui_desktop::TrayEvent::Clicked => bring_main_forward(app, None, self.appearance),
                cpui_desktop::TrayEvent::Menu(id) => match id.as_str() {
                    "open" => bring_main_forward(app, None, self.appearance),
                    "new-session" => {
                        bring_main_forward(app, None, self.appearance);
                        desktop.pending_desktop_action = Some(DesktopUiAction::NewSession);
                    }
                    "inbox" => {
                        bring_main_forward(app, None, self.appearance);
                        desktop.open(Page::Inbox);
                    }
                    "quit" => app.quit(),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn sync_shortcut(&mut self, app: &mut AppControl<'_>, prefs: &Preferences) {
        let configured = prefs.global_shortcut.trim().to_owned();
        if configured.is_empty() {
            if let (Some(shortcut), Some(shortcuts)) =
                (self.registered_shortcut.take(), &self.shortcuts)
            {
                shortcuts.unregister(shortcut);
            }
            self.shortcut_attempted_for = None;
            if let Ok(mut status) = self.status.lock() {
                status.global = GlobalShortcutStatus::Disabled;
            }
            return;
        }

        if self.shortcut_attempted_for.as_deref() != Some(configured.as_str()) {
            self.shortcut_attempted_for = Some(configured.clone());
            if let Some(old) = self.registered_shortcut.take()
                && let Some(shortcuts) = &self.shortcuts
            {
                shortcuts.unregister(old);
            }
            let parsed = crate::pages::shortcuts::decode(&configured).filter(|shortcut| {
                crate::pages::shortcuts::validate_global_candidate(
                    &prefs.shortcut_overrides,
                    *shortcut,
                )
                .is_ok()
            });
            match parsed {
                None => self.set_global_status(GlobalShortcutStatus::Unsupported),
                Some(shortcut) => {
                    if self.shortcuts.is_none() {
                        match (self.shortcut_factory)() {
                            Ok(handle) => self.shortcuts = Some(handle),
                            Err(error) => self.set_global_status(
                                GlobalShortcutStatus::Unavailable(global_error_text(&error)),
                            ),
                        }
                    }
                    if let Some(handle) = &self.shortcuts {
                        match handle.register(shortcut, "显示或隐藏 Aster 主窗口") {
                            Ok(()) => {
                                self.registered_shortcut = Some(shortcut);
                                self.set_global_status(GlobalShortcutStatus::Registered);
                            }
                            Err(error) => {
                                self.registered_shortcut = None;
                                self.set_global_status(match error {
                                    cpui_desktop::Error::Taken => GlobalShortcutStatus::Conflict,
                                    cpui_desktop::Error::Unsupported => {
                                        GlobalShortcutStatus::Unsupported
                                    }
                                    other => {
                                        GlobalShortcutStatus::Unavailable(global_error_text(&other))
                                    }
                                });
                            }
                        }
                    }
                }
            }
        }
        self.drain_shortcuts(app);
    }

    fn set_global_status(&self, status: GlobalShortcutStatus) {
        if let Ok(mut shared) = self.status.lock() {
            shared.global = status;
        }
    }

    fn drain_shortcuts(&mut self, app: &mut AppControl<'_>) {
        let Some(shortcuts) = &self.shortcuts else {
            return;
        };
        shortcuts.wake_with(app.waker());
        for event in shortcuts.events() {
            match event {
                cpui_desktop::Event::Pressed(shortcut)
                    if Some(shortcut) == self.registered_shortcut =>
                {
                    self.main_focused = toggle_main_window(
                        app,
                        self.main_focused,
                        is_wayland_session(),
                        self.appearance,
                    );
                }
                cpui_desktop::Event::Rejected(shortcut)
                    if Some(shortcut) == self.registered_shortcut =>
                {
                    self.set_global_status(GlobalShortcutStatus::Rejected);
                }
                _ => {}
            }
        }
    }

    fn sync_instance(&mut self, app: &mut AppControl<'_>, desktop: &mut Desktop) {
        let Some(instance) = &self.instance else {
            return;
        };
        instance.wake_with(app.waker());
        for activation in instance.activations() {
            if let Some(session) = activation_session_id(activation.args(), &desktop.view.sessions)
            {
                desktop.settings_open = false;
                desktop.select(session);
            }
            bring_main_forward(app, activation.activation_token(), self.appearance);
        }
    }
}

fn activation_session_id(args: &[OsString], sessions: &[Session]) -> Option<String> {
    args.iter()
        .filter_map(|arg| arg.to_str())
        .map(str::trim)
        .filter(|arg| !arg.is_empty() && !arg.starts_with('-'))
        .find(|arg| sessions.iter().any(|session| session.id == *arg))
        .map(str::to_owned)
}

fn bring_main_forward(app: &mut AppControl<'_>, token: Option<&str>, appearance: (bool, bool)) {
    if !app.windows().contains(&Window::MAIN) {
        app.open_window(Window::MAIN, super::options(appearance.0, appearance.1));
    } else {
        app.show_window(Window::MAIN);
        app.focus_window_with_token(Window::MAIN, token);
    }
}

fn toggle_main_window(
    app: &mut AppControl<'_>,
    focused: bool,
    wayland: bool,
    appearance: (bool, bool),
) -> bool {
    if app.is_window_visible(Window::MAIN) && !app.is_window_minimized(Window::MAIN) && focused {
        if wayland {
            app.minimize_window(Window::MAIN);
        } else {
            app.hide_window(Window::MAIN);
        }
        false
    } else {
        bring_main_forward(app, None, appearance);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui_desktop::{Event, TrayEvent};
    use std::collections::VecDeque;

    #[derive(Default)]
    struct FakeTrayState {
        tooltip: Vec<String>,
        menus: usize,
        events: VecDeque<TrayEvent>,
        dropped: usize,
    }

    struct FakeTray(Arc<Mutex<FakeTrayState>>);

    impl Drop for FakeTray {
        fn drop(&mut self) {
            if let Ok(mut s) = self.0.lock() {
                s.dropped += 1;
            }
        }
    }

    impl TrayHandle for FakeTray {
        fn set_tooltip(&self, text: &str) {
            if let Ok(mut s) = self.0.lock() {
                s.tooltip.push(text.to_owned());
            }
        }
        fn set_menu(&self, _menu: &cpui_desktop::TrayMenu) {
            if let Ok(mut s) = self.0.lock() {
                s.menus += 1;
            }
        }
        fn wake_with(&self, _waker: cpui::Waker) {}
        fn events(&self) -> Vec<TrayEvent> {
            self.0
                .lock()
                .map(|mut s| s.events.drain(..).collect())
                .unwrap_or_default()
        }
    }

    #[derive(Default)]
    struct FakeShortcutState {
        registered: Vec<Shortcut>,
        unregistered: Vec<Shortcut>,
        events: VecDeque<Event>,
        allow_register: bool,
        factory_fails: bool,
    }

    struct FakeShortcuts(Arc<Mutex<FakeShortcutState>>);

    impl ShortcutHandle for FakeShortcuts {
        fn register(
            &self,
            shortcut: Shortcut,
            _description: &str,
        ) -> Result<(), cpui_desktop::Error> {
            let mut s = self.0.lock().unwrap();
            if !s.allow_register {
                return Err(cpui_desktop::Error::Taken);
            }
            s.registered.push(shortcut);
            Ok(())
        }
        fn unregister(&self, shortcut: Shortcut) {
            if let Ok(mut s) = self.0.lock() {
                s.unregistered.push(shortcut);
            }
        }
        fn wake_with(&self, _waker: cpui::Waker) {}
        fn events(&self) -> Vec<Event> {
            self.0
                .lock()
                .map(|mut s| s.events.drain(..).collect())
                .unwrap_or_default()
        }
    }

    struct Harness {
        integration: DesktopIntegration,
        desktop: Desktop,
        status: Arc<Mutex<DesktopIntegrationStatus>>,
        tray: Arc<Mutex<FakeTrayState>>,
        shortcut: Arc<Mutex<FakeShortcutState>>,
    }

    impl Harness {
        fn new(tray_ok: bool) -> Self {
            let status = Arc::new(Mutex::new(DesktopIntegrationStatus::default()));
            let tray = Arc::new(Mutex::new(FakeTrayState::default()));
            let shortcut = Arc::new(Mutex::new(FakeShortcutState {
                allow_register: true,
                factory_fails: true,
                ..Default::default()
            }));
            let tray_clone = tray.clone();
            let shortcut_clone = shortcut.clone();
            let shortcut_factory_probe = shortcut.clone();
            let mut desktop = Desktop::new(
                aster_host::Host::new("http://127.0.0.1:8787", String::new()).unwrap(),
                "http://127.0.0.1:8787".into(),
            );
            desktop.changes = Some(Saver::detached(Preferences::default()));
            let integration = DesktopIntegration::with_factories(
                None,
                status.clone(),
                Arc::new(move || {
                    if tray_ok {
                        Ok(Box::new(FakeTray(tray_clone.clone())) as Box<dyn TrayHandle>)
                    } else {
                        Err(cpui_desktop::Error::Unavailable("no panel".into()))
                    }
                }),
                Arc::new(move || {
                    if shortcut_factory_probe
                        .lock()
                        .map(|s| s.factory_fails)
                        .unwrap_or(true)
                    {
                        Err(cpui_desktop::Error::Unavailable("no portal".into()))
                    } else {
                        Ok(Box::new(FakeShortcuts(shortcut_clone.clone()))
                            as Box<dyn ShortcutHandle>)
                    }
                }),
            );
            Self {
                integration,
                desktop,
                status,
                tray,
                shortcut,
            }
        }

        fn run_update(&mut self) {
            cpui::doctest::update(|app| self.integration.update(app, &mut self.desktop));
        }

        fn set_prefs(&mut self, update: impl FnOnce(&mut Preferences)) {
            let saver = self.desktop.changes.as_mut().unwrap();
            let mut next = saver.last.clone();
            update(&mut next);
            saver.update(next);
        }
    }

    #[test]
    fn wayland_and_close_behavior_follow_kettu_fallbacks() {
        assert_eq!(
            wayland_from_env(Some("Wayland"), None),
            cfg!(target_os = "linux")
        );
        assert!(!wayland_from_env(Some("x11"), Some("wayland-0")));
        assert_eq!(
            wayland_from_env(None, Some("wayland-0")),
            cfg!(target_os = "linux")
        );
        assert!(!wayland_from_env(None, Some("")));

        assert_eq!(
            effective_close_behavior(CloseBehavior::Quit, true, false),
            CloseBehavior::Quit
        );
        assert_eq!(
            effective_close_behavior(CloseBehavior::Hide, true, false),
            CloseBehavior::Hide
        );
        assert_eq!(
            effective_close_behavior(CloseBehavior::Hide, false, false),
            CloseBehavior::Minimize
        );
        assert_eq!(
            effective_close_behavior(CloseBehavior::Hide, true, true),
            CloseBehavior::Minimize
        );
    }

    #[test]
    fn tray_created_once_handles_menu_and_drops_when_disabled_or_unavailable() {
        let mut h = Harness::new(true);
        h.run_update();
        h.run_update();
        {
            let s = h.tray.lock().unwrap();
            assert_eq!(s.tooltip.as_slice(), &["Aster"]);
            assert_eq!(s.menus, 1, "static menu set once");
        }
        assert!(h.integration.tray_active());
        assert!(h.status.lock().unwrap().tray_active);

        h.tray
            .lock()
            .unwrap()
            .events
            .push_back(TrayEvent::Menu("inbox".into()));
        h.run_update();
        assert_eq!(h.desktop.page, Page::Inbox);

        h.tray
            .lock()
            .unwrap()
            .events
            .push_back(TrayEvent::Menu("new-session".into()));
        h.run_update();
        assert_eq!(
            h.desktop.pending_desktop_action,
            Some(DesktopUiAction::NewSession)
        );

        h.set_prefs(|p| p.tray_icon = false);
        h.run_update();
        assert!(!h.integration.tray_active());
        assert_eq!(h.tray.lock().unwrap().dropped, 1);

        let mut broken = Harness::new(false);
        broken.run_update();
        assert!(!broken.integration.tray_active());
        assert!(broken.status.lock().unwrap().tray_error.is_some());
    }

    #[test]
    fn global_shortcut_registers_toggles_retries_and_clears() {
        let mut h = Harness::new(false);
        let sc = Shortcut::parse("mod-shift-space").unwrap();
        let text = crate::pages::shortcuts::encode(sc).unwrap();
        h.set_prefs(|p| p.global_shortcut = text.clone());

        h.run_update();
        // Factory fails first time -> Unavailable, and does not hammer factory every update.
        assert!(matches!(
            h.status.lock().unwrap().global,
            GlobalShortcutStatus::Unavailable(_)
        ));

        h.shortcut.lock().unwrap().factory_fails = false;
        h.status.lock().unwrap().request_retry();
        h.run_update();
        assert_eq!(
            h.status.lock().unwrap().global,
            GlobalShortcutStatus::Registered
        );
        assert_eq!(h.shortcut.lock().unwrap().registered, vec![sc]);

        // Press while focused hides (main_focused becomes false), second press brings forward.
        h.integration.note_main_focus(true);
        h.shortcut
            .lock()
            .unwrap()
            .events
            .push_back(Event::Pressed(sc));
        h.run_update();
        assert!(!h.integration.main_focused);

        h.shortcut
            .lock()
            .unwrap()
            .events
            .push_back(Event::Pressed(sc));
        h.run_update();
        assert!(h.integration.main_focused);

        h.shortcut
            .lock()
            .unwrap()
            .events
            .push_back(Event::Rejected(sc));
        h.run_update();
        assert_eq!(
            h.status.lock().unwrap().global,
            GlobalShortcutStatus::Rejected
        );

        h.status.lock().unwrap().request_retry();
        h.shortcut.lock().unwrap().allow_register = false;
        h.run_update();
        assert_eq!(
            h.status.lock().unwrap().global,
            GlobalShortcutStatus::Conflict
        );

        h.set_prefs(|p| p.global_shortcut.clear());
        h.run_update();
        assert_eq!(
            h.status.lock().unwrap().global,
            GlobalShortcutStatus::Disabled
        );
        assert!(h.shortcut.lock().unwrap().unregistered.contains(&sc));
    }

    #[test]
    fn activation_args_and_global_validation() {
        let sessions = vec![Session {
            id: "sess-42".into(),
            title: "测试会话".into(),
            agent: "pi".into(),
            archived: false,
            project: None,
            worktree: None,
        }];
        assert_eq!(
            activation_session_id(
                &[OsString::from("--session"), OsString::from("sess-42")],
                &sessions
            ),
            Some("sess-42".to_owned())
        );
        assert_eq!(
            activation_session_id(&[OsString::from("other")], &sessions),
            None
        );

        let none = std::collections::BTreeMap::new();
        assert!(
            crate::pages::shortcuts::validate_global_candidate(&none, sc_for("mod-shift-space"))
                .is_ok()
        );
        assert!(
            crate::pages::shortcuts::validate_global_candidate(&none, sc_for("shift-f5")).is_err()
        );
        assert!(
            crate::pages::shortcuts::validate_global_candidate(&none, Shortcut::command('c'))
                .is_err()
        );
        let window_default =
            crate::pages::shortcuts::default_shortcut(crate::pages::shortcuts::Action::NewSession);
        let conflict = crate::pages::shortcuts::validate_global_candidate(&none, window_default);
        assert!(conflict.unwrap_err().contains("冲突"));
    }

    fn sc_for(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap()
    }
}
