use super::Api;
use aster_protocol::{BotAction, BotWorkspaceBrowse, BotWorkspaceDirEntry, Reply};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use std::{
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Once},
    time::Duration,
};

const MAX_WORKSPACE_BROWSE_ENTRIES: usize = 200;
const MAX_WORKSPACE_BROWSE_SCANNED: usize = 20_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotHookRequest {
    pub request_id: String,
    #[serde(default)]
    pub text: Option<String>,
}

fn ensure_maintenance(api: &Api) {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let db = api.db.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if let Err(error) = db.bot_maintenance_tick().await {
                    tracing::warn!(%error, "bot maintenance tick failed");
                }
            }
        });
    });
}

fn bad<E: std::fmt::Display>(error: E) -> StatusCode {
    tracing::debug!(%error, "bot action rejected");
    StatusCode::BAD_REQUEST
}

async fn check_restricted(api: &Api, actor: &str, id: &str) -> Result<(), StatusCode> {
    if actor == "admin" {
        return Ok(());
    }
    match api.db.bot_restricted(id.to_string()).await {
        Ok(true) => Err(StatusCode::FORBIDDEN),
        _ => Ok(()),
    }
}

pub async fn dispatch(api: &Api, actor: String, action: BotAction) -> Result<Reply, StatusCode> {
    ensure_maintenance(api);
    let target = match &action {
        BotAction::Get { id }
        | BotAction::Update { id, .. }
        | BotAction::SaveSettings { id, .. }
        | BotAction::SetAgent { id, .. }
        | BotAction::Delete { id }
        | BotAction::SetStatus { id, .. }
        | BotAction::Send { id, .. }
        | BotAction::NewSession { id, .. }
        | BotAction::Sessions { id }
        | BotAction::Tasks { id }
        | BotAction::MemoryList { id }
        | BotAction::MemorySave { id, .. }
        | BotAction::MemoryRemove { id, .. }
        | BotAction::MemoryUndo { id, .. }
        | BotAction::Files { id }
        | BotAction::FileRead { id, .. }
        | BotAction::Webhook { id, .. }
        | BotAction::TestSsh { id }
        | BotAction::Export { id }
        | BotAction::AuditLog { id } => Some(id.as_str()),
        BotAction::List | BotAction::Create { .. } | BotAction::BrowseWorkspace { .. } => None,
    };
    if let Some(id) = target {
        check_restricted(api, &actor, id).await?;
    }
    match action {
        // Match check_restricted: paired devices cannot open private/local-only Bots,
        // so they must not receive them in sidebar List projections either.
        BotAction::List => api
            .db
            .bot_list_visible(actor == "admin")
            .await
            .map_err(bad),
        BotAction::Get { id } => api.db.bot_get(id).await.map_err(bad),
        BotAction::BrowseWorkspace { path } => {
            Ok(Reply::BotWorkspaceBrowse(browse_workspace(path).await))
        }
        BotAction::Create {
            name,
            role_md,
            agent,
            model,
            avatar,
            options,
        } => api
            .db
            .bot_create(actor, name, role_md, agent, model, avatar, options)
            .await
            .map_err(bad),
        BotAction::Update {
            id,
            name,
            role_md,
            avatar,
        } => api
            .db
            .bot_update(actor, id, name, role_md, avatar)
            .await
            .map_err(bad),
        BotAction::SaveSettings { id, settings } => api
            .db
            .bot_save_settings(actor, id, settings)
            .await
            .map_err(bad),
        BotAction::SetAgent {
            id,
            agent,
            model,
            reasoning_effort,
        } => api
            .db
            .bot_set_agent(actor, id, agent, model, reasoning_effort)
            .await
            .map_err(bad),
        BotAction::Delete { id } => api.db.bot_delete(actor, id).await.map_err(bad),
        BotAction::SetStatus { id, paused } => {
            api.db.bot_set_status(actor, id, paused).await.map_err(bad)
        }
        BotAction::Send {
            id,
            text,
            request_id,
            session,
        } => api
            .db
            .bot_send(actor, id, text, request_id, session)
            .await
            .map_err(bad),
        BotAction::NewSession { id, title, project } => api
            .db
            .bot_new_session(id, title, project)
            .await
            .map_err(bad),
        BotAction::Sessions { id } => api.db.bot_sessions_for(id).await.map_err(bad),
        BotAction::Tasks { id } => api.db.bot_tasks(id).await.map_err(bad),
        BotAction::MemoryList { id } => api.db.bot_memory_list(id).await.map_err(bad),
        BotAction::MemorySave { id, key, body } => {
            api.db.bot_memory_save(id, key, body).await.map_err(bad)
        }
        BotAction::MemoryRemove { id, memory_id } => {
            api.db.bot_memory_remove(id, memory_id).await.map_err(bad)
        }
        BotAction::MemoryUndo { id, memory_id } => {
            api.db.bot_memory_undo(id, memory_id).await.map_err(bad)
        }
        BotAction::Files { id } => api.db.bot_files(id).await.map_err(bad),
        BotAction::FileRead { id, path } => api.db.bot_file_read(id, path).await.map_err(bad),
        BotAction::Webhook {
            id,
            enabled,
            rotate,
        } => api
            .db
            .bot_webhook(actor, id, enabled, rotate)
            .await
            .map_err(bad),
        BotAction::TestSsh { id } => test_ssh(api, actor, id).await,
        BotAction::Export { id } => api.db.bot_export(actor, id).await.map_err(bad),
        BotAction::AuditLog { id } => api.db.bot_audit(id).await.map_err(bad),
    }
}

async fn test_ssh(api: &Api, actor: String, id: String) -> Result<Reply, StatusCode> {
    let settings = api.db.bot_settings(id.clone()).await.map_err(bad)?;
    let host = settings.ssh_host.trim().to_string();
    if host.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let target = if settings.ssh_user.trim().is_empty() {
        host.clone()
    } else {
        format!("{}@{}", settings.ssh_user.trim(), host)
    };
    let port = settings.ssh_port.to_string();
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-p", &port])
        .arg(&target)
        .arg("echo")
        .arg("ASTER_SSH_OK")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let (ok, message) = match tokio::time::timeout(Duration::from_secs(10), command.output()).await
    {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let ok = output.status.success() && stdout.contains("ASTER_SSH_OK");
            let mut summary = String::new();
            if !stdout.trim().is_empty() {
                summary.push_str(stdout.trim());
            }
            if !stderr.trim().is_empty() {
                if !summary.is_empty() {
                    summary.push('\n');
                }
                summary.push_str(stderr.trim());
            }
            if summary.is_empty() {
                summary = match output.status.code() {
                    Some(code) => format!("退出码 {code}"),
                    None => "进程被信号终止".into(),
                };
            }
            if summary.chars().count() > 2000 {
                summary = summary.chars().take(2000).collect();
            }
            (ok, summary)
        }
        Ok(Err(error)) => (false, format!("无法执行 ssh：{error}")),
        Err(_) => (false, "SSH 测试超时（10 秒）".into()),
    };
    let target_audit = format!("{id}:{host}");
    if let Err(error) = api.db.log(actor, "bot_ssh_test", target_audit).await {
        tracing::warn!(%error, "bot ssh audit write failed");
    }
    Ok(Reply::BotActionResult { ok, message })
}

fn server_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(value) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            return PathBuf::from(value);
        }
        if let (Some(drive), Some(path)) =
            (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
        {
            let mut home = PathBuf::from(drive);
            home.push(path);
            if home.is_absolute() {
                return home;
            }
        }
    }
    #[cfg(unix)]
    if let Some(value) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn path_text(path: &FsPath) -> String {
    path.to_string_lossy().into_owned()
}

fn with_trailing_separator(mut value: String) -> String {
    let separator = if cfg!(windows) { '\\' } else { '/' };
    if !value.ends_with('/') && !(cfg!(windows) && value.ends_with('\\')) {
        value.push(separator);
    }
    value
}

fn browse_io_error(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "目录不存在",
        std::io::ErrorKind::PermissionDenied => "没有权限访问该目录",
        std::io::ErrorKind::NotADirectory => "路径不是目录",
        _ => "无法读取该目录",
    }
    .into()
}

async fn browse_workspace(path: String) -> BotWorkspaceBrowse {
    let fallback_request = path.clone();
    match tokio::task::spawn_blocking(move || browse_workspace_sync(&path)).await {
        Ok(result) => result,
        Err(_) => {
            let home = server_home_dir();
            BotWorkspaceBrowse {
                request: fallback_request,
                folder: path_text(&home),
                home: path_text(&home),
                parent: None,
                target: None,
                exact_dir: false,
                entries: Vec::new(),
                truncated: false,
                error: Some("读取服务器目录失败，请重试".into()),
            }
        }
    }
}

fn browse_workspace_sync(raw: &str) -> BotWorkspaceBrowse {
    browse_workspace_with_home(raw, &server_home_dir())
}

fn browse_workspace_with_home(raw: &str, home: &FsPath) -> BotWorkspaceBrowse {
    let home_canon = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let home_text = path_text(&home_canon);
    let mut out = BotWorkspaceBrowse {
        request: raw.to_string(),
        folder: home_text.clone(),
        home: home_text,
        parent: None,
        target: None,
        exact_dir: false,
        entries: Vec::new(),
        truncated: false,
        error: None,
    };
    let trimmed = raw.trim();
    if trimmed.chars().count() > 4096 || trimmed.chars().any(char::is_control) {
        out.error = Some("路径过长或包含控制字符".into());
        return out;
    }
    let expanded = if trimmed.is_empty() || trimmed == "~" {
        out.home.clone()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        path_text(&PathBuf::from(&out.home).join(rest))
    } else if cfg!(windows)
        && let Some(rest) = trimmed.strip_prefix("~\\")
    {
        path_text(&PathBuf::from(&out.home).join(rest))
    } else if trimmed.starts_with('~') {
        out.error = Some("仅支持 ~ 表示服务器当前用户主目录".into());
        return out;
    } else {
        trimmed.to_string()
    };

    let listing_self = trimmed.is_empty()
        || trimmed == "~"
        || expanded.ends_with('/')
        || (cfg!(windows) && expanded.ends_with('\\'));
    let written = PathBuf::from(&expanded);
    if !written.is_absolute() {
        out.error = Some("请输入绝对路径，或用 ~ 开头的路径".into());
        return out;
    }
    let (folder_candidate, prefix) = if listing_self {
        (written, String::new())
    } else {
        let Some(parent) = written.parent().filter(|path| !path.as_os_str().is_empty()) else {
            out.error = Some("路径缺少上级目录".into());
            return out;
        };
        let prefix = written
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        (parent.to_path_buf(), prefix)
    };

    let folder_canon = match std::fs::canonicalize(&folder_candidate) {
        Ok(path) if path.is_dir() => path,
        Ok(_) => {
            out.error = Some("上级路径不是目录".into());
            return out;
        }
        Err(error) => {
            out.folder = path_text(&folder_candidate);
            out.error = Some(browse_io_error(&error));
            return out;
        }
    };
    out.folder = path_text(&folder_canon);
    out.parent = folder_canon.parent().map(path_text);

    let candidate = if prefix.is_empty() {
        folder_canon.clone()
    } else {
        folder_canon.join(&prefix)
    };
    if candidate.is_dir() {
        if let Ok(canonical) = candidate.canonicalize()
            && canonical.parent().is_some()
        {
            out.target = Some(path_text(&canonical));
            out.exact_dir = true;
        }
    } else if !matches!(prefix.as_str(), "" | "." | "..") {
        let target = folder_canon.join(&prefix);
        if target.parent().is_some() {
            out.target = Some(path_text(&target));
            out.exact_dir = false;
        }
    }

    match std::fs::read_dir(&folder_canon) {
        Ok(read_dir) => {
            let mut scanned = 0usize;
            let mut matched: Vec<BotWorkspaceDirEntry> = Vec::new();
            for entry in read_dir {
                let Ok(entry) = entry else { continue };
                scanned += 1;
                if scanned > MAX_WORKSPACE_BROWSE_SCANNED {
                    out.truncated = true;
                    break;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') && !prefix.starts_with('.') {
                    continue;
                }
                let prefix_match = if cfg!(windows) {
                    name.to_lowercase().starts_with(&prefix.to_lowercase())
                } else {
                    name.starts_with(&prefix)
                };
                if !prefix_match {
                    continue;
                }
                let entry_path = entry.path();
                let is_dir = entry
                    .file_type()
                    .map(|kind| kind.is_dir() || (kind.is_symlink() && entry_path.is_dir()))
                    .unwrap_or(false);
                if !is_dir {
                    continue;
                }
                let child = folder_canon.join(&name);
                matched.push(BotWorkspaceDirEntry {
                    name,
                    path: with_trailing_separator(path_text(&child)),
                });
                if matched.len() > MAX_WORKSPACE_BROWSE_ENTRIES {
                    out.truncated = true;
                    break;
                }
            }
            matched.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.name.cmp(&b.name))
            });
            matched.truncate(MAX_WORKSPACE_BROWSE_ENTRIES);
            out.entries = matched;
        }
        Err(error) => {
            out.error = Some(browse_io_error(&error));
        }
    }
    out
}

pub async fn hook(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Json(request): Json<BotHookRequest>,
) -> Result<Json<Reply>, StatusCode> {
    ensure_maintenance(&api);
    let key = headers
        .get("Authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_string();
    let reply = api
        .db
        .bot_hook(key, request.request_id, request.text)
        .await
        .map_err(|error| {
            let message = error.to_string();
            if message.contains("rate limit") {
                StatusCode::TOO_MANY_REQUESTS
            } else if message.contains("request id") {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::FORBIDDEN
            }
        })?;
    Ok(Json(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_browse_filters_entries_and_expands_home() {
        let home_dir = tempfile::tempdir().unwrap();
        let home = home_dir.path().canonicalize().unwrap();
        let work = home.join("work");
        std::fs::create_dir_all(work.join("child-dir")).unwrap();
        std::fs::create_dir_all(home.join("work-extra")).unwrap();
        std::fs::create_dir_all(home.join(".hidden-dir")).unwrap();
        std::fs::write(home.join("work.txt"), b"file").unwrap();

        let prefix = format!("{}/work", home.display());
        let browse = browse_workspace_with_home(&prefix, &home);
        assert_eq!(browse.error, None, "{browse:?}");
        let names: Vec<&str> = browse
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["work", "work-extra"]);
        assert!(browse.target.as_deref() == work.to_str() && browse.exact_dir);
        let work_entry = browse
            .entries
            .iter()
            .find(|entry| entry.name == "work")
            .unwrap();
        assert!(work_entry.path.ends_with('/') || work_entry.path.ends_with('\\'));

        let inside = browse_workspace_with_home(&work_entry.path, &home);
        let inside_names: Vec<&str> = inside
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(inside_names, ["child-dir"]);
        assert!(inside.target.as_deref() == work.to_str() && inside.exact_dir);

        let hidden = browse_workspace_with_home(&format!("{}/.h", home.display()), &home);
        assert_eq!(hidden.entries.len(), 1);
        assert_eq!(hidden.entries[0].name, ".hidden-dir");

        let tilde = browse_workspace_with_home("~/work/", &home);
        assert_eq!(tilde.error, None);
        assert_eq!(tilde.folder, work.to_string_lossy());
        assert_eq!(tilde.target.as_deref(), work.to_str());

        let tilde_home = browse_workspace_with_home("~", &home);
        assert_eq!(tilde_home.folder, home.to_string_lossy());
        assert_eq!(tilde_home.target.as_deref(), home.to_str());

        let relative = browse_workspace_with_home("work", &home);
        assert!(relative.target.is_none());
        assert!(relative.error.is_some());

        let fresh = browse_workspace_with_home(&format!("{}/brand-new-bot", home.display()), &home);
        assert_eq!(fresh.error, None);
        assert_eq!(fresh.target.as_deref(), home.join("brand-new-bot").to_str());
        assert!(!fresh.exact_dir);

        let fs_root = home.ancestors().last().unwrap();
        let root_browse =
            browse_workspace_with_home(&with_trailing_separator(path_text(fs_root)), &home);
        assert!(
            root_browse.target.is_none(),
            "root is never a selectable Bot workspace"
        );

        let missing_parent =
            browse_workspace_with_home(&format!("{}/missing-parent/child", home.display()), &home);
        assert!(missing_parent.error.is_some());
        assert!(missing_parent.target.is_none());
    }
}
