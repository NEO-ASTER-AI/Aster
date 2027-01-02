//! Per-machine developer tools: Git/GitHub CLI probing, gh sign-in on the host,
//! host-scoped worktree/shell defaults, background fetch, and terminal copy/paste.

use crate::{Api, auth::Actor};
use anyhow::Result;
use aster_mcp::oauth;
use aster_protocol::{
    DevToolAction, DevToolsSettings, DevToolsStatus, GhLoginKind, GhLoginState, GhState, GhStatus,
    NewSessionWorkspace, Reply, Role, SecretString, ShellCandidate, ToolProbe,
};
use axum::http::StatusCode;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::watch,
    time::{Instant, sleep, timeout},
};

const GITHUB_HOST: &str = "github.com";
const DEVICE_URL: &str = "https://github.com/login/device";
const PROBE_TIMEOUT_SECS: u64 = 8;
const LOGIN_DEVICE_TIMEOUT_SECS: u64 = 900;
const LOGIN_TOKEN_TIMEOUT_SECS: u64 = 30;
const BACKGROUND_FETCH_INTERVAL: Duration = Duration::from_secs(300);
const FETCH_TICK: Duration = Duration::from_secs(15);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn gh_command(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN");
    command
}

fn gh_login_command(program: &Path, extra_args: &[&str]) -> Command {
    let mut args = vec![
        "auth",
        "login",
        "--hostname",
        GITHUB_HOST,
        "--git-protocol",
        "https",
    ];
    args.extend_from_slice(extra_args);
    let mut command = gh_command(program, &args);
    // gh refuses `auth login` while token environment variables take precedence.
    command
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never");
    command
}

async fn capture(command: &mut Command, seconds: u64) -> io::Result<std::process::Output> {
    timeout(Duration::from_secs(seconds), command.output())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "命令执行超时"))?
}

fn new_id() -> String {
    oauth::random_token().unwrap_or_else(|_| format!("login-{}", std::process::id()))
}

fn failed_login(id: String, message: String) -> GhLoginState {
    GhLoginState {
        kind: GhLoginKind::Failed,
        id,
        message: Some(message),
        ..Default::default()
    }
}

fn parse_git_version(output: &str) -> Option<String> {
    let first = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let version = first.strip_prefix("git version ").unwrap_or(first).trim();
    (!version.is_empty()).then(|| version.to_owned())
}

fn parse_gh_version(output: &str) -> Option<String> {
    let first = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    if let Some(rest) = first.strip_prefix("gh version ") {
        return rest
            .split_whitespace()
            .next()
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
    }
    Some(first.to_owned())
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                let mut prev_escape = false;
                for next in chars.by_ref() {
                    if next == '\x07' || (prev_escape && next == '\\') {
                        break;
                    }
                    prev_escape = next == '\x1b';
                }
            }
            _ => {}
        }
    }
    out
}

fn extract_device_code(clean: &str) -> Option<String> {
    let lower = clean.to_ascii_lowercase();
    let needle = "one-time code:";
    let pos = lower.find(needle)?;
    let rest = clean.get(pos + needle.len()..)?.trim_start();
    let raw = rest.split_whitespace().next()?;
    let code: String = raw
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .chars()
        .take(32)
        .collect();
    if (4..=32).contains(&code.len())
        && code.contains('-')
        && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Some(code)
    } else {
        None
    }
}

fn extract_device_url(clean: &str) -> Option<String> {
    for (idx, _) in clean.match_indices("https://") {
        let tail = clean.get(idx..)?;
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '\x07'))
            .unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches('.');
        if url.len() <= 200 && url.contains("/login/device") {
            return Some(url.to_owned());
        }
    }
    None
}

/// Redacts ANSI escapes, one-time codes and token-like strings from CLI error text.
pub(crate) fn sanitize_cli_error(text: &str, max_chars: usize) -> String {
    let clean = strip_ansi(text);
    let mut parts = Vec::new();
    for line in clean.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if line.is_empty() || lower.contains("one-time code:") || lower.contains("/login/device") {
            continue;
        }
        let redacted: Vec<String> = line
            .split_whitespace()
            .map(|word| {
                let token_like = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
                    .iter()
                    .any(|prefix| word.contains(prefix));
                if token_like {
                    "***".to_owned()
                } else {
                    word.to_owned()
                }
            })
            .collect();
        parts.push(redacted.join(" "));
    }
    let joined = parts.join(" · ");
    joined.chars().take(max_chars).collect()
}

fn classify_gh_error(text: &str) -> GhState {
    let lower = text.to_ascii_lowercase();
    const TRANSIENT: &[&str] = &[
        "timed out",
        "timeout",
        "network is unreachable",
        "temporary failure in name resolution",
        "could not resolve host",
        "connection reset",
        "connection refused",
        "proxyconnect",
        "tls handshake",
        "no such host",
    ];
    if TRANSIENT.iter().any(|marker| lower.contains(marker)) {
        return GhState::Unavailable;
    }
    const AUTH: &[&str] = &[
        "not logged in",
        "no oauth token",
        "bad credentials",
        "http 401",
        "401 unauthorized",
        "http 403",
        "invalid token",
        "token is invalid",
        "failed to log in",
    ];
    if AUTH.iter().any(|marker| lower.contains(marker)) {
        return GhState::SignedOut;
    }
    GhState::Unavailable
}

#[derive(Deserialize)]
struct GhHostsJson {
    #[serde(default)]
    hosts: BTreeMap<String, Vec<GhAccountJson>>,
}

#[derive(Deserialize)]
struct GhAccountJson {
    #[serde(default)]
    state: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    login: Option<String>,
    #[serde(rename = "tokenSource", default)]
    token_source: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn parse_gh_json_status(stdout: &str, version: Option<String>) -> Option<GhStatus> {
    let parsed: GhHostsJson = serde_json::from_str(stdout.trim()).ok()?;
    let empty = Vec::new();
    let accounts = parsed
        .hosts
        .get(GITHUB_HOST)
        .unwrap_or(&empty)
        .iter()
        .collect::<Vec<_>>();
    if accounts.is_empty() {
        return Some(GhStatus {
            state: GhState::SignedOut,
            version,
            ..Default::default()
        });
    }
    let active = accounts
        .iter()
        .copied()
        .find(|entry| entry.active)
        .or_else(|| accounts.first().copied())?;
    let account = clean_optional(active.login.clone());
    let token_source = clean_optional(active.token_source.clone());
    match active.state.as_str() {
        "success" => Some(GhStatus {
            state: GhState::Ready,
            version,
            account,
            token_source,
            detail: None,
        }),
        "error" => {
            let error = active.error.as_deref().unwrap_or_default();
            let detail = sanitize_cli_error(error, 200);
            Some(GhStatus {
                state: classify_gh_error(error),
                version,
                account,
                token_source,
                detail: (!detail.is_empty()).then_some(detail),
            })
        }
        _ => Some(GhStatus {
            state: GhState::Unavailable,
            version,
            account,
            token_source,
            detail: Some("gh 返回了无法识别的登录状态，请重试。".into()),
        }),
    }
}

fn parse_gh_text_status(combined: &str, exit_success: bool, version: Option<String>) -> GhStatus {
    let clean = strip_ansi(combined);
    let mut entries: Vec<(Option<String>, bool, bool)> = Vec::new();
    for line in clean.lines() {
        if let Some(pos) = line.find("Logged in to ") {
            let rest = &line[pos..];
            if let Some(marker) = rest.find(" account ").or_else(|| rest.find(" as ")) {
                let skip = if rest[marker..].starts_with(" account ") {
                    9
                } else {
                    4
                };
                let name = rest[marker + skip..]
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                entries.push(((!name.is_empty()).then_some(name), true, false));
                continue;
            }
        }
        if let Some(pos) = line.find("Failed to log in to ") {
            let rest = &line[pos..];
            let name = rest
                .find(" account ")
                .and_then(|m| rest[m + 9..].split_whitespace().next())
                .unwrap_or_default()
                .to_owned();
            entries.push(((!name.is_empty()).then_some(name), false, false));
            continue;
        }
        if line.contains("Active account: true")
            && let Some(last) = entries.last_mut()
        {
            last.2 = true;
        }
    }
    let active = entries
        .iter()
        .find(|entry| entry.2)
        .or_else(|| entries.first());
    if let Some((name, true, _)) = active {
        return GhStatus {
            state: GhState::Ready,
            version,
            account: name.clone(),
            ..Default::default()
        };
    }
    let state = if exit_success {
        GhState::Ready
    } else {
        classify_gh_error(&clean)
    };
    let detail = sanitize_cli_error(&clean, 200);
    GhStatus {
        state,
        version,
        account: active.and_then(|entry| entry.0.clone()),
        token_source: None,
        detail: if detail.is_empty() {
            None
        } else {
            Some(detail)
        },
    }
}

async fn probe_git() -> ToolProbe {
    let mut command = Command::new("git");
    command
        .arg("--version")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN");
    match capture(&mut command, 5).await {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            ToolProbe {
                found: true,
                version: parse_git_version(&text),
            }
        }
        _ => ToolProbe {
            found: false,
            version: None,
        },
    }
}

async fn probe_gh(program: &Path) -> GhStatus {
    let mut version_cmd = Command::new(program);
    version_cmd
        .arg("--version")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN");
    let version = match capture(&mut version_cmd, 5).await {
        Ok(out) if out.status.success() => parse_gh_version(&String::from_utf8_lossy(&out.stdout)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return GhStatus {
                state: GhState::NotInstalled,
                ..Default::default()
            };
        }
        Err(error) => {
            return GhStatus {
                state: GhState::Unavailable,
                detail: Some(format!("无法运行 gh：{error}")),
                ..Default::default()
            };
        }
        Ok(out) => {
            return GhStatus {
                state: GhState::Unavailable,
                detail: Some(sanitize_cli_error(
                    &String::from_utf8_lossy(&out.stderr),
                    160,
                )),
                ..Default::default()
            };
        }
    };

    let mut status_cmd = gh_command(
        program,
        &[
            "auth",
            "status",
            "--hostname",
            GITHUB_HOST,
            "--json",
            "hosts",
        ],
    );
    match capture(&mut status_cmd, PROBE_TIMEOUT_SECS).await {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(status) = parse_gh_json_status(&stdout, version.clone()) {
                return status;
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            parse_gh_text_status(
                &format!("{stdout}\n{stderr}"),
                out.status.success(),
                version,
            )
        }
        Err(error) => GhStatus {
            state: GhState::Unavailable,
            version,
            detail: Some(format!("读取 gh 登录状态超时或失败：{error}")),
            ..Default::default()
        },
    }
}

fn shell_candidates(platform: &str) -> Vec<ShellCandidate> {
    let mut result: Vec<ShellCandidate> = Vec::new();
    if platform == "windows" {
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let program_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        for (label, path) in [
            (
                "PowerShell 7",
                program_files.join("PowerShell").join("7").join("pwsh.exe"),
            ),
            (
                "Windows PowerShell",
                system_root
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe"),
            ),
            (
                "Command Prompt",
                system_root.join("System32").join("cmd.exe"),
            ),
        ] {
            if path.is_file() {
                result.push(ShellCandidate {
                    label: label.to_owned(),
                    path: path.to_string_lossy().into_owned(),
                });
            }
        }
        return result;
    }
    for (label, path) in [
        ("zsh", "/bin/zsh"),
        ("bash", "/bin/bash"),
        ("sh", "/bin/sh"),
        ("fish", "/usr/bin/fish"),
    ] {
        let p = Path::new(path);
        if p.is_file() && !result.iter().any(|item| item.label == label) {
            result.push(ShellCandidate {
                label: label.to_owned(),
                path: path.to_owned(),
            });
        }
    }
    result
}

async fn status_reply(api: &Api, role: Role, error: Option<String>) -> DevToolsStatus {
    let settings = api.execution.dev_settings();
    let program = api.gh_logins.program();
    let (git, gh) = tokio::join!(probe_git(), probe_gh(&program));
    let platform = std::env::consts::OS.to_owned();
    let default_shell = api
        .managed_shell
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            if platform == "windows" {
                "cmd.exe".to_owned()
            } else {
                "/bin/sh".to_owned()
            }
        });
    let shell_candidates = shell_candidates(&platform);
    DevToolsStatus {
        settings,
        git,
        gh,
        default_shell,
        platform,
        can_edit: role == Role::Admin,
        can_login: role == Role::Admin,
        shell_candidates,
        error,
    }
}

fn validate_settings(
    api: &Api,
    mut settings: DevToolsSettings,
) -> std::result::Result<DevToolsSettings, String> {
    let root_text = settings
        .worktree_root
        .take()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    settings.worktree_root = match root_text {
        None => None,
        Some(text) => {
            if text.contains('\0') || text.len() > 4096 {
                return Err("工作树目录路径无效。".into());
            }
            let path = PathBuf::from(&text);
            if !path.is_absolute() {
                return Err("工作树存放位置必须是目标电脑上的绝对路径。".into());
            }
            if path.exists() && !path.is_dir() {
                return Err("工作树存放位置必须是文件夹。".into());
            }
            if let Err(error) = std::fs::create_dir_all(&path) {
                return Err(format!("无法创建工作树目录：{error}"));
            }
            let dir = match path.canonicalize() {
                Ok(dir) => dir,
                Err(error) => return Err(format!("无法访问工作树目录：{error}")),
            };
            for location in api.db.project_locations().values() {
                if location.root.is_empty() {
                    continue;
                }
                let root = PathBuf::from(&location.root);
                if let Ok(root) = root.canonicalize()
                    && dir.starts_with(&root)
                {
                    return Err(format!("工作树目录不能放在项目目录内：{}", root.display()));
                }
            }
            Some(dir.to_string_lossy().into_owned())
        }
    };

    let shell_text = settings
        .shell_path
        .take()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    settings.shell_path = match shell_text {
        None => None,
        Some(text) => {
            if text.contains('\0') || text.len() > 4096 {
                return Err("Shell 程序路径无效。".into());
            }
            let path = PathBuf::from(&text);
            if !path.is_absolute() {
                return Err("Shell 程序必须使用目标电脑上的绝对路径。".into());
            }
            let real = match path.canonicalize() {
                Ok(real) => real,
                Err(_) => return Err(format!("Shell 程序不存在：{text}")),
            };
            if !real.is_file() {
                return Err("Shell 路径必须指向可执行程序文件。".into());
            }
            Some(real.to_string_lossy().into_owned())
        }
    };
    Ok(settings)
}

pub async fn dispatch(
    api: &Api,
    actor: &Actor,
    action: DevToolAction,
) -> Result<Reply, StatusCode> {
    match action {
        DevToolAction::Status => Ok(Reply::DevToolsStatus(
            status_reply(api, actor.role, None).await,
        )),
        DevToolAction::Save { settings } => match validate_settings(api, settings) {
            Ok(cleaned) => {
                api.db
                    .save_dev_tools_settings(cleaned.clone(), actor.id.clone())
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                api.execution.set_dev_settings(cleaned);
                Ok(Reply::DevToolsStatus(
                    status_reply(api, actor.role, None).await,
                ))
            }
            Err(message) => Ok(Reply::DevToolsStatus(
                status_reply(api, actor.role, Some(message)).await,
            )),
        },
        DevToolAction::LoginStart => {
            let state = api.gh_logins.start_web().await;
            if state.kind != GhLoginKind::Failed {
                let _ = api
                    .db
                    .log(actor.id.clone(), "gh_login_started", GITHUB_HOST.to_owned())
                    .await;
            }
            Ok(Reply::GhLogin(state))
        }
        DevToolAction::LoginToken { token } => {
            let state = api.gh_logins.start_token(token).await;
            let _ = api
                .db
                .log(
                    actor.id.clone(),
                    "gh_login_token_started",
                    GITHUB_HOST.to_owned(),
                )
                .await;
            Ok(Reply::GhLogin(state))
        }
        DevToolAction::LoginStatus { id } => {
            Ok(Reply::GhLogin(api.gh_logins.current(id.as_deref())))
        }
        DevToolAction::LoginCancel => Ok(Reply::GhLogin(api.gh_logins.cancel())),
        DevToolAction::Logout { account } => {
            let result = run_logout(&api.gh_logins.program(), account.clone()).await;
            let _ = api
                .db
                .log(
                    actor.id.clone(),
                    "gh_logout",
                    account.unwrap_or_else(|| GITHUB_HOST.to_owned()),
                )
                .await;
            let error = result.err();
            Ok(Reply::DevToolsStatus(
                status_reply(api, actor.role, error).await,
            ))
        }
    }
}

async fn run_logout(program: &Path, account: Option<String>) -> std::result::Result<(), String> {
    let mut args = vec!["auth", "logout", "--hostname", GITHUB_HOST];
    if let Some(account) = account.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        let valid = account.len() <= 39
            && account
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
            && account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !valid {
            return Err("GitHub 账号名称无效。".into());
        }
        args.push("--user");
        args.push(account);
    }
    let mut command = gh_command(program, &args);
    command
        .stdout(Stdio::null())
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN");
    match capture(&mut command, 20).await {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let detail = sanitize_cli_error(&String::from_utf8_lossy(&out.stderr), 200);
            Err(if detail.is_empty() {
                "退出 gh 登录未完成，请在终端中运行 gh auth logout。".into()
            } else {
                detail
            })
        }
        Err(_) => Err("退出 gh 登录超时，请检查主机状态后重试。".into()),
    }
}

/// Background fetch loop driven by the host setting; every 5 minutes by default.
pub async fn background_fetch_loop(execution: aster_execution::Execution) {
    let mut last_run: Option<Instant> = None;
    loop {
        sleep(FETCH_TICK).await;
        if !execution.dev_settings().background_fetch {
            last_run = None;
            continue;
        }
        let due =
            last_run.is_none_or(|since: Instant| since.elapsed() >= BACKGROUND_FETCH_INTERVAL);
        if !due {
            continue;
        }
        last_run = Some(Instant::now());
        let fetched = execution.background_fetch().await;
        tracing::debug!(fetched, "background git fetch finished");
    }
}

/// Applies the host/project default workspace policy to `Call::Create` for a project.
/// Returns `None` to keep normal local session creation (including graceful fallbacks).
pub async fn maybe_create_worktree_session(
    api: &Api,
    actor: &str,
    title: &str,
    agent: &str,
    project: &str,
) -> Option<Reply> {
    let settings = api.execution.dev_settings();
    let feature = api
        .db
        .project_feature_config(project.to_owned())
        .await
        .ok()
        .map(|(_, config)| config);
    let mut mode = feature
        .and_then(|config| config.worktree.new_session_workspace)
        .unwrap_or(settings.new_session_workspace);
    if mode == NewSessionWorkspace::Remember {
        mode = api
            .db
            .project_workspace_choice(project.to_owned())
            .await
            .unwrap_or(NewSessionWorkspace::Local);
    }
    if mode == NewSessionWorkspace::Remember {
        mode = NewSessionWorkspace::Local;
    }
    if let Err(error) = api
        .db
        .set_project_workspace_choice(project.to_owned(), mode)
        .await
    {
        tracing::warn!(%error, project, "could not remember project workspace choice");
    }
    if mode != NewSessionWorkspace::Worktree {
        return None;
    }
    let permissions = if api.managed_project_access {
        let access = api
            .db
            .project_access_override(project.to_owned())
            .await
            .ok()
            .flatten();
        api.execution
            .effective_permissions(agent, Some((access, api.managed_shell.clone())))
            .ok()?
    } else {
        api.execution.effective_permissions(agent, None).ok()?
    };
    if !permissions.git_write {
        return None;
    }
    if !api
        .execution
        .project_worktree_eligible(agent, project)
        .await
    {
        return None;
    }
    match api
        .execution
        .create_new_worktree_session(title.to_owned(), agent.to_owned(), Some(project.to_owned()))
        .await
    {
        Ok(reply) => Some(reply),
        Err(error) => {
            tracing::warn!(%error, project, "default worktree session failed; falling back to local");
            let _ = api
                .db
                .log(
                    actor.to_owned(),
                    "worktree_session_fallback",
                    project.to_owned(),
                )
                .await;
            None
        }
    }
}

struct Attempt {
    id: String,
    state: Arc<Mutex<GhLoginState>>,
    cancel: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct GhLogins {
    inner: Arc<Mutex<Option<Attempt>>>,
    start_lock: Arc<tokio::sync::Mutex<()>>,
    program: Arc<PathBuf>,
}

impl Default for GhLogins {
    fn default() -> Self {
        Self::with_program("gh")
    }
}

impl GhLogins {
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::default(),
            start_lock: Arc::default(),
            program: Arc::new(program.into()),
        }
    }

    pub fn program(&self) -> PathBuf {
        (*self.program).clone()
    }

    fn active_state(&self) -> Option<GhLoginState> {
        let guard = lock(&self.inner);
        let attempt = guard.as_ref()?;
        let state = lock(&attempt.state).clone();
        matches!(state.kind, GhLoginKind::Starting | GhLoginKind::Waiting).then_some(state)
    }

    pub fn current(&self, id: Option<&str>) -> GhLoginState {
        let id = id.filter(|value| !value.is_empty());
        let guard = lock(&self.inner);
        if let Some(attempt) = guard.as_ref()
            && id.is_none_or(|id| attempt.id == id)
        {
            return lock(&attempt.state).clone();
        }
        GhLoginState {
            kind: GhLoginKind::Idle,
            id: id.unwrap_or_default().to_owned(),
            ..Default::default()
        }
    }

    pub fn cancel(&self) -> GhLoginState {
        let guard = lock(&self.inner);
        let Some(attempt) = guard.as_ref() else {
            return GhLoginState::default();
        };
        let _ = attempt.cancel.send(true);
        let mut state = lock(&attempt.state);
        if matches!(state.kind, GhLoginKind::Starting | GhLoginKind::Waiting) {
            state.kind = GhLoginKind::Cancelled;
            state.code = None;
            state.message = Some("已取消授权。".into());
        }
        state.clone()
    }

    fn register_attempt(&self, state: &Arc<Mutex<GhLoginState>>) -> watch::Receiver<bool> {
        let id = lock(state).id.clone();
        let (cancel, cancel_rx) = watch::channel(false);
        let mut guard = lock(&self.inner);
        if let Some(previous) = guard.take() {
            let _ = previous.cancel.send(true);
        }
        *guard = Some(Attempt {
            id,
            state: state.clone(),
            cancel,
        });
        cancel_rx
    }

    pub async fn start_web(&self) -> GhLoginState {
        let _start_guard = self.start_lock.lock().await;
        if let Some(state) = self.active_state() {
            return state;
        }
        let mut command = gh_login_command(&self.program(), &["--web", "--clipboard=false"]);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return failed_login(
                    String::new(),
                    if error.kind() == io::ErrorKind::NotFound {
                        "这台电脑上未安装 GitHub CLI（gh），请先安装。".into()
                    } else {
                        format!("无法启动 gh：{error}")
                    },
                );
            }
        };
        let id = new_id();
        let state = Arc::new(Mutex::new(GhLoginState {
            kind: GhLoginKind::Starting,
            id,
            url: Some(DEVICE_URL.to_owned()),
            ..Default::default()
        }));
        let cancel_rx = self.register_attempt(&state);
        let task_state = state.clone();
        let program = self.program();
        tokio::spawn(async move {
            run_web_attempt(&mut child, task_state, cancel_rx, program).await;
        });
        lock(&state).clone()
    }

    pub async fn start_token(&self, token: SecretString) -> GhLoginState {
        let _start_guard = self.start_lock.lock().await;
        if self.active_state().is_some() {
            return failed_login(
                String::new(),
                "已有正在进行的授权任务，请先取消或等待完成后再使用 Token 登录。".into(),
            );
        }
        let trimmed = token.as_str().trim();
        if trimmed.is_empty()
            || trimmed.len() > 512
            || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return failed_login(String::new(), "Token 不能为空、超长或包含空白字符。".into());
        }
        let mut command = gh_login_command(&self.program(), &["--with-token"]);
        command.stdin(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                return failed_login(
                    String::new(),
                    if error.kind() == io::ErrorKind::NotFound {
                        "这台电脑上未安装 GitHub CLI（gh），请先安装。".into()
                    } else {
                        format!("无法启动 gh：{error}")
                    },
                );
            }
        };
        let mut payload = trimmed.as_bytes().to_vec();
        payload.push(b'\n');
        let id = new_id();
        let state = Arc::new(Mutex::new(GhLoginState {
            kind: GhLoginKind::Starting,
            id,
            message: Some("正在验证 Token…".into()),
            ..Default::default()
        }));
        let cancel_rx = self.register_attempt(&state);
        let task_state = state.clone();
        let program = self.program();
        tokio::spawn(async move {
            run_token_attempt(&mut child, payload, task_state, cancel_rx, program).await;
        });
        lock(&state).clone()
    }
}

async fn drain_into<R>(mut reader: R, buffer: Arc<Mutex<String>>, notify: Arc<tokio::sync::Notify>)
where
    R: AsyncRead + Unpin,
{
    let mut chunk = [0u8; 2048];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let text = String::from_utf8_lossy(&chunk[..n]);
                {
                    let mut guard = lock(&buffer);
                    guard.push_str(&text);
                    const LIMIT: usize = 32 * 1024;
                    if guard.len() > LIMIT {
                        let mut start = guard.len() - LIMIT;
                        while start < guard.len() && !guard.is_char_boundary(start) {
                            start += 1;
                        }
                        guard.drain(..start);
                    }
                }
                notify.notify_one();
            }
        }
    }
}

fn apply_device_info(state: &Arc<Mutex<GhLoginState>>, clean: &str) {
    let code = extract_device_code(clean);
    let url = extract_device_url(clean);
    let mut guard = lock(state);
    if let Some(code) = code {
        guard.code = Some(code);
        if guard.kind == GhLoginKind::Starting {
            guard.kind = GhLoginKind::Waiting;
        }
    }
    if let Some(url) = url {
        guard.url = Some(url);
    }
}

fn set_login_kind(state: &Arc<Mutex<GhLoginState>>, kind: GhLoginKind, message: Option<String>) {
    let mut guard = lock(state);
    guard.kind = kind;
    guard.code = None;
    guard.message = message;
}

async fn finish_gh_login(program: &Path) -> std::result::Result<String, String> {
    match probe_gh(program).await {
        gh if gh.state == GhState::Ready => Ok(gh.account.unwrap_or_default()),
        gh => Err(gh
            .detail
            .unwrap_or_else(|| "gh 已退出，但登录状态未能确认，请点击刷新。".into())),
    }
}

async fn run_web_attempt(
    child: &mut Child,
    state: Arc<Mutex<GhLoginState>>,
    mut cancel_rx: watch::Receiver<bool>,
    program: PathBuf,
) {
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill().await;
        set_login_kind(
            &state,
            GhLoginKind::Failed,
            Some("无法读取 gh 输出。".into()),
        );
        return;
    };
    let buffer = Arc::new(Mutex::new(String::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let h1 = tokio::spawn(drain_into(stdout, buffer.clone(), notify.clone()));
    let h2 = tokio::spawn(drain_into(stderr, buffer.clone(), notify.clone()));
    let deadline = Instant::now() + Duration::from_secs(LOGIN_DEVICE_TIMEOUT_SECS);

    let status = loop {
        if *cancel_rx.borrow() {
            break None;
        }
        apply_device_info(&state, &strip_ansi(&lock(&buffer)));
        match child.try_wait() {
            Ok(Some(status)) => break Some(Ok(status)),
            Ok(None) => {}
            Err(error) => break Some(Err(error)),
        }
        if Instant::now() >= deadline {
            let _ = child.kill().await;
            h1.abort();
            h2.abort();
            set_login_kind(
                &state,
                GhLoginKind::Failed,
                Some("授权已超时，请重新发起登录。".into()),
            );
            return;
        }
        tokio::select! {
            biased;
            changed = cancel_rx.changed() => {
                if changed.is_err() || *cancel_rx.borrow() {
                    break None;
                }
            }
            _ = notify.notified() => {}
            _ = sleep(Duration::from_millis(300)) => {}
        }
    };

    if status.is_some() {
        // Allow readers to drain the final pipe output before cancelling them.
        sleep(Duration::from_millis(80)).await;
        apply_device_info(&state, &strip_ansi(&lock(&buffer)));
    }
    h1.abort();
    h2.abort();

    match status {
        None => {
            let _ = child.kill().await;
            set_login_kind(&state, GhLoginKind::Cancelled, Some("已取消授权。".into()));
        }
        Some(Ok(exit)) if exit.success() => match finish_gh_login(&program).await {
            Ok(account) => {
                let mut guard = lock(&state);
                guard.kind = GhLoginKind::Succeeded;
                guard.code = None;
                guard.account = (!account.is_empty()).then_some(account);
                guard.message = None;
            }
            Err(message) => set_login_kind(&state, GhLoginKind::Failed, Some(message)),
        },
        Some(result) => {
            let text = lock(&buffer).clone();
            let detail = sanitize_cli_error(&text, 200);
            let message = match result {
                Ok(_) if detail.is_empty() => "授权未完成，请重试或使用 Token 登录。".to_owned(),
                Ok(_) => detail,
                Err(_) => "读取 gh 登录进程失败，请重试。".to_owned(),
            };
            set_login_kind(&state, GhLoginKind::Failed, Some(message));
        }
    }
}

async fn run_token_attempt(
    child: &mut Child,
    mut payload: Vec<u8>,
    state: Arc<Mutex<GhLoginState>>,
    mut cancel_rx: watch::Receiver<bool>,
    program: PathBuf,
) {
    if let Some(mut pipe) = child.stdin.take() {
        let flushed = match pipe.write_all(&payload).await {
            Ok(()) => pipe.flush().await,
            Err(error) => Err(error),
        };
        drop(pipe);
        if flushed.is_err() {
            payload.fill(0);
            let _ = child.kill().await;
            set_login_kind(
                &state,
                GhLoginKind::Failed,
                Some("无法向 gh 写入 Token。".into()),
            );
            return;
        }
    }
    payload.fill(0);
    drop(payload);

    let buffer = Arc::new(Mutex::new(String::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let h1 = child
        .stdout
        .take()
        .map(|pipe| tokio::spawn(drain_into(pipe, buffer.clone(), notify.clone())));
    let h2 = child
        .stderr
        .take()
        .map(|pipe| tokio::spawn(drain_into(pipe, buffer.clone(), notify.clone())));

    let result = tokio::select! {
        biased;
        changed = cancel_rx.changed() => {
            let _ = changed;
            None
        }
        waited = timeout(Duration::from_secs(LOGIN_TOKEN_TIMEOUT_SECS), child.wait()) => {
            match waited {
                Ok(Ok(status)) => Some(Ok(status)),
                Ok(Err(error)) => Some(Err(error)),
                Err(_) => {
                    let _ = child.kill().await;
                    Some(Err(io::Error::new(io::ErrorKind::TimedOut, "token timeout")))
                }
            }
        }
    };
    sleep(Duration::from_millis(50)).await;
    if let Some(h) = h1 {
        h.abort();
    }
    if let Some(h) = h2 {
        h.abort();
    }

    match result {
        None => {
            let _ = child.kill().await;
            set_login_kind(
                &state,
                GhLoginKind::Cancelled,
                Some("已取消 Token 登录。".into()),
            );
        }
        Some(Ok(exit)) if exit.success() => match finish_gh_login(&program).await {
            Ok(account) => {
                let mut guard = lock(&state);
                guard.kind = GhLoginKind::Succeeded;
                guard.code = None;
                guard.account = (!account.is_empty()).then_some(account);
                guard.message = None;
            }
            Err(message) => set_login_kind(&state, GhLoginKind::Failed, Some(message)),
        },
        Some(Ok(_)) => {
            let text = lock(&buffer).clone();
            let lower = text.to_ascii_lowercase();
            let detail = sanitize_cli_error(&text, 200);
            let message = if lower.contains("401") || lower.contains("bad credentials") {
                "Token 无效或缺少所需权限（GitHub 返回 401）。".to_owned()
            } else if detail.is_empty() {
                "Token 登录未完成，请检查 Token 权限或网络连接。".to_owned()
            } else {
                detail
            };
            set_login_kind(&state, GhLoginKind::Failed, Some(message));
        }
        Some(Err(_)) => {
            let _ = child.kill().await;
            set_login_kind(
                &state,
                GhLoginKind::Failed,
                Some("Token 登录超时或进程异常，请重试。".into()),
            );
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "aster-server-devtools-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_gh(dir: &Path) -> PathBuf {
        let script = dir.join("gh");
        let dir_str = dir.to_string_lossy();
        let body = format!(
            r#"#!/bin/sh
DIR="{dir_str}"
case "$*" in
  *--version*)
    echo "gh version 2.60.0 (2026-01-01)"
    exit 0
    ;;
  *"auth status"*)
    if [ -f "$DIR/logged_in" ]; then
      echo '{{"hosts":{{"github.com":[{{"state":"success","active":true,"host":"github.com","login":"octo-test","tokenSource":"keyring"}}]}}}}'
    else
      echo '{{"hosts":{{}}}}'
    fi
    exit 0
    ;;
  *--web*)
    printf '\033[1m! First copy your one-time code:\033[0m AB12-CD34\n' >&2
    printf 'Open this URL to continue in your web browser: https://github.com/login/device\n' >&2
    i=0
    while [ $i -lt 100 ]; do
      if [ -f "$DIR/approve" ]; then
        touch "$DIR/logged_in"
        exit 0
      fi
      i=$((i + 1))
      sleep 0.05
    done
    exit 1
    ;;
  *"auth logout"*)
    rm -f "$DIR/logged_in"
    exit 0
    ;;
  *--with-token*)
    IFS= read -r tok
    if [ "$tok" = "valid-token-123" ]; then
      touch "$DIR/logged_in"
      echo "ok"
      exit 0
    fi
    echo "error validating token: HTTP 401 Bad credentials ghp_shouldneverappear" >&2
    exit 1
    ;;
esac
exit 1
"#
        );
        std::fs::write(&script, body).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        script
    }

    async fn wait_terminal(logins: &GhLogins) -> GhLoginState {
        for _ in 0..100 {
            let state = logins.current(None);
            if !matches!(
                state.kind,
                GhLoginKind::Idle | GhLoginKind::Starting | GhLoginKind::Waiting
            ) {
                return state;
            }
            sleep(Duration::from_millis(30)).await;
        }
        panic!("login did not finish: {:?}", logins.current(None));
    }

    #[test]
    fn parsers_handle_real_gh_and_git_outputs() {
        assert_eq!(
            parse_git_version("git version 2.56.1.windows.1\n").as_deref(),
            Some("2.56.1.windows.1")
        );
        assert_eq!(
            parse_gh_version(
                "gh version 2.104.0 (2026-11-12)\nhttps://github.com/cli/cli/releases\n"
            )
            .as_deref(),
            Some("2.104.0")
        );
        let real_web = "\x1b[1m! First copy your one-time code:\x1b[0m D760-69EF\nOpen this URL to continue in your web browser: https://github.com/login/device\n";
        let clean = strip_ansi(real_web);
        assert_eq!(extract_device_code(&clean).as_deref(), Some("D760-69EF"));
        assert_eq!(
            extract_device_url(&clean).as_deref(),
            Some("https://github.com/login/device")
        );

        let signed_out = parse_gh_json_status(r#"{"hosts":{}}"#, Some("2.60.0".into())).unwrap();
        assert_eq!(signed_out.state, GhState::SignedOut);
        let mixed = parse_gh_json_status(
            r#"{"hosts":{"github.com":[{"state":"success","active":true,"login":"alpha","tokenSource":"keyring"},{"state":"error","active":false,"login":"beta","error":"HTTP 401"}]}}"#,
            Some("2.60.0".into()),
        )
        .unwrap();
        assert_eq!(mixed.state, GhState::Ready);
        assert_eq!(mixed.account.as_deref(), Some("alpha"));

        let bad_active = parse_gh_json_status(
            r#"{"hosts":{"github.com":[{"state":"error","active":true,"login":"beta","tokenSource":"GH_TOKEN","error":"HTTP 401: Bad credentials"},{"state":"success","active":false,"login":"alpha"}]}}"#,
            None,
        )
        .unwrap();
        assert_eq!(bad_active.state, GhState::SignedOut);
        assert_eq!(bad_active.token_source.as_deref(), Some("GH_TOKEN"));

        let suspended = parse_gh_json_status(
            r#"{"hosts":{"github.com":[{"state":"error","active":false,"login":"beta","error":"HTTP 403: Sorry. Your account was suspended"}]}}"#,
            None,
        )
        .unwrap();
        assert_eq!(suspended.state, GhState::SignedOut);
        assert_eq!(
            classify_gh_error("dial tcp: i/o timeout"),
            GhState::Unavailable
        );
    }

    #[test]
    fn sanitizer_removes_tokens_and_codes() {
        let out = sanitize_cli_error(
            "! First copy your one-time code: AB12-CD34\nfailed ghp_abcdefghijklmnopqrstuvwx token gho_1234567890\n",
            200,
        );
        assert!(!out.contains("AB12-CD34"));
        assert!(!out.contains("ghp_"));
        assert!(!out.contains("gho_"));
        assert!(out.contains("***"));
        assert!(out.contains("failed"));
    }

    #[tokio::test]
    async fn probe_gh_uses_json_and_handles_missing_binary() {
        let dir = TempDir::new();
        let missing = probe_gh(&dir.0.join("missing-gh")).await;
        assert_eq!(missing.state, GhState::NotInstalled);

        let program = fake_gh(&dir.0);
        let signed_out = probe_gh(&program).await;
        assert_eq!(signed_out.state, GhState::SignedOut);
        assert_eq!(signed_out.version.as_deref(), Some("2.60.0"));

        std::fs::write(dir.0.join("logged_in"), b"1").unwrap();
        let ready = probe_gh(&program).await;
        assert_eq!(ready.state, GhState::Ready);
        assert_eq!(ready.account.as_deref(), Some("octo-test"));
    }

    #[tokio::test]
    async fn web_login_flow_reports_code_completes_and_cancels() {
        let dir = TempDir::new();
        let program = fake_gh(&dir.0);
        let logins = GhLogins::with_program(&program);

        let started = logins.start_web().await;
        assert!(matches!(
            started.kind,
            GhLoginKind::Starting | GhLoginKind::Waiting
        ));
        let mut saw_waiting = None;
        for _ in 0..50 {
            let state = logins.current(None);
            if state.kind == GhLoginKind::Waiting && state.code.is_some() {
                saw_waiting = Some(state);
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let waiting = saw_waiting.expect("device code should be parsed from gh output");
        assert_eq!(waiting.code.as_deref(), Some("AB12-CD34"));
        assert_eq!(
            waiting.url.as_deref(),
            Some("https://github.com/login/device")
        );
        // Second start is idempotent while waiting.
        let again = logins.start_web().await;
        assert_eq!(again.id, waiting.id);

        // Token login is refused while web flow is running.
        let refused = logins
            .start_token(SecretString::new("valid-token-123"))
            .await;
        assert_eq!(refused.kind, GhLoginKind::Failed);

        std::fs::write(dir.0.join("approve"), b"1").unwrap();
        let done = wait_terminal(&logins).await;
        assert_eq!(done.kind, GhLoginKind::Succeeded);
        assert_eq!(done.account.as_deref(), Some("octo-test"));
        assert!(done.code.is_none());

        // Cancel a fresh attempt that never gets approved.
        std::fs::remove_file(dir.0.join("approve")).unwrap();
        std::fs::remove_file(dir.0.join("logged_in")).unwrap();
        let next = logins.start_web().await;
        assert!(!next.id.is_empty());
        let cancelled = logins.cancel();
        assert_eq!(cancelled.kind, GhLoginKind::Cancelled);
        let settled = wait_terminal(&logins).await;
        assert_eq!(settled.kind, GhLoginKind::Cancelled);
    }

    #[tokio::test]
    async fn token_login_sends_stdin_and_never_leaks_tokens_in_state() {
        let dir = TempDir::new();
        let program = fake_gh(&dir.0);
        let logins = GhLogins::with_program(&program);

        let invalid = logins
            .start_token(SecretString::new("bad token with spaces"))
            .await;
        assert_eq!(invalid.kind, GhLoginKind::Failed);

        logins
            .start_token(SecretString::new("wrong-secret-value"))
            .await;
        let failed = wait_terminal(&logins).await;
        assert_eq!(failed.kind, GhLoginKind::Failed);
        let message = failed.message.unwrap_or_default();
        assert!(!message.contains("wrong-secret-value"));
        assert!(!message.contains("ghp_shouldneverappear"));

        logins
            .start_token(SecretString::new("valid-token-123"))
            .await;
        let ok = wait_terminal(&logins).await;
        assert_eq!(ok.kind, GhLoginKind::Succeeded);
        assert_eq!(ok.account.as_deref(), Some("octo-test"));
        let debug = format!("{ok:?}");
        assert!(!debug.contains("valid-token-123"));

        // Logout runs non-interactively and restores signed-out state.
        assert!(run_logout(&program, None).await.is_ok());
        assert!(!dir.0.join("logged_in").exists());
        let after_logout = probe_gh(&program).await;
        assert_eq!(after_logout.state, GhState::SignedOut);
    }
}
