use crate::git;
use anyhow::{Context, Result, ensure};
use aster_protocol::WorktreeOption;
use aster_storage::GitCheckout as Checkout;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

// Git represents a linked checkout with a gitfile and two back-pointers in the
// shared repository. Resolve these without launching Git for every file read.
fn pointer(path: &Path, prefix: &str) -> Result<PathBuf> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "invalid Git path reference"
    );
    let mut text = String::new();
    File::open(path)?.take(16_385).read_to_string(&mut text)?;
    ensure!(text.len() <= 16_384, "invalid Git path reference");
    let value = text.trim_end_matches(['\r', '\n']);
    let value = value
        .strip_prefix(prefix)
        .context("invalid Git path reference")?;
    ensure!(!value.is_empty(), "missing Git path reference");
    Ok(path.parent().context("missing Git directory")?.join(value))
}

fn common_dir(repository: &Path) -> Result<PathBuf> {
    let git = repository.join(".git");
    let admin = if git.is_dir() {
        git.canonicalize()?
    } else {
        pointer(&git, "gitdir: ")?.canonicalize()?
    };
    let reference = admin.join("commondir");
    if reference.try_exists()? {
        pointer(&reference, "")?.canonicalize().map_err(Into::into)
    } else {
        Ok(admin)
    }
}

fn identify(path: &Path, base: &Path, repository: &Path, common: &Path) -> Result<Checkout> {
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "expected a checkout directory"
    );
    let path = path.canonicalize()?;
    ensure!(
        path.parent() == Some(base),
        "checkout is outside the worktree directory"
    );
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("invalid worktree name")?;
    ensure!(!name.chars().any(char::is_control), "invalid worktree name");
    let gitfile = path.join(".git");
    let metadata = gitfile.symlink_metadata()?;
    ensure!(metadata.is_file(), "expected a linked checkout");
    let git_dir = pointer(&gitfile, "gitdir: ")?.canonicalize()?;
    ensure!(
        git_dir.parent() == Some(common.join("worktrees").as_path())
            && pointer(&git_dir.join("commondir"), "")?.canonicalize()? == common
            && pointer(&git_dir.join("gitdir"), "")?.canonicalize()? == gitfile.canonicalize()?,
        "checkout is not registered to this repository"
    );
    let modified = metadata.modified()?.duration_since(UNIX_EPOCH)?;
    let identity = format!("{}:{}", modified.as_secs(), modified.subsec_nanos());
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{identity}",
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )
    };
    Ok(Checkout {
        name: name.to_owned(),
        path,
        repository: repository.to_owned(),
        git_dir,
        identity,
    })
}

pub(super) fn identify_at(path: &Path, base: &Path, repository: &Path) -> Result<Checkout> {
    identify(path, base, repository, &common_dir(repository)?)
}

pub(super) fn validate(checkout: Checkout, base: &Path, repository: &Path) -> Result<PathBuf> {
    let validate = || -> Result<PathBuf> {
        ensure!(
            checkout.repository == repository,
            "project directory changed"
        );
        let live = identify(&checkout.path, base, repository, &common_dir(repository)?)?;
        ensure!(
            live.path == checkout.path
                && live.git_dir == checkout.git_dir
                && live.identity == checkout.identity,
            "checkout registration changed"
        );
        Ok(live.path)
    };
    validate().context("session worktree is unavailable")
}

pub(super) async fn options(
    repository: PathBuf,
    base: PathBuf,
) -> Result<Vec<(WorktreeOption, Checkout)>> {
    if !repository.join(".git").try_exists()? {
        return Ok(Vec::new());
    }
    let output = git::run_bytes(&repository, &["worktree", "list", "--porcelain", "-z"]).await?;
    tokio::task::spawn_blocking(move || {
        let common = common_dir(&repository)?;
        let mut lines = output.split(|byte| *byte == 0);
        let mut items = Vec::new();
        while let Some(entry) = lines.next() {
            let mut branch = None;
            let mut prunable = false;
            for field in lines.by_ref().take_while(|line| !line.is_empty()) {
                if let Some(name) = field.strip_prefix(b"branch refs/heads/") {
                    branch = std::str::from_utf8(name).ok().map(str::to_owned);
                }
                prunable |= field == b"prunable" || field.starts_with(b"prunable ");
            }
            let Some(path) = entry
                .strip_prefix(b"worktree ")
                .and_then(|path| std::str::from_utf8(path).ok())
            else {
                continue;
            };
            if prunable {
                continue;
            }
            let Ok(checkout) = identify(Path::new(path), &base, &repository, &common) else {
                continue;
            };
            let id = format!("{:x}", Sha256::digest(serde_json::to_vec(&checkout)?));
            items.push((
                WorktreeOption {
                    id,
                    name: checkout.name.clone(),
                    branch,
                },
                checkout,
            ));
        }
        items.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
        Ok(items)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::{options, validate};
    use std::{fs, path::Path, process::Command};

    fn git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {} failed", args.join(" "));
    }

    #[tokio::test]
    async fn selectable_worktree_is_revalidated_against_its_repository() {
        let root =
            std::env::temp_dir().join(format!("aster-worktree-test-{}", uuid::Uuid::new_v4()));
        let repository = root.join("repo");
        let base = root.join("checkouts");
        fs::create_dir_all(&repository).unwrap();
        fs::create_dir_all(&base).unwrap();
        git(&repository, &["init", "-q"]);
        git(&repository, &["config", "user.name", "Aster test"]);
        git(
            &repository,
            &["config", "user.email", "aster@example.invalid"],
        );
        fs::write(repository.join("README.md"), "fixture\n").unwrap();
        git(&repository, &["add", "README.md"]);
        git(&repository, &["commit", "-q", "-m", "fixture"]);
        git(
            &repository,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "review",
                base.join("review").to_str().unwrap(),
                "HEAD",
            ],
        );

        // Match resolve_worktree_base. The checkout is canonicalized before
        // comparing parents, including the verbatim path prefix on Windows.
        let base = base.canonicalize().unwrap();
        let items = options(repository.clone(), base.clone()).await.unwrap();
        assert_eq!(items.len(), 1);
        let (choice, checkout) = items.into_iter().next().unwrap();
        assert_eq!(choice.name, "review");
        assert_eq!(choice.branch.as_deref(), Some("review"));
        assert_eq!(
            validate(checkout, &base, &repository).unwrap(),
            base.join("review")
        );

        // Windows and Wine can hold Git child handles briefly after exit.
        for _ in 0..40 {
            if fs::remove_dir_all(&root).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!root.exists());
    }
}
