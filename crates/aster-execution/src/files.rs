use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{FileEntry, Reply, WorkspaceAction};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 1024 * 1024;

fn relative(path: &str) -> Result<&Path> {
    let path = Path::new(path);
    ensure!(
        !path.as_os_str().is_empty()
            && path
                .components()
                .all(|p| matches!(p, Component::CurDir | Component::Normal(_))),
        "invalid relative path"
    );
    Ok(path)
}

fn read_text(dir: &Dir, path: &Path) -> Result<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = dir.open_with(path, &options)?;
    ensure!(file.metadata()?.is_file(), "regular files only");
    let mut text = String::new();
    let size = file.take(MAX_FILE + 1).read_to_string(&mut text)?;
    ensure!(size as u64 <= MAX_FILE, "file exceeds 1 MiB");
    Ok(text)
}

pub struct PendingWrite {
    pub root: PathBuf,
    pub path: String,
    pub content: String,
    pub expected: String,
    pub details: String,
}

pub fn prepare(root: PathBuf, action: WorkspaceAction) -> Result<PendingWrite> {
    let WorkspaceAction::Write {
        path,
        content,
        expected,
    } = action
    else {
        bail!("invalid file write")
    };
    ensure!(content.len() as u64 <= MAX_FILE, "file exceeds 1 MiB");
    let relative = relative(&path)?.to_owned();
    let dir = Dir::open_ambient_dir(root.clone(), ambient_authority())?;
    let current = read_text(&dir, &relative)?;
    ensure!(
        current == expected,
        "file changed; read it again before editing"
    );
    let details = serde_json::json!({
        "path": path,
        "before": expected,
        "after": content,
    })
    .to_string();
    Ok(PendingWrite {
        root,
        path,
        content,
        expected,
        details,
    })
}

pub fn commit(write: PendingWrite) -> Result<()> {
    let dir = Dir::open_ambient_dir(write.root, ambient_authority())?;
    let path = relative(&write.path)?;
    let current = read_text(&dir, path)?;
    ensure!(
        current == write.expected,
        "file changed while approval was pending"
    );
    let name = path
        .file_name()
        .context("invalid file name")?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.aster-{}", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = dir.open_with(&temporary, &options)?;
        file.write_all(write.content.as_bytes())?;
        file.set_permissions(dir.metadata(path)?.permissions())?;
        file.sync_all()?;
        drop(file);
        dir.rename(&temporary, &dir, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = dir.remove_file(&temporary);
    }
    result
}

pub fn read(root: PathBuf, action: WorkspaceAction) -> Result<Reply> {
    let dir = Dir::open_ambient_dir(root, ambient_authority())?;
    match action {
        WorkspaceAction::List { path } => {
            let mut items = Vec::new();
            for result in dir.read_dir(relative(&path)?)? {
                let item = result?;
                let kind = item.file_type()?;
                if !kind.is_dir() && !kind.is_file() {
                    continue;
                }
                ensure!(items.len() < 10000, "directory exceeds listing limit");
                if let Ok(name) = item.file_name().into_string() {
                    items.push(FileEntry {
                        name,
                        directory: kind.is_dir(),
                    });
                }
            }
            items.sort_by(|a, b| b.directory.cmp(&a.directory).then(a.name.cmp(&b.name)));
            Ok(Reply::Files(items))
        }
        WorkspaceAction::Read { path } => Ok(Reply::Text(read_text(&dir, relative(&path)?)?)),
        _ => bail!("invalid file operation"),
    }
}
