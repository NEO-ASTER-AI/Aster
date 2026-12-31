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

const PUSH_TIMEOUT: Duration = Duration::from_secs(60);

fn git_command(root: &Path) -> Result<Command> {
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
        .env_remove("GIT_TRACE")
        .env_remove("GIT_TRACE_CURL")
        .env_remove("GIT_TRACE_CURL_NO_DATA")
        .env_remove("GIT_TRACE_PACKET")
        .env_remove("GIT_TRACE_PACKFILE")
        .env_remove("GIT_TRACE_SETUP")
        .env_remove("GIT_TRACE_PERFORMANCE")
        .env_remove("GIT_TRACE_SHALLOW")
        .env_remove("GIT_TRACE2")
        .env_remove("GIT_TRACE2_EVENT")
        .env_remove("GIT_TRACE2_PERF")
        .env_remove("GIT_CURL_VERBOSE")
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
        ]);
    Ok(command)
}

pub(super) async fn run_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut command = git_command(root)?;
    command.args(args);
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
    match action {
        Op::GitHistoryPage { before } => return history_page(&root, before.as_deref()).await,
        Op::GitCommitDetail { commit } => return commit_detail(&root, &commit).await,
        Op::GitCommitFileDiff { commit, path } => {
            return commit_file_diff(&root, &commit, &path).await;
        }
        _ => (),
    }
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

fn commit_id(id: &str, object_format: &str) -> Result<()> {
    let expected = match object_format {
        "sha1" => 40,
        "sha256" => 64,
        _ => bail!("unsupported Git object format"),
    };
    ensure!(
        id.len() == expected && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid commit id"
    );
    Ok(())
}

async fn validate_commit(root: &Path, id: &str) -> Result<()> {
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    commit_id(id, format.trim())?;
    run(root, &["merge-base", "--is-ancestor", id, "HEAD"]).await?;
    Ok(())
}

#[derive(serde::Serialize)]
struct CommitRow {
    id: String,
    date: String,
    author: String,
    subject: String,
}

async fn history_page(root: &Path, before: Option<&str>) -> Result<Reply> {
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    let start = if let Some(before) = before {
        commit_id(before, format.trim())?;
        validate_commit(root, before).await?;
        match run(root, &["rev-parse", "--verify", &format!("{before}^1")]).await {
            Ok(parent) => Some(parent.trim().to_owned()),
            Err(_) => {
                return Ok(Reply::Text(
                    json!({ "commits": [], "next": null }).to_string(),
                ));
            }
        }
    } else {
        None
    };
    let mut args = vec![
        "log",
        "--first-parent",
        "--format=%H%x1f%aI%x1f%<(80,trunc)%an%x1f%<(240,trunc)%s",
        "-n",
        "51",
    ];
    if let Some(start) = &start {
        args.push(start);
    }
    let output = run(root, &args).await?;
    ensure!(
        output.len() <= 512 * 1024,
        "Git history page exceeds 512 KiB"
    );
    let mut commits: Vec<CommitRow> = output
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\x1f');
            Some(CommitRow {
                id: fields.next()?.to_owned(),
                date: fields.next()?.to_owned(),
                author: fields.next()?.trim_end().to_owned(),
                subject: fields.next()?.trim_end().to_owned(),
            })
        })
        .collect();
    ensure!(commits.len() <= 51, "Git returned too many history entries");
    let next = if commits.len() > 50 {
        commits.truncate(50);
        commits.last().map(|commit| commit.id.clone())
    } else {
        None
    };
    Ok(Reply::Text(
        json!({ "commits": commits, "next": next }).to_string(),
    ))
}

async fn changed_paths(root: &Path, commit: &str) -> Result<Vec<String>> {
    let bytes = run_bytes(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-only",
            "-r",
            "-z",
            "--no-renames",
            commit,
        ],
    )
    .await?;
    let paths: Vec<_> = bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    ensure!(paths.len() <= 2000, "commit has too many files to preview");
    Ok(paths)
}

async fn commit_detail(root: &Path, commit: &str) -> Result<Reply> {
    validate_commit(root, commit).await?;
    let bytes = run_bytes(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--root",
            "--format=fuller",
            "--stat",
            commit,
            "--",
        ],
    )
    .await?;
    ensure!(bytes.len() <= 1024 * 1024, "commit detail exceeds 1 MiB");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let files = changed_paths(root, commit).await?;
    Ok(Reply::Text(
        json!({ "id": commit, "text": text, "files": files }).to_string(),
    ))
}

fn valid_changed_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

async fn commit_file_diff(root: &Path, commit: &str, path: &str) -> Result<Reply> {
    validate_commit(root, commit).await?;
    ensure!(valid_changed_path(path), "invalid commit file path");
    let files = changed_paths(root, commit).await?;
    ensure!(
        files.iter().any(|changed| changed == path),
        "file is not part of this commit"
    );
    let bytes = run_bytes(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--root",
            "--format=",
            commit,
            "--",
            path,
        ],
    )
    .await?;
    ensure!(bytes.len() <= 1024 * 1024, "file diff exceeds 1 MiB");
    Ok(Reply::Text(String::from_utf8_lossy(&bytes).into_owned()))
}

pub struct Prepared {
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
    push: Option<PushTarget>,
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

#[derive(Clone)]
struct PushTarget {
    head: String,
    branch: String,
    remote: String,
    upstream_ref: String,
    push_url_sha256: String,
}

fn remote_name(remote: &str) -> Result<()> {
    ensure!(
        !remote.is_empty()
            && remote.len() <= 100
            && !remote.starts_with(['-', '.'])
            && !remote.ends_with('.')
            && !remote.ends_with(".lock")
            && !remote.contains("..")
            && remote
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "invalid Git remote name"
    );
    Ok(())
}

fn push_url(url: &str) -> Result<()> {
    ensure!(
        !url.is_empty() && !url.chars().any(char::is_control),
        "invalid push URL"
    );
    let scheme = url.find("://").map(|index| &url[..index]).or_else(|| {
        let index = url.find("::")?;
        let scheme = &url[..index];
        (scheme
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)))
        .then_some(scheme)
    });
    if let Some(scheme) = scheme {
        ensure!(
            matches!(
                scheme.to_ascii_lowercase().as_str(),
                "file" | "git" | "http" | "https" | "ssh"
            ),
            "unsupported push URL protocol"
        );
    }
    Ok(())
}

async fn resolve_push(root: &Path) -> Result<PushTarget> {
    let branch = run(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .map_err(|_| anyhow::anyhow!("cannot push from a detached HEAD"))?;
    let branch = branch.trim().to_owned();
    ensure!(!branch.is_empty(), "cannot push from a detached HEAD");
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    let head = run(root, &["rev-parse", "--verify", "HEAD"])
        .await
        .map_err(|_| anyhow::anyhow!("no commit to push"))?;
    let head = head.trim().to_owned();
    commit_id(&head, format.trim())?;
    let remote = run(
        root,
        &["config", "--get", &format!("branch.{branch}.remote")],
    )
    .await
    .map_err(|_| anyhow::anyhow!("current branch has no upstream"))?;
    let remote = remote.trim().to_owned();
    ensure!(!remote.is_empty(), "current branch has no upstream");
    remote_name(&remote)?;
    let upstream_ref = run(
        root,
        &["config", "--get", &format!("branch.{branch}.merge")],
    )
    .await
    .map_err(|_| anyhow::anyhow!("current branch has no upstream"))?;
    let upstream_ref = upstream_ref.trim().to_owned();
    ensure!(
        upstream_ref.starts_with("refs/heads/"),
        "unsupported upstream ref"
    );
    run(root, &["check-ref-format", &upstream_ref]).await?;
    let urls = run_bytes(root, &["remote", "get-url", "--push", "--all", &remote])
        .await
        .map_err(|_| anyhow::anyhow!("upstream remote has no push URL"))?;
    let urls = std::str::from_utf8(&urls).map_err(|_| anyhow::anyhow!("invalid push URL"))?;
    let mut urls = urls.lines();
    let url = urls
        .next()
        .ok_or_else(|| anyhow::anyhow!("upstream remote has no push URL"))?;
    ensure!(
        urls.next().is_none(),
        "multiple push URLs are not supported"
    );
    push_url(url)?;
    Ok(PushTarget {
        head,
        branch,
        remote,
        upstream_ref,
        push_url_sha256: format!("{:x}", Sha256::digest(url.as_bytes())),
    })
}

async fn execute_push(root: &Path, target: &PushTarget) -> Result<()> {
    let mirror = format!("remote.{}.mirror=false", target.remote);
    let refspec = format!("{}:{}", target.head, target.upstream_ref);
    let mut command = git_command(root)?;
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .args([
            "-c",
            &mirror,
            "-c",
            "core.askPass=",
            "push",
            "--no-verify",
            "--no-force",
            "--no-follow-tags",
            "--no-tags",
            "--no-mirror",
            "--no-prune",
            "--no-signed",
            "--no-progress",
            "--recurse-submodules=no",
            "--receive-pack=git-receive-pack",
            "--",
            &target.remote,
            &refspec,
        ]);
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            // A new session gives git and its ssh/curl helpers one process
            // group to kill together and detaches any controlling terminal,
            // so OpenSSH fails instead of waiting for an interactive prompt.
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let pid = child.id();
    match timeout(PUSH_TIMEOUT, child.wait()).await {
        Ok(status) => {
            ensure!(status?.success(), "Git push failed");
            Ok(())
        }
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = pid {
                unsafe {
                    libc::killpg(pid as i32, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!("Git 推送超时，请核对远端分支是否已更新")
        }
    }
}

struct Snapshot {
    details: String,
    push: Option<PushTarget>,
}

async fn snapshot(root: &Path, change: &Change, worktrees: Option<&Path>) -> Result<Snapshot> {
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
    let mut push = None;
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
        Change::Push => {
            let target = resolve_push(root).await?;
            review["head"] = json!(&target.head);
            review["branch"] = json!(&target.branch);
            review["remote"] = json!(&target.remote);
            review["upstream_ref"] = json!(&target.upstream_ref);
            review["push_url_sha256"] = json!(&target.push_url_sha256);
            push = Some(target);
        }
    }
    let text = review.to_string();
    ensure!(text.len() <= 2 * 1024 * 1024, "review limit exceeded");
    Ok(Snapshot {
        details: text,
        push,
    })
}
pub async fn prepare(
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
) -> Result<Prepared> {
    let snapshot = snapshot(&root, &change, worktrees.as_deref()).await?;
    Ok(Prepared {
        root,
        change,
        worktrees,
        push: snapshot.push,
        details: snapshot.details,
    })
}
pub async fn apply(prepared: Prepared) -> Result<()> {
    let Prepared {
        root,
        change,
        worktrees,
        push,
        details,
    } = prepared;
    ensure!(
        snapshot(&root, &change, worktrees.as_deref())
            .await?
            .details
            == details,
        "repository changed during review"
    );
    let adding = matches!(&change, Change::AddWorktree { .. });
    match change {
        Change::Stage { path } => {
            run(&root, &["add", "--", &path]).await?;
        }
        Change::Unstage { path } => {
            if run(&root, &["rev-parse", "--verify", "HEAD"]).await.is_ok() {
                run(&root, &["restore", "--staged", "--", &path]).await?;
            } else {
                run(&root, &["rm", "--cached", "--", &path]).await?;
            }
        }
        Change::Commit { message } => {
            run(&root, &["commit", "--no-gpg-sign", "-m", &message]).await?;
        }
        Change::CreateBranch { branch } => {
            run(&root, &["branch", &branch]).await?;
        }
        Change::SwitchBranch { branch } => {
            run(&root, &["switch", "--no-guess", &branch]).await?;
        }
        Change::AddWorktree { branch } | Change::RemoveWorktree { branch } => {
            let path = location(worktrees.as_deref(), &branch)?;
            let path = path.to_str().context("expected UTF-8 worktree path")?;
            if adding {
                run(
                    &root,
                    &["worktree", "add", "-b", &branch, "--", path, "HEAD"],
                )
                .await?;
            } else {
                run(&root, &["worktree", "remove", "--", path]).await?;
            }
        }
        Change::Push => {
            let target = push.context("missing approved push target")?;
            execute_push(&root, &target).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use std::process::Command;

    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(root: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    }

    fn repo(format: Option<&str>) -> TempRepo {
        let path = std::env::temp_dir().join(format!("aster-git-history-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let temp = TempRepo(path);
        let mut args = vec!["init", "-q"];
        if let Some(format) = format {
            args.extend(["--object-format", format]);
        }
        let initialized = Command::new("git")
            .arg(args[0])
            .args(&args[1..])
            .current_dir(&temp.0)
            .output()
            .unwrap();
        assert!(
            initialized.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&initialized.stderr)
        );
        assert!(
            git(&temp.0, &["config", "user.name", "Test Author"])
                .status
                .success()
        );
        assert!(
            git(&temp.0, &["config", "user.email", "test@example.invalid"])
                .status
                .success()
        );
        temp
    }

    fn commit_file(repo: &TempRepo, path: &str, body: &str, message: &str) -> String {
        let target = repo.0.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, body).unwrap();
        assert!(git(&repo.0, &["add", "--", path]).status.success());
        assert!(
            git(&repo.0, &["commit", "-q", "-m", message])
                .status
                .success()
        );
        String::from_utf8(git(&repo.0, &["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_owned()
    }

    #[tokio::test]
    async fn history_details_and_file_diff_are_read_only_and_hash_format_aware() {
        for format in [None, Some("sha256")] {
            let repo = repo(format);
            let first = commit_file(&repo, "src/main.rs", "one\n", "first");
            let second = commit_file(&repo, "src/main.rs", "one\ntwo\n", "second");
            let object_format = run(&repo.0, &["rev-parse", "--show-object-format"])
                .await
                .unwrap();
            let expected = if object_format.trim() == "sha256" {
                64
            } else {
                40
            };
            assert_eq!(second.len(), expected);

            let Reply::Text(page) = read(repo.0.clone(), Op::GitHistoryPage { before: None })
                .await
                .unwrap()
            else {
                panic!("expected history page")
            };
            let page: serde_json::Value = serde_json::from_str(&page).unwrap();
            assert_eq!(page["commits"].as_array().unwrap().len(), 2);
            assert_eq!(page["commits"][0]["id"], second);
            let Reply::Text(detail) = read(
                repo.0.clone(),
                Op::GitCommitDetail {
                    commit: second.clone(),
                },
            )
            .await
            .unwrap() else {
                panic!("expected commit detail")
            };
            let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
            assert_eq!(detail["files"][0], "src/main.rs");
            let Reply::Text(diff) = read(
                repo.0.clone(),
                Op::GitCommitFileDiff {
                    commit: second,
                    path: "src/main.rs".into(),
                },
            )
            .await
            .unwrap() else {
                panic!("expected file diff")
            };
            assert!(diff.contains("+two"));
            assert!(
                read(
                    repo.0.clone(),
                    Op::GitCommitDetail {
                        commit: "HEAD".into()
                    }
                )
                .await
                .is_err()
            );
            assert!(
                read(
                    repo.0.clone(),
                    Op::GitCommitFileDiff {
                        commit: first,
                        path: "../outside".into()
                    }
                )
                .await
                .is_err()
            );
        }
    }

    #[tokio::test]
    async fn history_pages_are_bounded_and_details_reject_unreachable_commits() {
        let repo = repo(None);
        let mut commits = Vec::new();
        for index in 0..51 {
            commits.push(commit_file(
                &repo,
                "history.txt",
                &format!("{index}\n"),
                &format!("entry {index}"),
            ));
        }
        let Reply::Text(first_json) = read(repo.0.clone(), Op::GitHistoryPage { before: None })
            .await
            .unwrap()
        else {
            panic!("expected first history page")
        };
        let first: serde_json::Value = serde_json::from_str(&first_json).unwrap();
        assert_eq!(first["commits"].as_array().unwrap().len(), 50);
        assert_eq!(first["commits"][0]["id"], commits[50]);
        let next = first["next"].as_str().unwrap();
        assert_eq!(next, commits[1]);

        let Reply::Text(second_json) = read(
            repo.0.clone(),
            Op::GitHistoryPage {
                before: Some(next.to_owned()),
            },
        )
        .await
        .unwrap() else {
            panic!("expected second history page")
        };
        let second: serde_json::Value = serde_json::from_str(&second_json).unwrap();
        assert_eq!(second["commits"].as_array().unwrap().len(), 1);
        assert_eq!(second["commits"][0]["id"], commits[0]);
        assert!(second["next"].is_null());

        assert!(
            read(
                repo.0.clone(),
                Op::GitCommitDetail {
                    commit: "not-a-commit".into(),
                },
            )
            .await
            .is_err()
        );
    }
}
