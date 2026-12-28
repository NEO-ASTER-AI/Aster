use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{Reply, WorkspaceAction};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

pub async fn read(root: PathBuf, action: WorkspaceAction) -> Result<Reply> {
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
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--no-optional-locks",
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
        ]);
    match action {
        WorkspaceAction::GitStatus => {
            command.args(["status", "--short", "--branch", "--ignore-submodules=all"]);
        }
        WorkspaceAction::GitBranches => {
            command.args(["branch", "--list", "--no-color"]);
        }
        WorkspaceAction::Worktrees => {
            command.args(["worktree", "list", "--porcelain"]);
        }
        WorkspaceAction::GitDiff { staged } => {
            command.args([
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--ignore-submodules=all",
            ]);
            if staged {
                command.arg("--cached");
            }
            command.arg("--");
        }
        _ => bail!("invalid Git operation"),
    }
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().context("missing git stdout")?;
    timeout(Duration::from_secs(15), async {
        let mut output = Vec::new();
        const LIMIT: u64 = 4 * 1024 * 1024;
        stdout.take(LIMIT + 1).read_to_end(&mut output).await?;
        ensure!(output.len() as u64 <= LIMIT, "Git output exceeds 4 MiB");
        ensure!(child.wait().await?.success(), "Git command failed");
        Ok(Reply::Text(String::from_utf8_lossy(&output).into_owned()))
    })
    .await?
}
