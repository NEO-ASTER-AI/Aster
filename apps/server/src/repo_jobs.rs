//! Admin-only GitHub repository search and background `git clone` jobs on this
//! host. Cloning never runs a shell, disables interactive credential prompts,
//! never embeds tokens in URLs, and never overwrites an existing non-empty dir.
use crate::dev_tools::sanitize_cli_error;
use crate::{Api, auth::Actor};
use aster_protocol::{
    Reply, RepoAction, RepoCandidate, RepoCloneKind, RepoCloneState, RepoReply, RepoSearchResult,
    Role,
};
use axum::http::StatusCode;
use serde_json::Value;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    process::Command,
    sync::{Mutex as TokioMutex, watch},
    time::timeout,
};

const CLONE_TIMEOUT_SECS: u64 = 300;
const SEARCH_TIMEOUT_SECS: u64 = 12;

struct ClonePlan {
    url: String,
    parent: PathBuf,
    target: PathBuf,
    repo_name: String,
    existed_before: bool,
}

pub struct RepoClones {
    inner: Arc<Mutex<Option<Attempt>>>,
    start_lock: Arc<TokioMutex<()>>,
    git: PathBuf,
    gh: PathBuf,
    extra_git_env: Vec<(String, String)>,
}

struct Attempt {
    id: String,
    state: RepoCloneState,
    cancel: watch::Sender<bool>,
}

impl Default for RepoClones {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
            start_lock: Arc::new(TokioMutex::new(())),
            git: PathBuf::from("git"),
            gh: PathBuf::from("gh"),
            extra_git_env: Vec::new(),
        }
    }
}

fn valid_segment(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 100
        && part != "."
        && part != ".."
        && !part.starts_with('-')
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Accepts owner/repo, https://github.com/... , git@github.com:... and returns a
/// canonical token-free clone URL.
pub(crate) fn normalize_repo_url(input: &str) -> Result<String, String> {
    let s = input.trim();
    if s.is_empty() || s.len() > 300 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("仓库地址为空、过长或包含空白/控制字符".into());
    }
    if s.starts_with('-') {
        return Err("仓库地址不能是命令行参数".into());
    }
    if let Some((owner, name)) = parse_owner_repo(s) {
        return Ok(format!("https://github.com/{owner}/{name}"));
    }
    for prefix in ["https://github.com/", "http://github.com/"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            if let Some((owner, name)) = parse_owner_repo(rest) {
                return Ok(format!("https://github.com/{owner}/{name}"));
            }
            return Err(
                "GitHub 仓库地址需为 https://github.com/<用户或组织>/<仓库>，不能带子目录或查询参数"
                    .into(),
            );
        }
    }
    if let Some(rest) = s.strip_prefix("git@github.com:") {
        if let Some((owner, name)) = parse_owner_repo(rest) {
            return Ok(format!("git@github.com:{owner}/{name}.git"));
        }
        return Err("SSH 仓库地址格式无效，示例：git@github.com:owner/repo.git".into());
    }
    if let Some(rest) = s.strip_prefix("ssh://git@github.com/") {
        if let Some((owner, name)) = parse_owner_repo(rest) {
            return Ok(format!("git@github.com:{owner}/{name}.git"));
        }
        return Err("SSH 仓库地址格式无效，示例：git@github.com:owner/repo.git".into());
    }
    Err("仅支持 GitHub 仓库（owner/repo、https://github.com/owner/repo 或 git@github.com:owner/repo）".into())
}

fn parse_owner_repo(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let mut parts = trimmed.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() || !valid_segment(owner) || !valid_segment(name) {
        return None;
    }
    Some((owner.to_owned(), name.to_owned()))
}

fn repo_name_from_url(normalized_url: &str) -> Option<String> {
    let tail = normalized_url
        .strip_prefix("https://github.com/")
        .or_else(|| normalized_url.strip_prefix("git@github.com:"))?;
    let (_, name) = tail.split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    valid_segment(name).then(|| name.to_owned())
}

/// Windows canonicalize() returns `\\?\` verbatim paths which Git for Windows
/// rejects for work tree directories. Strip them back to normal paths.
pub(crate) fn strip_verbatim(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

async fn plan_clone(url: &str, parent_dir: &str) -> Result<ClonePlan, String> {
    let url = normalize_repo_url(url)?;
    let repo_name = repo_name_from_url(&url).ok_or_else(|| "无法解析仓库名称".to_owned())?;
    let parent_raw = parent_dir.trim();
    let parent_path = PathBuf::from(parent_raw);
    if parent_raw.is_empty() || !parent_path.is_absolute() {
        return Err("本地保存父目录必须是目标主机上的绝对路径".into());
    }
    let parent = strip_verbatim(
        tokio::fs::canonicalize(&parent_path)
            .await
            .map_err(|_| "目标父目录不存在或无法访问，请先选择已存在的目录".to_owned())?,
    );
    if !parent.is_dir() {
        return Err("目标父路径不是目录".into());
    }
    let target = parent.join(&repo_name);
    if target.parent() != Some(parent.as_path()) {
        return Err("目标目录路径越界".into());
    }
    let mut existed_before = false;
    match tokio::fs::metadata(&target).await {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err("目标位置已存在同名文件，请更换父目录".into());
            }
            let mut entries = tokio::fs::read_dir(&target)
                .await
                .map_err(|_| "无法读取同名目标目录".to_owned())?;
            if entries
                .next_entry()
                .await
                .map_err(|_| "无法读取目标目录内容".to_owned())?
                .is_some()
            {
                return Err(format!(
                    "目标目录「{repo_name}」已存在且非空，为避免覆盖已有文件已拒绝拉取"
                ));
            }
            existed_before = true;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("无法检查目标目录状态".into()),
    }
    Ok(ClonePlan {
        url,
        parent,
        target,
        repo_name,
        existed_before,
    })
}

async fn remove_partial(plan: &ClonePlan) {
    if plan.existed_before {
        return;
    }
    if plan.target.parent() != Some(plan.parent.as_path()) {
        return;
    }
    if plan.target.file_name().and_then(|s| s.to_str()) != Some(plan.repo_name.as_str()) {
        return;
    }
    let _ = tokio::fs::remove_dir_all(&plan.target).await;
}

enum CloneOutcome {
    Completed(std::process::Output),
    TimedOut,
    Cancelled,
    SpawnError(String),
}

fn failed_state(id: String, message: String) -> RepoCloneState {
    RepoCloneState {
        kind: RepoCloneKind::Failed,
        id,
        root: None,
        message: Some(message),
    }
}

impl RepoClones {
    pub fn status(&self, id: Option<&str>) -> RepoCloneState {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.as_ref() {
            Some(attempt) if id.is_none_or(|wanted| wanted.is_empty() || wanted == attempt.id) => {
                attempt.state.clone()
            }
            Some(attempt) if attempt.state.kind == RepoCloneKind::Running => attempt.state.clone(),
            _ => RepoCloneState {
                id: id.unwrap_or_default().to_owned(),
                ..Default::default()
            },
        }
    }

    pub fn cancel(&self) -> RepoCloneState {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(attempt) = guard.as_mut()
            && attempt.state.kind == RepoCloneKind::Running
        {
            let _ = attempt.cancel.send(true);
            attempt.state.kind = RepoCloneKind::Cancelled;
            attempt.state.message = Some("已取消克隆".into());
            return attempt.state.clone();
        }
        guard
            .as_ref()
            .map(|attempt| attempt.state.clone())
            .unwrap_or_default()
    }

    pub async fn start(&self, id: String, url: String, parent_dir: String) -> RepoCloneState {
        if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
            return failed_state(id, "任务标识无效".into());
        }
        let _start_guard = self.start_lock.lock().await;
        let plan = match plan_clone(&url, &parent_dir).await {
            Ok(plan) => plan,
            Err(message) => return failed_state(id, message),
        };
        {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard
                .as_ref()
                .is_some_and(|attempt| attempt.state.kind == RepoCloneKind::Running)
            {
                return failed_state(id, "已有仓库正在拉取中，请等待完成或先取消当前任务".into());
            }
        }
        let initial = RepoCloneState {
            kind: RepoCloneKind::Running,
            id: id.clone(),
            root: None,
            message: Some("正在拉取 GitHub 仓库…".into()),
        };
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        *self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Attempt {
            id: id.clone(),
            state: initial.clone(),
            cancel: cancel_tx,
        });
        let inner = Arc::clone(&self.inner);
        let git = self.git.clone();
        let extra_git_env = self.extra_git_env.clone();
        tokio::spawn(async move {
            let running = *cancel_rx.borrow();
            let outcome = if running {
                CloneOutcome::Cancelled
            } else {
                let mut cmd = Command::new(&git);
                cmd.arg("clone")
                    .arg("--")
                    .arg(&plan.url)
                    .arg(&plan.target)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .env_remove("ASTER_TOKEN")
                    .env_remove("ASTER_RELAY_TOKEN")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .env("GCM_INTERACTIVE", "Never")
                    .envs(extra_git_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                tokio::select! {
                    res = timeout(Duration::from_secs(CLONE_TIMEOUT_SECS), cmd.output()) => {
                        match res {
                            Ok(Ok(out)) => CloneOutcome::Completed(out),
                            Ok(Err(err)) => CloneOutcome::SpawnError(err.to_string()),
                            Err(_) => CloneOutcome::TimedOut,
                        }
                    }
                    _ = cancel_rx.changed() => CloneOutcome::Cancelled,
                }
            };
            match outcome {
                CloneOutcome::Completed(out) if out.status.success() => {
                    let target = strip_verbatim(
                        tokio::fs::canonicalize(&plan.target)
                            .await
                            .unwrap_or_else(|_| plan.target.clone()),
                    );
                    let root = target.to_string_lossy().into_owned();
                    update_attempt(&inner, &id, |state| {
                        state.kind = RepoCloneKind::Cloned;
                        state.root = Some(root);
                        state.message = Some("仓库已拉取完成".into());
                    });
                }
                CloneOutcome::Completed(out) => {
                    remove_partial(&plan).await;
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let message = sanitize_cli_error(&stderr, 400);
                    let message = if message.trim().is_empty() {
                        format!("git clone 失败（退出码 {:?}）", out.status.code())
                    } else {
                        message
                    };
                    update_attempt(&inner, &id, |state| {
                        state.kind = RepoCloneKind::Failed;
                        state.message = Some(message);
                    });
                }
                CloneOutcome::TimedOut => {
                    remove_partial(&plan).await;
                    update_attempt(&inner, &id, |state| {
                        state.kind = RepoCloneKind::Failed;
                        state.message = Some("仓库拉取超过 5 分钟未完成，已中止".into());
                    });
                }
                CloneOutcome::Cancelled => {
                    remove_partial(&plan).await;
                    update_attempt(&inner, &id, |state| {
                        state.kind = RepoCloneKind::Cancelled;
                        state.message = Some("已取消克隆".into());
                    });
                }
                CloneOutcome::SpawnError(err) => {
                    let message = if git.as_os_str() == "git" && err.contains("not found")
                        || err.contains("系统找不到")
                        || err.contains("No such file")
                    {
                        "主机未找到 git，无法拉取仓库".into()
                    } else {
                        format!("无法启动 git：{}", sanitize_cli_error(&err, 200))
                    };
                    update_attempt(&inner, &id, |state| {
                        state.kind = RepoCloneKind::Failed;
                        state.message = Some(message);
                    });
                }
            }
        });
        initial
    }

    pub async fn search(&self, query: String) -> RepoSearchResult {
        let q = query.trim().to_owned();
        let mut out = self.search_inner(query).await;
        out.query = q;
        out
    }

    async fn search_inner(&self, query: String) -> RepoSearchResult {
        let q = query.trim().to_owned();
        if q.len() > 120 || q.chars().any(char::is_control) {
            return RepoSearchResult {
                gh_available: true,
                note: Some("搜索关键词过长或包含非法字符，可直接粘贴仓库地址".into()),
                ..Default::default()
            };
        }
        let mut cmd = Command::new(&self.gh);
        if q.is_empty() {
            cmd.args([
                "repo",
                "list",
                "--limit",
                "30",
                "--json",
                SEARCH_REPO_LIST_FIELDS,
            ]);
        } else {
            cmd.args([
                "search",
                "repos",
                "--limit",
                "30",
                "--json",
                SEARCH_QUERY_FIELDS,
                "--",
            ]);
            cmd.arg(&q);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_remove("ASTER_TOKEN")
            .env_remove("ASTER_RELAY_TOKEN");
        let out = match timeout(Duration::from_secs(SEARCH_TIMEOUT_SECS), cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(_)) => {
                return RepoSearchResult {
                    note: Some(
                        "主机未安装或未找到 gh CLI；可直接在下方粘贴 GitHub 仓库地址拉取".into(),
                    ),
                    ..Default::default()
                };
            }
            Err(_) => {
                return RepoSearchResult {
                    gh_available: true,
                    note: Some("GitHub 仓库查询超时，可直接粘贴仓库地址拉取".into()),
                    ..Default::default()
                };
            }
        };
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
            let auth_issue = stderr.contains("gh auth login")
                || stderr.contains("not logged")
                || stderr.contains("authentication")
                || stderr.contains("401")
                || stderr.contains("403")
                || stderr.contains("token");
            let note = if auth_issue {
                "gh CLI 未登录或令牌权限不足（私有库不可见）；可直接粘贴 GitHub 仓库地址拉取，或在「设置 › 开发工具」中登录 GitHub".into()
            } else {
                let clean = sanitize_cli_error(&String::from_utf8_lossy(&out.stderr), 200);
                format!(
                    "仓库搜索未完成（{}）；可直接粘贴仓库地址拉取",
                    if clean.is_empty() {
                        "请稍后重试"
                    } else {
                        &clean
                    }
                )
            };
            return RepoSearchResult {
                query: String::new(),
                gh_available: true,
                gh_signed_in: !auth_issue,
                items: Vec::new(),
                note: Some(note),
            };
        }
        let values: Vec<Value> = match serde_json::from_slice(&out.stdout) {
            Ok(values) => values,
            Err(_) => {
                return RepoSearchResult {
                    gh_available: true,
                    gh_signed_in: true,
                    note: Some("仓库列表解析失败，可直接粘贴仓库地址拉取".into()),
                    ..Default::default()
                };
            }
        };
        let mut items = Vec::new();
        for value in values.into_iter().take(30) {
            let full_name = value["nameWithOwner"]
                .as_str()
                .or_else(|| value["fullName"].as_str())
                .unwrap_or_default()
                .to_owned();
            if parse_owner_repo(&full_name).is_none() {
                continue;
            }
            let safe_url = format!("https://github.com/{full_name}");
            let url = value["url"]
                .as_str()
                .filter(|u| u.starts_with("https://github.com/") && !u.contains('@'))
                .map(str::to_owned)
                .unwrap_or(safe_url);
            items.push(RepoCandidate {
                full_name,
                url,
                description: value["description"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
                private: value["isPrivate"].as_bool().unwrap_or(false),
                visibility: value["visibility"].as_str().unwrap_or_default().to_owned(),
            });
        }
        RepoSearchResult {
            query: String::new(),
            gh_available: true,
            gh_signed_in: true,
            items,
            note: None,
        }
    }
}

const SEARCH_REPO_LIST_FIELDS: &str = "nameWithOwner,url,isPrivate,description,visibility";
const SEARCH_QUERY_FIELDS: &str = "fullName,url,isPrivate,description,visibility";

fn update_attempt(
    inner: &Arc<Mutex<Option<Attempt>>>,
    id: &str,
    f: impl FnOnce(&mut RepoCloneState),
) {
    let mut guard = inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(attempt) = guard.as_mut()
        && attempt.id == id
    {
        f(&mut attempt.state);
    }
}

pub async fn dispatch(api: &Api, actor: &Actor, action: RepoAction) -> Result<Reply, StatusCode> {
    if actor.role != Role::Admin {
        return Err(StatusCode::FORBIDDEN);
    }
    match action {
        RepoAction::Search { query } => Ok(Reply::Repo(RepoReply::Search(
            api.repo_clones.search(query).await,
        ))),
        RepoAction::CloneStart {
            id,
            url,
            parent_dir,
        } => {
            if !api.allow_project_registration {
                return Err(StatusCode::FORBIDDEN);
            }
            let _ = api
                .db
                .log(actor.id.clone(), "repo_clone_requested", url.clone())
                .await;
            let state = api.repo_clones.start(id, url, parent_dir).await;
            Ok(Reply::Repo(RepoReply::Clone(state)))
        }
        RepoAction::CloneStatus { id } => Ok(Reply::Repo(RepoReply::Clone(
            api.repo_clones.status(id.as_deref()),
        ))),
        RepoAction::CloneCancel => {
            let _ = api
                .db
                .log(actor.id.clone(), "repo_clone_cancelled", String::new())
                .await;
            Ok(Reply::Repo(RepoReply::Clone(api.repo_clones.cancel())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_url_normalization_and_injection_rejection() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\work\repo")),
            PathBuf::from(r"C:\work\repo")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\srv\share")
        );
        assert_eq!(
            normalize_repo_url("getpaseo/paseo").unwrap(),
            "https://github.com/getpaseo/paseo"
        );
        assert_eq!(
            normalize_repo_url("https://github.com/owner/repo.git/").unwrap(),
            "https://github.com/owner/repo"
        );
        assert_eq!(
            normalize_repo_url("git@github.com:owner/repo.git").unwrap(),
            "git@github.com:owner/repo.git"
        );
        assert_eq!(
            normalize_repo_url("ssh://git@github.com/owner/repo").unwrap(),
            "git@github.com:owner/repo.git"
        );
        for bad in [
            "",
            "--upload-pack=touch /tmp/pwn",
            "-u evil",
            "file:///tmp/repo",
            "ext::sh -c touch",
            "https://evil.example.com/owner/repo",
            "https://user:pass@github.com/owner/repo",
            "https://github.com/owner/repo/tree/main",
            "https://github.com/owner/repo?x=1",
            "../owner/repo",
            "owner/..",
            "owner/repo extra",
        ] {
            assert!(normalize_repo_url(bad).is_err(), "should reject: {bad}");
        }
    }

    #[tokio::test]
    async fn plan_rejects_nonexistent_or_nonempty_targets_and_never_deletes_user_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().to_str().unwrap().to_owned();
        assert!(plan_clone("owner/repo", "relative/dir").await.is_err());
        assert!(
            plan_clone("owner/repo", "/nonexistent-dir-xyz-9999")
                .await
                .is_err()
        );

        let plan = plan_clone("owner/repo", &parent).await.unwrap();
        assert!(!plan.existed_before);
        tokio::fs::create_dir_all(plan.target.join("inner"))
            .await
            .unwrap();
        assert!(
            plan_clone("owner/repo", &parent).await.is_err(),
            "non-empty target rejected"
        );
        // Never auto-deletes a target that existed before the job started.
        let existed_plan = ClonePlan {
            existed_before: true,
            ..plan
        };
        remove_partial(&existed_plan).await;
        assert!(existed_plan.target.exists());
    }

    #[cfg(test)]
    impl RepoClones {
        fn with_git_env(extra: Vec<(String, String)>) -> Self {
            Self {
                extra_git_env: extra,
                ..Self::default()
            }
        }
    }

    #[tokio::test]
    async fn real_offline_git_clone_task_produces_cloned_repo_and_never_overwrites() {
        use std::process::Command as StdCommand;
        let fixture_dir = tempfile::tempdir().unwrap();
        let fixture_repo = fixture_dir.path().join("source-repo");
        std::fs::create_dir_all(&fixture_repo).unwrap();
        let run_git = |args: &[&str], cwd: &PathBuf| {
            let out = StdCommand::new("git")
                .args(args)
                .current_dir(cwd)
                .env("GIT_TERMINAL_PROMPT", "0")
                .output()
                .expect("run git for fixture");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init"], &fixture_repo);
        run_git(
            &["config", "user.email", "test@example.invalid"],
            &fixture_repo,
        );
        run_git(&["config", "user.name", "Fixture"], &fixture_repo);
        std::fs::write(fixture_repo.join("README.md"), "cloned content\n").unwrap();
        run_git(&["add", "README.md"], &fixture_repo);
        run_git(&["commit", "-m", "init"], &fixture_repo);

        let canonical = std::fs::canonicalize(&fixture_repo).unwrap();
        let path_str = canonical.to_string_lossy().replace('\\', "/");
        let clean_path = path_str.strip_prefix("//?/").unwrap_or(&path_str);
        let file_url = format!("file:///{clean_path}");
        let key = format!("url.{file_url}.insteadOf");
        let repos = RepoClones::with_git_env(vec![
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), key),
            (
                "GIT_CONFIG_VALUE_0".into(),
                "https://github.com/fixture-owner/fixture-repo".into(),
            ),
        ]);

        let target_parent = tempfile::tempdir().unwrap();
        let parent_str = target_parent.path().to_str().unwrap().to_owned();
        let started = repos
            .start(
                "job-e2e".into(),
                "fixture-owner/fixture-repo".into(),
                parent_str.clone(),
            )
            .await;
        assert_eq!(started.kind, RepoCloneKind::Running, "{started:?}");
        let mut final_state = started;
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            final_state = repos.status(Some("job-e2e"));
            if final_state.kind != RepoCloneKind::Running {
                break;
            }
        }
        assert_eq!(final_state.kind, RepoCloneKind::Cloned, "{final_state:?}");
        let root = final_state.root.expect("cloned root returned");
        assert!(std::path::Path::new(&root).join("README.md").is_file());
        assert!(std::path::Path::new(&root).join(".git").is_dir());

        // Second clone to the same parent now sees a non-empty directory and refuses without touching files.
        let second = repos
            .start(
                "job-e2e-2".into(),
                "fixture-owner/fixture-repo".into(),
                parent_str,
            )
            .await;
        assert_eq!(second.kind, RepoCloneKind::Failed);
        assert!(second.message.unwrap_or_default().contains("非空"));
        assert!(std::path::Path::new(&root).join("README.md").is_file());
    }
}
