//! Server-backed board, notification center and usage views.
mod activity;
mod overview;
#[cfg(test)]
mod tests;
mod usage;

use super::*;
use crate::design::{empty, panel, state};
use cpui::{Color, Rect, Sizing};
pub use overview::Board;
pub use usage::UsageView;

#[derive(Default)]
enum Intent {
    #[default]
    None,
    Select(String),
    Inspect(String),
    SetPin(String, bool),
    ConfirmStop {
        session: String,
        task: String,
        title: String,
    },
    ConfirmArchive {
        session: String,
        title: String,
    },
    Open(Notice),
    SelectNotice(i64),
    Back,
    UndoRead,
    Later {
        seq: i64,
        until: Option<i64>,
    },
    UndoLater,
    Read(i64, bool),
    ReadThrough(i64),
    InboxLoad(Notice),
    InboxAnswer {
        seq: i64,
        session: String,
        task: String,
        id: String,
        action: aster_protocol::QuestionAction,
        values: aster_protocol::Answers,
    },
    InboxFlowAnswer {
        seq: i64,
        session: String,
        run: String,
        node: String,
        text: String,
    },
    InboxDecide {
        seq: i64,
        id: String,
        allow: bool,
    },
    InboxDismissError(i64),
    Page(Page),
}

fn age(created: i64) -> String {
    if created <= 0 {
        return String::new();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    match now.saturating_sub(created) {
        n if n < -60 => "时间超前".into(),
        n if n < 60 => "刚刚".into(),
        n if n < 3600 => format!("{} 分钟前", n / 60),
        n if n < 86400 => format!("{} 小时前", n / 3600),
        n => format!("{} 天前", n / 86400),
    }
}

impl Desktop {
    pub(crate) fn sync_inbox(&mut self, view: &View, online: bool) {
        self.board.inbox.sync(view, online);
    }

    pub(crate) fn inbox_failed(&mut self) {
        self.board.inbox.fail(&self.view);
    }

    pub(crate) fn inbox_acknowledge(&mut self) {
        self.board.inbox.acknowledge();
    }

    fn navigate_board(&mut self, intent: Intent) {
        match intent {
            Intent::None => (),
            Intent::Select(id) => self.select(id),
            Intent::Page(page) => self.open(page),
            Intent::Read(seq, seen) => self.write_notice(seq, seen),
            Intent::ReadThrough(through) => self.mark_all_notices_read(through),
            Intent::SetPin(session, pinned) => self.run(Call::Pin { session, pinned }),
            Intent::SelectNotice(_)
            | Intent::Back
            | Intent::UndoRead
            | Intent::UndoLater
            | Intent::Later { .. }
            | Intent::InboxLoad(_)
            | Intent::InboxAnswer { .. }
            | Intent::InboxFlowAnswer { .. }
            | Intent::InboxDecide { .. }
            | Intent::InboxDismissError(_)
            | Intent::ConfirmStop { .. }
            | Intent::ConfirmArchive { .. } => (),
            Intent::Inspect(id) => {
                let call = self.studio.inspection(&id);
                self.navigate_studio(call);
            }
            Intent::Open(n) => {
                match activity::open_target(&n) {
                    activity::OpenTarget::Artifact(id, version) => {
                        let call = self.studio.revision(&id, version);
                        if !self.navigate_studio(call) {
                            return;
                        }
                    }
                    activity::OpenTarget::Run(id) => {
                        let call = self.studio.inspection(&id);
                        if !self.navigate_studio(call) {
                            return;
                        }
                    }
                    activity::OpenTarget::Session => self.select(n.session.clone()),
                }
                if !n.seen {
                    self.write_notice(n.seq, true);
                }
            }
        }
    }
    pub(crate) fn navigate_studio(&mut self, call: Option<Call>) -> bool {
        if let Some(call) = call {
            self.page = Page::Studio;
            self.run(call);
            true
        } else {
            self.error = "工作室仍有未保存的输入，请先处理后再打开。".into();
            false
        }
    }
}

fn tile(ui: &mut Ui<'_>, symbol: I, color: Color) {
    let bg = ui.theme().surface.mix(color, 0.10);
    ui.row().rounded(11).p(9).bg(bg).children(|ui| {
        ui.icon(symbol).size(18).text_color(color);
    });
}
