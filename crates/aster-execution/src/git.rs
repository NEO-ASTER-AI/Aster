use super::files;
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{GitChange as Change, Reply, WorkspaceAction as Op};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

pub(super) async fn run_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    ensure!(
        root.join(".git").exists(),
        "workspace must be the repository root"
    );
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--no-optional-locks",
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args);
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().context("missing git stdout")?;
    timeout(Duration::from_secs(15), async {
        let mut output = Vec::new();
        const LIMIT: u64 = 4 * 1024 * 1024;
        stdout.take(LIMIT + 1).read_to_end(&mut output).await?;
        ensure!(output.len() as u64 <= LIMIT, "Git output exceeds 4 MiB");
        ensure!(child.wait().await?.success(), "Git command failed");
        Ok(output)
    })
    .await?
}

async fn run(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run_bytes(root, args).await?).into_owned())
}

pub async fn read(root: PathBuf, action: Op) -> Result<Reply> {
    let (action, observed) = match action {
        Op::ObserveGit { view, revision } => (view.action(), Some(revision)),
        action => (action, None),
    };
    let args: &[&str] = match action {
        Op::GitStatus => &["status", "--short", "--branch", "--ignore-submodules=all"],
        Op::GitBranches => &["branch", "--list", "--no-color"],
        Op::GitLog => &[
            "log",
            "-80",
            "--pretty=format:%h  %ad  %an  %s",
            "--date=short",
            "--no-color",
        ],
        Op::Worktrees => &["worktree", "list", "--porcelain"],
        Op::GitDiff { staged: true } => &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--cached",
            "--",
        ],
        Op::GitDiff { staged: false } => &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--",
        ],
        _ => bail!("invalid Git operation"),
    };
    let text = run(&root, args).await?;
    if let Some(previous) = observed {
        let revision = format!("{:x}", Sha256::digest(text.as_bytes()));
        let text = (previous.as_ref() != Some(&revision)).then_some(text);
        Ok(Reply::GitSnapshot { revision, text })
    } else {
        Ok(Reply::Text(text))
    }
}

pub struct Prepared {
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
    pub details: String,
}

fn branch_name(branch: &str) -> Result<()> {
    ensure!(
        !branch.is_empty()
            && branch.len() <= 80
            && !branch.starts_with(['-', '.'])
            && !branch.contains("..")
            && !branch.ends_with(['.', ' '])
            && !branch.ends_with(".lock")
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "invalid branch"
    );
    Ok(())
}
fn location(worktrees: Option<&Path>, branch: &str) -> Result<PathBuf> {
    branch_name(branch)?;
    let base = worktrees.context("worktree management disabled")?;
    ensure!(
        base.is_absolute() && base.is_dir(),
        "missing worktree directory"
    );
    let path = base.join(branch);
    ensure!(!path.is_symlink(), "symbolic link worktree");
    Ok(path)
}

pub(super) fn removal_path(change: &Change, worktrees: Option<&Path>) -> Result<Option<PathBuf>> {
    match change {
        Change::RemoveWorktree { branch } => Ok(Some(location(worktrees, branch)?)),
        _ => Ok(None),
    }
}
async fn snapshot(root: &Path, change: &Change, worktrees: Option<&Path>) -> Result<String> {
    let status = run(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--ignore-submodules=all",
        ],
    )
    .await?;
    let mut review = json!({"change":change,"status":status});
    match change {
        Change::Stage { path } | Change::Unstage { path } => {
            let relative = files::relative(path)?;
            ensure!(relative.file_name().is_some(), "expected a file");
            let target = root.join(relative);
            if target.try_exists()? {
                let meta = tokio::fs::symlink_metadata(&target).await?;
                ensure!(
                    meta.is_file() && meta.len() <= 1024 * 1024,
                    "select one regular file up to 1 MiB"
                );
                let Reply::Download { sha256, .. } = tokio::task::spawn_blocking({
                    let root = root.to_path_buf();
                    let path = path.clone();
                    move || files::read(root, Op::Download { path })
                })
                .await??
                else {
                    bail!("file unavailable")
                };
                review["sha256"] = json!(sha256);
            }
            review["index"] = json!(run(root, &["ls-files", "--stage", "--", path]).await?);
            let flags = if matches!(change, Change::Stage { .. }) {
                "--no-color"
            } else {
                "--cached"
            };
            review["diff"] = json!(
                run(
                    root,
                    &["diff", "--no-ext-diff", "--no-textconv", flags, "--", path]
                )
                .await?
            );
            if matches!(change, Change::Stage { .. }) && review["index"] == "" && target.is_file() {
                let root = root.to_path_buf();
                let path = path.clone();
                if let Ok(Reply::Text(text)) =
                    tokio::task::spawn_blocking(move || files::read(root, Op::Read { path }))
                        .await?
                {
                    review["after"] = json!(text);
                }
            }
        }
        Change::Commit { message } => {
            ensure!(
                !message.trim().is_empty() && message.len() <= 4096 && !message.contains('\0'),
                "invalid commit message"
            );
            let raw = run(
                root,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--cached",
                    "--binary",
                    "--",
                ],
            )
            .await?;
            ensure!(!raw.is_empty(), "nothing staged");
            review["staged_sha256"] = json!(format!("{:x}", Sha256::digest(raw.as_bytes())));
            review["diff"] = json!(
                run(
                    root,
                    &["diff", "--no-ext-diff", "--no-textconv", "--cached", "--"]
                )
                .await?
            );
        }
        Change::CreateBranch { branch } | Change::SwitchBranch { branch } => {
            branch_name(branch)?;
            review["refs"] = json!(
                run(
                    root,
                    &["branch", "--no-color", "--format=%(refname) %(objectname)"]
                )
                .await?
            );
        }
        Change::AddWorktree { branch } | Change::RemoveWorktree { branch } => {
            let path = location(worktrees, branch)?;
            if matches!(change, Change::AddWorktree { .. }) {
                ensure!(!path.try_exists()?, "worktree destination exists")
            } else {
                ensure!(path.join(".git").is_file(), "not a linked worktree");
                let workdir = run(&path, &["status", "--porcelain", "--ignored"]).await?;
                ensure!(
                    workdir.is_empty(),
                    "worktree contains local changes or ignored files"
                );
            }
            review["path"] = json!(path);
            review["trees"] = json!(run(root, &["worktree", "list", "--porcelain"]).await?);
        }
    }
    let text = review.to_string();
    ensure!(text.len() <= 2 * 1024 * 1024, "review limit exceeded");
    Ok(text)
}
pub async fn prepare(
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
) -> Result<Prepared> {
    let details = snapshot(&root, &change, worktrees.as_deref()).await?;
    Ok(Prepared {
        root,
        change,
        worktrees,
        details,
    })
}
pub async fn apply(prepared: Prepared) -> Result<()> {
    let Prepared {
        root,
        change,
        worktrees,
        details,
    } = prepared;
    ensure!(
        snapshot(&root, &change, worktrees.as_deref()).await? == details,
        "repository changed during review"
    );
    let adding = matches!(&change, Change::AddWorktree { .. });
    match change {
        Change::Stage { path } => run(&root, &["add", "--", &path]).await?,
        Change::Unstage { path } => {
            if run(&root, &["rev-parse", "--verify", "HEAD"]).await.is_ok() {
                run(&root, &["restore", "--staged", "--", &path]).await?
            } else {
                run(&root, &["rm", "--cached", "--", &path]).await?
            }
        }
        Change::Commit { message } => {
            run(&root, &["commit", "--no-gpg-sign", "-m", &message]).await?
        }
        Change::CreateBranch { branch } => run(&root, &["branch", &branch]).await?,
        Change::SwitchBranch { branch } => run(&root, &["switch", "--no-guess", &branch]).await?,
        Change::AddWorktree { branch } | Change::RemoveWorktree { branch } => {
            let path = location(worktrees.as_deref(), &branch)?;
            let path = path.to_str().context("expected UTF-8 worktree path")?;
            if adding {
                run(
                    &root,
                    &["worktree", "add", "-b", &branch, "--", path, "HEAD"],
                )
                .await?
            } else {
                run(&root, &["worktree", "remove", "--", path]).await?
            }
        }
    };
    Ok(())
}
