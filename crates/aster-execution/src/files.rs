use anyhow::{Result, bail, ensure};
use aster_protocol::{FileEntry, Reply, WorkspaceAction};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    io::Read,
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 1024 * 1024;

fn relative(path: &str) -> Result<&Path> {
    let path = Path::new(path);
    ensure!(
        path.components()
            .all(|p| matches!(p, Component::CurDir | Component::Normal(_))),
        "invalid relative path"
    );
    Ok(path)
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
        WorkspaceAction::Read { path } => {
            let mut options = OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
            }
            let file = dir.open_with(relative(&path)?, &options)?;
            ensure!(file.metadata()?.is_file(), "regular files only");
            let mut text = String::new();
            let size = file.take(MAX_FILE + 1).read_to_string(&mut text)?;
            ensure!(size as u64 <= MAX_FILE, "file exceeds 1 MiB");
            Ok(Reply::Text(text))
        }
        _ => bail!("invalid file operation"),
    }
}
