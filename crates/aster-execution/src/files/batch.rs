//! Turn checkpoints use only task-bound writes the host actually observed.
//! An intervening edit, a partial history, or one inaccessible path blocks
//! the entire turn. The same plan is built at preview, request and approval.
use super::*;
use aster_protocol::{TurnFile, TurnFileConflict as Conflict, TurnFiles};
use aster_storage::{StoredFileChange, TurnSnapshot};
use std::{collections::BTreeMap, time::Duration};

#[cfg(debug_assertions)]
fn fault(point: &str, path: &str) -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);

    let Ok(spec) = std::env::var("ASTER_TEST_TURN_RESTORE_FAULT") else {
        return Ok(());
    };
    let Some((occurrence, expected)) = spec.split_once(':') else {
        return Ok(());
    };
    if expected != format!("{point}:{path}") {
        return Ok(());
    }
    let occurrence = occurrence.parse::<usize>().unwrap_or(0);
    if CALLS.fetch_add(1, Ordering::Relaxed) + 1 == occurrence {
        anyhow::bail!("injected turn restore {point} failure for {path}");
    }
    Ok(())
}

#[cfg(not(debug_assertions))]
fn fault(_point: &str, _path: &str) -> Result<()> {
    Ok(())
}

pub(crate) struct Plan {
    pub(crate) preview: TurnFiles,
    pub(crate) revision: i64,
    writes: Vec<PendingWrite>,
}

fn diff(before: Option<&[u8]>, after: Option<&[u8]>, budget: &mut usize) -> Option<String> {
    let before = std::str::from_utf8(before.unwrap_or_default()).ok()?;
    let after = std::str::from_utf8(after.unwrap_or_default()).ok()?;
    if *budget == 0 || before.contains('\0') || after.contains('\0') {
        return None;
    }
    let text = similar::TextDiff::configure()
        .timeout(Duration::from_millis(30))
        .diff_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .to_string();
    if text.len() > (*budget).min(32 * 1024) || text.lines().count() > 400 {
        return None;
    }
    *budget -= text.len();
    Some(text)
}

fn inspect(root: &Path, file: &str, current: Option<&[u8]>) -> Result<(Dir, PathBuf), Conflict> {
    let (parent, name) = destination(root, file).map_err(|_| Conflict::Unavailable)?;
    match parent.symlink_metadata(&name) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if current.is_some() {
                return Err(Conflict::Missing);
            }
        }
        Ok(meta) if meta.is_file() => {
            let expected = current.ok_or(Conflict::Exists)?;
            if regular(&parent, &name).map_err(|_| Conflict::Unavailable)? != expected {
                return Err(Conflict::Modified);
            }
        }
        _ => return Err(Conflict::Unavailable),
    }
    Ok((parent, name))
}

fn identify(dir: &Dir, fingerprint: &mut Sha256) -> Result<()> {
    let meta = dir.dir_metadata()?;
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        fingerprint.update(meta.dev().to_le_bytes());
        fingerprint.update(meta.ino().to_le_bytes());
    }
    #[cfg(not(unix))]
    fingerprint.update(format!("{:?}", meta.created()?));
    Ok(())
}

impl Plan {
    pub(crate) fn prepare(
        root: PathBuf,
        session: String,
        task: String,
        direction: FileChangeDirection,
        snapshot: TurnSnapshot,
        review: bool,
    ) -> Result<Self> {
        ensure!(root.canonicalize()? == root, "workspace moved");
        let mut result = Self {
            preview: TurnFiles {
                task,
                direction,
                recorded: snapshot.recorded,
                retained: snapshot.records.len(),
                files: vec![],
                fingerprint: None,
            },
            revision: snapshot.revision,
            writes: vec![],
        };
        if snapshot.records.len() != snapshot.recorded {
            return Ok(result);
        }
        let mut groups = BTreeMap::<String, Vec<StoredFileChange>>::new();
        let mut fingerprint = Sha256::new();
        fingerprint.update(serde_json::to_vec(&(
            &session,
            &result.preview.task,
            direction,
            &root,
            snapshot.revision,
        ))?);
        for record in snapshot.records {
            ensure!(
                record.root == root.to_string_lossy()
                    && record.session == session
                    && record.task.as_deref() == Some(result.preview.task.as_str()),
                "snapshot does not belong to this workspace"
            );
            let path = relative(&record.path)?
                .components()
                .filter(|part| matches!(part, Component::Normal(_)))
                .collect::<PathBuf>()
                .to_string_lossy()
                .replace('\\', "/");
            fingerprint.update(serde_json::to_vec(&(&record.id, &path, record.side))?);
            groups.entry(path).or_default().push(record);
        }

        let mut budget = 192 * 1024;
        for (path, records) in groups {
            // An individual restore can move the active point part of the way
            // along the chain. It must still be one applied prefix.
            let cut = records.partition_point(|item| item.side == 1);
            let continuous = records
                .windows(2)
                .all(|pair| pair[0].after == pair[1].before && pair[0].side >= pair[1].side);
            let start = &records[0].before;
            let end = &records[records.len() - 1].after;
            let current = if cut == 0 {
                start
            } else {
                &records[cut - 1].after
            };
            let desired = match direction {
                FileChangeDirection::Undo => start,
                FileChangeDirection::Redo => end,
            };
            let mut file = TurnFile {
                path: path.clone(),
                edits: records.len(),
                before_sha256: current.as_deref().map(hash),
                after_sha256: desired.as_deref().map(hash),
                before_bytes: current.as_ref().map(Vec::len),
                after_bytes: desired.as_ref().map(Vec::len),
                diff: None,
                conflict: None,
            };
            fingerprint.update(serde_json::to_vec(&file)?);
            let target = if continuous {
                inspect(&root, &path, current.as_deref())
            } else {
                Err(Conflict::Discontinuous)
            };
            match target {
                Ok((parent, name)) => {
                    identify(&parent, &mut fingerprint)?;
                    if current != desired {
                        if review {
                            file.diff = diff(current.as_deref(), desired.as_deref(), &mut budget);
                        }
                        result.writes.push(PendingWrite {
                            root: root.clone(),
                            parent,
                            name,
                            path,
                            content: desired.clone(),
                            expected: current.clone(),
                            details: String::new(),
                        });
                    }
                }
                Err(reason) => file.conflict = Some(reason),
            }
            result.preview.files.push(file);
        }
        if !result.writes.is_empty() && result.preview.files.iter().all(|f| f.conflict.is_none()) {
            result.preview.fingerprint = Some(format!("{:x}", fingerprint.finalize()));
        }
        Ok(result)
    }

    pub(crate) fn stage(self) -> Result<Batch> {
        ensure!(self.preview.fingerprint.is_some(), "blocked turn restore");
        let files = self
            .writes
            .into_iter()
            .map(Staged::new)
            .collect::<Result<_>>()?;
        Ok(Batch {
            files,
            finished: false,
        })
    }
}

/// A private staging directory beside each destination allows same-filesystem
/// moves. Never recursively remove a directory containing an unexpected file.
struct Staged {
    write: PendingWrite,
    dir: Dir,
    temp: String,
    saved: bool,
    installed: bool,
}

impl Staged {
    fn new(write: PendingWrite) -> Result<Self> {
        let temp = format!(".aster-{}.tmp", uuid::Uuid::new_v4());
        let mut builder = cap_std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use cap_std::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        write.parent.create_dir_with(&temp, &builder)?;
        let dir = write.parent.open_dir(&temp).inspect_err(|_| {
            let _ = write.parent.remove_dir(&temp);
        })?;
        let staged = Self {
            write,
            dir,
            temp,
            saved: false,
            installed: false,
        };
        if let Some(bytes) = &staged.write.content {
            let mut opts = OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            {
                use cap_std::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = staged.dir.open_with("new", &opts)?;
            file.write_all(bytes)?;
            if staged.write.expected.is_some() {
                file.set_permissions(
                    staged
                        .write
                        .parent
                        .symlink_metadata(&staged.write.name)?
                        .permissions(),
                )?;
            }
            file.sync_all()?;
        }
        Ok(staged)
    }

    fn install(&mut self) -> Result<()> {
        let parent = recheck(&self.write)?;
        let name = &self.write.name;
        if self.write.expected.is_some() {
            parent.rename(name, &self.dir, "old")?;
            self.saved = true;
            validate(&self.dir, Path::new("old"), self.write.expected.as_deref())?;
        }
        if self.write.content.is_some() {
            // Atomic no-replace, including when an external editor just created
            // a file between validation and the actual filesystem operation.
            self.dir.hard_link("new", &parent, name)?;
            self.installed = true;
        }
        fault("install", &self.write.path)?;
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        let w = &self.write;
        if self.installed {
            validate(&w.parent, &w.name, w.content.as_deref())?;
            w.parent.rename(&w.name, &self.dir, "applied")?;
            if let Err(err) = validate(&self.dir, Path::new("applied"), w.content.as_deref()) {
                // A racing replacement belongs to the external writer.
                self.dir.hard_link("applied", &w.parent, &w.name)?;
                return Err(err);
            }
            self.installed = false;
            self.dir.remove_file("applied")?;
        }
        if self.saved {
            self.dir.hard_link("old", &w.parent, &w.name)?;
            self.saved = false;
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.saved {
            tracing::error!(path = %self.write.path, backup = %self.temp, "a concurrent edit prevented recovery; retained original in staging");
        } else {
            let _ = self.dir.remove_file("old");
        }
        let _ = self.dir.remove_file("new");
        let _ = self.write.parent.remove_dir(&self.temp);
    }
}

pub(crate) struct Batch {
    files: Vec<Staged>,
    finished: bool,
}

impl Batch {
    pub(crate) fn apply(mut self) -> Result<Self> {
        for stage in &self.files {
            recheck(&stage.write)?;
        }
        for stage in &mut self.files {
            stage.install()?;
        }
        for stage in &self.files {
            validate(
                &stage.write.parent,
                &stage.write.name,
                stage.write.content.as_deref(),
            )?;
            fault("validate", &stage.write.path)?;
        }
        Ok(self)
    }

    pub(crate) fn finish(mut self) {
        self.finished = true;
        for stage in &mut self.files {
            stage.saved = false;
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        if !self.finished {
            for stage in self.files.iter_mut().rev() {
                if let Err(err) = stage.rollback() {
                    tracing::error!(%err, path = %stage.write.path, "restoring a checkpoint failed during rollback");
                }
            }
        }
    }
}
