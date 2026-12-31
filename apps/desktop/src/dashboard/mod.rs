//! Server-backed board, notification center and usage views.
mod activity;
mod overview;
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
    Open(Notice),
    Read(i64, bool),
    ReadThrough(i64),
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
    fn navigate_board(&mut self, intent: Intent) {
        match intent {
            Intent::None => (),
            Intent::Select(id) => self.select(id),
            Intent::Page(page) => self.open(page),
            Intent::Read(seq, seen) => self.run(Call::SetNotice { seq, seen }),
            Intent::ReadThrough(through) => self.run(Call::MarkRead { through }),
            Intent::SetPin(session, pinned) => self.run(Call::Pin { session, pinned }),
            Intent::Inspect(id) => {
                let call = self.studio.inspection(&id);
                self.navigate_studio(call);
            }
            Intent::Open(n) => {
                if let Some(target) = n.reference {
                    let call = if n.kind == "ArtifactCommented" {
                        self.studio.revision(&target, n.version)
                    } else {
                        self.studio.inspection(&target)
                    };
                    if !self.navigate_studio(call) {
                        return;
                    }
                } else {
                    self.select(n.session);
                }
                if !n.seen {
                    self.run(Call::SetNotice {
                        seq: n.seq,
                        seen: true,
                    });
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
