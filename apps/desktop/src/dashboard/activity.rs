use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Unread,
    Reviews,
    Issues,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Task,
    Request,
    Problem,
    Work,
    Comment,
}

fn category(kind: &str) -> (&'static str, I, Category) {
    use Category::*;
    match kind {
        "PermissionRequested" => ("请求审批", I::Shield, Request),
        "TaskCompleted" => ("任务完成", I::Check, Task),
        "FileWriteCompleted" => ("文件已更新", I::File, Task),
        "TaskInterrupted" => ("任务中断", I::Stop, Problem),
        "TaskFailed" => ("执行失败", I::Alert, Problem),
        "FileWriteFailed" => ("文件写入失败", I::FileDiff, Problem),
        "AgentQuestion" => ("Agent 提问", I::Help, Request),
        "WorkflowQuestion" => ("等待回答", I::Help, Request),
        "WorkflowCompleted" => ("工作流完成", I::Layers, Task),
        "WorkflowFailed" => ("工作流失败", I::Layers, Problem),
        "ArtifactCommented" => ("产物有新评论", I::MessageSquare, Comment),
        _ => ("会话动态", I::Bell, Work),
    }
}

pub(super) fn entry(ui: &mut Ui<'_>, n: &Notice, controls: bool, action: &mut Intent) {
    let t = ui.theme();
    let (title, symbol, category) = category(&n.kind);
    let tone = match category {
        Category::Task => t.success,
        Category::Request => t.warning,
        Category::Problem => t.danger,
        Category::Comment | Category::Work => t.accent,
    };
    let compact = ui.available_width() < 486.;
    ui.key(n.seq, |ui| {
        ui.row()
            .w_fill()
            .px(13)
            .h(66)
            .rounded(12)
            .gap(12)
            .items_center()
            .bg(if n.seen || !controls {
                t.surface
            } else {
                t.surface.mix(t.accent, 0.046)
            })
            .border(
                if controls { 1 } else { 0 },
                if n.seen {
                    t.border
                } else {
                    t.border.mix(t.accent, 0.22)
                },
            )
            .hover(|s| s.bg(t.muted))
            .children(|ui| {
                tile(ui, symbol, tone);
                ui.column().gap(5).w_fill().children(|ui| {
                    ui.row().gap(7).w_fill().items_center().children(|ui| {
                        ui.text(&n.title).font_semibold().truncate().w_fill();
                        if !n.seen {
                            ui.canvas(7, 7)
                                .aria_label("未读")
                                .paint(|p| p.rounded(Rect::new(0., 0., 7., 7.), 3.5, t.accent));
                        }
                    });
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(title).text_color(tone).text_size(12);
                        ui.text(age(n.created))
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                    });
                });
                if controls {
                    if !compact {
                        ui.text(format!("#{}", n.seq)).mono().text_size(12).muted();
                    }
                    let toggle = if n.seen {
                        ("标为未读", I::Mail)
                    } else {
                        ("标为已读", I::Check)
                    };
                    if icon(ui, toggle.0, toggle.1) {
                        *action = Intent::Read(n.seq, !n.seen);
                    }
                }
                if icon(
                    ui,
                    if category == Category::Comment {
                        "查看产物"
                    } else if n.reference.is_some() {
                        "查看运行记录"
                    } else {
                        "打开对应会话"
                    },
                    I::ArrowUpRight,
                ) {
                    *action = Intent::Open(n.clone());
                }
            });
    });
}

impl Desktop {
    pub fn inbox(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let unread = self.view.notices.iter().filter(|n| !n.seen).count();
        let mut intent = Intent::None;
        let compact = ui.available_width() < 470.;
        ui.column()
            .fill()
            .p(if compact { 14 } else { 24 })
            .gap(17)
            .children(|ui| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    ui.text("最近通知").font_bold().text_size(23);
                    if unread > 0 && !compact {
                        badge(ui, &format!("{unread} 未读"), t.accent);
                    }
                    ui.spacer();
                    if let Some(first) = self.view.notices.first()
                        && ui
                            .button("全部标为已读")
                            .small()
                            .outline()
                            .disabled(unread == 0)
                            .icon(I::Check)
                            .clicked()
                    {
                        intent = Intent::ReadThrough(first.seq);
                    }
                });
                if self.view.notices.is_empty() {
                    empty(
                        ui,
                        I::Bell,
                        "还没有通知",
                        "任务进展、审批请求和评论会出现在这里。",
                    );
                    return;
                }
                ui.tabs(
                    &mut self.board.inbox,
                    &[
                        (Filter::All, "全部"),
                        (Filter::Unread, "未读"),
                        (Filter::Reviews, "审批与提问"),
                        (Filter::Issues, "异常"),
                    ],
                );
                let filter = self.board.inbox;
                let rows: Vec<_> = self
                    .view
                    .notices
                    .iter()
                    .filter(|n| match filter {
                        Filter::All => true,
                        Filter::Unread => !n.seen,
                        Filter::Reviews => category(&n.kind).2 == Category::Request,
                        Filter::Issues => category(&n.kind).2 == Category::Problem,
                    })
                    .collect();
                if rows.is_empty() {
                    empty(
                        ui,
                        I::Check,
                        if filter == Filter::Unread {
                            "都已读完"
                        } else {
                            "没有匹配的通知"
                        },
                        "可切换到「全部」查看最近的动态。",
                    );
                    return;
                }
                ui.key(filter as u8, |ui| {
                    ui.list(rows.len())
                        .row_height(73)
                        .fill()
                        .show(|ui, i| entry(ui, rows[i], true, &mut intent));
                });
            });
        self.navigate_board(intent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_work_and_new_comments_are_not_failures() {
        for kind in [
            "WorkflowCompleted",
            "WorkflowQuestion",
            "ArtifactCommented",
            "unknown",
        ] {
            assert!(category(kind).2 != Category::Problem);
        }
        for kind in [
            "TaskFailed",
            "TaskInterrupted",
            "WorkflowFailed",
            "FileWriteFailed",
        ] {
            assert!(category(kind).2 == Category::Problem);
        }
    }
}
