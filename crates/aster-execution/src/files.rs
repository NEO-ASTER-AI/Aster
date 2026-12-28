use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{FileEntry, FileMatch, Reply, WorkspaceAction as Op};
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
    parent: Dir,
    name: PathBuf,
    pub path: String,
    content: Option<Vec<u8>>,
    expected: Option<String>,
    pub details: String,
}
fn validate(parent: &Dir, name: &Path, expected: Option<&str>) -> Result<()> {
    if let Some(previous) = expected {
        ensure!(
            read_text(parent, name)? == previous,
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
pub fn prepare(root: PathBuf, action: Op) -> Result<PendingWrite> {
    let (path, expected, content, operation) = match action {
        Op::Write {
            path,
            expected,
            content,
        } => (path, Some(expected), Some(content.into_bytes()), "edit"),
        Op::CreateFile { path, content } => (path, None, Some(content.into_bytes()), "create"),
        Op::RemoveFile { path, expected } => (path, Some(expected), None, "remove"),
        Op::Upload {
            path,
            base64,
            sha256,
        } => {
            ensure!(base64.len() <= 1_398_104, "upload size limit");
            let data = STANDARD.decode(base64)?;
            ensure!(hash(&data) == sha256, "upload checksum mismatch");
            (path, None, Some(data), "upload")
        }
        _ => bail!("invalid file operation"),
    };
    ensure!(
        content.as_ref().is_none_or(
            |v| v.len() as u64 <= MAX_FILE && (operation == "upload" || !v.contains(&0))
        ),
        "invalid file content or size"
    );
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    let relative = relative(&path)?;
    let name = PathBuf::from(relative.file_name().context("missing file name")?);
    let parent = match relative.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(p) => dir.open_dir(p)?,
        None => dir,
    };
    validate(&parent, &name, expected.as_deref())?;
    let details=if operation=="upload" {
        let bytes=content.as_deref().context("missing upload")?;
        json!({"path":path,"operation":operation,"bytes":bytes.len(),"sha256":hash(bytes)})
    }else{
        json!({"path":path,"operation":operation,"before":expected,"after":content.as_ref().map(|v|std::str::from_utf8(v)).transpose()?})
    }.to_string();
    Ok(PendingWrite {
        parent,
        name,
        path,
        content,
        expected,
        details,
    })
}
pub fn commit(write: PendingWrite) -> Result<()> {
    let PendingWrite {
        parent: dir,
        name,
        content,
        expected,
        ..
    } = write;
    validate(&dir, &name, expected.as_deref())?;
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
    let mut stack = vec![relative(&path)?.to_path_buf()];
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
            let path = child.to_string_lossy().replace('\\', "/");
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

pub fn read(root: PathBuf, action: Op) -> Result<Reply> {
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    match action {
        Op::List { path } => {
            let mut items = Vec::new();
            for result in dir.read_dir(relative(&path)?)? {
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
        Op::Read { path } => Ok(Reply::Text(read_text(&dir, relative(&path)?)?)),
        Op::Download { path } => {
            let bytes = regular(&dir, relative(&path)?)?;
            Ok(Reply::Download {
                sha256: hash(&bytes),
                base64: STANDARD.encode(bytes),
            })
        }
        Op::Find { path, query } => search(dir, path, query),
        _ => bail!("invalid file operation"),
    }
}
