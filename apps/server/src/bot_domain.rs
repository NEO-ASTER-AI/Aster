use super::Api;
use aster_protocol::{BotAction, Reply};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use std::sync::{Arc, Once};
use std::time::Duration;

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
        BotAction::List | BotAction::Create { .. } => None,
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
