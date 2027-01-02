//! Draft context is local to one host, pane and session, never persisted to settings.
mod controls;
mod library;
pub(crate) mod model_icons;
mod models;
pub use models::Discovery;
mod progress;
mod questions;
mod stash;
#[cfg(test)]
pub(crate) use stash::StashOutcome;
mod steering;
pub(super) use questions::receipts as question_receipts;
pub(super) use steering::receipts;
mod tray;
use super::*;

pub const NEW_SESSION: &str = "new-session-draft";
pub(crate) const DRAFT_TARGET_CHANGED_HINT: &str =
    "已切换项目或 Agent，已清除原项目记忆引用；全局记忆仍保留。";
use anyhow::{Result, ensure};
use aster_protocol::{
    AttachmentInput, MAX_ATTACHMENTS, MAX_FILE_BYTES, MAX_MEMORIES, MAX_TEXT_BYTES, Memory,
    MemoryAction as M, MemoryScope as Scope, WorkspaceAction as Op,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Bitmap, FileDialog};
use std::path::PathBuf;

pub enum Source {
    Local(Vec<PathBuf>),
    Workspace(String),
    Screenshot(Vec<u8>),
}
#[derive(Clone)]
pub struct File {
    input: AttachmentInput,
    size: usize,
    image: Option<Bitmap>,
    excerpt: String,
}
#[derive(Clone, Default)]
struct Basket {
    files: Vec<File>,
    notes: Vec<Memory>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemoryTarget {
    Session(String),
    Draft {
        agent: String,
        project: Option<String>,
    },
}
impl MemoryTarget {
    pub(super) fn key(&self) -> &str {
        match self {
            Self::Session(session) => session,
            Self::Draft { .. } => NEW_SESSION,
        }
    }
    pub(super) fn is_draft(&self) -> bool {
        matches!(self, Self::Draft { .. })
    }
    fn call(&self, action: M) -> Call {
        match self {
            Self::Session(session) => Call::Memory {
                session: session.clone(),
                action,
            },
            Self::Draft { agent, project } => Call::DraftMemory {
                agent: agent.clone(),
                project: project.clone(),
                action,
            },
        }
    }
    pub(crate) fn from_call(call: &Call) -> Option<Self> {
        match call {
            Call::Memory { session, .. } => Some(Self::Session(session.clone())),
            Call::DraftMemory { agent, project, .. } => Some(Self::Draft {
                agent: agent.clone(),
                project: project.clone(),
            }),
            _ => None,
        }
    }
}
#[derive(Default)]
pub struct Composer {
    pub pane: u8,
    inspecting: Option<String>,
    questions: questions::Questions,
    pub input: Option<cpui::Response>,
    drafts: BTreeMap<String, Basket>,
    instructions: BTreeMap<String, (u64, Call)>,
    stashes: BTreeMap<String, stash::Scope>,
    submissions: BTreeMap<String, u64>,
    library: library::Library,
    draft_target: Option<MemoryTarget>,
    models: models::Picker,
    download: Option<(Call, String)>,
    pub compose_workflow: bool,
    pub selected_workflow: Option<String>,
    pub launch_workflow: Option<String>,
    pub project_filter: String,
    pub model_filter: String,
}

impl Basket {
    fn matches(&self, task: &Task) -> bool {
        self.files
            .iter()
            .map(|f| (&f.input.name, &f.input.sha256))
            .eq(task.files.iter().map(|f| (&f.name, &f.sha256)))
            && self
                .notes
                .iter()
                .map(Memory::reference)
                .eq(task.memories.iter().cloned())
    }
    fn same_context(
        &self,
        files: &[AttachmentInput],
        memories: &[aster_protocol::MemoryRef],
    ) -> bool {
        files
            .iter()
            .map(|f| (&f.name, &f.sha256))
            .eq(self.files.iter().map(|f| (&f.input.name, &f.input.sha256)))
            && memories
                .iter()
                .cloned()
                .eq(self.notes.iter().map(Memory::reference))
    }
    fn full(&self) -> bool {
        !self.files.is_empty() || !self.notes.is_empty()
    }
}
impl Composer {
    pub fn any_drafts(&self) -> bool {
        self.drafts.values().any(Basket::full) || !self.instructions.is_empty()
    }
    pub fn has_context(&self, session: &str) -> bool {
        self.drafts.get(session).is_some_and(Basket::full)
    }
    pub fn context_count(&self, session: &str) -> usize {
        self.drafts
            .get(session)
            .map_or(0, |basket| basket.files.len() + basket.notes.len())
    }
    pub fn take_launch_workflow(&mut self) -> Option<String> {
        self.launch_workflow.take()
    }

    pub fn move_new_draft(&mut self, session: &str) {
        self.models.move_new_draft(session);
        if let Some(draft) = self.drafts.remove(NEW_SESSION) {
            self.drafts.insert(session.to_owned(), draft);
        }
        if let Some(stash) = self.stashes.remove(NEW_SESSION) {
            self.stashes.insert(session.to_owned(), stash);
        }
    }

    pub fn switch(&mut self) {
        self.questions.opened = None;
        self.inspecting = None;
        self.input = None;
        self.library = Default::default();
        self.download = None;
        self.project_filter.clear();
        self.model_filter.clear();
    }
    pub fn stage(&mut self, session: &str, files: Vec<File>) -> Result<(), String> {
        let entry = self.drafts.entry(session.to_owned()).or_default();
        let mut sizes = (0, 0);
        if entry.files.len() + files.len() > MAX_ATTACHMENTS {
            return Err("一次最多添加 8 个文件。".into());
        }
        for file in entry.files.iter().chain(files.iter()) {
            sizes.0 += file.size;
            if file.image.is_none() {
                sizes.1 += file.size;
            }
        }
        if sizes.0 > MAX_FILE_BYTES || sizes.1 > MAX_TEXT_BYTES {
            return Err("附件总计上限 4 MiB，其中文本最多 256 KiB。".into());
        }
        for file in files {
            if !entry
                .files
                .iter()
                .any(|f| f.input.name == file.input.name && f.input.sha256 == file.input.sha256)
            {
                entry.files.push(file);
            }
        }
        Ok(())
    }
    pub fn sent(&mut self, task: &Task) -> bool {
        let fresh = self.consume_submission(&task.id, &task.session);
        if fresh
            && self
                .drafts
                .get(&task.session)
                .is_some_and(|b| b.matches(task))
        {
            self.drafts.remove(&task.session);
        }
        fresh
    }
    pub fn submission(&mut self, session: String, prompt: &str, pending: Option<&Call>) -> Call {
        let pending = pending
            .filter(|call| submission_scope(call).is_some_and(|(scope, _)| scope == session));
        let options = self.models.submission_options(&session);
        let call = if options != aster_protocol::TurnOptions::default() {
            let empty = Basket::default();
            let data = self.drafts.get(&session).unwrap_or(&empty);
            if let Some(
                call @ Call::SubmitWithOptions {
                    session: s,
                    prompt: p,
                    options: old,
                    files,
                    memories,
                    ..
                },
            ) = pending
                && s == &session
                && p == prompt
                && old == &options
                && data.same_context(files, memories)
            {
                call.clone()
            } else {
                Call::SubmitWithOptions {
                    session: session.clone(),
                    id: Uuid::new_v4().to_string(),
                    prompt: prompt.into(),
                    files: data.files.iter().map(|f| f.input.clone()).collect(),
                    memories: data.notes.iter().map(Memory::reference).collect(),
                    options,
                }
            }
        } else if let Some(data) = self.drafts.get(&session).filter(|b| b.full()) {
            if let Some(
                call @ Call::Compose {
                    session: s,
                    prompt: p,
                    files,
                    memories,
                    ..
                },
            ) = pending
                && s == &session
                && p == prompt
                && data.same_context(files, memories)
            {
                call.clone()
            } else {
                Call::Compose {
                    session: session.clone(),
                    id: Uuid::new_v4().to_string(),
                    prompt: prompt.into(),
                    files: data.files.iter().map(|f| f.input.clone()).collect(),
                    memories: data.notes.iter().map(Memory::reference).collect(),
                }
            }
        } else if let Some(
            call @ Call::Submit {
                session: s,
                prompt: p,
                ..
            },
        ) = pending
            && s == &session
            && p == prompt
        {
            call.clone()
        } else {
            Call::Submit {
                session: session.clone(),
                id: Uuid::new_v4().to_string(),
                prompt: prompt.into(),
            }
        };
        if let Some((scope, id)) = submission_scope(&call) {
            self.record_submission(scope, id);
        }
        call
    }
}

pub(crate) fn call_id(call: &Call) -> Option<&str> {
    match call {
        Call::Submit { id, .. }
        | Call::Compose { id, .. }
        | Call::SubmitWithOptions { id, .. }
        | Call::Steer { id, .. } => Some(id),
        _ => None,
    }
}

fn submission_scope(call: &Call) -> Option<(&str, &str)> {
    match call {
        Call::Submit { session, id, .. }
        | Call::Compose { session, id, .. }
        | Call::SubmitWithOptions { session, id, .. } => Some((session, id)),
        _ => None,
    }
}

fn load(paths: Vec<PathBuf>) -> Result<Vec<AttachmentInput>> {
    use std::io::Read;
    ensure!(paths.len() <= MAX_ATTACHMENTS, "一次最多 8 个附件。");
    let mut files = Vec::new();
    let mut budget = MAX_FILE_BYTES;
    for path in paths {
        ensure!(path.is_file(), "请选择常规文件。");
        let mut bytes = Vec::new();
        std::fs::File::open(&path)?
            .take(budget as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= budget,
            "请选择非空文件，总计最多 4 MiB。"
        );
        budget -= bytes.len();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("需要 UTF-8 文件名。"))?;
        files.push(aster_context::prepare(name.into(), &bytes)?);
    }
    Ok(files)
}

fn validate(files: Vec<AttachmentInput>) -> Result<Vec<File>> {
    let checked = aster_context::check(files.clone())
        .map_err(|_| anyhow::anyhow!("支持 UTF-8 文本、PNG 和 JPEG。请检查内容与大小。"))?;
    files
        .into_iter()
        .zip(checked)
        .map(|(input, checked)| {
            let (image, excerpt) = if checked.info.mime == "text/plain" {
                (
                    None,
                    std::str::from_utf8(&checked.data)?
                        .chars()
                        .take(2400)
                        .collect(),
                )
            } else {
                let thumbnail = image::load_from_memory(&checked.data)?
                    .thumbnail(480, 300)
                    .into_rgba8();
                let image =
                    Bitmap::from_rgba(thumbnail.width(), thumbnail.height(), thumbnail.into_raw())
                        .ok_or_else(|| anyhow::anyhow!("无法生成缩略图"))?;
                (Some(image), String::new())
            };
            Ok(File {
                input,
                size: checked.data.len(),
                image,
                excerpt,
            })
        })
        .collect()
}

pub async fn collect(host: &Host, session: String, source: Source) -> Result<Update> {
    let files = match source {
        Source::Local(paths) => {
            tokio::task::spawn_blocking(move || validate(load(paths)?)).await??
        }
        Source::Screenshot(data) => {
            tokio::task::spawn_blocking(move || {
                validate(vec![aster_context::prepare(
                    format!("browser-{}.jpg", Uuid::new_v4().simple()),
                    &data,
                )?])
            })
            .await??
        }
        Source::Workspace(path) => {
            let name = path.rsplit('/').next().unwrap_or_default().to_owned();
            let Reply::Download { base64, sha256 } = host
                .call(Call::Workspace {
                    session: session.clone(),
                    action: Op::Download { path },
                })
                .await?
            else {
                anyhow::bail!("无法读取项目文件")
            };
            tokio::task::spawn_blocking(move || {
                validate(vec![AttachmentInput {
                    name,
                    base64,
                    sha256,
                }])
            })
            .await??
        }
    };
    Ok(Update::Files(session, files))
}
pub async fn save(host: &Host, call: Call, dest: PathBuf, expected: String) -> Result<Update> {
    let Reply::Download { base64, sha256 } = host.call(call).await? else {
        anyhow::bail!("无法下载附件")
    };
    let bytes = STANDARD.decode(base64)?;
    ensure!(
        sha256 == expected && aster_context::digest(&bytes) == expected,
        "附件校验失败。"
    );
    tokio::fs::write(dest, bytes).await?;
    Ok(Update::Success("附件已校验并保存。".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attachment_scope_retry_and_integrity() {
        let image = aster_context::prepare(
            "image.png".into(),
            include_bytes!("../../../../resources/128.png"),
        )
        .unwrap();
        let text = aster_context::prepare("notes.txt".into(), b"notes").unwrap();
        let mut c = Composer::default();
        let files = validate(vec![image, text.clone()]).unwrap();
        assert!(files[0].image.is_some());
        assert_eq!(files[1].excerpt, "notes");
        c.stage("a", files).unwrap();
        let first = c.submission("a".into(), "first", None);
        let retry = c.submission("a".into(), "first", Some(&first));
        assert!(matches!(
            c.submission("b".into(), "first", Some(&first)),
            Call::Submit { .. }
        ));
        let (Call::Compose { id: a, files, .. }, Call::Compose { id: b, .. }) = (first, retry)
        else {
            panic!()
        };
        assert_eq!(a, b);
        assert_eq!(files.len(), 2);
        let mut corrupt = text;
        corrupt.base64 = STANDARD.encode("other");
        assert!(validate(vec![corrupt]).is_err());
    }

    #[test]
    fn new_session_attachments_follow_the_created_session() {
        let text = aster_context::prepare("notes.txt".into(), b"notes").unwrap();
        let mut composer = Composer::default();
        composer
            .stage(NEW_SESSION, validate(vec![text]).unwrap())
            .unwrap();
        composer.move_new_draft("created-session");
        let call = composer.submission("created-session".into(), "summarize", None);
        assert!(matches!(
            call,
            Call::Compose { session, files, .. }
                if session == "created-session" && files.len() == 1
        ));
        assert!(!composer.drafts.contains_key(NEW_SESSION));
    }

    #[test]
    fn memory_target_preserves_original_call_scope() {
        let list = M::List {
            query: String::new(),
            deleted: false,
        };
        assert_eq!(
            MemoryTarget::from_call(&Call::DraftMemory {
                agent: "cli".into(),
                project: Some("north".into()),
                action: list.clone(),
            }),
            Some(MemoryTarget::Draft {
                agent: "cli".into(),
                project: Some("north".into()),
            })
        );
        assert_eq!(
            MemoryTarget::from_call(&Call::Memory {
                session: "notes".into(),
                action: list,
            }),
            Some(MemoryTarget::Session("notes".into()))
        );
        assert_eq!(MemoryTarget::from_call(&Call::Status), None);
    }
}
