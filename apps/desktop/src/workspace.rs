use super::background::Action;
use aster_protocol::{Approval, Call, Capabilities, FileEntry, Reply, WorkspaceAction as Op};
use cpui::{Bitmap, Ui};
use std::path::Path;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
    #[default]
    Chat,
    Files,
    Git,
    Terminal,
}

use crate::{
    content::{diff_line, highlighted},
    design::{empty, icon, label},
    terminal::{self, Fit, Frame, Grid, Size},
};
use aster_protocol::{FileMatch, GitChange, GitView};
use cpui::{FileDialog, IconName as I};

struct Edit {
    path: String,
    original: Option<String>,
    draft: String,
}

pub enum Preview {
    Text(String),
    Image {
        bitmap: Bitmap,
        width: u32,
        height: u32,
    },
}

impl Preview {
    pub fn from_bytes(bytes: Vec<u8>) -> anyhow::Result<Self> {
        if let Ok(format @ (image::ImageFormat::Png | image::ImageFormat::Jpeg)) =
            image::guess_format(&bytes)
        {
            let original = aster_context::decode_image(&bytes, format)?;
            let (width, height) = (original.width(), original.height());
            let thumbnail = original
                .thumbnail(width.min(1280), height.min(1000))
                .into_rgba8();
            let bitmap =
                Bitmap::from_rgba(thumbnail.width(), thumbnail.height(), thumbnail.into_raw())
                    .ok_or_else(|| anyhow::anyhow!("无法生成文件预览"))?;
            return Ok(Self::Image {
                bitmap,
                width,
                height,
            });
        }
        anyhow::ensure!(!bytes.contains(&0), "支持 UTF-8 文本、PNG 和 JPEG 预览");
        Ok(Self::Text(String::from_utf8(bytes)?))
    }
}

fn preview_action(path: String) -> Op {
    if Path::new(&path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(ext))
        })
    {
        Op::Download { path }
    } else {
        Op::Read { path }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitQuery {
    pub session: String,
    view: GitView,
    conditional: bool,
    generation: u64,
}

impl GitQuery {
    pub fn call(&self, revision: Option<String>) -> Call {
        let action = if self.conditional {
            Op::ObserveGit {
                view: self.view,
                revision,
            }
        } else {
            self.view.action()
        };
        Call::Workspace {
            session: self.session.clone(),
            action,
        }
    }
}

#[derive(Default)]
pub struct Panel {
    tab: Tab,
    directory: String,
    path: String,
    files: Vec<FileEntry>,
    preview: Option<Preview>,
    edit: Option<Edit>,
    notice: String,
    pending_git: Option<String>,
    find: String,
    hits: Option<Vec<FileMatch>>,
    git: Option<Result<Vec<String>, String>>,
    git_view: GitView,
    git_generation: u64,
    git_argument: String,
    git_button: usize,
    terminals: Vec<String>,
    terminal: String,
    screen: String,
    terminal_grid: Option<Grid>,
    terminal_closed: bool,
    input: String,
    download: String,
    attach: Option<String>,
    can_attach: bool,
    pub secondary: bool,
    dimensions: Size,
    fit: Fit,
}
impl Panel {
    pub fn chat(&self) -> bool {
        self.tab == Tab::Chat
    }
    pub fn activate_chat(&mut self) {
        self.tab = Tab::Chat;
    }
    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }
    pub fn git_query(&self, session: &str, access: Capabilities) -> Option<GitQuery> {
        (self.tab == Tab::Git && access.git).then(|| GitQuery {
            session: session.into(),
            view: self.git_view,
            conditional: access.git_updates,
            generation: self.git_generation,
        })
    }
    pub fn receive_git(&mut self, result: Result<String, String>) {
        self.git = Some(result.map(|text| text.lines().map(str::to_owned).collect()));
    }
    pub fn receive_preview(&mut self, path: String, preview: Preview) {
        self.path = path;
        self.preview = Some(preview);
        self.edit = None;
        self.notice.clear();
    }
    pub fn receive_terminal(&mut self, frame: Frame) {
        if self.terminal != frame.id {
            return;
        }
        self.terminal_grid = Some(frame.size);
        self.screen = frame.text;
        if frame.closed {
            self.terminal_unavailable(&frame.id);
        }
    }
    pub fn terminal_unavailable(&mut self, id: &str) {
        self.terminals.retain(|existing| existing != id);
        if self.terminal == id {
            self.terminal_closed = true;
        }
    }
    pub fn sync_git_approval(&mut self, approvals: &[Approval]) {
        let Some(id) = &self.pending_git else { return };
        let Some(state) = approvals
            .iter()
            .find(|a| &a.id == id)
            .map(|a| a.state.as_str())
        else {
            return;
        };
        let message = match state {
            "completed" => "Git 变更已应用。",
            "failed" => "Git 变更失败。请查看审批历史。",
            "rejected" => "Git 变更请求已拒绝。",
            "interrupted" => "Git 变更请求已中断。请核对仓库状态。",
            _ => return,
        };
        self.pending_git = None;
        if self.tab == Tab::Git {
            self.notice = message.into();
        }
    }
    pub fn receive(&mut self, op: Op, result: Reply) {
        match (op, result) {
            (Op::List { path }, Reply::Files(items)) => {
                self.directory = path;
                self.files = items;
                self.preview = None;
                self.edit = None;
                self.path.clear();
                self.notice.clear();
                self.hits = None;
                self.find.clear();
            }
            (Op::Read { path }, Reply::Text(text)) => {
                self.receive_preview(path, Preview::Text(text));
            }
            (Op::Find { .. }, Reply::Matches { items, truncated }) => {
                self.hits = Some(items);
                self.notice = if truncated {
                    "已到搜索上限，请缩小范围。".into()
                } else {
                    String::new()
                };
            }
            (Op::GitWrite { .. }, Reply::Approval(approval)) => {
                self.pending_git = Some(approval.id);
                self.notice = "Git 变更请求已提交，等待审批。".into();
            }
            (_, Reply::Approval(_)) => {
                self.edit = None;
                self.notice = "请求已提交，等待审批。完成后刷新以查看更改。".into();
            }
            (_, Reply::Terminals(ids)) => self.terminals = ids,
            (action, Reply::Terminal(id)) => {
                if !self.terminals.contains(&id) {
                    self.terminals.push(id.clone());
                }
                self.terminal = id;
                self.screen.clear();
                self.input.clear();
                self.terminal_closed = false;
                self.terminal_grid = match action {
                    Op::OpenTerminal { rows, cols } => Some(Grid { rows, cols }),
                    _ => None,
                };
                self.dimensions = Size::Current;
                self.fit = Fit::default();
            }
            (Op::CloseTerminal { id }, Reply::Ok) => self.terminal_unavailable(&id),
            _ => (),
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        session: &str,
        access: Capabilities,
        can_attach: bool,
    ) -> (bool, Option<Action>) {
        self.can_attach = can_attach;
        if matches!(self.tab, Tab::Files) && !access.files
            || matches!(self.tab, Tab::Git) && !access.git
            || matches!(self.tab, Tab::Terminal) && !access.terminal
        {
            *self = Self::default();
        }
        if !access.files && !access.git && !access.terminal {
            self.tab = Tab::Chat;
            return (true, None);
        }
        let mut operation = None;
        let mut extra = None;
        let t = ui.theme();
        ui.row()
            .gap(4)
            .p(4)
            .bg(t.background)
            .border(1, t.border)
            .rounded(13)
            .children(|ui| {
                for (tab, title, symbol, enabled) in [
                    (Tab::Chat, "对话", I::MessageCircle, true),
                    (Tab::Files, "文件", I::Folder, access.files),
                    (Tab::Git, "Git", I::GitBranch, access.git),
                    (Tab::Terminal, "终端", I::Terminal, access.terminal),
                ] {
                    if !enabled {
                        continue;
                    }
                    let button = ui.button(title).small().icon(symbol);
                    if (if tab == self.tab {
                        button
                    } else {
                        button.ghost()
                    })
                    .clicked()
                    {
                        self.tab = tab;
                        self.notice.clear();
                        operation = match tab {
                            Tab::Chat => None,
                            Tab::Files if self.directory.is_empty() => {
                                Some(Op::List { path: ".".into() })
                            }
                            Tab::Files => {
                                if self.edit.is_none()
                                    && self.preview.is_none()
                                    && self.hits.is_none()
                                {
                                    Some(Op::List {
                                        path: self.directory.clone(),
                                    })
                                } else {
                                    None
                                }
                            }
                            Tab::Git => {
                                self.git_view = GitView::Status;
                                self.git_generation = self.git_generation.wrapping_add(1);
                                self.git = None;
                                None
                            }
                            Tab::Terminal => Some(Op::Terminals),
                        };
                    }
                }
            });
        if !self.notice.is_empty() {
            ui.text(&self.notice).muted().text_sm().w_fill();
        }
        match self.tab {
            Tab::Chat => (),
            Tab::Files => self.files(ui, session, &mut operation, access.write_files),
            Tab::Git => self.git(ui, &mut operation, access),
            Tab::Terminal => self.terminal(ui, session, &mut operation, &mut extra),
        }
        if let Some(path) = self.attach.take()
            && can_attach
        {
            self.tab = Tab::Chat;
            extra = Some(Action::Collect(
                session.into(),
                super::composer::Source::Workspace(path),
            ));
        }
        if let Some([path]) = ui.file_dialog_result(("upload", self.secondary, session)) {
            extra = Some(Action::Upload {
                session: session.into(),
                directory: self.directory.clone(),
                source: path.clone(),
            });
        }
        if let Some([path]) = ui.file_dialog_result(("download", self.secondary, session)) {
            extra = Some(Action::Download {
                session: session.into(),
                path: self.download.clone(),
                destination: path.clone(),
            });
        }
        (
            self.tab == Tab::Chat,
            extra.or_else(|| {
                operation.map(|action| {
                    Action::Run(Call::Workspace {
                        session: session.into(),
                        action,
                    })
                })
            }),
        )
    }
    fn files(&mut self, ui: &mut Ui<'_>, session: &str, op: &mut Option<Op>, write: bool) {
        let t = ui.theme();
        if let Some(edit) = &mut self.edit {
            let create = edit.original.is_none();
            if create {
                ui.text_input(&mut edit.path)
                    .w_fill()
                    .placeholder("工作区相对路径");
            } else {
                ui.text(&edit.path).mono().w_fill().truncate();
            }
            ui.textarea(&mut edit.draft)
                .multiline(12)
                .mono()
                .w_fill()
                .h_fill();
            let mut close = false;
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text(format!("{} B", edit.draft.len()))
                    .muted()
                    .text_sm()
                    .w_fill();
                if ui.button("取消编辑").small().clicked() {
                    close = true;
                }
                let changed = edit.original.as_deref() != Some(edit.draft.as_str());
                if ui
                    .button("请求保存")
                    .icon(I::Save)
                    .small()
                    .primary()
                    .disabled(!changed)
                    .clicked()
                {
                    *op = Some(if let Some(original) = &edit.original {
                        Op::Write {
                            path: edit.path.clone(),
                            content: edit.draft.clone(),
                            expected: original.clone(),
                        }
                    } else {
                        Op::CreateFile {
                            path: edit.path.clone(),
                            content: edit.draft.clone(),
                        }
                    });
                }
            });
            if close {
                self.edit = None;
            }
            return;
        }
        ui.row().w_fill().gap(6).children(|ui| {
            if icon(ui, "返回目录", I::ArrowLeft) && self.preview.take().is_none() {
                if self.hits.take().is_some() {
                    self.find.clear();
                } else {
                    *op = Some(Op::List {
                        path: self
                            .directory
                            .rsplit_once('/')
                            .map_or(".", |(parent, _)| parent)
                            .into(),
                    });
                }
            }
            ui.text(if self.preview.is_some() {
                &self.path
            } else {
                &self.directory
            })
            .mono()
            .text_sm()
            .muted()
            .truncate()
            .w_fill();
            if icon(ui, "刷新文件", I::Refresh) {
                *op = Some(if self.preview.is_some() {
                    preview_action(self.path.clone())
                } else {
                    Op::List {
                        path: self.directory.clone(),
                    }
                });
            }
            if write && self.preview.is_none() {
                if icon(ui, "新建文件", I::FilePlus) {
                    self.edit = Some(Edit {
                        path: format!("{}/", self.directory),
                        draft: String::new(),
                        original: None,
                    });
                }
                if icon(ui, "上传文件", I::Upload) {
                    ui.show_file_dialog(
                        ("upload", self.secondary, session),
                        FileDialog::open_file().title("上传到当前目录"),
                    );
                }
            }
            if self.preview.is_some() {
                if self.can_attach && icon(ui, "引用到对话", I::PlusCircle) {
                    self.attach = Some(self.path.clone());
                }
                if icon(ui, "下载文件", I::Download) {
                    self.download = self.path.clone();
                    let name = self.download.rsplit('/').next().unwrap_or("download");
                    ui.show_file_dialog(
                        ("download", self.secondary, session),
                        FileDialog::save_file().file_name(name),
                    );
                }
            }
            if let Some(Preview::Text(text)) = &self.preview {
                if write && ui.button("编辑").small().icon(I::Edit).outline().clicked() {
                    self.edit = Some(Edit {
                        path: self.path.clone(),
                        original: Some(text.clone()),
                        draft: text.clone(),
                    });
                }
                if write && icon(ui, "申请删除文件", I::Trash) {
                    *op = Some(Op::RemoveFile {
                        path: self.path.clone(),
                        expected: text.clone(),
                    });
                }
            }
        });
        if let Some(preview) = &self.preview {
            ui.scroll()
                .fill()
                .bg(t.surface)
                .p(14)
                .rounded(10)
                .children(|ui| match preview {
                    Preview::Text(text) => highlighted(ui, text),
                    Preview::Image {
                        bitmap,
                        width,
                        height,
                    } => {
                        let (w, h) = bitmap.size();
                        ui.column().w_fill().items_center().gap(10).children(|ui| {
                            ui.column().w_fill().max_w(w as f32).children(|ui| {
                                let scale = (ui.available_width() / w as f32).min(1.);
                                ui.image(bitmap)
                                    .w(cpui::Sizing::FILL)
                                    .h(h as f32 * scale)
                                    .alt(&self.path);
                            });
                            label(ui, &format!("{width} × {height}"));
                        });
                    }
                });
            return;
        }
        ui.row().w_fill().gap(8).children(|ui| {
            let enter = ui
                .text_input(&mut self.find)
                .w_fill()
                .icon(I::Search)
                .clearable()
                .placeholder("查找文件名或正文")
                .submitted();
            if (enter || ui.button("查找").outline().clicked()) && !self.find.trim().is_empty() {
                *op = Some(Op::Find {
                    path: self.directory.clone(),
                    query: self.find.clone(),
                });
            }
        });
        if let Some(items) = &self.hits {
            if items.is_empty() {
                empty(
                    ui,
                    I::FileSearch,
                    "未找到匹配文件",
                    "尝试更短的关键词或切换目录。",
                );
                return;
            }
            ui.list(items.len()).row_height(60).fill().show(|ui, i| {
                let hit = &items[i];
                let title = if let Some(line) = hit.line {
                    format!("{}  ·  第 {line} 行", hit.path)
                } else {
                    hit.path.clone()
                };
                ui.column().w_fill().gap(3).children(|ui| {
                    if ui
                        .button(title)
                        .ghost()
                        .small()
                        .icon(I::FileSearch)
                        .clicked()
                    {
                        *op = Some(preview_action(hit.path.clone()));
                    }
                    ui.text(&hit.preview).text_sm().muted().truncate().w_fill();
                });
            });
            return;
        }
        if self.files.is_empty() {
            empty(ui, I::Folder, "此目录为空", "可以在工具栏刷新目录。");
            return;
        }
        ui.list(self.files.len())
            .row_height(39)
            .fill()
            .show(|ui, i| {
                let entry = &self.files[i];
                let path = format!("{}/{}", self.directory, entry.name);
                ui.row().w_fill().gap(8).py(3).children(|ui| {
                    if ui
                        .button(&entry.name)
                        .ghost()
                        .small()
                        .icon(if entry.directory {
                            I::Folder
                        } else {
                            I::FileCode
                        })
                        .clicked()
                    {
                        *op = Some(if entry.directory {
                            Op::List { path: path.clone() }
                        } else {
                            preview_action(path.clone())
                        });
                    }
                    ui.spacer();
                    if self.can_attach && !entry.directory && icon(ui, "引用文件", I::PlusCircle)
                    {
                        self.attach = Some(path.clone());
                    }
                    if !entry.directory && icon(ui, "下载", I::Download) {
                        self.download = path;
                        let name = self.download.rsplit('/').next().unwrap_or("download");
                        ui.show_file_dialog(
                            ("download", self.secondary, session),
                            FileDialog::save_file().file_name(name),
                        );
                    }
                });
            });
    }
    fn git(&mut self, ui: &mut Ui<'_>, op: &mut Option<Op>, access: Capabilities) {
        let t = ui.theme();
        let modes = [
            (GitView::Status, "状态"),
            (GitView::Changes, "差异"),
            (GitView::Staged, "已暂存"),
            (GitView::Branches, "分支"),
            (GitView::History, "提交历史"),
            (GitView::Worktrees, "工作树"),
        ];
        ui.row().w_fill().gap(8).children(|ui| {
            if ui.select(&mut self.git_view, &modes).w(144).changed() {
                self.git = None;
            }
            if icon(ui, "刷新 Git", I::Refresh) {
                self.git_generation = self.git_generation.wrapping_add(1);
            }
            ui.spacer();
            if let Some(Ok(lines)) = &self.git
                && !lines.is_empty()
                && icon(ui, "复制 Git 输出", I::Copy)
            {
                ui.copy_text(lines.join("\n"));
            }
        });
        match &self.git {
            None => empty(ui, I::Sync, "正在读取 Git", ""),
            Some(Err(error)) => empty(ui, I::Alert, "无法读取 Git", error),
            Some(Ok(lines)) if lines.is_empty() => {
                empty(
                    ui,
                    I::GitBranch,
                    "暂无输出",
                    "当前 Git 视图没有变更或记录。",
                );
            }
            Some(Ok(lines)) => {
                ui.list(lines.len())
                    .estimated_row_height(22)
                    .fill()
                    .show(|ui, i| diff_line(ui, &lines[i]));
            }
        }
        if access.git_write {
            let choices = [
                (0, "暂存文件"),
                (1, "取消暂存"),
                (2, "提交暂存区"),
                (3, "新建分支"),
                (4, "切换分支"),
                (5, "添加工作树"),
                (6, "移除工作树"),
            ];
            ui.column()
                .w_fill()
                .p(12)
                .gap(8)
                .bg(t.surface)
                .rounded(10)
                .border(1, t.border)
                .children(|ui| {
                    label(ui, "申请 Git 变更");
                    ui.row().w_fill().gap(6).children(|ui| {
                        if ui
                            .select(
                                &mut self.git_button,
                                &choices[..if access.worktrees { 7 } else { 5 }],
                            )
                            .w(124)
                            .changed()
                        {
                            self.git_argument.clear();
                        }
                        ui.text_input(&mut self.git_argument)
                            .placeholder(match self.git_button {
                                0 | 1 => "文件路径",
                                2 => "提交说明",
                                _ => "分支名称",
                            })
                            .w_fill();
                        if ui
                            .button("申请")
                            .primary()
                            .disabled(self.git_argument.trim().is_empty())
                            .clicked()
                        {
                            let value = self.git_argument.trim().to_owned();
                            let change = match self.git_button {
                                0 => GitChange::Stage { path: value },
                                1 => GitChange::Unstage { path: value },
                                2 => GitChange::Commit { message: value },
                                3 => GitChange::CreateBranch { branch: value },
                                4 => GitChange::SwitchBranch { branch: value },
                                5 => GitChange::AddWorktree { branch: value },
                                _ => GitChange::RemoveWorktree { branch: value },
                            };
                            *op = Some(Op::GitWrite { change });
                        }
                    });
                });
        }
    }
    fn terminal(
        &mut self,
        ui: &mut Ui<'_>,
        session: &str,
        op: &mut Option<Op>,
        extra: &mut Option<Action>,
    ) {
        let attach = |id| Action::Attach {
            session: session.into(),
            id,
        };
        ui.row().w_fill().gap(8).children(|ui| {
            if ui
                .button("新建终端")
                .small()
                .icon(I::Plus)
                .outline()
                .clicked()
            {
                *op = Some(Op::OpenTerminal { rows: 24, cols: 80 });
            }
            if self.terminal.is_empty()
                && let [id] = self.terminals.as_slice()
            {
                if ui
                    .button("附加终端")
                    .icon(I::Link)
                    .small()
                    .outline()
                    .clicked()
                {
                    *extra = Some(attach(id.clone()));
                }
            } else if !self.terminals.is_empty() {
                let mut selected = self.terminal.clone();
                let options: Vec<_> = self
                    .terminals
                    .iter()
                    .map(|s| (s.clone(), s.chars().take(8).collect::<String>()))
                    .collect();
                if ui.select(&mut selected, &options).w(124).changed() {
                    *extra = Some(attach(selected));
                }
                if self.terminals.contains(&self.terminal) && icon(ui, "重新附加", I::Refresh) {
                    *extra = Some(attach(self.terminal.clone()));
                }
            }
            ui.spacer();
            if !self.terminal.is_empty() && !self.terminal_closed && icon(ui, "关闭终端", I::Close)
            {
                *op = Some(Op::CloseTerminal {
                    id: self.terminal.clone(),
                });
            }
        });
        if self.terminal.is_empty() {
            empty(
                ui,
                I::Terminal,
                "打开一个终端",
                "终端在服务器上运行，切换会话后可以重新附加。",
            );
            return;
        }
        let id = self.terminal.clone();
        let (_, area) = ui
            .scroll()
            .fill()
            .scrollbar_gutter()
            .p(terminal::PADDING)
            .bg(cpui::Color::hex(0x101827))
            .rounded(11)
            .children_with_response(|ui| {
                ui.text(&self.screen)
                    .mono()
                    .text_size(terminal::FONT_SIZE)
                    .line_height(terminal::LINE_HEIGHT)
                    .text_color(cpui::Color::hex(0xbde9df))
                    .selectable()
                    .w_fill();
            });
        if self.terminal_closed {
            label(ui, "终端已结束");
            return;
        }
        let resize = |size: Grid| Op::Resize {
            id: id.clone(),
            rows: size.rows,
            cols: size.cols,
        };
        ui.row().w_fill().gap(5).children(|ui| {
            if ui
                .select(&mut self.dimensions, &Size::OPTIONS)
                .w(106)
                .small()
                .changed()
            {
                self.fit = Fit::default();
                *op = self.dimensions.fixed().map(resize);
            }
            for (key, data) in [
                ("Ctrl+C", "\x03"),
                ("Tab", "\t"),
                ("↑", "\x1b[A"),
                ("↓", "\x1b[B"),
            ] {
                if ui.button(key).small().ghost().clicked() {
                    *op = Some(Op::Input {
                        id: id.clone(),
                        data: data.into(),
                    });
                }
            }
            ui.spacer();
            if let Some(size) = self.terminal_grid {
                label(ui, &format!("{} × {}", size.cols, size.rows));
            }
        });
        ui.row().gap(6).w_fill().children(|ui| {
            let send = ui
                .text_input(&mut self.input)
                .mono()
                .icon(I::Prompt)
                .w_fill()
                .placeholder("输入命令")
                .submitted();
            if ui.button("执行").primary().clicked() || send {
                *op = Some(Op::Input {
                    id: id.clone(),
                    data: format!("{}\r", std::mem::take(&mut self.input)),
                });
            }
        });
        if self.dimensions == Size::Fit
            && op.is_none()
            && extra.is_none()
            && let Some(size) = self.fit.resize(ui, area.rect())
        {
            *op = Some(resize(size));
        }
    }
}
