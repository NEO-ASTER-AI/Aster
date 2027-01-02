//! Preferences that affect the workbench on this device only.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum LinkTarget {
    System,
    Session,
    Ask,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum BrowserEngine {
    #[default]
    Isolated,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Experience {
    pub flat_sidebar: bool,
    pub hover_sidebar: bool,
    pub collapse_last_tab: bool,
    pub show_remote: bool,
    pub page_order: [usize; 6],
    pub compact_sidebar: bool,
    pub wide_chat: bool,
    /// Custom conversation content width in px dragged on the session's side edges; zero follows the preset.
    pub chat_width: u32,
    pub full_browser: bool,
    pub browser_engine: BrowserEngine,
    pub slow_browser: bool,
    pub browser_idle_seconds: u16,
    pub link_target: LinkTarget,
    pub confirm_links: bool,
    pub requests: bool,
    pub problems: bool,
    pub completed: bool,
    pub comments: bool,
    #[serde(rename = "auto_open_approvals", alias = "auto_review")]
    pub auto_review: bool,
    pub show_activity_time: bool,
    pub auto_follow_session: bool,
    pub show_overview: bool,
    pub show_documents: bool,
    pub show_automations: bool,
    pub show_extensions: bool,
    pub show_usage: bool,
    pub toast_seconds: u16,
    /// Play the system sound with OS notifications sent while the window is in the background.
    pub sound: bool,
}

impl Default for Experience {
    fn default() -> Self {
        Self {
            flat_sidebar: false,
            hover_sidebar: true,
            collapse_last_tab: false,
            show_remote: true,
            page_order: [0, 1, 2, 3, 4, 5],
            compact_sidebar: false,
            wide_chat: false,
            chat_width: 0,
            full_browser: false,
            browser_engine: BrowserEngine::Isolated,
            slow_browser: false,
            browser_idle_seconds: 60,
            link_target: LinkTarget::System,
            confirm_links: true,
            requests: true,
            problems: true,
            completed: true,
            comments: true,
            auto_review: true,
            show_activity_time: true,
            auto_follow_session: true,
            show_overview: true,
            show_documents: true,
            show_automations: true,
            show_extensions: true,
            show_usage: true,
            toast_seconds: 6,
            sound: false,
        }
    }
}

cpui::actions! {
    pub(crate) enum NotificationAction {
        Inbox = "aster.notification.inbox",
    }
}

impl Experience {
    pub fn sidebar_order(self) -> [usize; 6] {
        let mut sorted = self.page_order;
        sorted.sort_unstable();
        if sorted == Self::default().page_order {
            self.page_order
        } else {
            Self::default().page_order
        }
    }

    pub fn refresh_ms(self) -> u64 {
        if self.slow_browser { 1000 } else { 375 }
    }

    pub(crate) fn toast_duration(self) -> Option<std::time::Duration> {
        (self.toast_seconds != 0)
            .then(|| std::time::Duration::from_secs(u64::from(self.toast_seconds)))
    }

    fn message(self, notice: &Notice) -> Option<&'static str> {
        match notice.kind.as_str() {
            "PermissionRequested" if self.requests && notice.waiting => Some("有新的审批请求"),
            "AgentQuestion" | "WorkflowQuestion" if self.requests && notice.waiting => {
                Some("有问题等待回答")
            }
            "TaskFailed" | "FileWriteFailed" | "WorkflowFailed" | "TaskInterrupted"
                if self.problems =>
            {
                Some("有任务失败或中断")
            }
            "TaskCompleted" | "WorkflowCompleted" if self.completed => Some("任务已完成"),
            "ArtifactCommented" if self.comments => Some("产物有新评论"),
            _ => None,
        }
    }

    // Notices the user has not seen and not put off, newer than the last snapshot.
    fn fresh<'a>(self, old: &View, next: &'a View) -> Vec<&'a Notice> {
        if old.version.is_empty() || next.version.is_empty() || next.cursor < old.cursor {
            return Vec::new();
        }
        let floor = old
            .notices
            .iter()
            .map(|n| n.seq)
            .max()
            .unwrap_or_default()
            .max(old.cursor);
        next.notices
            .iter()
            .filter(|n| {
                n.seq > floor && !n.seen && n.snooze_until.is_none_or(|at| at <= next.server_now)
            })
            .collect()
    }

    // Key replaces per session like Kettu; title carries the session title (120 chars like
    // Kettu's MAX_TITLE) and body only says how to act, never message content.
    fn system_notice(self, notice: &Notice) -> Option<(String, String, String)> {
        self.message(notice)?;
        let (label, body) = match notice.kind.as_str() {
            "PermissionRequested" => ("需要授权", "等待你的批准，点击回到会话处理。"),
            "AgentQuestion" | "WorkflowQuestion" => {
                ("等待回答", "有问题等你回答，点击回到会话处理。")
            }
            "TaskFailed" | "FileWriteFailed" | "WorkflowFailed" | "TaskInterrupted" => {
                ("任务失败或中断", "点击回到会话查看详情。")
            }
            "ArtifactCommented" => ("产物有新评论", "点击回到 Aster 查看详情。"),
            _ => ("任务已完成", "点击回到会话查看结果。"),
        };
        let session = notice.title.trim();
        let session = if session.is_empty() {
            "会话"
        } else {
            session
        };
        let key = if notice.session.is_empty() {
            format!("notice:{}", notice.seq)
        } else {
            notice.session.clone()
        };
        Some((
            key,
            clip_notify_text(&format!("{session} · {label}")),
            body.to_owned(),
        ))
    }

    // Inbox and status are fetched separately. A notice can already be in the
    // last inbox even though its sequence is newer than the last status.
    fn summary(
        self,
        old: &View,
        next: &View,
        visible_sessions: &std::collections::BTreeSet<&str>,
    ) -> Option<String> {
        let mut fresh = self
            .fresh(old, next)
            .into_iter()
            .filter(|n| n.session.is_empty() || !visible_sessions.contains(n.session.as_str()))
            .filter_map(|n| self.message(n));
        let first = fresh.next()?;
        match fresh.count() {
            0 => Some(first.to_owned()),
            more => Some(format!("收件箱有 {} 条新动态", more + 1)),
        }
    }
}

pub(crate) const MIN_CHAT_WIDTH: f32 = 480.;
const MAX_NOTIFY_TITLE: usize = 120;
const TEST_NOTIFY_KEY: &str = "aster-test";

fn clip_notify_text(text: &str) -> String {
    if text.chars().count() <= MAX_NOTIFY_TITLE {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(MAX_NOTIFY_TITLE - 1).collect();
    clipped.push('…');
    clipped
}

fn notify_unavailable_text(error: &cpui_notify::Error) -> String {
    match error {
        cpui_notify::Error::Unsupported => "当前平台不支持系统通知，仅在窗口内提醒。".into(),
        cpui_notify::Error::NotBundled => {
            "macOS 需从打包的 .app 应用运行才能发送系统通知，当前仅支持窗口内提醒。".into()
        }
        cpui_notify::Error::Denied => {
            "系统通知已被系统关闭，请在系统设置中允许 Aster 通知。".into()
        }
        cpui_notify::Error::Unavailable(reason) => {
            format!("系统通知服务不可用，仅窗口内提醒生效（{reason}）。")
        }
        other => format!("无法启用系统通知，仅窗口内提醒生效（{other}）。"),
    }
}

#[derive(Default)]
pub(crate) struct SystemNotifications {
    service: Option<Result<cpui_notify::Notifications, cpui_notify::Error>>,
    sent: BTreeMap<String, Notice>,
    last_error: Option<String>,
    #[cfg(test)]
    pub(crate) fake: Option<FakeNotify>,
}

#[cfg(test)]
pub(crate) struct FakeNotify {
    pub permission: Option<cpui_notify::Permission>,
    pub sent: BTreeMap<String, (String, String, bool, bool)>,
    pub removed: Vec<String>,
    pub clicked: Vec<String>,
    pub requested: bool,
}

#[cfg(test)]
impl Default for FakeNotify {
    fn default() -> Self {
        Self {
            permission: Some(cpui_notify::Permission::Granted),
            sent: BTreeMap::new(),
            removed: Vec::new(),
            clicked: Vec::new(),
            requested: false,
        }
    }
}

impl SystemNotifications {
    // One per application, created lazily with the window waker. Unit tests never open a real
    // session bus connection or post banners to the developer's desktop.
    pub(crate) fn ensure(&mut self, waker: cpui::Waker) {
        if cfg!(test) {
            return;
        }
        if self.service.is_none() {
            self.service = Some(cpui_notify::Notifications::new("Aster", waker));
        }
    }

    pub(crate) fn permission(&self) -> Option<cpui_notify::Permission> {
        #[cfg(test)]
        if let Some(fake) = &self.fake {
            return fake.permission;
        }
        match self.service.as_ref()? {
            Ok(notifications) => Some(notifications.permission()),
            Err(_) => None,
        }
    }

    pub(crate) fn status_text(&self) -> String {
        if let Some(err) = &self.last_error {
            return format!("最近一条系统通知发送失败：{err}");
        }
        match self.permission() {
            Some(cpui_notify::Permission::Granted) => {
                "系统通知已开启。窗口在后台时发送系统横幅，点击通知可回到对应会话。".into()
            }
            Some(cpui_notify::Permission::Undetermined) => {
                "系统通知尚未授权，可请求权限，或在首次发送通知时允许。".into()
            }
            Some(cpui_notify::Permission::Denied) => {
                "系统通知已被系统关闭，请在系统设置中允许 Aster 通知。".into()
            }
            _ => self
                .service
                .as_ref()
                .and_then(|s| s.as_ref().err())
                .map(notify_unavailable_text)
                .unwrap_or_else(|| "窗口在后台时通过系统横幅提醒你，点击通知可回到会话。".into()),
        }
    }

    pub(crate) fn request_permission(&mut self) {
        #[cfg(test)]
        if let Some(fake) = &mut self.fake {
            fake.requested = true;
            return;
        }
        if let Some(Ok(notifications)) = &self.service {
            notifications.request_permission();
        }
    }

    fn send(
        &mut self,
        key: &str,
        title: &str,
        body: &str,
        show_in_front: bool,
        silent: bool,
    ) -> Result<(), String> {
        #[cfg(test)]
        if let Some(fake) = &mut self.fake {
            if fake.permission == Some(cpui_notify::Permission::Denied) {
                return Err(cpui_notify::Error::Denied.to_string());
            }
            fake.sent.insert(
                key.to_owned(),
                (title.to_owned(), body.to_owned(), show_in_front, silent),
            );
            return Ok(());
        }
        let service = self
            .service
            .as_ref()
            .ok_or_else(|| "系统通知尚未初始化".to_owned())?;
        let notifications = service.as_ref().map_err(notify_unavailable_text)?;
        notifications
            .send(
                key,
                cpui_notify::Notification::new(title)
                    .body(body)
                    .show_in_front(show_in_front)
                    .silent(silent),
            )
            .map_err(|e| e.to_string())
    }

    fn remove(&mut self, key: &str) {
        #[cfg(test)]
        if let Some(fake) = &mut self.fake {
            fake.removed.push(key.to_owned());
            fake.sent.remove(key);
            return;
        }
        if let Some(Ok(notifications)) = &self.service {
            notifications.remove(key);
        }
    }

    fn take_clicked(&mut self) -> Vec<String> {
        #[cfg(test)]
        if let Some(fake) = &mut self.fake {
            return std::mem::take(&mut fake.clicked);
        }
        match &self.service {
            Some(Ok(notifications)) => notifications.clicked(),
            _ => Vec::new(),
        }
    }
}

impl Desktop {
    pub(crate) fn experience(&self) -> Experience {
        self.changes
            .as_ref()
            .map(|s| s.last.experience)
            .unwrap_or_default()
    }

    /// Sets the dragged conversation width override on this device (`0.` resets to the preset).
    pub(crate) fn set_chat_width(&mut self, chat_width: f32) {
        let next = if chat_width.is_finite() && chat_width >= MIN_CHAT_WIDTH {
            chat_width.round().min(4096.) as u32
        } else {
            0
        };
        if let Some(saver) = &mut self.changes
            && saver.last.experience.chat_width != next
        {
            saver.update(Preferences {
                experience: Experience {
                    chat_width: next,
                    ..saver.last.experience
                },
                ..saver.last.clone()
            });
        }
    }

    // Like Kettu: in-window toast while the window is focused, OS system notification while it
    // is in the background. Only the primary pane announces so split panes do not duplicate it.
    pub(crate) fn announce(&mut self, ui: &mut Ui<'_>, next: &View) {
        if self.pane != 0 || self.changes.is_none() || self.offline {
            return;
        }
        self.cleanup_system_notices(next);
        let experience = self.experience();
        if ui.window_focused() {
            if self.page != Page::Inbox
                && !self.settings_open
                && self.page != Page::Settings
                && let Some(message) =
                    experience.summary(&self.view, next, &self.visible_session_ids())
            {
                let toast = ui
                    .toast(message)
                    .key("aster-inbox")
                    .action("查看收件箱", NotificationAction::Inbox);
                if let Some(duration) = experience.toast_duration() {
                    toast.duration(duration);
                } else {
                    toast.persistent();
                }
            }
            return;
        }
        let mut fresh: Vec<_> = experience
            .fresh(&self.view, next)
            .into_iter()
            .filter_map(|n| {
                experience
                    .system_notice(n)
                    .map(|(k, t, b)| (k, t, b, n.clone()))
            })
            .collect();
        if fresh.is_empty() {
            return;
        }
        // Oldest first so a session's latest notice replaces its earlier one.
        fresh.sort_by_key(|(_, _, _, n)| n.seq);
        self.system_notifications.ensure(ui.waker());
        for (key, title, body, notice) in fresh {
            match self
                .system_notifications
                .send(&key, &title, &body, false, !experience.sound)
            {
                Ok(()) => {
                    self.system_notifications.last_error = None;
                    self.system_notifications.sent.insert(key, notice);
                }
                Err(error) => self.system_notifications.last_error = Some(error),
            }
        }
    }

    // Withdraw banners once their notice is read, snoozed or answered in the window, as Kettu
    // closes a reminder's notification once it is handled.
    fn cleanup_system_notices(&mut self, next: &View) {
        if self.system_notifications.sent.is_empty() {
            return;
        }
        let stale: Vec<String> = self
            .system_notifications
            .sent
            .iter()
            .filter(|(_, sent)| {
                next.notices
                    .iter()
                    .find(|n| n.seq == sent.seq)
                    .is_none_or(|n| {
                        n.seen
                            || n.snooze_until.is_some_and(|at| at > next.server_now)
                            || (matches!(
                                n.kind.as_str(),
                                "PermissionRequested" | "AgentQuestion" | "WorkflowQuestion"
                            ) && !n.waiting)
                    })
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            self.system_notifications.remove(&key);
            self.system_notifications.sent.remove(&key);
        }
    }

    pub(crate) fn send_test_system_notification(&mut self, ui: &mut Ui<'_>) {
        self.system_notifications.ensure(ui.waker());
        let silent = !self.experience().sound;
        match self.system_notifications.send(
            TEST_NOTIFY_KEY,
            "Aster",
            "通知已开启。智能体需要你时，会这样提醒你。",
            true,
            silent,
        ) {
            Ok(()) => {
                self.system_notifications.last_error = None;
                ui.toast("系统测试通知已发送").success();
            }
            Err(error) => {
                self.system_notifications.last_error = Some(error.clone());
                ui.toast("系统通知发送失败").description(error).danger();
            }
        }
    }

    pub(crate) fn notification_action(&mut self, ui: &mut Ui<'_>) {
        if self.pane == 0 {
            for key in self.system_notifications.take_clicked() {
                ui.focus_window();
                self.system_notifications.remove(&key);
                if key == TEST_NOTIFY_KEY {
                    continue;
                }
                match self.system_notifications.sent.remove(&key) {
                    Some(notice) => {
                        self.run(Call::SetNotice {
                            seq: notice.seq,
                            seen: true,
                        });
                        if notice.session.is_empty() {
                            self.open(Page::Inbox);
                        } else {
                            self.settings_open = false;
                            self.select(notice.session);
                        }
                    }
                    None => self.open(Page::Inbox),
                }
            }
        }
        // Place reminders at top-center below the title bar so they never cover
        // composer/model controls or bottom status-bar buttons.
        ui.set_toast_position(cpui::ToastPosition::TopCenter);
        ui.set_toast_insets(cpui::Edges {
            left: 0.0,
            right: 0.0,
            top: 52.0,
            bottom: 0.0,
        });
        if ui.action(NotificationAction::Inbox) {
            self.open(Page::Inbox);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(seq: i64, kind: &str) -> View {
        let notice = Notice {
            seq,
            kind: kind.into(),
            seen: false,
            waiting: true,
            title: "private".into(),
            session: "s".into(),
            created: 1,
            reference: None,
            version: None,
            snooze_until: None,
        };
        View {
            cursor: seq,
            version: "1".into(),
            notices: vec![notice],
            ..Default::default()
        }
    }
    #[test]
    fn auto_review_key_is_explicit_and_legacy_alias_still_loads() {
        let prefs = Preferences {
            experience: Experience::default(),
            ..Preferences::default()
        };
        let encoded = toml::to_string(&prefs).unwrap();
        assert!(encoded.contains("auto_open_approvals"));
        assert!(!encoded.contains("review"));
        let legacy: Preferences = toml::from_str("[experience]\nauto_review = false\n").unwrap();
        assert!(!legacy.experience.auto_review);
    }

    #[test]
    fn alerts_are_private_filtered_and_not_replayed() {
        let prefs = Experience::default();
        let mut old = snapshot(4, "TaskCompleted");
        let mut next = snapshot(5, "AgentQuestion");
        let none = std::collections::BTreeSet::new();
        assert!(prefs.summary(&View::default(), &next, &none).is_none());
        assert_eq!(
            prefs.summary(&old, &next, &none).as_deref(),
            Some("有问题等待回答")
        );
        next.notices[0].snooze_until = Some(200);
        assert!(prefs.summary(&old, &next, &none).is_none());
        next.notices[0].snooze_until = None;
        next.notices[0].seen = true;
        assert!(prefs.summary(&old, &next, &none).is_none());
        next.notices[0].seen = false;
        next.notices[0].waiting = false;
        assert!(prefs.summary(&old, &next, &none).is_none());
        next.notices[0].waiting = true;
        old.notices[0].seq = 5;
        assert!(prefs.summary(&old, &next, &none).is_none());
        let more = snapshot(6, "TaskCompleted");
        assert_eq!(
            prefs.summary(&old, &more, &none).as_deref(),
            Some("任务已完成")
        );
        assert!(
            Experience {
                completed: false,
                ..prefs
            }
            .summary(&old, &more, &none)
            .is_none()
        );
    }

    #[test]
    fn notices_for_on_screen_sessions_do_not_toast() {
        let prefs = Experience::default();
        let mut old = snapshot(4, "TaskCompleted");
        let next = snapshot(5, "TaskCompleted");
        let visible = std::collections::BTreeSet::from(["s"]);
        assert!(prefs.summary(&old, &next, &visible).is_none());
        assert_eq!(
            prefs.summary(&old, &next, &std::collections::BTreeSet::new()),
            Some("任务已完成".into())
        );

        // A second session finishing off-screen still toasts, counted alone.
        old.notices.clear();
        let mut merged = snapshot(6, "TaskCompleted");
        let mut other = snapshot(6, "TaskCompleted").notices.remove(0);
        other.session = "other".into();
        merged.notices.push(other);
        merged.cursor = 6;
        assert_eq!(
            prefs.summary(&old, &merged, &visible).as_deref(),
            Some("任务已完成")
        );

        // Other alert kinds for the visible session are silenced too.
        let ask = snapshot(7, "AgentQuestion");
        assert!(prefs.summary(&old, &ask, &visible).is_none());
    }

    fn system_app() -> (
        Desktop,
        tokio::sync::mpsc::Sender<Update>,
        tokio::sync::mpsc::Receiver<Action>,
    ) {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(
            aster_host::Host::new(url, String::new()).unwrap(),
            url.into(),
        );
        app.host = None;
        let (actions_tx, actions_rx) = tokio::sync::mpsc::channel(32);
        app.actions = actions_tx;
        let (updates_tx, updates_rx) = tokio::sync::mpsc::channel(32);
        app.updates = updates_rx;
        app.view = snapshot(4, "TaskCompleted");
        app.changes = Some(Saver::detached(Preferences::default()));
        app.system_notifications.fake = Some(FakeNotify::default());
        (app, updates_tx, actions_rx)
    }

    #[test]
    fn system_notice_clips_long_session_title_without_splitting_chars() {
        let mut view = snapshot(5, "TaskCompleted");
        view.notices[0].title = "会话".repeat(80);
        let (_, title, _) = Experience::default()
            .system_notice(&view.notices[0])
            .unwrap();
        assert_eq!(title.chars().count(), MAX_NOTIFY_TITLE);
        assert!(title.ends_with('…'));
        assert!(!title.ends_with(" · 任务已完成"));
        assert!(!Experience::default().sound);
    }

    #[test]
    fn background_snapshot_sends_replaces_and_withdraws_system_notifications() {
        use cpui_test::{Harness, Role, Setup};
        let (app, updates_tx, _actions_rx) = system_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.ctx.set_window_focused(false);

        let mut next = snapshot(5, "PermissionRequested");
        next.notices[0].title = "数据库迁移".into();
        next.notices[0].session = "session-1".into();
        updates_tx
            .try_send(Update::Snapshot(Box::new(next)))
            .unwrap();
        window.frame();

        {
            let fake = window.app.system_notifications.fake.as_ref().unwrap();
            assert_eq!(fake.sent.len(), 1);
            let (title, _, show_in_front, silent) = &fake.sent["session-1"];
            assert_eq!(title, "数据库迁移 · 需要授权");
            assert!(
                !show_in_front,
                "background notices must not force show_in_front"
            );
            assert!(silent, "sound is off by default like Kettu");
        }
        assert!(window.find(Role::Status, "有新的审批请求").is_none());

        // A newer notice for the same session replaces the banner under the same key.
        let mut newer = snapshot(6, "TaskCompleted");
        newer.notices[0].title = "数据库迁移".into();
        newer.notices[0].session = "session-1".into();
        updates_tx
            .try_send(Update::Snapshot(Box::new(newer)))
            .unwrap();
        window.frame();
        assert_eq!(
            window
                .app
                .system_notifications
                .fake
                .as_ref()
                .unwrap()
                .sent
                .len(),
            1
        );
        assert_eq!(
            window.app.system_notifications.fake.as_ref().unwrap().sent["session-1"].0,
            "数据库迁移 · 任务已完成"
        );

        // Marking it read in the window withdraws the system banner.
        let mut seen = snapshot(6, "TaskCompleted");
        seen.notices[0].seen = true;
        seen.notices[0].session = "session-1".into();
        updates_tx
            .try_send(Update::Snapshot(Box::new(seen)))
            .unwrap();
        window.frame();
        let fake = window.app.system_notifications.fake.as_ref().unwrap();
        assert!(fake.sent.is_empty());
        assert!(fake.removed.contains(&"session-1".to_owned()));
    }

    #[test]
    fn sound_setting_enables_notification_sound() {
        use cpui_test::{Harness, Setup};
        let (mut app, updates_tx, _actions_rx) = system_app();
        app.changes = Some(Saver::detached(Preferences {
            experience: Experience {
                sound: true,
                ..Experience::default()
            },
            ..Preferences::default()
        }));
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.ctx.set_window_focused(false);
        updates_tx
            .try_send(Update::Snapshot(Box::new(snapshot(5, "TaskCompleted"))))
            .unwrap();
        window.frame();
        assert!(!window.app.system_notifications.fake.as_ref().unwrap().sent["s"].3);
    }

    #[test]
    fn focused_snapshot_toasts_in_window_without_system_banner() {
        use cpui_test::{Harness, Role, Setup};
        let (app, updates_tx, _actions_rx) = system_app();
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.ctx.set_window_focused(true);
        updates_tx
            .try_send(Update::Snapshot(Box::new(snapshot(
                5,
                "PermissionRequested",
            ))))
            .unwrap();
        window.frame();
        assert!(
            window
                .app
                .system_notifications
                .fake
                .as_ref()
                .unwrap()
                .sent
                .is_empty()
        );
        assert!(window.find(Role::Status, "有新的审批请求").is_some());
    }

    #[test]
    fn clicking_system_notification_focuses_window_and_opens_session() {
        use cpui_test::{Harness, Setup};
        let (mut app, updates_tx, mut actions_rx) = system_app();
        app.settings_open = true;
        app.page = Page::Settings;
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.ctx.set_window_focused(false);

        let mut next = snapshot(5, "PermissionRequested");
        next.notices[0].session = "session-click".into();
        updates_tx
            .try_send(Update::Snapshot(Box::new(next)))
            .unwrap();
        window.frame();

        // Session-key click selects that session and closes settings.
        window
            .app
            .system_notifications
            .fake
            .as_mut()
            .unwrap()
            .clicked = vec!["session-click".into()];
        window.frame();
        assert_eq!(window.app.page, Page::Thread);
        assert!(!window.app.settings_open);
        let fake = window.app.system_notifications.fake.as_ref().unwrap();
        assert!(fake.removed.contains(&"session-click".to_owned()));

        // Unknown key falls back to the Inbox.
        window.app.open(Page::Settings);
        window.frame();
        window
            .app
            .system_notifications
            .fake
            .as_mut()
            .unwrap()
            .clicked = vec!["unknown-key".into()];
        window.frame();
        assert_eq!(window.app.page, Page::Inbox);
        assert!(!window.app.settings_open);

        let mut saw_select = false;
        while let Ok(action) = actions_rx.try_recv() {
            if matches!(action, Action::Select(id) if id == "session-click") {
                saw_select = true;
            }
        }
        assert!(saw_select, "clicking notification must select its session");
    }
}
