use super::background::Action;
use aster_protocol::{Call, Capabilities, Event, FileEntry, Reply, WorkspaceAction as Op};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::Ui;

// Owned by the network worker. Only the current terminal is decoded.
#[derive(Default)]
pub struct Screen {
    pub id: String,
    parser: vt100::Parser,
}
impl Screen {
    pub fn new(id: String, rows: u16, cols: u16) -> Self {
        let mut screen = Self {
            id,
            ..Default::default()
        };
        screen.resize(rows, cols);
        screen
    }
    pub fn resize(&mut self, rows: u16, cols: u16) {
        if let (Some(rows), Some(cols)) = (
            std::num::NonZeroU16::new(rows),
            std::num::NonZeroU16::new(cols),
        ) {
            self.parser.set_size(rows, cols);
        }
    }
    pub fn consume(&mut self, events: &[Event]) -> Option<String> {
        let mut changed = false;
        for event in events {
            if !matches!(
                event.kind.as_str(),
                "TerminalOutput" | "TerminalClosed" | "TerminalResized"
            ) {
                continue;
            }
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(&event.text) else {
                continue;
            };
            if payload["id"] != self.id {
                continue;
            }
            if event.kind == "TerminalResized" {
                if let (Some(rows), Some(cols)) =
                    (payload["rows"].as_u64(), payload["cols"].as_u64())
                    && (1..=500).contains(&rows)
                    && (1..=1000).contains(&cols)
                {
                    self.resize(rows as u16, cols as u16);
                    changed = true;
                }
            } else if event.kind == "TerminalClosed" {
                self.parser.process(b"\r\n[Terminal closed]");
                changed = true;
            } else if let Some(data) = payload["base64"].as_str()
                && let Ok(bytes) = STANDARD.decode(data)
            {
                self.parser.process(&bytes);
                changed = true;
            }
        }
        changed.then(|| self.parser.screen().contents())
    }
}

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
};
use aster_protocol::{FileMatch, GitChange};
use cpui::{FileDialog, IconName as I};

struct Edit {
    path: String,
    original: Option<String>,
    draft: String,
}
#[derive(Default)]
pub struct Panel {
    tab: Tab,
    directory: String,
    path: String,
    files: Vec<FileEntry>,
    preview: Option<String>,
    edit: Option<Edit>,
    notice: String,
    find: String,
    hits: Option<Vec<FileMatch>>,
    git: Vec<String>,
    git_mode: usize,
    git_argument: String,
    git_button: usize,
    terminals: Vec<String>,
    pub terminal: String,
    pub screen: String,
    input: String,
    download: String,
    attach: Option<String>,
    can_attach: bool,
    pub secondary: bool,
    dimensions: usize,
}
impl Panel {
    pub fn chat(&self) -> bool {
        self.tab == Tab::Chat
    }
    pub fn editing(&self) -> bool {
        self.edit.is_some()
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
                self.path = path;
                self.preview = Some(text);
                self.edit = None;
                self.notice.clear();
            }
            (Op::Find { .. }, Reply::Matches { items, truncated }) => {
                self.hits = Some(items);
                self.notice = if truncated {
                    "已到搜索上限，请缩小范围。".into()
                } else {
                    String::new()
                };
            }
            (_, Reply::Approval(_)) => {
                self.edit = None;
                self.notice = "请求已提交，等待审批。完成后刷新以查看更改。".into();
            }
            (_, Reply::Text(text)) => {
                self.notice.clear();
                self.git = text.lines().map(str::to_string).collect();
            }
            (_, Reply::Terminals(ids)) => self.terminals = ids,
            (_, Reply::Terminal(id)) => {
                if !self.terminals.contains(&id) {
                    self.terminals.push(id.clone());
                }
                self.terminal = id;
                self.screen.clear();
                self.input.clear();
                self.dimensions = 0;
            }
            (Op::CloseTerminal { id }, Reply::Ok) => {
                self.terminals.retain(|existing| existing != &id);
                self.terminal.clear();
                self.screen.clear();
                self.input.clear();
            }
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
                                self.git_mode = 0;
                                Some(Op::GitStatus)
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
            Tab::Terminal => self.terminal(ui, &mut operation, &mut extra),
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
                    Op::Read {
                        path: self.path.clone(),
                    }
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
            if let Some(text) = &self.preview {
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
        if let Some(text) = &self.preview {
            ui.scroll()
                .fill()
                .bg(t.surface)
                .p(14)
                .rounded(10)
                .children(|ui| highlighted(ui, text));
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
                        *op = Some(Op::Read {
                            path: hit.path.clone(),
                        });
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
                            Op::Read { path: path.clone() }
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
            (0, "状态"),
            (1, "差异"),
            (2, "已暂存"),
            (3, "分支"),
            (4, "提交历史"),
            (5, "工作树"),
        ];
        ui.row().w_fill().gap(8).children(|ui| {
            let changed = ui.select(&mut self.git_mode, &modes).w(144).changed();
            if icon(ui, "刷新 Git", I::Refresh) || changed {
                *op = Some(match self.git_mode {
                    1 => Op::GitDiff { staged: false },
                    2 => Op::GitDiff { staged: true },
                    3 => Op::GitBranches,
                    4 => Op::GitLog,
                    5 => Op::Worktrees,
                    _ => Op::GitStatus,
                });
            }
            ui.spacer();
            if icon(ui, "复制 Git 输出", I::Copy) {
                ui.copy_text(self.git.join("\n"));
            }
        });
        if self.git.is_empty() {
            empty(ui, I::GitBranch, "暂无输出", "当前 Git 视图没有返回内容。");
        } else {
            ui.list(self.git.len())
                .estimated_row_height(22)
                .fill()
                .show(|ui, i| diff_line(ui, &self.git[i]));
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
    fn terminal(&mut self, ui: &mut Ui<'_>, op: &mut Option<Op>, extra: &mut Option<Action>) {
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
            if !self.terminals.is_empty() {
                let mut selected = self.terminal.clone();
                let options: Vec<_> = self
                    .terminals
                    .iter()
                    .map(|s| (s.clone(), s.chars().take(8).collect::<String>()))
                    .collect();
                if ui.select(&mut selected, &options).w(124).changed() {
                    *extra = Some(Action::Attach(selected));
                }
                if !self.terminal.is_empty() && icon(ui, "重新附加", I::Refresh) {
                    *extra = Some(Action::Attach(self.terminal.clone()));
                }
            }
            ui.spacer();
            if !self.terminal.is_empty() && icon(ui, "关闭终端", I::Close) {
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
        ui.scroll()
            .fill()
            .p(14)
            .bg(cpui::Color::hex(0x101827))
            .rounded(11)
            .children(|ui| {
                ui.text(&self.screen)
                    .mono()
                    .text_size(13)
                    .text_color(cpui::Color::hex(0xbde9df))
                    .selectable()
                    .w_fill();
            });
        ui.row().w_fill().gap(5).children(|ui| {
            if ui
                .select(
                    &mut self.dimensions,
                    &[(0, "80 × 24"), (1, "100 × 32"), (2, "120 × 42")],
                )
                .w(106)
                .small()
                .changed()
            {
                let (rows, cols) = [(24, 80), (32, 100), (42, 120)][self.dimensions];
                *op = Some(Op::Resize {
                    id: id.clone(),
                    rows,
                    cols,
                });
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
                    id,
                    data: format!("{}\r", std::mem::take(&mut self.input)),
                });
            }
        });
    }
}
