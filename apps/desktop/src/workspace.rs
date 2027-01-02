use super::background::Action;
use aster_protocol::{
    Approval, Call, Capabilities, FileEntry, Reply, Session, WorkspaceAction as Op, WorktreeOption,
};
use cpui::{Bitmap, Ui};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum Tab {
    #[default]
    Chat,
    Files,
    Git,
    Terminal,
    Tasks,
    Side,
    Artifacts,
    Board,
    Requests,
}

use crate::{
    content::diff_line,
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
    Markdown(crate::content::Document),
    Table {
        rows: Vec<Vec<String>>,
        truncated: bool,
    },
    Image {
        bitmap: Bitmap,
        width: u32,
        height: u32,
    },
    PdfPages(Vec<(Bitmap, u32, u32)>),
}

impl Preview {
    #[cfg(test)]
    pub fn from_bytes(bytes: Vec<u8>) -> anyhow::Result<Self> {
        Self::from_path_bytes("", bytes)
    }

    pub fn from_path_bytes(path: &str, bytes: Vec<u8>) -> anyhow::Result<Self> {
        let extension = Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(extension.as_str(), "md" | "markdown" | "mdx") {
            anyhow::ensure!(bytes.len() <= 1024 * 1024, "Markdown 预览上限为 1 MiB");
            let text = String::from_utf8(bytes)?;
            return Ok(Self::Markdown(crate::content::Document::parse(&text)));
        }
        if matches!(extension.as_str(), "csv" | "tsv") {
            anyhow::ensure!(bytes.len() <= 4 * 1024 * 1024, "表格预览上限为 4 MiB");
            anyhow::ensure!(!bytes.contains(&0), "表格文件不是文本");
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(if extension == "tsv" { b'\t' } else { b',' })
                .has_headers(false)
                .flexible(true)
                .from_reader(bytes.as_slice());
            let mut rows = Vec::new();
            let mut truncated = false;
            let mut records = reader.records();
            for row in records.by_ref().take(2_000) {
                let row = row?;
                truncated |= row.len() > 64;
                rows.push(row.iter().take(64).map(str::to_owned).collect());
            }
            truncated |= records.next().is_some();
            return Ok(Self::Table { rows, truncated });
        }
        if matches!(extension.as_str(), "docx" | "xlsx" | "pptx") {
            let text = aster_artifact::office_preview(&extension, &bytes)?;
            return Ok(Self::Text(text));
        }
        if extension == "pdf" {
            return pdf_preview(&bytes);
        }
        if let Ok(format @ (image::ImageFormat::Png | image::ImageFormat::Jpeg)) =
            image::guess_format(&bytes)
        {
            anyhow::ensure!(bytes.len() <= 16 * 1024 * 1024, "图像预览输入上限为 16 MiB");
            let original = aster_context::decode_image(&bytes, format)?;
            let (width, height) = (original.width(), original.height());
            anyhow::ensure!(
                u64::from(width) * u64::from(height) <= 12_000_000,
                "图像像素超过预览上限"
            );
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
        anyhow::ensure!(bytes.len() <= 4 * 1024 * 1024, "文本预览上限为 4 MiB");
        anyhow::ensure!(!bytes.contains(&0), "支持 UTF-8 文本、PNG 和 JPEG 预览");
        Ok(Self::Text(String::from_utf8(bytes)?))
    }
}

// Only Op::Read supplies the original bytes for optimistic writes. Text extracted
// from binary downloads (Office, PDF diagnostics) must remain read-only.
struct OpenFile {
    rendered: Option<Preview>,
    source: Option<String>,
    show_source: bool,
    line: Option<usize>,
    reveal: bool,
}

impl OpenFile {
    fn download(preview: Preview) -> Self {
        Self {
            rendered: Some(preview),
            source: None,
            show_source: false,
            line: None,
            reveal: false,
        }
    }

    fn read(path: &str, text: String, line: Option<usize>) -> Self {
        let rich = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                ["md", "mdx", "markdown", "csv", "tsv"]
                    .iter()
                    .any(|e| ext.eq_ignore_ascii_case(e))
            });
        let preview = rich
            .then(|| Preview::from_path_bytes(path, text.as_bytes().to_vec()).ok())
            .flatten();
        let line = line.filter(|&n| n > 0 && text.lines().nth(n - 1).is_some());
        Self {
            show_source: line.is_some() || preview.is_none(),
            rendered: preview,
            source: Some(text),
            line,
            reveal: line.is_some(),
        }
    }
}

fn source_lines(ui: &mut Ui<'_>, text: &str, line: Option<usize>, reveal: &mut bool) {
    let t = ui.theme();
    for (index, text) in text.lines().enumerate() {
        let number = index + 1;
        let selected = line == Some(number);
        ui.row()
            .w_fill()
            .gap(10)
            .px(5)
            .bg(if selected { t.muted } else { t.surface })
            .children(|ui| {
                ui.text(number.to_string()).mono().text_sm().muted().w(42);
                let marker = ui.text(text).mono().selectable().w_fill().response();
                if selected && std::mem::take(reveal) {
                    ui.scroll_into_view(&marker);
                }
            });
    }
}

fn pdf_preview(bytes: &[u8]) -> anyhow::Result<Preview> {
    anyhow::ensure!(bytes.len() <= 16 * 1024 * 1024, "PDF 输入上限为 16 MiB");
    anyhow::ensure!(bytes.starts_with(b"%PDF-"), "PDF 文件头无效");
    let directory =
        std::env::temp_dir().join(format!("aster-pdf-preview-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
    }
    let input = directory.join("input.pdf");
    std::fs::write(&input, bytes)?;
    let prefix = directory.join("page");
    let mut command = Command::new("prlimit");
    #[cfg(target_os = "linux")]
    {
        command
            .arg("--as=536870912")
            .arg("--cpu=6")
            .arg("--fsize=8388608")
            .arg("--")
            .arg("pdftoppm");
    }
    #[cfg(not(target_os = "linux"))]
    return Ok(Preview::Text(
        "PDF 安全预览目前需要 Linux 资源隔离工具；请下载文件后查看。".into(),
    ));
    let mut child = match command
        .arg("-f")
        .arg("1")
        .arg("-l")
        .arg("4")
        .arg("-scale-to")
        .arg("1200")
        .arg("-jpeg")
        .arg("-jpegopt")
        .arg("quality=75")
        .arg(&input)
        .arg(&prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => {
            return Ok(Preview::Text(
                "PDF 预览需要 pdftoppm；请下载文件后在本机 PDF 阅读器中查看。".into(),
            ));
        }
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Preview::Text("PDF 渲染超时；请下载文件后查看。".into()));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let mut pages = Vec::new();
    let mut total_bytes = 0usize;
    // pdftoppm pads names to the digit count of the entire document.
    let mut outputs = [None, None, None, None];
    for entry in std::fs::read_dir(&directory)? {
        let path = entry?.path();
        if let Some(page @ 1..=4) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("page-"))
            .and_then(|n| n.strip_suffix(".jpg"))
            .and_then(|n| n.parse::<usize>().ok())
        {
            outputs[page - 1] = Some(path);
        }
    }
    for path in outputs.into_iter().map_while(|path| path) {
        let size = std::fs::metadata(&path)?.len();
        anyhow::ensure!(size <= 2 * 1024 * 1024, "PDF 页面图片超过 2 MiB");
        total_bytes = total_bytes.saturating_add(size as usize);
        anyhow::ensure!(total_bytes <= 8 * 1024 * 1024, "PDF 页面总图片超过 8 MiB");
        let image = image::load_from_memory(&std::fs::read(&path)?)?;
        let (width, height) = (image.width(), image.height());
        anyhow::ensure!(
            u64::from(width) * u64::from(height) <= 1_440_000,
            "PDF 单页像素超过上限"
        );
        let thumbnail = image.thumbnail(900, 900).into_rgba8();
        let bitmap = Bitmap::from_rgba(thumbnail.width(), thumbnail.height(), thumbnail.into_raw())
            .ok_or_else(|| anyhow::anyhow!("无法生成 PDF 页面预览"))?;
        pages.push((bitmap, width, height));
    }
    if pages.is_empty() {
        return Ok(Preview::Text(
            "PDF 未生成可预览页面；请下载文件后查看。".into(),
        ));
    }
    Ok(Preview::PdfPages(pages))
}

fn preview_action(path: String) -> Op {
    if Path::new(&path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "pdf", "docx", "xlsx", "pptx"]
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
    before: Option<String>,
    conditional: bool,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GitFile {
    path: String,
    staged: bool,
    unstaged: bool,
}

fn parse_git_status(lines: &[String]) -> Vec<GitFile> {
    lines
        .iter()
        .filter_map(|line| {
            let bytes = line.as_bytes();
            if bytes.len() < 4 || line.starts_with("## ") || bytes[2] != b' ' {
                return None;
            }
            let (x, y) = (bytes[0], bytes[1]);
            let path = line[3..]
                .rsplit_once(" -> ")
                .map_or(&line[3..], |(_, destination)| destination)
                .trim_matches('"');
            (!path.is_empty()).then(|| GitFile {
                path: path.to_owned(),
                staged: x != b' ' && x != b'?',
                unstaged: y != b' ' || (x == b'?' && y == b'?'),
            })
        })
        .collect()
}

fn git_status_summary(lines: &[String]) -> Option<String> {
    let branch = lines
        .iter()
        .find_map(|line| line.strip_prefix("## "))
        .map(str::trim)
        .filter(|branch| !branch.is_empty())?;
    let files = parse_git_status(lines);
    let staged = files.iter().filter(|file| file.staged).count();
    let unstaged = files.iter().filter(|file| file.unstaged).count();
    let mut summary = branch.to_owned();
    if !files.is_empty() {
        summary.push_str(&format!(
            "  ·  {} 个变更文件（{} 已暂存，{} 未暂存）",
            files.len(),
            staged,
            unstaged
        ));
    } else {
        summary.push_str("  ·  工作区干净");
    }
    Some(summary)
}

fn diff_sections(lines: &[String]) -> Vec<(String, Vec<String>)> {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    for line in lines {
        if line.starts_with("diff --git ") {
            let path = line
                .split_once(" b/")
                .map(|(_, path)| path.trim_matches('"').to_owned())
                .unwrap_or_else(|| line.clone());
            sections.push((path, vec![line.clone()]));
        } else if let Some((_, content)) = sections.last_mut() {
            content.push(line.clone());
        }
    }
    sections
}

/// The title a worktree session gets when the user does not type one: the
/// worktree name, falling back to its branch.
pub(crate) fn worktree_default_title(tree: &WorktreeOption) -> String {
    [
        tree.name.trim(),
        tree.branch.as_deref().unwrap_or_default().trim(),
    ]
    .into_iter()
    .find(|candidate| !candidate.is_empty())
    .unwrap_or_default()
    .to_owned()
}

/// The title actually sent to the server. A typed name wins; an empty field
/// falls back to the inferred worktree title instead of blocking creation.
pub(crate) fn worktree_session_title(typed: &str, tree: &WorktreeOption) -> String {
    let typed = typed.trim();
    if typed.is_empty() {
        worktree_default_title(tree)
    } else {
        typed.to_owned()
    }
}

/// Keeps the title field following the selected worktree until the user types
/// their own name. `auto` remembers the last default that was written, so a
/// manual edit survives a change of selection and an emptied field is refilled.
pub(crate) fn follow_worktree_title(
    title: &mut String,
    auto: &mut String,
    tree: Option<&WorktreeOption>,
) {
    let Some(tree) = tree else {
        return;
    };
    if !title.trim().is_empty() && *title != *auto {
        return;
    }
    *auto = worktree_default_title(tree);
    title.clone_from(auto);
}

/// Duplicate hint for a new file, taken from the directory the panel already
/// listed. It only covers entries directly inside that directory and never
/// replaces the server-side check on the write itself.
fn conflicting_entry<'a>(files: &'a [FileEntry], directory: &str, path: &str) -> Option<&'a str> {
    let (parent, name) = path.trim().rsplit_once('/')?;
    if name.is_empty() || parent.trim_end_matches('/') != directory.trim_end_matches('/') {
        return None;
    }
    files
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.name.as_str())
}

/// Terminal ids are opaque, so a terminal opened here is named by its ordinal
/// and the clock time it was opened at.
fn terminal_label(sequence: usize, seconds_of_day: u32) -> String {
    format!(
        "终端 {sequence} · {:02}:{:02}",
        (seconds_of_day / 3600) % 24,
        (seconds_of_day % 3600) / 60
    )
}

fn seconds_of_day() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as u32 % 86_400)
}

impl GitQuery {
    pub fn call(&self, revision: Option<String>) -> Call {
        let action = if self.view == GitView::History {
            Op::GitHistoryPage {
                before: self.before.clone(),
            }
        } else if self.conditional {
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

#[derive(Debug, Clone, serde::Deserialize)]
struct CommitRow {
    id: String,
    date: String,
    author: String,
    subject: String,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct HistoryPage {
    commits: Vec<CommitRow>,
    next: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
struct CommitDetail {
    id: String,
    text: String,
    files: Vec<String>,
}

#[derive(Debug, Clone)]
struct PullRequest {
    url: String,
    title: String,
    state: String,
    reviews: Vec<String>,
    checks: Vec<String>,
    summary: String,
}

#[derive(Default)]
pub struct Panel {
    tab: Tab,
    directory: String,
    path: String,
    files: Vec<FileEntry>,
    preview: Option<OpenFile>,
    recent_files: Vec<String>,
    recent_session: String,
    show_recent: bool,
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
    terminal_names: std::collections::BTreeMap<String, String>,
    terminal_sequence: usize,
    terminal: String,
    screen: String,
    terminal_find: String,
    terminal_find_index: usize,
    terminal_find_reveal: bool,
    terminal_scroll_bottom: bool,
    terminal_grid: Option<Grid>,
    terminal_closed: bool,
    input: String,
    download: String,
    attach: Option<String>,
    can_attach: bool,
    pending_line: Option<(String, usize)>,
    agent: String,
    project: Option<String>,
    worktrees: Vec<WorktreeOption>,
    worktree_selection: usize,
    worktree_title: String,
    worktree_title_auto: String,
    worktrees_requested: bool,
    worktrees_loaded: bool,
    selected_diff_path: Option<String>,
    history_before: Option<String>,
    history_page: Option<HistoryPage>,
    commit_detail: Option<CommitDetail>,
    commit_file_diff: Option<(String, String)>,
    pr_open: bool,
    pr_url: String,
    pr_result: Option<Result<PullRequest, String>>,
    pr_receiver: Option<Receiver<Result<PullRequest, String>>>,
    pub pane: u8,
    dimensions: Size,
    fit: Fit,
    show_more_controls: bool,
    pub tool_expanded: std::collections::BTreeSet<String>,
    pub find_focus: bool,
    pub progress_task: Option<String>,
}
impl Panel {
    // A panel can be parked behind another tab while a different administrator
    // changes its grant. Purge revoked data without losing unrelated drafts.
    pub(crate) fn restrict(&mut self, access: Capabilities) {
        if !access.files {
            self.close(Tab::Files);
            self.directory.clear();
            self.path.clear();
            self.files.clear();
            self.preview = None;
            self.recent_files.clear();
            self.recent_session.clear();
            self.show_recent = false;
            self.edit = None;
            self.find.clear();
            self.hits = None;
            self.download.clear();
            self.attach = None;
            self.pending_line = None;
        }
        if !access.git {
            self.close(Tab::Git);
            self.git = None;
            self.git_view = GitView::Status;
            self.git_argument.clear();
            self.pending_git = None;
            self.history_before = None;
            self.history_page = None;
            self.commit_detail = None;
            self.commit_file_diff = None;
            self.selected_diff_path = None;
            self.pr_receiver = None;
            self.pr_result = None;
            self.pr_open = false;
            self.pr_url.clear();
        }
        if !access.worktree_sessions {
            self.worktrees.clear();
            self.worktree_title.clear();
            self.worktree_title_auto.clear();
            self.worktrees_loaded = false;
            self.worktrees_requested = false;
            self.worktree_selection = 0;
        }
        if !access.terminal {
            self.close(Tab::Terminal);
            self.terminals.clear();
            self.terminal_names.clear();
            self.terminal.clear();
            self.screen.clear();
            self.input.clear();
            self.terminal_grid = None;
            self.terminal_closed = true;
        }
    }

    pub(crate) fn accepts(access: Capabilities, op: &Op) -> bool {
        match op {
            Op::List { .. } | Op::Read { .. } | Op::Find { .. } | Op::Download { .. } => {
                access.files
            }
            Op::Write { .. }
            | Op::CreateFile { .. }
            | Op::Upload { .. }
            | Op::RemoveFile { .. }
            | Op::RestoreFileChange { .. } => access.write_files,
            Op::PreviewTurnFiles { .. }
            | Op::RestoreTurnFiles { .. }
            | Op::RestoreTurnWithConversation { .. } => access.files && access.write_files,
            Op::GitWrite { .. } => access.git_write,
            Op::GitLog
            | Op::GitHistoryPage { .. }
            | Op::GitCommitDetail { .. }
            | Op::GitCommitFileDiff { .. }
            | Op::GitStatus
            | Op::GitDiff { .. }
            | Op::GitBranches
            | Op::ObserveGit { .. }
            | Op::Worktrees => access.git,
            Op::Terminals
            | Op::TerminalScreen { .. }
            | Op::OpenTerminal { .. }
            | Op::CloseTerminal { .. }
            | Op::Input { .. }
            | Op::Resize { .. }
            | Op::ObserveTerminal { .. } => access.terminal,
        }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn activate(&mut self, tab: Tab, session_id: &str) -> Option<Action> {
        let changed = self.tab != tab;
        self.tab = tab;
        if !changed {
            return None;
        }
        self.notice.clear();
        let action = match tab {
            Tab::Chat | Tab::Tasks | Tab::Side | Tab::Artifacts | Tab::Board | Tab::Requests => {
                return None;
            }
            Tab::Files if self.directory.is_empty() => Some(Op::List { path: ".".into() }),
            Tab::Files if self.edit.is_none() && self.preview.is_none() && self.hits.is_none() => {
                Some(Op::List {
                    path: self.directory.clone(),
                })
            }
            Tab::Files | Tab::Git => None,
            Tab::Terminal => Some(Op::Terminals),
        };
        if tab == Tab::Git {
            self.git_view = GitView::Status;
            self.git_generation = self.git_generation.wrapping_add(1);
            self.git = None;
        }
        action.map(|action| {
            Action::Run(Call::Workspace {
                session: session_id.into(),
                action,
            })
        })
    }

    pub fn close(&mut self, tab: Tab) {
        if self.tab == tab {
            self.tab = Tab::Chat;
        }
    }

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
            before: self.history_before.clone(),
            conditional: access.git_updates,
            generation: self.git_generation,
        })
    }
    pub fn receive_git(&mut self, result: Result<String, String>) {
        self.git = Some(result.map(|text| text.lines().map(str::to_owned).collect()));
        if self.git_view == GitView::History {
            match &self.git {
                Some(Ok(lines)) => match serde_json::from_str::<HistoryPage>(&lines.join("\n")) {
                    Ok(page)
                        if page.commits.iter().all(|commit| valid_git_id(&commit.id))
                            && page.next.as_deref().is_none_or(valid_git_id) =>
                    {
                        self.history_page = Some(page)
                    }
                    Err(_) => {
                        self.history_page = None;
                        self.git = Some(Err("提交历史响应格式无效".into()));
                    }
                    _ => {
                        self.history_page = None;
                        self.git = Some(Err("提交历史包含无效的提交 ID".into()));
                    }
                },
                _ => self.history_page = None,
            }
        } else {
            self.history_page = None;
        }
    }
    pub fn receive_preview(&mut self, path: String, preview: Preview) {
        self.remember_file(&path);
        self.path = path;
        self.pending_line = None;
        self.preview = Some(OpenFile::download(preview));
        self.edit = None;
        self.notice.clear();
    }

    fn remember_file(&mut self, path: &str) {
        self.recent_files.retain(|recent| recent != path);
        self.recent_files.insert(0, path.to_owned());
        self.recent_files.truncate(8);
    }

    fn scope_recent_to(&mut self, session: &str) {
        if self.recent_session != session {
            self.recent_files.clear();
            self.recent_session = session.to_owned();
            self.show_recent = false;
        }
    }
    pub fn receive_terminal(&mut self, frame: Frame) {
        if self.terminal != frame.id {
            return;
        }
        if !self.terminal_find.trim().is_empty() {
            self.terminal_find_index = terminal::follow_match(
                &self.screen,
                &frame.text,
                &self.terminal_find,
                self.terminal_find_index,
            );
        }
        self.terminal_grid = Some(frame.size);
        self.screen = frame.text;
        if frame.closed {
            self.terminal_unavailable(&frame.id);
        }
    }
    pub fn terminal_unavailable(&mut self, id: &str) {
        self.terminals.retain(|existing| existing != id);
        self.terminal_names.remove(id);
        if self.terminal == id {
            self.terminal_closed = true;
        }
    }
    /// Terminal ids are opaque hashes, so the selector reads from a client-side
    /// id → name map. Names are assigned once and stay stable for the id.
    fn remember_terminal(&mut self, id: &str, opened: bool) {
        if self.terminal_names.contains_key(id) {
            return;
        }
        self.terminal_sequence += 1;
        let name = if opened {
            terminal_label(self.terminal_sequence, seconds_of_day())
        } else {
            format!("终端 {}", self.terminal_sequence)
        };
        self.terminal_names.insert(id.to_owned(), name);
    }
    fn terminal_options(&self) -> Vec<(String, String)> {
        self.terminals
            .iter()
            .map(|id| {
                let name = self
                    .terminal_names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.chars().take(8).collect());
                (id.clone(), name)
            })
            .collect()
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
            self.git = None;
            self.git_generation = self.git_generation.wrapping_add(1);
            if self.git_view == GitView::History {
                self.history_before = None;
                self.history_page = None;
                self.commit_detail = None;
                self.commit_file_diff = None;
            }
        }
    }
    pub fn receive(&mut self, op: Op, result: Reply) {
        match (op, result) {
            (Op::GitCommitDetail { commit }, Reply::Text(text)) => {
                let detail = serde_json::from_str::<CommitDetail>(&text)
                    .ok()
                    .filter(|detail| {
                        detail.id == commit
                            && valid_git_id(&detail.id)
                            && detail.files.iter().all(|path| valid_git_path(path))
                    });
                self.commit_detail = detail;
                self.commit_file_diff = None;
            }
            (Op::GitCommitFileDiff { commit, path }, Reply::Text(text)) => {
                self.commit_file_diff = valid_git_id(&commit)
                    .then_some(())
                    .filter(|_| valid_git_path(&path))
                    .map(|_| (path, text));
                if self
                    .commit_detail
                    .as_ref()
                    .is_none_or(|detail| detail.id != commit)
                {
                    self.commit_detail = None;
                }
            }
            (Op::List { path }, Reply::Files(items)) => {
                self.directory = path;
                self.files = items;
                self.preview = None;
                self.edit = None;
                self.path.clear();
                self.notice.clear();
                self.hits = None;
                self.find.clear();
                self.pending_line = None;
            }
            (Op::Read { path }, Reply::Text(text)) => {
                self.remember_file(&path);
                let line = self
                    .pending_line
                    .take()
                    .filter(|(p, _)| p == &path)
                    .map(|(_, n)| n);
                self.preview = Some(OpenFile::read(&path, text, line));
                self.path = path;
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
            (Op::GitWrite { .. }, Reply::Approval(approval)) => {
                self.pending_git = Some(approval.id);
                self.notice = "Git 变更请求已提交，等待审批。".into();
            }
            (_, Reply::Approval(_)) => {
                self.edit = None;
                self.notice = "请求已提交，等待审批。完成后刷新以查看更改。".into();
            }
            (_, Reply::Terminals(ids)) => {
                for id in &ids {
                    self.remember_terminal(id, false);
                }
                self.terminals = ids;
            }
            (action, Reply::Terminal(id)) => {
                self.remember_terminal(&id, matches!(action, Op::OpenTerminal { .. }));
                if !self.terminals.contains(&id) {
                    self.terminals.push(id.clone());
                }
                self.terminal = id;
                self.screen.clear();
                self.terminal_find.clear();
                self.terminal_find_index = 0;
                self.terminal_find_reveal = false;
                self.terminal_scroll_bottom = true;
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

    pub fn receive_worktrees(&mut self, items: Vec<WorktreeOption>) {
        self.worktrees = items;
        self.worktree_selection = 0;
        self.worktrees_requested = false;
        self.worktrees_loaded = true;
        follow_worktree_title(
            &mut self.worktree_title,
            &mut self.worktree_title_auto,
            self.worktrees.first(),
        );
    }

    fn selected_worktree(&self) -> Option<&WorktreeOption> {
        self.worktrees.get(self.worktree_selection)
    }

    fn create_selected_worktree(&self) -> Option<Action> {
        let worktree = self.selected_worktree()?;
        let title = worktree_session_title(&self.worktree_title, worktree);
        (!title.is_empty()).then(|| {
            Action::Run(Call::CreateInWorktree {
                title,
                agent: self.agent.clone(),
                project: self.project.clone(),
                worktree: worktree.id.clone(),
            })
        })
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        session: &Session,
        access: Capabilities,
        can_attach: bool,
        ctrl_copy_paste: bool,
    ) -> (bool, Option<Action>) {
        self.can_attach = can_attach;
        self.scope_recent_to(&session.id);
        self.agent.clone_from(&session.agent);
        self.project.clone_from(&session.project);
        self.restrict(access);
        let mut operation = None;
        let mut extra = None;
        if !self.notice.is_empty() {
            ui.text(&self.notice).muted().text_sm().w_fill();
        }
        match self.tab {
            Tab::Chat | Tab::Tasks | Tab::Side | Tab::Artifacts | Tab::Board | Tab::Requests => (),
            Tab::Files => self.files(ui, &session.id, &mut operation, access.write_files),
            Tab::Git => self.git(ui, &session.id, &mut operation, &mut extra, access),
            Tab::Terminal => {
                self.terminal(ui, &session.id, &mut operation, &mut extra, ctrl_copy_paste)
            }
        }
        if let Some(path) = self.attach.take()
            && can_attach
        {
            self.tab = Tab::Chat;
            extra = Some(Action::Collect(
                session.id.clone(),
                super::composer::Source::Workspace(path),
            ));
        }
        if let Some([path]) = ui.file_dialog_result(("upload", self.pane, &session.id))
            && access.write_files
        {
            extra = Some(Action::Upload {
                session: session.id.clone(),
                directory: self.directory.clone(),
                source: path.clone(),
            });
        }
        if let Some([path]) = ui.file_dialog_result(("download", self.pane, &session.id))
            && access.files
            && !self.download.is_empty()
        {
            extra = Some(Action::Download {
                session: session.id.clone(),
                path: self.download.clone(),
                destination: path.clone(),
            });
        }
        (
            self.tab == Tab::Chat,
            extra.or_else(|| {
                operation.map(|action| {
                    Action::Run(Call::Workspace {
                        session: session.id.clone(),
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
                if let Some(name) = conflicting_entry(&self.files, &self.directory, &edit.path) {
                    ui.text(format!(
                        "当前目录已有同名条目“{name}”；提交后仍由 Server 校验。"
                    ))
                    .text_sm()
                    .text_color(t.warning)
                    .w_fill();
                }
            } else {
                ui.text(&edit.path).mono().w_fill().truncate();
            }
            if !write {
                ui.text("此项目已关闭写入权限，你仍可复制当前编辑内容。")
                    .text_sm()
                    .text_color(t.warning)
                    .w_fill();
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
                    .disabled(!write || !changed)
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
            if !self.recent_files.is_empty()
                && ui
                    .button(if self.show_recent {
                        "收起最近文件"
                    } else {
                        "最近文件"
                    })
                    .small()
                    .outline()
                    .icon(I::Clock)
                    .clicked()
            {
                self.show_recent = !self.show_recent;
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
                        ("upload", self.pane, session),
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
                        ("download", self.pane, session),
                        FileDialog::save_file().file_name(name),
                    );
                }
            }
            if let Some(file) = &mut self.preview {
                if file.source.is_some()
                    && file.rendered.is_some()
                    && ui
                        .button(if file.show_source { "预览" } else { "原文" })
                        .small()
                        .outline()
                        .clicked()
                {
                    file.show_source = !file.show_source;
                    file.reveal = file.show_source && file.line.is_some();
                }
                let Some(text) = &file.source else { return };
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
        if self.show_recent {
            ui.row().w_fill().gap(6).children(|ui| {
                ui.text("最近打开").text_sm().muted();
                for path in self.recent_files.iter().take(5) {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    if ui
                        .button(name)
                        .small()
                        .ghost()
                        .icon(I::FileCode)
                        .tooltip(path)
                        .clicked()
                    {
                        *op = Some(preview_action(path.clone()));
                    }
                }
            });
        }
        if let Some(file) = &mut self.preview {
            ui.scroll()
                .fill()
                .bg(t.surface)
                .p(14)
                .rounded(10)
                .children(|ui| {
                    if file.show_source
                        && let Some(source) = &file.source
                    {
                        source_lines(ui, source, file.line, &mut file.reveal);
                        return;
                    }
                    let Some(rendered) = &file.rendered else {
                        return;
                    };
                    match rendered {
                        Preview::Text(text) => source_lines(ui, text, None, &mut file.reveal),
                        Preview::Markdown(document) => document.show(ui),
                        Preview::Table { rows, truncated } => {
                            if *truncated {
                                ui.text("预览最多显示 2,000 行、64 列。切换到原文可查看完整内容。")
                                    .text_sm()
                                    .text_color(t.warning)
                                    .w_fill();
                            }
                            for (index, row) in rows.iter().enumerate() {
                                ui.row().w_fill().gap(1).children(|ui| {
                                    for value in row {
                                        ui.text(value).mono().selectable().w_fill();
                                    }
                                });
                                if index + 1 < rows.len() {
                                    ui.separator();
                                }
                            }
                        }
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
                        Preview::PdfPages(pages) => {
                            ui.column().w_fill().items_center().gap(16).children(|ui| {
                                if pages.len() == 4 {
                                    label(ui, "预览最多显示前 4 页，下载后可查看完整 PDF。");
                                }
                                for (index, (bitmap, width, height)) in pages.iter().enumerate() {
                                    let (w, h) = bitmap.size();
                                    ui.column().w_fill().max_w(w as f32).gap(5).children(|ui| {
                                        label(
                                            ui,
                                            &format!(
                                                "PDF 第 {} 页 · {width} × {height}",
                                                index + 1
                                            ),
                                        );
                                        let scale = (ui.available_width() / w as f32).min(1.);
                                        ui.image(bitmap)
                                            .w(cpui::Sizing::FILL)
                                            .h(h as f32 * scale)
                                            .alt(&self.path);
                                    });
                                }
                            });
                        }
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
                        self.pending_line = hit.line.map(|line| (hit.path.clone(), line as usize));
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
                            ("download", self.pane, session),
                            FileDialog::save_file().file_name(name),
                        );
                    }
                });
            });
    }
    fn git(
        &mut self,
        ui: &mut Ui<'_>,
        session: &str,
        op: &mut Option<Op>,
        extra: &mut Option<Action>,
        access: Capabilities,
    ) {
        if let Some(receiver) = &self.pr_receiver {
            match receiver.try_recv() {
                Ok(result) => {
                    self.pr_result = Some(result);
                    self.pr_receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pr_result = Some(Err("gh 读取任务已中断".into()));
                    self.pr_receiver = None;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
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
            if crate::navigation::popup_select!(ui, ui.select(&mut self.git_view, &modes).w(144))
                .changed()
            {
                self.git = None;
                self.selected_diff_path = None;
                self.history_before = None;
                self.history_page = None;
                self.commit_detail = None;
                self.commit_file_diff = None;
            }
            if icon(ui, "刷新 Git", I::Refresh) {
                self.git = None;
                self.history_page = None;
                self.git_generation = self.git_generation.wrapping_add(1);
                if self.git_view == GitView::History {
                    self.history_before = None;
                    self.commit_detail = None;
                    self.commit_file_diff = None;
                }
            }
            ui.spacer();
            if access.worktree_sessions
                && ui.button("从工作树创建会话").small().outline().clicked()
                && !self.worktrees_requested
            {
                self.worktrees_requested = true;
                self.worktrees.clear();
                self.worktrees_loaded = false;
                self.worktree_title.clear();
                self.worktree_title_auto.clear();
                *extra = Some(Action::Run(Call::WorktreeOptions {
                    agent: self.agent.clone(),
                    project: self.project.clone(),
                }));
            }
            if matches!(self.git_view, GitView::Branches | GitView::History)
                && ui
                    .button(if self.pr_open {
                        "收起 GitHub PR"
                    } else {
                        "读取 GitHub PR"
                    })
                    .small()
                    .outline()
                    .clicked()
            {
                self.pr_open = !self.pr_open;
            }
            if let Some(Ok(lines)) = &self.git
                && !lines.is_empty()
                && icon(ui, "复制 Git 输出", I::Copy)
            {
                ui.copy_text(lines.join("\n"));
            }
        });
        if self.pr_open {
            ui.column()
                .w_fill()
                .p(10)
                .gap(6)
                .bg(t.surface)
                .rounded(8)
                .border(1, t.border)
                .children(|ui| {
                    ui.text("仅在点击读取后连接 GitHub；需要本机安装并登录 gh。只读取 PR 信息。")
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text_input(&mut self.pr_url)
                            .placeholder("https://github.com/owner/repo/pull/123")
                            .w_fill();
                        if ui
                            .button("读取")
                            .primary()
                            .small()
                            .disabled(
                                self.pr_receiver.is_some()
                                    || parse_github_pr_url(&self.pr_url).is_none(),
                            )
                            .clicked()
                        {
                            self.pr_result = None;
                            self.pr_receiver = Some(start_gh_pr(self.pr_url.trim().to_owned()));
                        }
                    });
                    if self.pr_receiver.is_some() {
                        ui.text("正在读取 PR…").text_sm().muted().w_fill();
                    }
                    match &self.pr_result {
                        Some(Ok(pr)) => {
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                ui.text(&pr.title).font_semibold().w_fill();
                                ui.text(&pr.state).text_sm().muted();
                                if icon(ui, "复制 PR 链接", I::Copy) {
                                    ui.copy_text(pr.url.clone());
                                }
                            });
                            ui.text(&pr.url).text_sm().muted().w_fill();
                            ui.text("审核").font_semibold().w_fill();
                            if pr.reviews.is_empty() {
                                ui.text("未返回审核记录").text_sm().muted().w_fill();
                            }
                            for review in &pr.reviews {
                                ui.text(review).text_sm().w_fill();
                            }
                            ui.text("检查").font_semibold().w_fill();
                            if pr.checks.is_empty() {
                                ui.text("未返回状态检查").text_sm().muted().w_fill();
                            }
                            for check in &pr.checks {
                                ui.text(check).text_sm().w_fill();
                            }
                            if !pr.summary.is_empty() {
                                ui.text("摘要").font_semibold().w_fill();
                                ui.text(&pr.summary).selectable().w_fill();
                            }
                        }
                        Some(Err(error)) => {
                            ui.text(error).text_sm().w_fill();
                        }
                        None => (),
                    }
                });
        }
        if self.git_view == GitView::Status
            && let Some(Ok(lines)) = self.git.as_ref()
            && let Some(summary) = git_status_summary(lines)
        {
            ui.row()
                .w_fill()
                .px(10)
                .py(7)
                .gap(8)
                .bg(t.surface)
                .rounded(7)
                .children(|ui| {
                    ui.text(summary).mono().text_sm().muted().w_fill();
                });
        }
        if access.worktree_sessions && (self.worktrees_requested || self.worktrees_loaded) {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                if self.worktrees.is_empty() {
                    ui.text(if self.worktrees_loaded {
                        "没有可用工作树。"
                    } else {
                        "正在读取可用工作树…"
                    })
                    .text_sm()
                    .muted()
                    .w_fill();
                } else {
                    let options: Vec<_> = self
                        .worktrees
                        .iter()
                        .enumerate()
                        .map(|(index, tree)| {
                            (
                                index,
                                format!(
                                    "{}{}",
                                    tree.name,
                                    tree.branch
                                        .as_deref()
                                        .map_or_else(String::new, |b| format!(" · {b}"))
                                ),
                            )
                        })
                        .collect();
                    let _ = crate::navigation::popup_select!(
                        ui,
                        ui.select(&mut self.worktree_selection, &options)
                            .w(180)
                            .small()
                    );
                }
                let selected = self.worktrees.get(self.worktree_selection);
                follow_worktree_title(
                    &mut self.worktree_title,
                    &mut self.worktree_title_auto,
                    selected,
                );
                ui.text_input(&mut self.worktree_title)
                    .placeholder("新会话名称")
                    .w_fill();
                if ui
                    .button("创建会话")
                    .primary()
                    .small()
                    .disabled(self.create_selected_worktree().is_none())
                    .clicked()
                {
                    *extra = self.create_selected_worktree();
                }
            });
        }
        match self.git.clone() {
            None => empty(ui, I::Sync, "正在读取 Git", ""),
            Some(Err(error)) => empty(ui, I::Alert, "无法读取 Git", &error),
            Some(Ok(lines)) if lines.is_empty() => {
                empty(
                    ui,
                    I::GitBranch,
                    "暂无输出",
                    "当前 Git 视图没有变更或记录。",
                );
            }
            Some(Ok(lines)) if self.git_view == GitView::Status => {
                let files = parse_git_status(&lines);
                if files.is_empty() {
                    empty(ui, I::GitBranch, "工作区干净", "当前仓库没有文件变更。");
                } else {
                    ui.list(files.len()).row_height(38).fill().show(|ui, i| {
                        let file = &files[i];
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            let label = format!(
                                "{}{}  {}",
                                if file.staged { "●" } else { "○" },
                                if file.unstaged { "✎" } else { "" },
                                file.path
                            );
                            if ui
                                .button(label)
                                .ghost()
                                .small()
                                .icon(I::FileCode)
                                .w_fill()
                                .clicked()
                            {
                                self.selected_diff_path = Some(file.path.clone());
                                self.git_view = if file.unstaged {
                                    GitView::Changes
                                } else {
                                    GitView::Staged
                                };
                                self.git = None;
                                self.git_generation = self.git_generation.wrapping_add(1);
                            }
                            if access.git_write {
                                if file.unstaged
                                    && ui
                                        .button("暂存")
                                        .small()
                                        .outline()
                                        .disabled(self.pending_git.is_some())
                                        .clicked()
                                    && self.pending_git.is_none()
                                {
                                    *op = Some(Op::GitWrite {
                                        change: GitChange::Stage {
                                            path: file.path.clone(),
                                        },
                                    });
                                }
                                if file.staged
                                    && ui
                                        .button("取消暂存")
                                        .small()
                                        .outline()
                                        .disabled(self.pending_git.is_some())
                                        .clicked()
                                    && self.pending_git.is_none()
                                {
                                    *op = Some(Op::GitWrite {
                                        change: GitChange::Unstage {
                                            path: file.path.clone(),
                                        },
                                    });
                                }
                            }
                        });
                    });
                }
            }
            Some(Ok(lines)) if matches!(self.git_view, GitView::Changes | GitView::Staged) => {
                let sections = diff_sections(&lines);
                for (path, content) in sections {
                    let selected = self
                        .selected_diff_path
                        .as_deref()
                        .is_none_or(|selected| path == selected || path.ends_with(selected));
                    if !selected {
                        continue;
                    }
                    if ui
                        .button(&path)
                        .small()
                        .ghost()
                        .icon(I::FileCode)
                        .w_fill()
                        .clicked()
                    {
                        self.selected_diff_path = Some(path.clone());
                    }
                    ui.list(content.len())
                        .estimated_row_height(22)
                        .fill()
                        .show(|ui, i| diff_line(ui, &content[i]));
                }
            }
            Some(Ok(_lines)) if self.git_view == GitView::History => {
                if let Some(detail) = self.commit_detail.clone() {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if ui.button("返回提交历史").small().outline().clicked() {
                            self.commit_detail = None;
                            self.commit_file_diff = None;
                        }
                        ui.text(&detail.id).mono().text_sm().muted().w_fill();
                    });
                    if let Some((path, diff)) = &self.commit_file_diff {
                        ui.text(path).font_semibold().w_fill();
                        let lines: Vec<_> = diff.lines().map(str::to_owned).collect();
                        ui.list(lines.len())
                            .estimated_row_height(22)
                            .fill()
                            .show(|ui, i| diff_line(ui, &lines[i]));
                    } else {
                        ui.text(&detail.text).mono().selectable().w_fill();
                        ui.text("提交文件").font_semibold().w_fill();
                        for path in &detail.files {
                            if ui
                                .button(format!("查看差异 · {path}"))
                                .small()
                                .ghost()
                                .icon(I::FileCode)
                                .w_fill()
                                .clicked()
                            {
                                *extra = Some(Action::Run(Call::Workspace {
                                    session: session.to_owned(),
                                    action: Op::GitCommitFileDiff {
                                        commit: detail.id.clone(),
                                        path: path.clone(),
                                    },
                                }));
                            }
                        }
                    }
                } else if let Some(page) = &self.history_page {
                    for commit in &page.commits {
                        if ui
                            .button(format!(
                                "{}  {}",
                                commit.id.chars().take(12).collect::<String>(),
                                commit.subject
                            ))
                            .small()
                            .ghost()
                            .w_fill()
                            .clicked()
                        {
                            self.commit_detail = None;
                            self.commit_file_diff = None;
                            *extra = Some(Action::Run(Call::Workspace {
                                session: session.to_owned(),
                                action: Op::GitCommitDetail {
                                    commit: commit.id.clone(),
                                },
                            }));
                        }
                        ui.text(format!("{}  ·  {}", commit.date, commit.author))
                            .text_sm()
                            .muted()
                            .w_fill();
                    }
                    if let Some(next) = &page.next
                        && ui.button("更早提交").small().outline().clicked()
                    {
                        self.history_before = Some(next.clone());
                        self.history_page = None;
                        self.git = None;
                        self.git_generation = self.git_generation.wrapping_add(1);
                    }
                }
            }
            Some(Ok(lines)) => {
                ui.list(lines.len())
                    .estimated_row_height(22)
                    .fill()
                    .show(|ui, i| diff_line(ui, &lines[i]));
            }
        }
        if access.git_write {
            let git_pending = self.pending_git.is_some();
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
                        if crate::navigation::popup_select!(
                            ui,
                            ui.select(
                                &mut self.git_button,
                                &choices[..if access.worktrees { 7 } else { 5 }],
                            )
                            .w(124)
                        )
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
                            .disabled(git_pending || self.git_argument.trim().is_empty())
                            .clicked()
                            && !git_pending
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
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        if ui
                            .button("推送当前分支")
                            .small()
                            .outline()
                            .disabled(git_pending)
                            .clicked()
                            && !git_pending
                        {
                            *op = Some(Op::GitWrite {
                                change: GitChange::Push,
                            });
                        }
                        if git_pending {
                            ui.text("等待审批…").text_sm().muted().w_fill();
                        } else {
                            ui.text("仅推送当前分支已配置的 upstream。")
                                .text_sm()
                                .muted()
                                .w_fill();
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
        ctrl_copy_paste: bool,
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
                let options = self.terminal_options();
                if crate::navigation::popup_select!(ui, ui.select(&mut selected, &options).w(124))
                    .changed()
                {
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
            if !self.screen.is_empty() && icon(ui, "复制终端输出", I::Copy) {
                ui.copy_text(self.screen.clone());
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
        let changed = ui
            .text_input(&mut self.terminal_find)
            .w_fill()
            .icon(I::Search)
            .clearable()
            .placeholder("在当前终端屏幕中查找")
            .changed();
        if !self.terminal_find.is_empty() && ui.button("清除查找").small().outline().clicked() {
            self.terminal_find.clear();
            self.terminal_find_index = 0;
            self.terminal_find_reveal = false;
            self.terminal_scroll_bottom = true;
        }
        let hits = terminal::matching_lines(&self.screen, &self.terminal_find);
        if changed {
            self.terminal_find_index = 0;
            self.terminal_find_reveal = !hits.is_empty();
            self.terminal_scroll_bottom = self.terminal_find.trim().is_empty();
        }
        self.terminal_find_index = self.terminal_find_index.min(hits.len().saturating_sub(1));
        if !self.terminal_find.trim().is_empty() {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(if hits.is_empty() {
                    "没有匹配行".to_owned()
                } else {
                    format!("{} / {} 行", self.terminal_find_index + 1, hits.len())
                })
                .text_sm()
                .muted()
                .w_fill();
                if ui
                    .button("上一个")
                    .small()
                    .outline()
                    .disabled(hits.is_empty())
                    .clicked()
                {
                    self.terminal_find_index = if self.terminal_find_index == 0 {
                        hits.len().saturating_sub(1)
                    } else {
                        self.terminal_find_index - 1
                    };
                    self.terminal_find_reveal = true;
                }
                if ui
                    .button("下一个")
                    .small()
                    .outline()
                    .disabled(hits.is_empty())
                    .clicked()
                {
                    self.terminal_find_index = (self.terminal_find_index + 1) % hits.len().max(1);
                    self.terminal_find_reveal = true;
                }
            });
        }
        let selected_line = hits.get(self.terminal_find_index).copied();
        let reveal = std::mem::take(&mut self.terminal_find_reveal);
        let scroll_bottom = std::mem::take(&mut self.terminal_scroll_bottom)
            && self.terminal_find.trim().is_empty();
        let lines: Vec<_> = self.screen.lines().collect();
        let list = ui
            .list(lines.len())
            .estimated_row_height(terminal::LINE_HEIGHT as f32)
            .fill()
            .scrollbar_gutter();
        let list = if self.terminal_find.trim().is_empty() {
            list.stick_to_end()
        } else {
            list
        };
        let area = list.show(|ui, i| {
            let matching = hits.contains(&i);
            let active = selected_line == Some(i);
            let hit_bg = cpui::Color::hex(0x4d3c16);
            let hit_fg = cpui::Color::hex(0xffdf8c);
            let active_bg = cpui::Color::hex(0x2458a6);
            let active_fg = cpui::Color::hex(0xffffff);
            ui.row()
                .w_fill()
                .px(terminal::PADDING)
                .bg(if active {
                    active_bg
                } else if matching {
                    hit_bg
                } else {
                    cpui::Color::hex(0x101827)
                })
                .children(|ui| {
                    ui.text(lines[i])
                        .mono()
                        .text_size(terminal::FONT_SIZE)
                        .line_height(terminal::LINE_HEIGHT)
                        .text_color(if active {
                            active_fg
                        } else if matching {
                            hit_fg
                        } else {
                            cpui::Color::hex(0xbde9df)
                        })
                        .selectable()
                        .w_fill();
                });
        });
        if reveal && let Some(row) = selected_line {
            ui.scroll_to_row(&area, row);
        } else if scroll_bottom && !lines.is_empty() {
            ui.scroll_to_row(&area, lines.len() - 1);
        }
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
            if crate::navigation::popup_select!(
                ui,
                ui.select(&mut self.dimensions, &Size::OPTIONS)
                    .w(106)
                    .small()
            )
            .changed()
            {
                self.fit = Fit::default();
                *op = self.dimensions.fixed().map(resize);
            }
            ui.spacer();
            if let Some(size) = self.terminal_grid {
                label(ui, &format!("{} × {}", size.cols, size.rows));
            }
        });
        for row in terminal::CONTROL_KEYS[..8].chunks(4) {
            ui.row().w_fill().gap(4).children(|ui| {
                for (key, data) in row {
                    if ui.button(*key).small().ghost().clicked() {
                        *op = Some(Op::Input {
                            id: id.clone(),
                            data: (*data).into(),
                        });
                    }
                }
            });
        }
        if ui
            .button(if self.show_more_controls {
                "收起按键"
            } else {
                "更多按键"
            })
            .small()
            .ghost()
            .clicked()
        {
            self.show_more_controls = !self.show_more_controls;
        }
        if self.show_more_controls {
            for row in terminal::CONTROL_KEYS[8..].chunks(4) {
                ui.row().w_fill().gap(4).children(|ui| {
                    for (key, data) in row {
                        if ui.button(*key).small().ghost().clicked() {
                            *op = Some(Op::Input {
                                id: id.clone(),
                                data: (*data).into(),
                            });
                        }
                    }
                });
            }
        }
        let mut input_focused = false;
        ui.row().gap(6).w_fill().children(|ui| {
            let input = ui
                .text_input(&mut self.input)
                .mono()
                .icon(I::Prompt)
                .w_fill()
                .placeholder("输入命令")
                .response();
            input_focused = input.focused();
            let send = input.submitted();
            if ui.button("执行").primary().clicked() || send {
                *op = Some(Op::Input {
                    id: id.clone(),
                    data: format!("{}\r", std::mem::take(&mut self.input)),
                });
            }
        });
        let ctrl_v = ui
            .input()
            .shortcuts
            .iter()
            .any(|shortcut| terminal::is_ctrl_chord(shortcut, 'v'));
        let clipboard = if ctrl_copy_paste && ctrl_v && !input_focused {
            ui.clipboard_text()
        } else {
            None
        };
        if let Some(text) =
            terminal::ctrl_paste_text(ctrl_copy_paste, input_focused, ctrl_v, clipboard)
        {
            *op = Some(Op::Input {
                id: id.clone(),
                data: text,
            });
        }
        if self.dimensions == Size::Fit
            && op.is_none()
            && extra.is_none()
            && let Some(size) = self.fit.resize(ui, area.rect())
        {
            *op = Some(resize(size));
        }
    }
}

fn valid_git_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_git_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains(['\\', '\0'])
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

fn parse_github_pr_url(url: &str) -> Option<(String, u64)> {
    let mut parts = url.strip_prefix("https://github.com/")?.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let pull = parts.next()?;
    let number = parts.next()?;
    let valid_owner = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !owner.starts_with('-')
        && !owner.ends_with('-');
    let valid_repo = !repo.is_empty()
        && repo.len() <= 100
        && repo
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !repo.starts_with('.')
        && !repo.ends_with(['.', '-']);
    if !valid_owner
        || !valid_repo
        || pull != "pull"
        || number.is_empty()
        || !number.bytes().all(|byte| byte.is_ascii_digit())
        || (number.len() > 1 && number.starts_with('0'))
        || parts.next().is_some()
    {
        return None;
    }
    let number = number.parse::<u64>().ok().filter(|number| *number > 0)?;
    Some((format!("{owner}/{repo}"), number))
}

fn run_gh_pr(gh: &Path, url: &str) -> Result<PullRequest, String> {
    let (repository, number) = parse_github_pr_url(url)
        .ok_or_else(|| "请输入格式为 https://github.com/owner/repo/pull/数字 的链接".to_owned())?;
    let repository_arg = format!("github.com/{repository}");
    let number_arg = number.to_string();
    let mut child = Command::new(gh)
        .args([
            "pr",
            "view",
            number_arg.as_str(),
            "--repo",
            repository_arg.as_str(),
            "--json",
            "number,title,state,url,author,headRefName,baseRefName,body,reviews,statusCheckRollup",
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("PAGER", "cat")
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GH_HOST")
        .env_remove("GH_ENTERPRISE_HOST")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动本机 gh。请安装 GitHub CLI 并登录后重试。".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取 gh 输出".to_owned())?;
    const OUTPUT_LIMIT: u64 = 256 * 1024;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stdout = stdout.take(OUTPUT_LIMIT + 1);
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader
                    .join()
                    .map_err(|_| "gh 输出读取失败".to_owned())?
                    .map_err(|_| "gh 输出读取失败".to_owned())?;
                if bytes.len() as u64 > OUTPUT_LIMIT {
                    return Err("GitHub PR 信息超过 256 KiB 限制".into());
                }
                if !status.success() {
                    return Err(
                        "读取 PR 失败。请检查 PR 链接、本机 gh 登录状态和仓库访问权限。".into(),
                    );
                }
                let value: serde_json::Value = serde_json::from_slice(&bytes)
                    .map_err(|_| "gh 返回的数据格式无效".to_owned())?;
                let short = |value: &str, limit: usize| value.chars().take(limit).collect();
                let title = value["title"].as_str().unwrap_or("(无标题)");
                let state = value["state"].as_str().unwrap_or("未知");
                let body = value["body"].as_str().unwrap_or("").trim();
                let reviews = value["reviews"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(50)
                    .map(|review| {
                        let author = review["author"]["login"].as_str().unwrap_or("未知审核者");
                        let state = review["state"].as_str().unwrap_or("未知状态");
                        format!("{} · {}", short(author, 80), short(state, 80))
                    })
                    .collect();
                let checks = value["statusCheckRollup"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(100)
                    .map(|check| {
                        let name = check["name"]
                            .as_str()
                            .or_else(|| check["context"].as_str())
                            .unwrap_or("检查");
                        let state = check["conclusion"]
                            .as_str()
                            .or_else(|| check["state"].as_str())
                            .or_else(|| check["status"].as_str())
                            .unwrap_or("未知状态");
                        format!("{} · {}", short(name, 100), short(state, 80))
                    })
                    .collect();
                let pr_url = value["url"].as_str().unwrap_or(url);
                if parse_github_pr_url(pr_url) != Some((repository.clone(), number)) {
                    return Err("gh 返回了无效的 PR 链接".into());
                }
                return Ok(PullRequest {
                    url: pr_url.to_owned(),
                    title: short(title, 300),
                    state: short(state, 80),
                    reviews,
                    checks,
                    summary: short(body, 4000),
                });
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("读取 GitHub PR 超时（15 秒）".into());
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("无法读取 gh 进程状态".into());
            }
        }
    }
}

fn start_gh_pr(url: String) -> Receiver<Result<PullRequest, String>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run_gh_pr(Path::new("gh"), &url);
        let _ = sender.send(result);
    });
    receiver
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod inferred_fields {
    use super::*;

    fn worktree(id: &str, name: &str, branch: Option<&str>) -> WorktreeOption {
        WorktreeOption {
            id: id.into(),
            name: name.into(),
            branch: branch.map(str::to_owned),
        }
    }

    #[test]
    fn worktree_session_titles_default_to_the_selected_worktree() {
        let named = worktree("a", "review", Some("feature/review"));
        assert_eq!(worktree_default_title(&named), "review");
        assert_eq!(worktree_session_title("", &named), "review");
        assert_eq!(worktree_session_title("   ", &named), "review");
        assert_eq!(
            worktree_session_title("  My session  ", &named),
            "My session"
        );
        let unnamed = worktree("b", "  ", Some("main"));
        assert_eq!(worktree_default_title(&unnamed), "main");
        assert_eq!(worktree_session_title("", &unnamed), "main");
        let bare = worktree("c", "", None);
        assert_eq!(worktree_default_title(&bare), "");
        assert_eq!(worktree_session_title("", &bare), "");
    }

    #[test]
    fn worktree_title_follows_the_selection_until_the_user_types_one() {
        let review = worktree("a", "review", None);
        let hotfix = worktree("b", "hotfix", None);
        let (mut title, mut auto) = (String::new(), String::new());
        follow_worktree_title(&mut title, &mut auto, Some(&review));
        assert_eq!(title, "review");
        follow_worktree_title(&mut title, &mut auto, Some(&hotfix));
        assert_eq!(title, "hotfix");
        title.push_str(" · custom");
        follow_worktree_title(&mut title, &mut auto, Some(&review));
        assert_eq!(title, "hotfix · custom");
        title.clear();
        follow_worktree_title(&mut title, &mut auto, Some(&review));
        assert_eq!(title, "review");
        follow_worktree_title(&mut title, &mut auto, None);
        assert_eq!(title, "review");
    }

    #[test]
    fn an_empty_worktree_title_creates_a_session_but_a_missing_selection_does_not() {
        let mut panel = Panel {
            agent: "rust".into(),
            project: Some("aster".into()),
            ..Default::default()
        };
        assert!(panel.create_selected_worktree().is_none());
        panel.receive_worktrees(vec![worktree(&"f".repeat(64), "review", Some("review"))]);
        assert_eq!(panel.worktree_title, "review");
        panel.worktree_title.clear();
        assert!(matches!(
            panel.create_selected_worktree(),
            Some(Action::Run(Call::CreateInWorktree {
                title,
                agent,
                project,
                worktree,
            })) if title == "review"
                && agent == "rust"
                && project == Some("aster".into())
                && worktree == "f".repeat(64)
        ));
        panel.worktree_selection = 9;
        assert!(panel.create_selected_worktree().is_none());
    }

    #[test]
    fn new_file_paths_warn_about_entries_already_listed_in_the_directory() {
        let files = [
            FileEntry {
                name: "notes.md".into(),
                directory: false,
            },
            FileEntry {
                name: "src".into(),
                directory: true,
            },
        ];
        assert_eq!(
            conflicting_entry(&files, "docs", "docs/notes.md"),
            Some("notes.md")
        );
        assert_eq!(conflicting_entry(&files, "docs", "docs/src"), Some("src"));
        assert_eq!(conflicting_entry(&files, "docs", "docs/other.md"), None);
        assert_eq!(conflicting_entry(&files, "docs", "docs/src/main.rs"), None);
        assert_eq!(conflicting_entry(&files, "docs", "docs/"), None);
        assert_eq!(conflicting_entry(&files, "docs", "notes.md"), None);
        assert_eq!(
            conflicting_entry(&files, ".", "./notes.md"),
            Some("notes.md")
        );
    }

    #[derive(Default)]
    struct NewFileHarness {
        panel: Panel,
        action: Option<Op>,
        write: bool,
    }

    impl cpui::App for NewFileHarness {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.panel
                .files(ui, "session", &mut self.action, self.write);
        }
    }

    #[test]
    fn creating_a_file_warns_about_a_duplicate_without_blocking_the_request() {
        use cpui_test::{Harness, Role, Setup};
        let mut app = NewFileHarness {
            write: true,
            ..Default::default()
        };
        app.panel.directory = "docs".into();
        app.panel.files = vec![FileEntry {
            name: "notes.md".into(),
            directory: false,
        }];
        app.panel.edit = Some(Edit {
            path: "docs/notes.md".into(),
            original: None,
            draft: String::new(),
        });
        let window = Harness::with(Setup::new().size(480, 360), app);
        assert!(
            window
                .find(
                    Role::Label,
                    "当前目录已有同名条目“notes.md”；提交后仍由 Server 校验。"
                )
                .is_some()
        );
        assert!(window.find(Role::Button, "请求保存").is_some());
    }

    #[test]
    fn terminal_selector_shows_readable_names_instead_of_raw_ids() {
        let mut panel = Panel::default();
        panel.receive(
            Op::Terminals,
            Reply::Terminals(vec!["abcdef0123456789".into()]),
        );
        panel.receive(
            Op::OpenTerminal { rows: 24, cols: 80 },
            Reply::Terminal("fedcba9876543210".into()),
        );
        let options = panel.terminal_options();
        assert_eq!(
            options[0],
            ("abcdef0123456789".to_owned(), "终端 1".to_owned())
        );
        assert!(
            options[1].1.starts_with("终端 2 · "),
            "unexpected name {}",
            options[1].1
        );
        assert!(
            options
                .iter()
                .all(|(id, name)| name != &id.chars().take(8).collect::<String>())
        );

        panel.receive(
            Op::Terminals,
            Reply::Terminals(vec!["abcdef0123456789".into(), "fedcba9876543210".into()]),
        );
        assert_eq!(panel.terminal_options(), options);

        panel.terminal_unavailable("abcdef0123456789");
        assert_eq!(panel.terminal_options().len(), 1);
        assert!(!panel.terminal_names.contains_key("abcdef0123456789"));
    }

    #[test]
    fn terminal_labels_pair_the_ordinal_with_the_open_time() {
        assert_eq!(terminal_label(3, 14 * 3600 + 5 * 60), "终端 3 · 14:05");
        assert_eq!(terminal_label(1, 0), "终端 1 · 00:00");
        assert_eq!(terminal_label(2, 23 * 3600 + 59 * 60), "终端 2 · 23:59");
    }
}
