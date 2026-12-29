use super::*;
use crate::content::Document;
use aster_protocol::Shape;
use cpui::{Color, FileDialog, Rect, Sizing};

#[derive(Default)]
pub(super) enum Preview {
    #[default]
    Raw,
    Pages(Vec<Document>),
    Sheet(Vec<csv::StringRecord>),
    Canvas(Vec<Shape>),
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
            Format::Canvas => serde_json::from_str(body)
                .map(Self::Canvas)
                .unwrap_or_default(),
            _ => Self::Raw,
        }
    }
    fn show(&self, ui: &mut Ui<'_>, body: &str, index: &mut usize, column: &mut usize) {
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
                let wide = if ui.window_size().0 > 1050. { 5 } else { 3 };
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
                ui.canvas(Sizing::FILL, 300).paint(|p| {
                    let (w, h) = p.size();
                    p.rounded(Rect::new(0., 0., w, h), 10., t.background);
                    for s in items.iter().take(1000) {
                        p.rect(
                            Rect::new(w * s.x, h * s.y, w * s.w, h * s.h),
                            Color::hex(s.color),
                        );
                    }
                });
            }
            Self::Raw => {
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
struct Draft {
    session: String,
    id: Option<String>,
    version: u32,
    title: String,
    format: Format,
    body: String,
}
#[derive(Default)]
pub(super) struct Library {
    list: Vec<Artifact>,
    versions: Vec<Artifact>,
    item: Option<Revision>,
    preview: Preview,
    draft: Option<Draft>,
    search: String,
    page: usize,
    column: usize,
    anchor: String,
    comment: String,
    shares: Vec<Share>,
    key: Option<(String, String)>,
    password: String,
    lifetime: usize,
    sharing: bool,
    export: Option<String>,
}

impl Library {
    pub(super) fn can_navigate(&self) -> bool {
        self.draft.is_none() && self.comment.is_empty()
    }
    pub(super) fn receive(&mut self, op: Doc, reply: Reply, preview: Preview) -> Vec<Call> {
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
                    self.key = None;
                    self.password.clear();
                    self.shares.clear();
                }
                if matches!(op, Doc::Save { .. }) {
                    self.draft = None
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
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        if let Some([path]) = ui.file_dialog_result("artifact-export")
            && let Some(body) = self.export.take()
        {
            changes.actions.push(Action::Export(path.clone(), body));
        }
        if let Some(draft) = &mut self.draft {
            let mut close = false;
            ui.row().w_fill().items_center().gap(9).children(|ui| {
                if icon(ui, "放弃本次编辑", I::ArrowLeft) {
                    close = true
                }
                ui.text(if draft.id.is_some() {
                    "编辑产物"
                } else {
                    "新建产物"
                })
                .text_size(22)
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
            panel(ui, |ui| {
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.text_input(&mut draft.title)
                        .w_fill()
                        .placeholder("产物标题");
                    format_select(ui, &mut draft.format);
                });
                let hint = match draft.format {
                    Format::Sheet => "使用逗号分隔单元格，每行列数相同。",
                    Format::Slides => "使用单独一行 --- 分隔 Markdown 幻灯片。",
                    Format::Html => "仅保存和展示源码，不在客户端运行脚本。",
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
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            ui.text("产物库").text_size(23).font_bold().w_fill();
            if let Some(s) = view
                .active
                .as_ref()
                .filter(|s| !s.archived && view.role.can_run())
                && ui.button("新建产物").icon(I::Plus).primary().clicked()
            {
                self.draft = Some(Draft {
                    session: s.id.clone(),
                    id: None,
                    version: 0,
                    title: String::new(),
                    format: Format::Markdown,
                    body: String::new(),
                });
            }
        });
        ui.text_input(&mut self.search)
            .icon(I::Search)
            .w_fill()
            .clearable()
            .placeholder("按标题筛选文档、表格与幻灯片");
        if self.list.is_empty() {
            ui.column().w_fill().h(260).children(|ui| {
                empty(
                    ui,
                    I::Layers,
                    "留存每一次交付",
                    "在活跃会话里创建产物，或在工作流末尾添加保存节点。",
                );
            });
        }
        for a in self.list.iter().filter(|a| a.title.contains(&self.search)) {
            ui.key(&a.id, |ui| {
                panel(ui, |ui| {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        let sub = format!(
                            "{}  ·  v{}  ·  {} B",
                            NAMES[format_index(a.format)],
                            a.version,
                            a.size
                        );
                        named(ui, &a.title, &sub, I::FileText);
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
                });
            });
        }
    }
    fn read(&mut self, ui: &mut Ui<'_>, view: &View, changes: &mut Changes) {
        let Some(item) = &self.item else { return };
        let a = &item.artifact;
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
        ui.row().w_fill().gap(7).items_center().children(|ui| {
            if icon(ui, "返回产物库", I::ArrowLeft) {
                close = true
            }
            ui.text(&a.title)
                .text_size(20)
                .font_bold()
                .w_fill()
                .line_clamp(1);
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
            if icon(ui, "导出文件", I::Download) {
                self.export = Some(item.content.clone());
                ui.show_file_dialog(
                    "artifact-export",
                    FileDialog::save_file().file_name(format!(
                        "aster-v{}.{}",
                        a.version,
                        a.format.extension()
                    )),
                );
            }
            if view.role == Role::Admin && icon(ui, "发布与撤销", I::Share) {
                self.sharing = !self.sharing;
                changes.call(doc(Doc::Shares { id: a.id.clone() }));
            }
        });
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
                && ui
                    .select(&mut selected, &options_for(&labels))
                    .w(164)
                    .changed()
            {
                changes.call(doc(Doc::Read {
                    id: a.id.clone(),
                    version: Some(self.versions[selected].version),
                }))
            }
        });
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
                    ui.select(
                        &mut self.lifetime,
                        &options_for(&["1 小时", "24 小时", "7 天", "30 天"]),
                    )
                    .w_fill();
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
            self.preview
                .show(ui, &item.content, &mut self.page, &mut self.column)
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
        }
    }
}
