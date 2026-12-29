use super::*;
use aster_protocol::{ExtensionAction as Op, HookRequest};
use axum::{Json, extract::State, http::HeaderMap};
use serde_json::json;

pub async fn dispatch(api: &Api, actor: String, op: Op) -> Result<Reply> {
    match op {
        Op::Servers => Ok(Reply::Servers(api.mcp.keys().cloned().collect())),
        Op::Services => Ok(Reply::Services(
            api.mcp
                .iter()
                .map(|(name, spec)| spec.describe(name))
                .collect::<Result<Vec<_>>>()?,
        )),
        Op::Tools { server } => Ok(Reply::Tools(
            api.mcp
                .get(&server)
                .context("unknown server")?
                .list()
                .await?,
        )),
        Op::Invoke {
            server,
            tool,
            arguments,
            session,
        } => {
            let service = api.mcp.get(&server).context("unknown server")?.clone();
            let definition = service.check(&tool, &arguments).await?;
            let details = json!({
                "server":server, "destination":service.destination()?, "protocol":definition.revision,
                "tool":tool, "arguments":arguments, "description":definition.tool.description,
                "mirrored_headers":service.mirrored_headers(&definition,&arguments)?,
            });
            let db = api.db.clone();
            let gate = db
                .create_approval(session.clone(), "mcp".into(), details.to_string(), None)
                .await?;
            let id = gate.id.clone();
            tokio::spawn(async move {
                if !matches!(db.wait_approval(id.clone()).await, Ok(true)) {
                    return;
                }
                if db
                    .terminal_event(session, "ToolCallStarted", id.clone())
                    .await
                    .is_err()
                {
                    return;
                }
                let result=service.invoke(&definition,&arguments).await.unwrap_or_else(|_|json!({"isError":true,"content":[{"type":"text","text":"MCP call failed or tool definition changed"}]}));
                if let Err(error) = db.tool_result(id, result).await {
                    tracing::error!(%error,"failed to save tool result")
                }
            });
            Ok(Reply::Approval(gate))
        }
        _ => api.db.extension(actor, op, api.skills.clone()).await,
    }
}

pub async fn hook(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Json(request): Json<HookRequest>,
) -> Result<Json<Reply>, StatusCode> {
    let key = headers
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let task = api
        .db
        .webhook(key, request.request_id)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(Json(Reply::Triggered { task }))
}
