use anyhow::{Context, Result, bail, ensure};
pub(super) mod batch;
use aster_protocol::{FileChangeDirection, FileEntry, FileMatch, Reply, WorkspaceAction as Op};
use base64::{Engine, engine::general_purpose::STANDARD};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 1024 * 1024;
pub(super) fn relative(value: &str) -> Result<&Path> {
    ensure!(
        !value.is_empty() && value.len() <= 4096 && !value.contains(['\\', ':', '\0']),
        "invalid path"
    );
    let path = Path::new(value);
    for part in path.components() {
        match part {
            Component::CurDir => (),
            Component::Normal(name) if !name.eq_ignore_ascii_case(".git") => (),
            _ => bail!("invalid relative path"),
        }
    }
    Ok(path)
}
fn regular(dir: &Dir, path: &Path) -> Result<Vec<u8>> {
    ensure!(dir.symlink_metadata(path)?.is_file(), "regular files only");
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW);
    }
    let file = dir.open_with(path, &options)?;
    ensure!(file.metadata()?.is_file(), "regular files only");
    let mut bytes = Vec::new();
    let size = file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(size as u64 <= MAX_FILE, "file exceeds 1 MiB");
    Ok(bytes)
}
fn read_text(dir: &Dir, path: &Path) -> Result<String> {
    let data = regular(dir, path)?;
    ensure!(!data.contains(&0), "binary file");
    Ok(String::from_utf8(data)?)
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub struct PendingWrite {
    root: PathBuf,
    parent: Dir,
    name: PathBuf,
    path: String,
    content: Option<Vec<u8>>,
    expected: Option<Vec<u8>>,
    pub details: String,
}
impl PendingWrite {
    pub(super) fn snapshot(&self) -> (String, String, Option<Vec<u8>>, Option<Vec<u8>>) {
        (
            self.root.to_string_lossy().into_owned(),
            self.path.clone(),
            self.expected.clone(),
            self.content.clone(),
        )
    }
}

fn validate(parent: &Dir, name: &Path, expected: Option<&[u8]>) -> Result<()> {
    if let Some(previous) = expected {
        ensure!(
            regular(parent, name)?.as_slice() == previous,
            "file changed; read it again before editing"
        );
    } else {
        ensure!(
            parent
                .symlink_metadata(name)
                .is_err_and(|e| e.kind() == ErrorKind::NotFound),
            "destination exists"
        );
    }
    Ok(())
}
fn destination(root: &Path, path: &str) -> Result<(Dir, PathBuf)> {
    let relative = relative(path)?;
    let name = relative.file_name().context("missing file name")?;
    ensure!(
        !path.ends_with('/') && !path.ends_with("/."),
        "invalid file name"
    );
    let parent = relative.parent().context("missing parent")?;
    Ok((directory(root, parent)?, PathBuf::from(name)))
}

fn directory(root: &Path, path: &Path) -> Result<Dir> {
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    for part in path.components() {
        if let Component::Normal(child) = part {
            ensure!(dir.symlink_metadata(child)?.is_dir(), "directory required");
            dir = dir.open_dir(child)?;
        }
    }
    Ok(dir)
}

enum Baseline {
    Absent,
    Match(Vec<u8>),
    // ACP supplies the proposed contents alone. Take the baseline under the
    // same parent handle used to prepare the approval.
    Inspect,
}

enum WriteIntent {
    Text,
    Upload,
    Restore(FileChangeDirection),
}

pub fn prepare_agent(root: PathBuf, path: String, content: String) -> Result<PendingWrite> {
    prepare_write(
        root,
        path,
        Baseline::Inspect,
        Some(content.into_bytes()),
        WriteIntent::Text,
    )
}

pub fn prepare(root: PathBuf, action: Op) -> Result<PendingWrite> {
    let (path, baseline, content, intent) = match action {
        Op::Write {
            path,
            expected,
            content,
        } => (
            path,
            Baseline::Match(expected.into_bytes()),
            Some(content.into_bytes()),
            WriteIntent::Text,
        ),
        Op::CreateFile { path, content } => (
            path,
            Baseline::Absent,
            Some(content.into_bytes()),
            WriteIntent::Text,
        ),
        Op::RemoveFile { path, expected } => (
            path,
            Baseline::Match(expected.into_bytes()),
            None,
            WriteIntent::Text,
        ),
        Op::Upload {
            path,
            base64,
            sha256,
        } => {
            ensure!(base64.len() <= 1_398_104, "upload size limit");
            let data = STANDARD.decode(base64)?;
            ensure!(hash(&data) == sha256, "upload checksum mismatch");
            (path, Baseline::Absent, Some(data), WriteIntent::Upload)
        }
        _ => bail!("invalid file operation"),
    };
    prepare_write(root, path, baseline, content, intent)
}

fn prepare_write(
    root: PathBuf,
    path: String,
    baseline: Baseline,
    content: Option<Vec<u8>>,
    intent: WriteIntent,
) -> Result<PendingWrite> {
    ensure!(
        content.as_ref().is_none_or(|v| v.len() as u64 <= MAX_FILE
            && (!matches!(intent, WriteIntent::Text) || !v.contains(&0))),
        "invalid file content or size"
    );
    let (parent, name) = destination(&root, &path)?;
    let expected = match baseline {
        Baseline::Absent => None,
        Baseline::Match(bytes) => Some(bytes),
        Baseline::Inspect => match parent.symlink_metadata(&name) {
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
            Ok(_) => Some(read_text(&parent, &name)?.into_bytes()),
        },
    };
    validate(&parent, &name, expected.as_deref())?;
    let details = if let WriteIntent::Restore(direction) = intent {
        let mut details = json!({
            "path":path,
            "operation": if content.is_none() { "remove" } else { "restore" },
            "direction":direction,
            "expectedSha256": expected.as_deref().map(hash),
            "afterSha256": content.as_deref().map(hash),
            "bytes": content.as_ref().map_or(0,Vec::len),
        });
        // Reuse the normal diff review for text, including restore to/from
        // an absent file. A binary snapshot is never decoded as text.
        let text = |bytes: &Vec<u8>| !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok();
        if expected.as_ref().is_none_or(text) && content.as_ref().is_none_or(text) {
            details["before"] = json!(
                expected
                    .as_deref()
                    .and_then(|b| std::str::from_utf8(b).ok())
            );
            details["after"] = json!(content.as_deref().and_then(|b| std::str::from_utf8(b).ok()));
        }
        details
    } else if matches!(intent, WriteIntent::Upload) {
        let bytes = content.as_deref().context("missing upload")?;
        json!({"path":path,"operation":"upload","bytes":bytes.len(),"sha256":hash(bytes)})
    } else {
        let operation = if content.is_none() {
            "remove"
        } else if expected.is_some() {
            "edit"
        } else {
            "create"
        };
        let before = expected
            .as_deref()
            .map(std::str::from_utf8)
            .transpose()
            .context("binary edits require upload")?;
        let after = content.as_deref().map(std::str::from_utf8).transpose()?;
        json!({"path":path,"operation":operation,"before":before,"after":after})
    }
    .to_string();
    Ok(PendingWrite {
        root,
        parent,
        name,
        path,
        content,
        expected,
        details,
    })
}

pub fn prepare_restore(
    root: PathBuf,
    path: String,
    expected: Option<Vec<u8>>,
    desired: Option<Vec<u8>>,
    direction: FileChangeDirection,
) -> Result<PendingWrite> {
    prepare_write(
        root,
        path,
        expected.map_or(Baseline::Absent, Baseline::Match),
        desired,
        WriteIntent::Restore(direction),
    )
}

fn recheck(write: &PendingWrite) -> Result<Dir> {
    let (dir, _) = destination(&write.root, &write.path)?;
    // The path may have moved while a reviewer was reading the diff. Never
    // operate on a directory handle that no longer resolves under this root.
    let before = write.parent.dir_metadata()?;
    let now = dir.dir_metadata()?;
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        ensure!(
            before.dev() == now.dev() && before.ino() == now.ino(),
            "parent directory changed"
        );
    }
    #[cfg(not(unix))]
    ensure!(
        before.created()? == now.created()?,
        "parent directory changed"
    );
    validate(&dir, &write.name, write.expected.as_deref())?;
    Ok(dir)
}

pub fn commit(write: PendingWrite) -> Result<()> {
    let dir = recheck(&write)?;
    let PendingWrite {
        name,
        content,
        expected,
        ..
    } = write;
    let Some(data) = content else {
        dir.remove_file(name)?;
        return Ok(());
    };
    let temporary = format!(".aster-{}.tmp", uuid::Uuid::new_v4());
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = dir.open_with(&temporary, &options)?;
    let result = (|| -> Result<()> {
        file.write_all(&data)?;
        if expected.is_some() {
            file.set_permissions(dir.metadata(&name)?.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        validate(&dir, &name, expected.as_deref())?;
        if expected.is_some() {
            dir.rename(&temporary, &dir, &name)?;
        } else {
            // A concurrent create must never be overwritten, including after the existence check.
            dir.hard_link(&temporary, &dir, &name)?;
            dir.remove_file(&temporary)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = dir.remove_file(&temporary);
    }
    result
}

fn search(dir: Dir, path: String, query: String) -> Result<Reply> {
    let query = query.trim().to_lowercase();
    ensure!(!query.is_empty() && query.len() <= 256, "invalid query");
    let base = relative(&path)?;
    let mut stack = vec![PathBuf::from(".")];
    let mut items = vec![];
    let mut inspected = 0;
    let mut bytes = 0;
    while let Some(folder) = stack.pop() {
        for result in dir.read_dir(folder.as_path())? {
            let entry = result?;
            inspected += 1;
            if inspected > 20_000 || items.len() >= 200 || bytes > 32 * 1024 * 1024 {
                return Ok(Reply::Matches {
                    items,
                    truncated: true,
                });
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.eq_ignore_ascii_case(".git") {
                continue;
            }
            let child = folder.join(&name);
            let ty = entry.file_type()?;
            if ty.is_dir() {
                if !matches!(name.as_str(), "target" | "node_modules")
                    && child.components().count() <= 40
                {
                    stack.push(child)
                }
                continue;
            }
            if !ty.is_file() {
                continue;
            }
            let path = base
                .join(child.strip_prefix(".").unwrap_or(&child))
                .to_string_lossy()
                .replace('\\', "/");
            if name.to_lowercase().contains(&query) {
                items.push(FileMatch {
                    path,
                    line: None,
                    preview: name,
                });
                continue;
            }
            let size = entry.metadata()?.len();
            if size > MAX_FILE {
                continue;
            }
            bytes += size;
            if let Ok(text) = read_text(&dir, &child) {
                for (line, content) in text.lines().enumerate() {
                    if content.to_lowercase().contains(&query) {
                        items.push(FileMatch {
                            path,
                            line: Some(line as u32 + 1),
                            preview: content.trim().chars().take(200).collect(),
                        });
                        break;
                    }
                }
            }
        }
    }
    Ok(Reply::Matches {
        items,
        truncated: false,
    })
}

fn extra_target(
    root: &Path,
    extra_roots: &[PathBuf],
    raw: &str,
) -> Result<Option<(PathBuf, PathBuf, PathBuf)>> {
    if relative(raw).is_ok() {
        return Ok(None);
    }
    ensure!(
        !raw.is_empty() && raw.len() <= 4096 && !raw.contains('\0'),
        "invalid path"
    );
    let candidate = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    let canonical = candidate
        .canonicalize()
        .context("path is outside the workspace")?;
    for extra in extra_roots {
        // Stored extra roots are already canonical absolute paths. Do not canonicalize the root
        // again: if an attacker replaced the root directory with a symlink to /etc, canonicalizing
        // targets would escape. Using the stored prefix makes strip_prefix fail closed.
        let extra_canonical = extra.clone();
        if !extra_canonical.is_absolute() {
            continue;
        }
        if extra_canonical.is_dir()
            && let Ok(relative) = canonical.strip_prefix(&extra_canonical)
        {
            return Ok(Some((extra_canonical, relative.to_path_buf(), canonical)));
        }
    }
    bail!("path is outside the workspace")
}

fn read_extra_text(path: &Path) -> Result<String> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(metadata.is_file(), "regular files only");
    let file = open_nofollow(path)?;
    let mut bytes = Vec::new();
    let size = file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(size as u64 <= MAX_FILE, "file exceeds 1 MiB");
    ensure!(!bytes.contains(&0), "binary file");
    Ok(String::from_utf8(bytes)?)
}

fn read_extra_bytes(path: &Path) -> Result<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(metadata.is_file(), "regular files only");
    let file = open_nofollow(path)?;
    let mut bytes = Vec::new();
    let size = file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(size as u64 <= MAX_FILE, "file exceeds 1 MiB");
    Ok(bytes)
}

fn list_extra(path: &Path) -> Result<Reply> {
    ensure!(path.is_dir(), "directory required");
    let mut items = Vec::new();
    for result in std::fs::read_dir(path)? {
        let item = result?;
        let kind = item.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        ensure!(items.len() < 10000, "directory exceeds listing limit");
        if let Ok(name) = item.file_name().into_string()
            && relative(&name).is_ok()
        {
            items.push(FileEntry {
                name,
                directory: kind.is_dir(),
            });
        }
    }
    items.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
    Ok(Reply::Files(items))
}

pub fn read(root: PathBuf, extra_roots: Vec<PathBuf>, action: Op) -> Result<Reply> {
    match action {
        Op::List { path } => {
            if let Some((_, _, canonical)) = extra_target(&root, &extra_roots, &path)? {
                return list_extra(&canonical);
            }
            let mut items = Vec::new();
            for result in directory(&root, relative(&path)?)?.entries()? {
                let item = result?;
                let kind = item.file_type()?;
                if !kind.is_dir() && !kind.is_file() {
                    continue;
                }
                ensure!(items.len() < 10000, "directory exceeds listing limit");
                if let Ok(name) = item.file_name().into_string()
                    && relative(&name).is_ok()
                {
                    items.push(FileEntry {
                        name,
                        directory: kind.is_dir(),
                    });
                }
            }
            items.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
            Ok(Reply::Files(items))
        }
        Op::Read { path } => {
            if let Some((_, _, canonical)) = extra_target(&root, &extra_roots, &path)? {
                return Ok(Reply::Text(read_extra_text(&canonical)?));
            }
            let (dir, name) = destination(&root, &path)?;
            Ok(Reply::Text(read_text(&dir, &name)?))
        }
        Op::Download { path } => {
            if let Some((_, _, canonical)) = extra_target(&root, &extra_roots, &path)? {
                let bytes = read_extra_bytes(&canonical)?;
                return Ok(Reply::Download {
                    sha256: hash(&bytes),
                    base64: STANDARD.encode(bytes),
                });
            }
            let (dir, name) = destination(&root, &path)?;
            let bytes = regular(&dir, &name)?;
            Ok(Reply::Download {
                sha256: hash(&bytes),
                base64: STANDARD.encode(bytes),
            })
        }
        Op::Find { path, query } => {
            if let Some((_, _, canonical)) = extra_target(&root, &extra_roots, &path)? {
                ensure!(canonical.is_dir(), "directory required");
                let dir = Dir::open_ambient_dir(&canonical, ambient_authority())?;
                return search(dir, ".".into(), query);
            }
            search(directory(&root, relative(&path)?)?, path, query)
        }
        _ => bail!("invalid file operation"),
    }
}

/// Only check the preconditions. The external agent owns the patch operation.
pub struct PatchReview(Vec<PendingWrite>);

pub(super) fn patch_review(root: PathBuf, paths: Vec<(String, bool)>) -> Result<PatchReview> {
    ensure!((1..=16).contains(&paths.len()), "invalid patch size");
    let mut targets = Vec::with_capacity(paths.len());
    for (path, creating) in paths {
        let mut target = prepare_agent(root.clone(), path, String::new())?;
        ensure!(
            target.expected.is_none() == creating,
            "patch destination mismatch"
        );
        target.details = String::new();
        targets.push(target);
    }
    Ok(PatchReview(targets))
}

impl PatchReview {
    pub async fn recheck(self) -> Result<()> {
        tokio::task::spawn_blocking(move || {
            for target in &self.0 {
                recheck(target)?;
            }
            Ok(())
        })
        .await?
    }
}

fn open_nofollow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
}
