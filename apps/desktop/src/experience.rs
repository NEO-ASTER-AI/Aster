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

    // Inbox and status are fetched separately. A notice can already be in the
    // last inbox even though its sequence is newer than the last status.
    fn summary(
        self,
        old: &View,
        next: &View,
        visible_sessions: &std::collections::BTreeSet<&str>,
    ) -> Option<String> {
        if old.version.is_empty() || next.version.is_empty() || next.cursor < old.cursor {
            return None;
        }
        let floor = old
            .notices
            .iter()
            .map(|n| n.seq)
            .max()
            .unwrap_or_default()
            .max(old.cursor);
        let mut fresh = next
            .notices
            .iter()
            .filter(|n| {
                n.seq > floor && !n.seen && n.snooze_until.is_none_or(|at| at <= next.server_now)
            })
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

    pub(crate) fn announce(&self, ui: &mut Ui<'_>, next: &View) {
        let experience = self.experience();
        if self.changes.is_some()
            && self.page != Page::Inbox
            && !self.settings_open
            && self.page != Page::Settings
            && !self.offline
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
    }

    pub(crate) fn notification_action(&mut self, ui: &mut Ui<'_>) {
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
}
