use super::*;
use cpui::Rect;

pub(super) struct Template {
    pub name: &'static str,
    pub description: &'static str,
    pub prompt: &'static str,
    pub period: &'static str,
    pub seconds: u32,
}

/// Templates match what the host can actually schedule: a fixed interval in seconds and the
/// permissions of the chosen target session. Nothing here runs until the form is confirmed.
pub(super) static TEMPLATES: [Template; 6] = [
    Template {
        name: "早间整理",
        description: "总结目标会话最近进展、未提交改动和今日优先级。",
        prompt: "请总结目标会话最近的进展、未提交的改动，并列出今天的优先事项。",
        period: "每天",
        seconds: 86_400,
    },
    Template {
        name: "夜间测试",
        description: "运行当前项目测试套件，归纳失败项与可能原因。",
        prompt: "请运行当前项目的测试套件，归纳失败项和可能的原因。",
        period: "每天",
        seconds: 86_400,
    },
    Template {
        name: "依赖检查",
        description: "检查项目依赖清单与已知过期项，列出值得升级的关键依赖。",
        prompt: "请检查项目的依赖清单和已知的过期项，列出值得升级的关键依赖。",
        period: "每 12 小时",
        seconds: 43_200,
    },
    Template {
        name: "更新日志草稿",
        description: "汇总最近提交与文件变更，起草发布说明草稿。",
        prompt: "请汇总最近的提交和文件变更，起草一份发布说明草稿。",
        period: "每周",
        seconds: 604_800,
    },
    Template {
        name: "文档链接检查",
        description: "扫描项目文档中的链接与文件引用，列出失效项。",
        prompt: "请扫描项目文档中的链接和文件引用，列出失效的条目。",
        period: "每 6 小时",
        seconds: 21_600,
    },
    Template {
        name: "每周回顾",
        description: "回顾本周完成的工作、遗留问题与下一步建议。",
        prompt: "请回顾本周完成的工作、遗留的问题，并给出下一步建议。",
        period: "每周",
        seconds: 604_800,
    },
];

/// Fixed intervals the form offers; the server accepts `0` or `60..=31_536_000` seconds.
pub(super) const INTERVALS: [(u32, &str); 7] = [
    (0, "仅手动或 Webhook"),
    (900, "每 15 分钟"),
    (3600, "每小时"),
    (21_600, "每 6 小时"),
    (43_200, "每 12 小时"),
    (86_400, "每 24 小时"),
    (604_800, "每周"),
];

pub(super) fn valid_seconds(seconds: u32) -> bool {
    seconds == 0 || (60..=31_536_000).contains(&seconds)
}

pub(super) fn interval_index(seconds: u32) -> usize {
    INTERVALS
        .iter()
        .position(|(value, _)| *value == seconds)
        .unwrap_or(INTERVALS.len())
}

pub(super) fn interval_choices() -> Vec<(usize, &'static str)> {
    let mut out: Vec<(usize, &'static str)> = INTERVALS
        .iter()
        .enumerate()
        .map(|(i, (_, label))| (i, *label))
        .collect();
    out.push((INTERVALS.len(), "自定义间隔"));
    out
}

fn default_session(view: &View) -> String {
    view.active
        .as_ref()
        .filter(|s| !s.archived)
        .map(|s| s.id.clone())
        .or_else(|| {
            view.sessions
                .iter()
                .find(|s| !s.archived)
                .map(|s| s.id.clone())
        })
        .unwrap_or_default()
}

pub(super) fn new_routine_draft(view: &View) -> RoutineDraft {
    RoutineDraft {
        id: None,
        name: String::new(),
        session: default_session(view),
        prompt: String::new(),
        seconds: 86_400,
        seconds_input: 86_400.to_string(),
    }
}

pub(super) fn template_draft(template: &Template, view: &View) -> RoutineDraft {
    RoutineDraft {
        id: None,
        name: template.name.to_string(),
        session: default_session(view),
        prompt: template.prompt.to_string(),
        seconds: template.seconds,
        seconds_input: template.seconds.to_string(),
    }
}

/// The action a confirmed form sends. A draft without a real target session never produces a
/// call, and opening a template never reaches this function on its own.
pub(super) fn save_action(draft: &RoutineDraft) -> Option<Op> {
    if draft.name.trim().is_empty()
        || draft.prompt.trim().is_empty()
        || draft.session.trim().is_empty()
        || !valid_seconds(draft.seconds)
    {
        return None;
    }
    Some(match &draft.id {
        Some(id) => Op::UpdateRoutine {
            id: id.clone(),
            name: draft.name.clone(),
            session: draft.session.clone(),
            prompt: draft.prompt.clone(),
            seconds: draft.seconds,
        },
        None => Op::Create {
            name: draft.name.clone(),
            session: draft.session.clone(),
            prompt: draft.prompt.clone(),
            seconds: draft.seconds,
        },
    })
}

/// A quiet 5×3 dot matrix above the hero copy, echoing the schedule motif without borrowing art.
pub(super) fn paint_dots(ui: &mut Ui<'_>) {
    let t = ui.theme();
    let on = t.foreground;
    let off = t.border_strong;
    ui.canvas(70, 22).pointer_events_none().paint(|p| {
        let (w, _) = p.size();
        let pattern = [1u8, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        let cols = 5;
        let step_x = (w - 8.0) / (cols - 1) as f32;
        let step_y = 9.0;
        for (i, filled) in pattern.into_iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let cx = 4.0 + col as f32 * step_x;
            let cy = 4.0 + row as f32 * step_y;
            let color = if filled == 1 { on } else { off };
            p.rounded(Rect::new(cx - 3.0, cy - 3.0, 6.0, 6.0), 3.0, color);
        }
    });
}
