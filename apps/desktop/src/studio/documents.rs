use super::*;
use crate::content::Document;
use aster_protocol::{Comment, Shape};
use cpui::{Color, CursorIcon, FileDialog, Rect, Sizing};

mod html;
mod starters;

#[derive(Default)]
pub(crate) enum Preview {
    #[default]
    Raw,
    Pages(Vec<Document>),
    Sheet(Vec<csv::StringRecord>),
    Canvas(Vec<Shape>),
    Html(html::HtmlPreview),
}
impl Preview {
    pub fn new(revision: &Revision) -> Self {
        let body = &revision.content;
        match revision.artifact.format {
            Format::Markdown => Self::Pages(vec![Document::parse(body)]),
            Format::Slides => Self::Pages(
                body.split("\n---\n")
                    .take(256)
                    .map(Document::parse)
                    .collect(),
            ),
            Format::Sheet => Self::Sheet(
                csv::ReaderBuilder::new()
                    .has_headers(false)
                    .from_reader(body.as_bytes())
                    .records()
                    .take(10_000)
                    .flatten()
                    .collect(),
            ),
            Format::Canvas => serde_json::from_str::<Vec<Shape>>(body)
                .ok()
                .map(|items| {
                    Self::Canvas(
                        items
                            .into_iter()
                            .filter(|s| {
                                s.x.is_finite()
                                    && s.y.is_finite()
                                    && s.w.is_finite()
                                    && s.h.is_finite()
                                    && s.x >= 0.
                                    && s.y >= 0.
                                    && s.w > 0.
                                    && s.h > 0.
                                    && s.x + s.w <= 1.
                                    && s.y + s.h <= 1.
                            })
                            .take(1000)
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            Format::Html => Self::Html(html::HtmlPreview::parse(body)),
            _ => Self::Raw,
        }
    }
    pub(crate) fn show(
        &self,
        ui: &mut Ui<'_>,
        body: &str,
        index: &mut usize,
        column: &mut usize,
        anchor: &mut String,
        html_source: bool,
    ) {
        let t = ui.theme();
        match self {
            Self::Pages(pages) => {
                if pages.len() > 1 {
                    pager(ui, index, pages.len(), "页")
                }
                if let Some(doc) = pages.get(*index) {
                    doc.show(ui)
                }
            }
            Self::Sheet(rows) => {
                let wide = if ui.available_width() > 700. { 5 } else { 3 };
                let cols = rows.first().map_or(0, csv::StringRecord::len);
                if rows.len() > 20 {
                    pager(ui, index, rows.len().div_ceil(20), "页")
                }
                if cols > wide {
                    pager(ui, column, cols.div_ceil(wide), "列组")
                }
                for (i, row) in rows.iter().enumerate().skip(*index * 20).take(20) {
                    ui.row()
                        .w_fill()
                        .bg(if i == 0 {
                            t.secondary
                        } else if i % 2 == 1 {
                            t.background
                        } else {
                            t.surface
                        })
                        .px(8)
                        .py(7)
                        .gap(10)
                        .children(|ui| {
                            for field in row.iter().skip(*column * wide).take(wide) {
                                ui.text(field).selectable().w_fill().line_clamp(3);
                            }
                        });
                }
            }
            Self::Canvas(items) => {
                let selected = anchor
                    .strip_prefix("canvas:shape:")
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1));
                let canvas = ui.canvas(Sizing::FILL, 300).track_pointer().paint(|p| {
                    let (w, h) = p.size();
                    p.rounded(Rect::new(0., 0., w, h), 10., t.background);
                    for s in items.iter().take(1000) {
                        p.rect(
                            Rect::new(w * s.x, h * s.y, w * s.w, h * s.h),
                            Color::hex(s.color),
                        );
                    }
                    if let Some(s) = selected.and_then(|n| items.get(n)) {
                        let x = w * s.x;
                        let y = h * s.y;
                        let sw = w * s.w;
                        let sh = h * s.h;
                        let edge = 3.0f32.min(sw / 2.0).min(sh / 2.0);
                        for border in [
                            Rect::new(x, y, sw, edge),
                            Rect::new(x, y + sh - edge, sw, edge),
                            Rect::new(x, y, edge, sh),
                            Rect::new(x + sw - edge, y, edge, sh),
                        ] {
                            p.rect(border, t.accent);
                        }
                    }
                });
                if canvas.clicked()
                    && let Some((px, py)) = ui.pointer()
                    && canvas.rect().w > 0.
                    && canvas.rect().h > 0.
                {
                    let x = ((px - canvas.rect().x) / canvas.rect().w).clamp(0., 1.);
                    let y = ((py - canvas.rect().y) / canvas.rect().h).clamp(0., 1.);
                    if let Some(n) = shape_at(items, x, y) {
                        *anchor = format!("canvas:shape:{}", n + 1);
                    }
                }
                ui.text("点击画布上的矩形可将批注定位到该区域。")
                    .text_sm()
                    .muted();
            }
            Self::Html(preview) if !html_source => {
                label(ui, "安全静态预览 · 不加载脚本、网络、文件或页面链接");
                preview.show(ui, anchor);
            }
            Self::Raw | Self::Html(_) => {
                if matches!(self, Self::Html(_)) {
                    label(ui, "HTML 源码 · 原样文本，不运行页面脚本");
                }
                let len = body.floor_char_boundary(65536);
                ui.text(&body[..len]).selectable().w_fill();
                if len < body.len() {
                    label(ui, "预览显示前 64 KiB，导出可获取完整正文。")
                }
            }
        }
    }
}
fn pager(ui: &mut Ui<'_>, index: &mut usize, n: usize, label: &str) {
    ui.row()
        .w_fill()
        .gap(12)
        .items_center()
        .justify_center()
        .children(|ui| {
            if icon(ui, "上一项", I::ChevronLeft) {
                *index = index.saturating_sub(1)
            }
            ui.text(format!("{} / {} {label}", *index + 1, n))
                .text_sm()
                .muted();
            if icon(ui, "下一项", I::ChevronRight) {
                *index = (*index + 1).min(n - 1)
            }
        });
}

fn shape_at(items: &[Shape], x: f32, y: f32) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, s)| (x >= s.x && x <= s.x + s.w && y >= s.y && y <= s.y + s.h).then_some(i))
}

fn comments_markdown(title: &str, version: u32, comments: &[Comment]) -> String {
    let mut text = format!("# {title} · v{version} 批注\n\n");
    for c in comments {
        text.push_str(&format!(
            "- **{}** · {}\n  - 位置：{}\n  - 作者：{}\n  - {}\n\n",
            if c.resolved { "已解决" } else { "未解决" },
            c.created,
            if c.anchor.is_empty() {
                "整篇"
            } else {
                &c.anchor
            },
            c.author,
            c.body.replace('\n', "\n    "),
        ));
    }
    text
}

struct Draft {
    session: String,
    id: Option<String>,
    version: u32,
    title: String,
    format: Format,
    body: String,
}
fn new_draft(session: String, format: Format) -> Draft {
    let starter = starters::starter(format);
    Draft {
        session,
        id: None,
        version: 0,
        title: starter.draft_title.into(),
        format,
        body: starter.body.into(),
    }
}
fn starter_columns(width: f32) -> u32 {
    if width >= 760. {
        3
    } else if width >= 500. {
        2
    } else {
        1
    }
}
fn recent_sessions(view: &View) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(active) = view.active.as_ref().filter(|s| !s.archived)
        && !view.sessions.iter().any(|item| item.id == active.id)
    {
        out.push((active.id.clone(), active.title.clone()));
    }
    for session in view.sessions.iter().filter(|s| !s.archived) {
        if !out.iter().any(|(id, _)| id == &session.id) {
            out.push((session.id.clone(), session.title.clone()));
        }
    }
    out.truncate(5);
    out
}
fn starter_card(ui: &mut Ui<'_>, starter: &starters::Starter, enabled: bool) -> bool {
    let t = ui.theme();
    let (_, card) = ui
        .column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(14)
        .p(13)
        .gap(10)
        .disabled(!enabled)
        .hover(|s| s.border(1, t.border_strong))
        .children_with_response(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.icon(starter.icon).size(17).text_color(t.accent);
                ui.text(starter.title)
                    .text_size(14)
                    .font_medium()
                    .w_fill()
                    .line_clamp(1);
            });
            ui.text(starter.subtitle)
                .muted()
                .text_sm()
                .w_fill()
                .line_clamp(1);
            starters::illustration(ui, starter.format);
        });
    if enabled && card.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    enabled && card.clicked()
}
fn matches_filter(a: &Artifact, query: &str, session: &str, format_filter: usize) -> bool {
    (query.is_empty() || a.title.to_lowercase().contains(query))
        && (session.is_empty() || a.session == session)
        && (format_filter == 0 || format_index(a.format) + 1 == format_filter)
}
fn sort_artifacts(items: &mut [&Artifact], order: usize) {
    match order {
        1 => items.sort_by_key(|a| a.title.to_lowercase()),
        2 => items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| b.created.cmp(&a.created))),
        _ => items.sort_by_key(|a| std::cmp::Reverse(a.created)),
    }
}
fn version_diff(before: &str, after: &str) -> String {
    similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(180))
        .diff_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .to_string()
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct ComparisonRequest {
    request: u64,
    id: String,
    version: u32,
}
fn request_comparison(
    pending: &mut Option<ComparisonRequest>,
    next_request: &mut u64,
    changes: &mut Changes,
    id: String,
    version: u32,
) {
    *next_request = next_request.saturating_add(1).max(1);
    let request = *next_request;
    *pending = Some(ComparisonRequest {
        request,
        id: id.clone(),
        version,
    });
    changes.comparison_call(
        request,
        doc(Doc::Read {
            id,
            version: Some(version),
        }),
    );
}
#[derive(Default)]
pub(super) struct Library {
    list: Vec<Artifact>,
    versions: Vec<Artifact>,
    item: Option<Revision>,
    comparison: Option<Revision>,
    comparison_pending: Option<ComparisonRequest>,
    comparison_target: Option<u32>,
    next_comparison_request: u64,
    comparison_open: bool,
    preview: Preview,
    draft: Option<Draft>,
    search: String,
    format_filter: usize,
    session_filter: String,
    sort_order: usize,
    list_page: usize,
    page: usize,
    column: usize,
    anchor: String,
    comment: String,
    shares: Vec<Share>,
    key: Option<(String, String)>,
    password: String,
    lifetime: usize,
    sharing: bool,
    export: Option<Vec<u8>>,
    html_source: bool,
    pending_format: Option<Format>,
    notice: Option<String>,
}

impl Library {
    pub(super) fn list(&self) -> &[Artifact] {
        &self.list
    }

    pub(super) fn can_navigate(&self) -> bool {
        self.draft.is_none() && self.comment.is_empty()
    }
    pub(super) fn comparison_failed(&mut self, request: u64) {
        if self
            .comparison_pending
            .as_ref()
            .is_some_and(|pending| pending.request == request)
        {
            self.comparison_pending = None;
        }
    }
    pub(super) fn receive(
        &mut self,
        op: Doc,
        reply: Reply,
        preview: Preview,
        comparison: Option<u64>,
    ) -> Vec<Call> {
        if let Some(request) = comparison {
            // Only replies tagged with a comparison request id belong to comparison;
            // stale/superseded generations are dropped and never touch `item`.
            if self
                .comparison_pending
                .as_ref()
                .is_some_and(|pending| pending.request == request)
                && let Some(pending) = self.comparison_pending.take()
            {
                self.comparison = match &reply {
                    Reply::Revision(revision)
                        if revision.artifact.id == pending.id
                            && revision.artifact.version == pending.version
                            && self
                                .item
                                .as_ref()
                                .is_some_and(|current| current.artifact.id == pending.id) =>
                    {
                        Some(revision.clone())
                    }
                    _ => None,
                };
            }
            return vec![];
        }
        match reply {
            Reply::Artifacts(items) => {
                if matches!(op, Doc::Versions { .. }) {
                    self.versions = items
                } else {
                    self.list = items
                }
            }
            Reply::Revision(r) => {
                let a = &r.artifact;
                let id = a.id.clone();
                if !self
                    .item
                    .as_ref()
                    .is_some_and(|v| v.artifact.id == id && v.artifact.version == a.version)
                {
                    self.page = 0;
                    self.column = 0;
                    self.sharing = false;
                    self.html_source = false;
                    self.key = None;
                    self.password.clear();
                    self.shares.clear();
                    self.comparison = None;
                    self.comparison_pending = None;
                    self.comparison_target = None;
                    self.comparison_open = false;
                }
                if matches!(op, Doc::Save { .. }) {
                    self.draft = None;
                    self.pending_format = None;
                    self.notice = None;
                }
                self.comment.clear();
                self.anchor.clear();
                self.preview = preview;
                self.item = Some(r);
                return vec![doc(Doc::Versions { id }), doc(Doc::List { session: None })];
            }
            Reply::Published { share, key } => {
                self.password.clear();
                if self
                    .item
                    .as_ref()
                    .is_some_and(|r| r.artifact.id == share.artifact)
                {
                    self.key = Some((share.id, key));
                    return vec![doc(Doc::Shares { id: share.artifact })];
                }
            }
            Reply::Shares(items) => {
                if self
                    .key
                    .as_ref()
                    .is_some_and(|(id, _)| !items.iter().any(|i| &i.id == id && !i.revoked))
                {
                    self.key = None
                }
                self.shares = items;
            }
            _ => (),
        }
        vec![]
    }
    fn start_draft(&mut self, session: String, format: Format) {
        self.draft = Some(new_draft(session, format));
        self.pending_format = None;
        self.notice = None;
    }
    fn choose_starter(&mut self, view: &View, format: Format) {
        if !view.role.can_run() {
            self.notice = Some("当前角色为只读，无法创建产物。".into());
            return;
        }
        if let Some(session) = view.active.as_ref().filter(|s| !s.archived) {
            self.start_draft(session.id.clone(), format);
        } else {
            self.pending_format = Some(format);
            self.notice = None;
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        if let Some([path]) = ui.file_dialog_result("artifact-export")
            && let Some(body) = self.export.take()
        {
            changes.actions.push(Action::Export(path.clone(), body));
        }
        if let Some(draft) = &mut self.draft {
            let mut close = false;
            let creating = draft.id.is_none();
            ui.row().w_fill().items_center().gap(9).children(|ui| {
                if icon(ui, "放弃本次编辑", I::ArrowLeft) {
                    close = true
                }
                ui.text(if creating {
                    "新建产物"
                } else {
                    "编辑产物"
                })
                .text_size(20)
                .font_bold()
                .w_fill();
                if ui
                    .button("保存版本")
                    .primary()
                    .disabled(
                        !view.role.can_run()
                            || draft.title.trim().is_empty()
                            || draft.body.len() > 1_048_576,
                    )
                    .clicked()
                {
                    changes.call(doc(Doc::Save {
                        session: draft.session.clone(),
                        id: draft.id.clone(),
                        expected: draft.version,
                        title: draft.title.clone(),
                        format: draft.format,
                        content: draft.body.clone(),
                    }));
                }
            });
            let narrow = ui.available_width() < 560.;
            panel(ui, |ui| {
                if narrow {
                    ui.text_input(&mut draft.title)
                        .w_fill()
                        .placeholder("产物标题")
                        .when(creating, |input| input.autofocus());
                    format_select(ui, &mut draft.format);
                } else {
                    ui.row().w_fill().gap(12).children(|ui| {
                        ui.text_input(&mut draft.title)
                            .w_fill()
                            .placeholder("产物标题")
                            .when(creating, |input| input.autofocus());
                        format_select(ui, &mut draft.format);
                    });
                }
                let hint = match draft.format {
                    Format::Sheet => "使用逗号分隔单元格，每行列数相同。",
                    Format::Slides => "使用单独一行 --- 分隔 Markdown 幻灯片。",
                    Format::Html => {
                        "使用安全静态预览；脚本、网络资源、文件和链接不会加载。导出源文件保留原文。"
                    }
                    Format::Canvas => {
                        "输入矩形数组，字段 x、y、w、h 为 0 到 1 的比例，color 为 RGB 整数。"
                    }
                    _ => "保存会新增版本，之前的内容和批注仍可查看。",
                };
                ui.text(hint).muted().text_sm().w_fill();
                ui.textarea(&mut draft.body)
                    .multiline(15)
                    .w_fill()
                    .placeholder("在这里撰写内容…");
                label(ui, &format!("{} 字节  ·  最大 1 MiB", draft.body.len()));
            });
            if close {
                self.draft = None
            }
            return;
        }
        if self.item.is_some() {
            self.read(ui, view, changes);
            return;
        }
        let t = ui.theme();
        let can_run = view.role.can_run();
        ui.text("智能体在各个项目里做的文档、表格、幻灯片和网页，都在这里。")
            .muted()
            .text_sm()
            .w_fill()
            .line_height(18);
        ui.row().w_fill().items_end().gap(10).children(|ui| {
            ui.column().gap(3).w_fill().children(|ui| {
                ui.text("让智能体做一份").text_size(16).font_semibold();
                ui.text("选一种类型开始撰写；保存后按版本管理，可批注、导出或分享。")
                    .muted()
                    .text_sm()
                    .w_fill()
                    .line_height(18);
            });
            if can_run
                && let Some(s) = view.active.as_ref().filter(|s| !s.archived)
                && ui
                    .button("新建产物")
                    .icon(I::Plus)
                    .small()
                    .outline()
                    .clicked()
            {
                self.start_draft(s.id.clone(), Format::Markdown);
            }
        });
        if !can_run {
            ui.text("当前角色为只读，无法创建产物。")
                .text_sm()
                .muted()
                .w_fill();
        }
        if let Some(format) = self.pending_format {
            let starter = starters::starter(format);
            let sessions = recent_sessions(view);
            let mut chosen = None;
            let mut cancel = false;
            panel(ui, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(format!("选择要创建「{}」的会话", starter.title))
                        .font_medium()
                        .w_fill();
                    if ui.button("取消").small().ghost().clicked() {
                        cancel = true;
                    }
                });
                if sessions.is_empty() {
                    ui.text("没有可用的未归档会话。请先在左侧新建或打开一个会话，再回来创建。")
                        .muted()
                        .text_sm()
                        .w_fill();
                } else {
                    ui.text("产物会归属于你选择的会话。")
                        .muted()
                        .text_sm()
                        .w_fill();
                    ui.flow().w_fill().gap(8).children(|ui| {
                        for (id, title) in &sessions {
                            if ui.button(title.as_str()).small().outline().clicked() {
                                chosen = Some(id.clone());
                            }
                        }
                    });
                }
            });
            if let Some(id) = chosen {
                self.start_draft(id, format);
            } else if cancel {
                self.pending_format = None;
            }
        }
        let columns = starter_columns(ui.available_width());
        let mut picked = None;
        ui.grid_cols(columns).gap(12).w_fill().children(|ui| {
            for starter in starters::STARTERS.iter() {
                ui.key(starter.title, |ui| {
                    if starter_card(ui, starter, can_run) {
                        picked = Some(starter.format);
                    }
                });
            }
        });
        if let Some(format) = picked {
            self.choose_starter(view, format);
        }
        if let Some(notice) = &self.notice {
            ui.row()
                .w_fill()
                .gap(8)
                .items_center()
                .px(10)
                .py(8)
                .rounded(10)
                .bg(crate::design::chip_bg(t.is_dark()))
                .children(|ui| {
                    ui.icon(I::Info).size(14).text_color(t.muted_foreground);
                    ui.text(notice).text_sm().w_fill();
                });
        }
        ui.text("最近产物").text_size(16).font_semibold();
        let narrow = ui.available_width() < 720.;
        ui.text_input(&mut self.search)
            .icon(I::Search)
            .w_fill()
            .clearable()
            .placeholder("搜索产物标题");
        let mut sessions = vec![(String::new(), "所有会话")];
        sessions.extend(
            view.sessions
                .iter()
                .map(|s| (s.id.clone(), s.title.as_str())),
        );
        let formats = [
            (0, "所有类型"),
            (1, "Markdown"),
            (2, "纯文本"),
            (3, "HTML"),
            (4, "表格"),
            (5, "幻灯片"),
            (6, "画布"),
        ];
        let sorts = [(0, "最近更新"), (1, "标题 A–Z"), (2, "文件较大")];
        if narrow {
            let _ = crate::navigation::popup_select!(
                ui,
                ui.select(&mut self.session_filter, &sessions).w_fill()
            );
            ui.row().w_fill().gap(8).children(|ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.format_filter, &formats).w_fill()
                );
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.sort_order, &sorts).w_fill()
                );
            });
        } else {
            ui.row().w_fill().gap(8).children(|ui| {
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.session_filter, &sessions).w_fill()
                );
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.format_filter, &formats).w(150)
                );
                let _ = crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut self.sort_order, &sorts).w(150)
                );
            });
        }
        if self.list.is_empty() {
            ui.column().w_fill().h(220).children(|ui| {
                empty(
                    ui,
                    I::Layers,
                    "还没有保存的产物",
                    "从上方选一种类型开始撰写；保存后按版本管理，可批注、导出或分享。",
                );
            });
        }
        let query = self.search.trim().to_lowercase();
        let mut filtered: Vec<_> = self
            .list
            .iter()
            .filter(|a| matches_filter(a, &query, &self.session_filter, self.format_filter))
            .collect();
        sort_artifacts(&mut filtered, self.sort_order);
        const PAGE_SIZE: usize = 20;
        let pages = filtered.len().div_ceil(PAGE_SIZE);
        let total = filtered.len();
        self.list_page = self.list_page.min(pages.saturating_sub(1));
        let start = self.list_page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(filtered.len());
        for a in filtered
            .into_iter()
            .skip(start)
            .take(end.saturating_sub(start))
        {
            ui.key(&a.id, |ui| {
                let session = view
                    .sessions
                    .iter()
                    .find(|s| s.id == a.session)
                    .map(|s| s.title.as_str())
                    .unwrap_or("已归档会话");
                let sub = format!(
                    "{}  ·  {}  ·  v{}  ·  {} UTC",
                    NAMES[format_index(a.format)],
                    session,
                    a.version,
                    super::extensions::utc_time(a.created)
                );
                let (_, row) = ui
                    .row()
                    .w_fill()
                    .gap(10)
                    .items_center()
                    .bg(t.surface)
                    .border(1, t.border)
                    .rounded(12)
                    .p(10)
                    .px(12)
                    .hover(|s| s.border(1, t.border_strong))
                    .children_with_response(|ui| {
                        ui.row().p(8).rounded(10).bg(t.muted).children(|ui| {
                            ui.icon(I::FileText).size(16).text_color(t.muted_foreground);
                        });
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(&a.title).font_medium().w_fill().line_clamp(1);
                            ui.text(&sub).muted().text_sm().w_fill().line_clamp(1);
                        });
                        if ui
                            .button("打开")
                            .icon(I::ChevronRight)
                            .small()
                            .outline()
                            .clicked()
                        {
                            changes.call(doc(Doc::Read {
                                id: a.id.clone(),
                                version: None,
                            }));
                        }
                    });
                if row.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if row.clicked() {
                    changes.call(doc(Doc::Read {
                        id: a.id.clone(),
                        version: None,
                    }));
                }
            });
        }
        if end > 0 {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(format!(
                    "{} 个产物 · 第 {} / {} 页",
                    total,
                    self.list_page + 1,
                    pages
                ))
                .muted()
                .w_fill();
                if ui
                    .button("上一页")
                    .small()
                    .outline()
                    .disabled(self.list_page == 0)
                    .clicked()
                {
                    self.list_page -= 1;
                }
                if ui
                    .button("下一页")
                    .small()
                    .outline()
                    .disabled(self.list_page + 1 >= pages)
                    .clicked()
                {
                    self.list_page += 1;
                }
            });
        } else if !self.list.is_empty() {
            empty(
                ui,
                I::Search,
                "没有匹配的产物",
                "调整标题、会话或类型筛选。",
            );
        }
    }
    fn read(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        let Some(item) = &self.item else { return };
        let a = &item.artifact;
        let artifact_id = a.id.clone();
        let mut close = false;
        let writable = view.role.can_run()
            && view
                .sessions
                .iter()
                .any(|s| s.id == a.session && !s.archived);
        let current = self
            .list
            .iter()
            .find(|i| i.id == a.id)
            .is_some_and(|i| i.version == a.version);
        let t = ui.theme();
        let mut requested_export = None;
        ui.row().w_fill().gap(7).items_center().children(|ui| {
            if icon(ui, "返回产物库", I::ArrowLeft) {
                close = true
            }
            ui.text(&a.title)
                .text_size(20)
                .font_bold()
                .w_fill()
                .line_clamp(1);
        });
        ui.flow().w_fill().gap(6).items_center().children(|ui| {
            if writable && current && ui.button("编辑").small().outline().icon(I::Edit).clicked()
            {
                self.draft = Some(Draft {
                    session: a.session.clone(),
                    id: Some(a.id.clone()),
                    version: a.version,
                    title: a.title.clone(),
                    format: a.format,
                    body: item.content.clone(),
                })
            }
            if icon(ui, "复制正文", I::Copy) {
                ui.copy_text(&item.content)
            }
            if ui.button("导出源文件").small().outline().clicked() {
                requested_export = Some((
                    item.content.as_bytes().to_vec(),
                    format!("aster-v{}.{}", a.version, a.format.extension()),
                ));
            }
            if ui
                .button("导出批注")
                .small()
                .outline()
                .disabled(item.comments.is_empty())
                .clicked()
            {
                requested_export = Some((
                    comments_markdown(&a.title, a.version, &item.comments).into_bytes(),
                    format!("aster-v{}-comments.md", a.version),
                ));
            }
            if a.format == Format::Html
                && ui
                    .button(if self.html_source {
                        "安全预览"
                    } else {
                        "查看源码"
                    })
                    .small()
                    .outline()
                    .clicked()
            {
                self.html_source = !self.html_source;
            }
            let office = match a.format {
                Format::Markdown | Format::Text | Format::Html => {
                    Some((aster_artifact::OfficeFormat::Docx, "DOCX"))
                }
                Format::Sheet => Some((aster_artifact::OfficeFormat::Xlsx, "XLSX")),
                Format::Slides => Some((aster_artifact::OfficeFormat::Pptx, "PPTX")),
                Format::Canvas => None,
            };
            if let Some((kind, label)) = office
                && ui.button(label).small().outline().clicked()
            {
                match aster_artifact::office_export(kind, &a.title, &item.content) {
                    Ok(bytes) => {
                        requested_export =
                            Some((bytes, format!("aster-v{}.{}", a.version, kind.extension())))
                    }
                    Err(error) => changes.error = Some(error.to_string()),
                }
            }
            if view.role == Role::Admin
                && ui
                    .button("发布与撤销")
                    .icon(I::Share)
                    .small()
                    .outline()
                    .clicked()
            {
                self.sharing = !self.sharing;
                changes.call(doc(Doc::Shares { id: a.id.clone() }));
            }
        });
        if let Some((bytes, name)) = requested_export {
            self.export = Some(bytes);
            ui.show_file_dialog("artifact-export", FileDialog::save_file().file_name(name));
        }
        ui.row().w_fill().items_center().gap(9).children(|ui| {
            badge(ui, NAMES[format_index(a.format)], t.accent);
            label(
                ui,
                if current {
                    "当前版本"
                } else {
                    "历史版本"
                },
            );
            ui.spacer();
            let names: Vec<_> = self
                .versions
                .iter()
                .map(|i| format!("v{}  ·  {} B", i.version, i.size))
                .collect();
            let labels: Vec<_> = names.iter().map(String::as_str).collect();
            if let Some(mut selected) = self
                .versions
                .iter()
                .position(|i| i.id == a.id && i.version == a.version)
                && crate::navigation::popup_select!(
                    ui,
                    ui.select(&mut selected, &options_for(&labels))
                        .w(164)
                        .disabled(
                            self.comparison_pending
                                .as_ref()
                                .is_some_and(|pending| pending.id == a.id),
                        )
                )
                .changed()
            {
                changes.call(doc(Doc::Read {
                    id: a.id.clone(),
                    version: Some(self.versions[selected].version),
                }))
            }
        });
        let other_versions: Vec<_> = self
            .versions
            .iter()
            .filter(|version| version.id == a.id && version.version != a.version)
            .map(|version| (version.version, version.size))
            .collect();
        if !other_versions.is_empty() {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                if ui
                    .button(if self.comparison_open {
                        "收起版本对比"
                    } else {
                        "比较版本"
                    })
                    .small()
                    .outline()
                    .icon(I::GitBranch)
                    .clicked()
                {
                    self.comparison_open = !self.comparison_open;
                    if self.comparison_open
                        && self.comparison.is_none()
                        && self.comparison_pending.is_none()
                        && let Some((version, _)) = other_versions.first()
                    {
                        self.comparison_target = Some(*version);
                        request_comparison(
                            &mut self.comparison_pending,
                            &mut self.next_comparison_request,
                            changes,
                            artifact_id.clone(),
                            *version,
                        );
                    }
                }
                ui.text("逐行查看此版本与历史版本的差异")
                    .text_sm()
                    .muted()
                    .w_fill();
            });
            if self.comparison_open {
                let choices: Vec<_> = other_versions
                    .iter()
                    .map(|(version, size)| (*version, format!("v{}  ·  {} B", version, size)))
                    .collect();
                let labels: Vec<_> = choices.iter().map(|(_, title)| title.as_str()).collect();
                let target_version = self
                    .comparison_target
                    .filter(|version| choices.iter().any(|(candidate, _)| candidate == version))
                    .or_else(|| {
                        self.comparison
                            .as_ref()
                            .map(|revision| revision.artifact.version)
                    })
                    .unwrap_or(choices[0].0);
                let initial = choices
                    .iter()
                    .position(|(candidate, _)| *candidate == target_version)
                    .unwrap_or(0);
                panel(ui, |ui| {
                    let mut retry_version = None;
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text("对比基准").text_sm().muted();
                        let mut selected = initial;
                        if crate::navigation::popup_select!(
                            ui,
                            ui.select(&mut selected, &options_for(&labels))
                                .w(190)
                                .small()
                                .disabled(self.comparison_pending.is_some())
                        )
                        .changed()
                            && let Some((version, _)) = choices.get(selected)
                            && self.comparison_pending.is_none()
                        {
                            self.comparison_target = Some(*version);
                            self.comparison = None;
                            request_comparison(
                                &mut self.comparison_pending,
                                &mut self.next_comparison_request,
                                changes,
                                artifact_id.clone(),
                                *version,
                            );
                        }
                        let shown_version = choices
                            .get(selected)
                            .map(|(version, _)| *version)
                            .unwrap_or(target_version);
                        if self.comparison_pending.is_some() {
                            ui.text("正在读取版本…").text_sm().muted().w_fill();
                        } else if let Some(old) = self
                            .comparison
                            .as_ref()
                            .filter(|old| old.artifact.version == shown_version)
                        {
                            ui.text(format!("v{} → v{}", old.artifact.version, a.version))
                                .text_sm()
                                .muted()
                                .w_fill();
                        } else {
                            ui.text("版本对比失败或超时").text_sm().muted().w_fill();
                            if ui.button("重试").small().outline().clicked()
                                && self.comparison_pending.is_none()
                            {
                                retry_version = Some(shown_version);
                            }
                        }
                    });
                    if let Some(version) = retry_version {
                        self.comparison_target = Some(version);
                        request_comparison(
                            &mut self.comparison_pending,
                            &mut self.next_comparison_request,
                            changes,
                            artifact_id.clone(),
                            version,
                        );
                    }
                    if self.comparison_pending.is_none()
                        && let Some(old) = self.comparison.as_ref().filter(|old| {
                            self.comparison_target
                                .is_none_or(|target| target == old.artifact.version)
                        })
                    {
                        let diff = version_diff(&old.content, &item.content);
                        if diff.is_empty() {
                            ui.text("这两个版本的正文相同。").text_sm().muted().w_fill();
                        } else {
                            let lines: Vec<_> = diff.lines().take(2000).collect();
                            ui.list(lines.len())
                                .estimated_row_height(22)
                                .h(320)
                                .show(|ui, index| crate::content::diff_line(ui, lines[index]));
                            if diff.lines().count() > lines.len() {
                                label(ui, "差异超过 2,000 行；请导出两个版本查看完整内容。");
                            }
                        }
                    }
                });
            }
        }
        if self.sharing && view.role == Role::Admin {
            panel(ui, |ui| {
                ui.text("发布此版本的只读快照").font_semibold();
                ui.text("接收者通过 /v1/shared 读取。请分别传递密钥和密码。")
                    .text_sm()
                    .muted()
                    .w_fill();
                ui.text_input(&mut self.password)
                    .password()
                    .w_fill()
                    .placeholder("可选密码，至少 12 字节");
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(
                            &mut self.lifetime,
                            &options_for(&["1 小时", "24 小时", "7 天", "30 天"]),
                        )
                        .w_fill()
                    );
                    let invalid =
                        !self.password.is_empty() && !(12..=256).contains(&self.password.len());
                    if ui
                        .button("生成访问密钥")
                        .primary()
                        .disabled(invalid || !writable)
                        .clicked()
                    {
                        changes.call(doc(Doc::Publish {
                            id: a.id.clone(),
                            version: a.version,
                            expires_in: [3600, 86400, 604800, 2592000][self.lifetime],
                            password: (!self.password.is_empty()).then(|| self.password.clone()),
                        }));
                    }
                });
                if let Some((_, key)) = &self.key {
                    ui.row().w_fill().gap(9).items_center().children(|ui| {
                        ui.text("离开文档后无法再次获取密钥")
                            .muted()
                            .text_sm()
                            .w_fill();
                        if ui.button("复制密钥").icon(I::Copy).outline().clicked() {
                            ui.copy_text(key)
                        }
                    });
                }
                for share in self
                    .shares
                    .iter()
                    .filter(|i| i.artifact == a.id && i.version == a.version && !i.revoked)
                {
                    ui.key(&share.id, |ui| {
                        ui.row().w_fill().gap(9).items_center().children(|ui| {
                            ui.text(format!(
                                "{}  ·  {}",
                                share.id.chars().take(8).collect::<String>(),
                                if share.protected {
                                    "有密码"
                                } else {
                                    "仅密钥"
                                }
                            ))
                            .w_fill();
                            if ui.button("撤销").small().outline().clicked() {
                                changes.call(doc(Doc::Revoke {
                                    share: share.id.clone(),
                                }))
                            }
                        });
                    });
                }
            });
        }
        panel(ui, |ui| {
            self.preview.show(
                ui,
                &item.content,
                &mut self.page,
                &mut self.column,
                &mut self.anchor,
                self.html_source,
            )
        });
        panel(ui, |ui| {
            ui.text(format!("批注  ·  {}", item.comments.len()))
                .font_semibold();
            for c in &item.comments {
                ui.key(&c.id, |ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let tag = if c.anchor.is_empty() {
                            "整篇"
                        } else {
                            &c.anchor
                        };
                        ui.text(format!(
                            "{}  ·  {tag}",
                            c.author.chars().take(10).collect::<String>()
                        ))
                        .w_fill()
                        .line_clamp(2)
                        .text_sm()
                        .muted();
                        if !c.anchor.is_empty() && ui.button("定位").small().outline().clicked() {
                            self.anchor = c.anchor.clone();
                        }
                        if writable
                            && ui
                                .button(if c.resolved { "重开" } else { "标记解决" })
                                .outline()
                                .small()
                                .clicked()
                        {
                            changes.call(doc(Doc::Resolve {
                                comment: c.id.clone(),
                                resolved: !c.resolved,
                            }));
                        }
                    });
                    ui.text(&c.body)
                        .text_color(if c.resolved {
                            t.muted_foreground
                        } else {
                            t.foreground
                        })
                        .w_fill()
                        .selectable();
                });
            }
            if writable {
                ui.text_input(&mut self.anchor)
                    .w_fill()
                    .placeholder("位置或段落（可选）");
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text_input(&mut self.comment)
                        .w_fill()
                        .placeholder("添加到此版本的批注");
                    if ui
                        .button("发送批注")
                        .primary()
                        .disabled(self.comment.trim().is_empty())
                        .clicked()
                    {
                        changes.call(doc(Doc::Comment {
                            id: a.id.clone(),
                            version: a.version,
                            anchor: self.anchor.clone(),
                            body: self.comment.clone(),
                        }));
                    }
                });
            }
        });
        if close {
            self.item = None;
            self.key = None;
            self.password.clear();
            self.preview = Preview::Raw;
            self.comparison = None;
            self.comparison_pending = None;
            self.comparison_target = None;
            self.comparison_open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(
        id: &str,
        title: &str,
        session: &str,
        format: Format,
        size: u64,
        created: i64,
    ) -> Artifact {
        Artifact {
            id: id.into(),
            session: session.into(),
            title: title.into(),
            format,
            version: 1,
            size,
            created,
        }
    }

    fn revision(id: &str, version: u32, content: &str) -> Revision {
        let mut artifact = artifact(id, "Draft", "s", Format::Markdown, content.len() as u64, 0);
        artifact.version = version;
        Revision {
            artifact,
            content: content.into(),
            comments: Vec::new(),
        }
    }

    #[test]
    fn version_diff_marks_added_and_removed_lines() {
        let diff = version_diff("# Title\nold line\n", "# Title\nnew line\n");
        assert!(diff.contains("-old line"));
        assert!(diff.contains("+new line"));
        assert!(version_diff("same\n", "same\n").is_empty());
    }

    fn start_comparison(library: &mut Library, id: &str, version: u32) -> u64 {
        let mut changes = Changes::default();
        request_comparison(
            &mut library.comparison_pending,
            &mut library.next_comparison_request,
            &mut changes,
            id.into(),
            version,
        );
        assert_eq!(changes.actions.len(), 1);
        match &changes.actions[0] {
            Action::RunComparison(
                request,
                Call::Artifact {
                    action:
                        Doc::Read {
                            id: action_id,
                            version: Some(action_version),
                        },
                },
            ) if action_id == id && *action_version == version => *request,
            _ => panic!("comparison must emit a tagged read action"),
        }
    }

    fn read_op(id: &str, version: u32) -> Doc {
        Doc::Read {
            id: id.into(),
            version: Some(version),
        }
    }

    #[test]
    fn comparison_reads_preserve_current_item_and_drop_late_old_artifact_replies() {
        let mut library = Library {
            item: Some(revision("a", 3, "current body")),
            ..Library::default()
        };
        let first = start_comparison(&mut library, "a", 1);
        let calls = library.receive(
            read_op("a", 1),
            Reply::Revision(revision("a", 1, "old body")),
            Preview::Raw,
            Some(first),
        );
        assert!(calls.is_empty());
        assert_eq!(library.item.as_ref().unwrap().content, "current body");
        assert_eq!(library.comparison.as_ref().unwrap().content, "old body");
        assert!(library.comparison_pending.is_none());

        library.item = Some(revision("b", 1, "other item"));
        library.comparison = None;
        let old_a = start_comparison(&mut library, "a", 2);
        let new_b = start_comparison(&mut library, "b", 2);
        assert_ne!(old_a, new_b);

        // Late reply for the superseded artifact A comparison is dropped and keeps B pending.
        let calls = library.receive(
            read_op("a", 2),
            Reply::Revision(revision("a", 2, "late comparison")),
            Preview::Raw,
            Some(old_a),
        );
        assert!(calls.is_empty());
        assert_eq!(library.item.as_ref().unwrap().artifact.id, "b");
        assert_eq!(
            library.comparison_pending.as_ref().map(|p| p.request),
            Some(new_b)
        );
        assert!(library.comparison.is_none());

        // Reply for B's active comparison resolves without touching item.
        let calls = library.receive(
            read_op("b", 2),
            Reply::Revision(revision("b", 2, "b v2")),
            Preview::Raw,
            Some(new_b),
        );
        assert!(calls.is_empty());
        assert_eq!(library.item.as_ref().unwrap().artifact.id, "b");
        assert_eq!(library.comparison.as_ref().unwrap().content, "b v2");
        assert!(library.comparison_pending.is_none());
    }

    #[test]
    fn out_of_order_comparison_replies_only_apply_to_latest_generation() {
        let mut library = Library {
            item: Some(revision("a", 3, "current body")),
            ..Library::default()
        };
        let first = start_comparison(&mut library, "a", 1);
        let second = start_comparison(&mut library, "a", 2);
        assert!(second > first);

        // Older generation replies after the newer target was selected: ignored, pending kept.
        assert!(
            library
                .receive(
                    read_op("a", 1),
                    Reply::Revision(revision("a", 1, "v1 body")),
                    Preview::Raw,
                    Some(first),
                )
                .is_empty()
        );
        assert!(library.comparison.is_none());
        assert_eq!(
            library.comparison_pending.as_ref().map(|p| p.request),
            Some(second)
        );

        assert!(
            library
                .receive(
                    read_op("a", 2),
                    Reply::Revision(revision("a", 2, "v2 body")),
                    Preview::Raw,
                    Some(second),
                )
                .is_empty()
        );
        assert_eq!(library.comparison.as_ref().unwrap().content, "v2 body");
        assert!(library.comparison_pending.is_none());

        // Duplicate/late reply for the finished generation never overwrites item or comparison.
        library.receive(
            read_op("a", 2),
            Reply::Revision(revision("a", 2, "stale duplicate")),
            Preview::Raw,
            Some(second),
        );
        assert_eq!(library.item.as_ref().unwrap().content, "current body");
        assert_eq!(library.comparison.as_ref().unwrap().content, "v2 body");
    }

    #[test]
    fn normal_version_reads_are_not_consumed_as_comparison_responses() {
        let mut library = Library {
            item: Some(revision("a", 1, "version one")),
            ..Library::default()
        };
        // Same (id, version) as the in-flight comparison, but tagged as a normal read.
        let comparison = start_comparison(&mut library, "a", 1);
        let follow_up = library.receive(
            read_op("a", 1),
            Reply::Revision(revision("a", 1, "refreshed version one")),
            Preview::Raw,
            None,
        );
        assert_eq!(follow_up.len(), 2);
        assert_eq!(
            library.item.as_ref().unwrap().content,
            "refreshed version one"
        );
        assert!(library.comparison.is_none());

        // Comparison reply with that version still resolves normally afterwards.
        library.receive(
            read_op("a", 1),
            Reply::Revision(revision("a", 1, "comparison body")),
            Preview::Raw,
            Some(comparison),
        );
        assert_eq!(
            library.comparison.as_ref().map(|c| c.content.as_str()),
            Some("comparison body")
        );

        // Switching current version normally clears pending comparison and never populates it.
        let stale_comparison = start_comparison(&mut library, "a", 2);
        library.receive(
            read_op("a", 2),
            Reply::Revision(revision("a", 2, "user switched to v2")),
            Preview::Raw,
            None,
        );
        assert_eq!(
            library.item.as_ref().unwrap().content,
            "user switched to v2"
        );
        assert!(library.comparison.is_none());
        assert!(library.comparison_pending.is_none());
        // Its tagged late reply is dropped rather than replacing item or diff.
        library.receive(
            read_op("a", 2),
            Reply::Revision(revision("a", 2, "late diff body")),
            Preview::Raw,
            Some(stale_comparison),
        );
        assert_eq!(
            library.item.as_ref().unwrap().content,
            "user switched to v2"
        );
        assert!(library.comparison.is_none());
    }

    #[test]
    fn comparison_failure_allows_retry_and_ignores_late_unrelated_errors() {
        let mut library = Library {
            item: Some(revision("a", 3, "current body")),
            ..Library::default()
        };
        let first = start_comparison(&mut library, "a", 1);
        library.comparison_failed(first);
        assert!(library.comparison_pending.is_none());

        let retry = start_comparison(&mut library, "a", 1);
        assert!(retry > first);

        // Duplicate/old failure from the failed attempt cannot clear the retry.
        library.comparison_failed(first);
        assert_eq!(
            library.comparison_pending.as_ref().map(|p| p.request),
            Some(retry)
        );

        // Late reply from the failed attempt cannot populate or clear the retry either.
        library.receive(
            read_op("a", 1),
            Reply::Revision(revision("a", 1, "late failed body")),
            Preview::Raw,
            Some(first),
        );
        assert_eq!(
            library.comparison_pending.as_ref().map(|p| p.request),
            Some(retry)
        );
        assert!(library.comparison.is_none());

        // Unrelated cross-artifact failure is ignored; matching failure clears pending.
        let other_artifact = start_comparison(&mut library, "b", 2);
        assert_ne!(other_artifact, retry);
        library.comparison_failed(retry);
        assert_eq!(
            library.comparison_pending.as_ref().map(|p| p.request),
            Some(other_artifact)
        );
        library.comparison_failed(other_artifact);
        assert!(library.comparison_pending.is_none());
    }

    #[test]
    fn cross_artifact_comparison_reply_requires_matching_current_item() {
        let mut library = Library {
            item: Some(revision("a", 3, "a current")),
            ..Library::default()
        };
        let for_b = start_comparison(&mut library, "b", 2);
        // Server replies for B but current view is A: never show cross-artifact diff.
        library.receive(
            read_op("b", 2),
            Reply::Revision(revision("b", 2, "b v2")),
            Preview::Raw,
            Some(for_b),
        );
        assert!(library.comparison.is_none());
        assert!(library.comparison_pending.is_none());
        assert_eq!(library.item.as_ref().unwrap().artifact.id, "a");

        let for_a = start_comparison(&mut library, "a", 1);
        // Payload version/id mismatch with the request target is rejected.
        library.receive(
            read_op("a", 2),
            Reply::Revision(revision("a", 2, "wrong version")),
            Preview::Raw,
            Some(for_a),
        );
        assert!(library.comparison.is_none());
        assert!(library.comparison_pending.is_none());
        assert_eq!(library.item.as_ref().unwrap().content, "a current");
    }

    #[test]
    fn queued_comparison_dispatch_failure_clears_pending_for_retry() {
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        let (tx, _rx) = mpsc::channel(1);
        tx.try_send(Action::Refresh).unwrap();
        app.actions = tx;

        let request = {
            let docs = &mut app.studio.docs;
            docs.item = Some(revision("a", 3, "current"));
            start_comparison(docs, "a", 1)
        };
        assert!(app.studio.docs.comparison_pending.is_some());
        let queued = app
            .studio
            .docs
            .comparison_pending
            .as_ref()
            .map(|p| p.request)
            .unwrap();
        assert_eq!(request, queued);
        assert!(!app.dispatch(Action::RunComparison(queued, read_call("a", 1))));
        assert!(app.studio.docs.comparison_pending.is_none());
        assert!(!app.error.is_empty());
    }

    fn read_call(id: &str, version: u32) -> Call {
        doc(Doc::Read {
            id: id.into(),
            version: Some(version),
        })
    }

    #[test]
    fn artifact_filters_ignore_case_and_combine_session_and_format() {
        let item = artifact("a", "Release Notes", "session-1", Format::Markdown, 10, 1);
        assert!(matches_filter(&item, "release", "", 0));
        assert!(matches_filter(&item, "", "session-1", 1));
        assert!(!matches_filter(&item, "release", "session-2", 1));
        assert!(!matches_filter(&item, "release", "session-1", 2));
    }

    #[test]
    fn artifact_sort_modes_are_stable_and_utc_time_formats_epoch() {
        let first = artifact("a", "Alpha", "s", Format::Text, 8, 10);
        let second = artifact("b", "beta", "s", Format::Text, 20, 5);
        let mut items = [&first, &second];
        sort_artifacts(&mut items, 1);
        assert_eq!(items[0].id, "a");
        sort_artifacts(&mut items, 2);
        assert_eq!(items[0].id, "b");
        sort_artifacts(&mut items, 0);
        assert_eq!(items[0].id, "a");
        assert_eq!(super::super::extensions::utc_time(0), "1970-01-01 00:00");
    }

    #[test]
    fn canvas_hit_testing_chooses_topmost_valid_region() {
        let shapes = vec![
            Shape {
                x: 0.1,
                y: 0.1,
                w: 0.5,
                h: 0.5,
                color: 0,
            },
            Shape {
                x: 0.3,
                y: 0.3,
                w: 0.2,
                h: 0.2,
                color: 0,
            },
        ];
        assert_eq!(shape_at(&shapes, 0.4, 0.4), Some(1));
        assert_eq!(shape_at(&shapes, 0.2, 0.2), Some(0));
        assert_eq!(shape_at(&shapes, 0.9, 0.9), None);
    }

    #[test]
    fn annotation_export_keeps_region_and_resolution_state() {
        let comment = Comment {
            id: "c".into(),
            author: "reviewer".into(),
            anchor: "canvas:shape:2".into(),
            body: "Check this area\nsecond line".into(),
            resolved: true,
            created: 123,
        };
        let markdown = comments_markdown("Demo", 4, &[comment]);
        assert!(markdown.contains("Demo · v4"));
        assert!(markdown.contains("canvas:shape:2"));
        assert!(markdown.contains("已解决"));
        assert!(markdown.contains("second line"));
    }

    fn preview_of(format: Format, body: &str) -> Preview {
        Preview::new(&Revision {
            artifact: Artifact {
                id: "a".into(),
                session: "s".into(),
                title: "t".into(),
                format,
                version: 1,
                size: body.len() as u64,
                created: 0,
            },
            content: body.into(),
            comments: vec![],
        })
    }

    fn session(id: &str, title: &str, archived: bool) -> Session {
        Session {
            id: id.into(),
            title: title.into(),
            agent: "local".into(),
            archived,
            project: None,
            worktree: None,
        }
    }

    #[test]
    fn starter_drafts_cover_every_format_and_parse_in_preview() {
        let mut formats: Vec<Format> = starters::STARTERS.iter().map(|s| s.format).collect();
        formats.sort_by_key(|format| format_index(*format));
        formats.dedup();
        assert_eq!(formats.len(), 6);
        for starter in starters::STARTERS.iter() {
            let draft = new_draft("session-1".into(), starter.format);
            assert_eq!(draft.format, starter.format);
            assert_eq!(draft.version, 0);
            assert!(draft.id.is_none());
            assert!(!draft.title.trim().is_empty());
            assert!(!draft.body.trim().is_empty());
            let preview = preview_of(draft.format, &draft.body);
            match draft.format {
                Format::Markdown => {
                    assert!(matches!(preview, Preview::Pages(ref pages) if pages.len() == 1))
                }
                Format::Slides => {
                    assert!(matches!(preview, Preview::Pages(ref pages) if pages.len() == 2))
                }
                Format::Sheet => assert!(matches!(
                    preview,
                    Preview::Sheet(ref rows)
                        if rows.len() == 2 && rows.iter().all(|row| row.len() == 2)
                )),
                Format::Html => assert!(matches!(preview, Preview::Html(_))),
                Format::Canvas => {
                    assert!(matches!(preview, Preview::Canvas(ref items) if items.len() == 4));
                    let parsed: Vec<Shape> = serde_json::from_str(&draft.body).unwrap();
                    assert_eq!(parsed.len(), 4);
                }
                Format::Text => assert!(matches!(preview, Preview::Raw)),
            }
        }
    }

    #[test]
    fn starter_grid_is_responsive_and_session_picker_is_bounded() {
        assert_eq!(starter_columns(900.), 3);
        assert_eq!(starter_columns(760.), 3);
        assert_eq!(starter_columns(759.), 2);
        assert_eq!(starter_columns(500.), 2);
        assert_eq!(starter_columns(499.), 1);
        let sessions: Vec<_> = (0..7)
            .map(|i| session(&format!("s{i}"), &format!("会话 {i}"), i == 1))
            .collect();
        let view = View {
            sessions,
            active: Some(session("active", "当前", false)),
            ..Default::default()
        };
        let recent = recent_sessions(&view);
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0].0, "active");
        assert!(!recent.iter().any(|(id, _)| id == "s1"));
    }

    #[test]
    fn choose_starter_without_active_session_waits_for_a_real_session() {
        let mut library = Library::default();
        let view = View {
            role: Role::Operator,
            sessions: vec![session("s1", "项目一", false), session("s2", "旧", true)],
            ..Default::default()
        };
        library.choose_starter(&view, Format::Slides);
        assert!(library.draft.is_none());
        assert_eq!(library.pending_format, Some(Format::Slides));
        let format = library.pending_format.unwrap();
        library.start_draft("s1".into(), format);
        let draft = library.draft.as_ref().unwrap();
        assert_eq!(draft.session, "s1");
        assert_eq!(draft.format, Format::Slides);
        assert!(draft.body.contains("\n---\n"));
        assert!(library.pending_format.is_none());
        library.choose_starter(&view, Format::Text);
        assert_eq!(library.pending_format, Some(Format::Text));
    }

    #[test]
    fn choose_starter_rejects_read_only_role() {
        let mut library = Library::default();
        let view = View {
            role: Role::Viewer,
            active: Some(session("s1", "项目一", false)),
            ..Default::default()
        };
        library.choose_starter(&view, Format::Markdown);
        assert!(library.draft.is_none());
        assert!(library.pending_format.is_none());
        assert!(library.notice.is_some());
    }

    #[test]
    fn starter_card_click_opens_prefilled_slides_draft() {
        use cpui_test::{Harness, Setup};
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = Role::Admin;
        app.view.active = Some(session("active", "项目一", false));
        let (tx, mut actions) = mpsc::channel(8);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Documents);
        let mut window = Harness::with(Setup::new().size(1240, 820), app);
        window.click(cpui_test::Role::Label, "幻灯片");
        assert!(actions.try_recv().is_err());
        window.frame();
        assert!(window.find(cpui_test::Role::Button, "保存版本").is_some());
        window.click(cpui_test::Role::Button, "保存版本");
        let Action::Run(Call::Artifact {
            action:
                Doc::Save {
                    session,
                    title,
                    format,
                    content,
                    ..
                },
        }) = actions.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(session, "active");
        assert_eq!(title, "未命名幻灯片");
        assert_eq!(format, Format::Slides);
        assert!(content.contains("\n---\n"));
    }

    fn comparison_app() -> (Desktop, mpsc::Receiver<Action>) {
        use aster_protocol::Role as ViewRole;
        let url = "http://127.0.0.1:8787";
        let mut app = Desktop::new(Host::new(url, String::new()).unwrap(), url.into());
        app.host = None;
        app.view.role = ViewRole::Admin;
        let (tx, actions) = mpsc::channel(16);
        app.actions = tx;
        app.page = Page::Studio;
        app.studio.open(Destination::Documents);
        let version = |v: u32, size: u64| {
            let mut item = artifact("a", "Draft", "s", Format::Markdown, size, v as i64);
            item.version = v;
            item
        };
        let versions = vec![version(3, 12), version(2, 8), version(1, 4)];
        {
            let docs = &mut app.studio.docs;
            docs.versions = versions;
            docs.item = Some(revision("a", 3, "current body"));
        }
        (app, actions)
    }

    fn next_comparison_action(actions: &mut mpsc::Receiver<Action>) -> (u64, u32) {
        let Action::RunComparison(
            request,
            Call::Artifact {
                action:
                    Doc::Read {
                        id,
                        version: Some(version),
                    },
            },
        ) = actions.try_recv().expect("expected comparison action")
        else {
            panic!("comparison must dispatch a tagged RunComparison action");
        };
        assert_eq!(id, "a");
        (request, version)
    }

    fn baseline_combo(window: &cpui_test::Harness<Desktop>) -> cpui_test::Element {
        window
            .all(cpui_test::Role::ComboBox)
            .into_iter()
            .max_by(|a, b| a.center().1.total_cmp(&b.center().1))
            .expect("baseline select")
    }

    fn comparison_succeeds(app: &mut Desktop, request: u64, version: u32, body: &str) {
        app.studio.receive(Message::prepare_comparison(
            request,
            read_call("a", version),
            Reply::Revision(revision("a", version, body)),
        ));
    }

    #[test]
    fn comparison_auto_failure_retries_via_retry_button_and_isolates_request_ids() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let (app, mut actions) = comparison_app();
        let mut window = Harness::with(Setup::new().size(1240, 1400), app);
        window.frame();
        window.click(TestRole::Button, "比较版本");

        // Automatic comparison defaults to choices[0] (v2).
        let (first_id, first_version) = next_comparison_action(&mut actions);
        assert_eq!(first_version, 2);
        assert!(window.app.studio.docs.comparison_pending.is_some());

        // Simulate timeout/failure from the background worker.
        window.app.studio.comparison_failed(first_id);
        window.frame();
        assert!(window.app.studio.docs.comparison.is_none());
        assert!(window.app.studio.docs.comparison_pending.is_none());
        assert!(window.find(TestRole::Button, "重试").is_some());

        // Re-selecting the same dropdown option yields select.changed == false and no request.
        let combo = baseline_combo(&window);
        window.click_at(combo.center());
        window.click(TestRole::ListBoxOption, "v2  ·  8 B");
        assert!(actions.try_recv().is_err());

        // Clicking the visible retry control issues a new monotonic request id for the same target.
        window.click(TestRole::Button, "重试");
        let (retry_id, retry_version) = next_comparison_action(&mut actions);
        assert!(retry_id > first_id);
        assert_eq!(retry_version, 2);

        // While the retry is pending no duplicate request can be triggered through the UI.
        window.frame();
        assert!(window.find(TestRole::Button, "重试").is_none());
        assert!(actions.try_recv().is_err());

        // Old failure and old reply from the failed attempt are isolated by request id.
        window.app.studio.comparison_failed(first_id);
        comparison_succeeds(&mut window.app, first_id, 2, "stale body");
        assert_eq!(
            window
                .app
                .studio
                .docs
                .comparison_pending
                .as_ref()
                .map(|p| p.request),
            Some(retry_id)
        );
        assert!(window.app.studio.docs.comparison.is_none());

        // The retry reply succeeds and renders the diff.
        comparison_succeeds(&mut window.app, retry_id, 2, "v2 body");
        window.frame();
        assert_eq!(
            window
                .app
                .studio
                .docs
                .comparison
                .as_ref()
                .map(|c| c.content.as_str()),
            Some("v2 body")
        );
        assert!(window.app.studio.docs.comparison_pending.is_none());
        assert!(window.find(TestRole::Button, "重试").is_none());
        assert!(window.find(TestRole::Label, "v2 → v3").is_some());

        // Late failure after success does not clear or overwrite the completed comparison.
        window.app.studio.comparison_failed(retry_id);
        window.app.studio.comparison_failed(first_id);
        window.frame();
        assert_eq!(
            window
                .app
                .studio
                .docs
                .comparison
                .as_ref()
                .map(|c| c.content.as_str()),
            Some("v2 body")
        );
    }

    #[test]
    fn comparison_failure_on_non_default_target_keeps_target_for_retry() {
        use cpui_test::{Harness, Role as TestRole, Setup};
        let (app, mut actions) = comparison_app();
        let mut window = Harness::with(Setup::new().size(1240, 1400), app);
        window.frame();
        window.click(TestRole::Button, "比较版本");
        let (first_id, first_version) = next_comparison_action(&mut actions);
        assert_eq!(first_version, 2);
        window.app.studio.comparison_failed(first_id);
        window.frame();

        // Pick another baseline version via the dropdown control.
        let combo = baseline_combo(&window);
        window.click_at(combo.center());
        window.click(TestRole::ListBoxOption, "v1  ·  4 B");
        let (second_id, second_version) = next_comparison_action(&mut actions);
        assert!(second_id > first_id);
        assert_eq!(second_version, 1);

        window.app.studio.comparison_failed(second_id);
        window.frame();
        // The dropdown still shows the failed baseline (v1), not the fallback choices[0].
        assert_eq!(baseline_combo(&window).node.value(), Some("v1  ·  4 B"));
        window.click(TestRole::Button, "重试");
        let (retry_id, retry_version) = next_comparison_action(&mut actions);
        assert!(retry_id > second_id);
        assert_eq!(retry_version, 1);

        comparison_succeeds(&mut window.app, retry_id, 1, "v1 body");
        window.frame();
        assert_eq!(
            window
                .app
                .studio
                .docs
                .comparison
                .as_ref()
                .map(|c| c.content.as_str()),
            Some("v1 body")
        );
        assert!(window.find(TestRole::Label, "v1 → v3").is_some());
    }
}
