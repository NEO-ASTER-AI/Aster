use super::Api;
use anyhow::{Result, ensure};
use aster_protocol::{Call, Device, Enrollment, Reply, Role};
use aster_relay::{DeviceStream, Peer};
use aster_storage::Store;
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub id: String,
    pub role: Role,
}
#[derive(Clone)]
pub enum Transport {
    RelayToken,
    RelayCert(Actor),
}

async fn certificate(db: &Store, peer: &Peer) -> Result<Option<Actor>> {
    let Some(hash) = peer.certificate.as_ref() else {
        return Ok(None);
    };
    match db.certificate(hash.clone()).await? {
        Some(record) => {
            ensure!(record.state == "active", "device not authorized");
            Ok(Some(Actor {
                id: record.id,
                role: record.role,
            }))
        }
        None => {
            ensure!(peer.listed, "device not registered");
            Ok(Some(Actor {
                id: hash.clone(),
                role: Role::Operator,
            }))
        }
    }
}

pub async fn serve(db: Store, router: Router, peer: Peer, stream: DeviceStream) -> Result<()> {
    let mut revisions = db.subscribe_access();
    let original = certificate(&db, &peer).await?;
    let transport = original
        .clone()
        .map(Transport::RelayCert)
        .unwrap_or(Transport::RelayToken);
    let service = TowerToHyperService::new(router.layer(Extension(transport)));
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(12))
        .keep_alive(original.is_some());
    let serving = builder.serve_connection(TokioIo::new(stream), service);
    tokio::pin!(serving);
    loop {
        tokio::select! {
            biased;
            changed=revisions.changed(), if original.is_some()=>{
                changed?;
                if certificate(&db,&peer).await?!=original {return Ok(())}
            }
            result=&mut serving=>{result?;return Ok(())}
        }
    }
}

pub async fn enroll(
    State(api): State<Arc<Api>>,
    transport: Option<Extension<Transport>>,
    Json(request): Json<Enrollment>,
) -> Result<Json<Reply>, StatusCode> {
    if matches!(transport, Some(Extension(Transport::RelayCert(_)))) {
        return Err(StatusCode::FORBIDDEN);
    }
    let credential = api
        .db
        .enroll(request)
        .await
        .ok()
        .flatten()
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Json(Reply::Credential(credential)))
}

pub(super) async fn authenticate(
    api: &Api,
    transport: Option<&Transport>,
    header: &HeaderMap,
) -> Result<(Actor, Option<Device>), StatusCode> {
    let value = header
        .get("authorization")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let master = bool::from(api.auth.as_bytes().ct_eq(value.as_bytes()));
    if let Some(Transport::RelayCert(cert)) = transport {
        return if master {
            Ok((cert.clone(), None))
        } else {
            Err(StatusCode::UNAUTHORIZED)
        };
    }
    if master && transport.is_none() {
        return Ok((
            Actor {
                id: "admin".into(),
                role: Role::Admin,
            },
            None,
        ));
    }
    let token = value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let device = api
        .db
        .authenticate(token)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    Ok((
        Actor {
            id: device.id.clone(),
            role: device.role,
        },
        Some(device),
    ))
}

pub async fn call(
    State(api): State<Arc<Api>>,
    transport: Option<Extension<Transport>>,
    headers: HeaderMap,
    Json(call): Json<Call>,
) -> Result<Json<Reply>, StatusCode> {
    let mut revisions = api.db.subscribe_access();
    let transport = transport.as_ref().map(|e| &e.0);
    let (actor, device) = authenticate(&api, transport, &headers).await?;
    if !actor.role.permits(&call) {
        let _ = api.db.log(actor.id, "forbidden", String::new()).await;
        return Err(StatusCode::FORBIDDEN);
    }
    if matches!(
        call,
        Call::Inbox
            | Call::Later { .. }
            | Call::LaterList
            | Call::MarkRead { .. }
            | Call::SetNotice { .. }
    ) {
        return api
            .db
            .inbox(actor.id, call)
            .await
            .map(Json)
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    if let Call::RotateToken = call {
        let key = api
            .db
            .rotate(device.ok_or(StatusCode::FORBIDDEN)?)
            .await
            .map_err(|_| StatusCode::UNAUTHORIZED)?;
        return Ok(Json(Reply::Credential(key)));
    }
    if let Call::Decide { id, allow } = &call {
        api.db
            .log(
                actor.id.clone(),
                if *allow {
                    "allow_requested"
                } else {
                    "deny_requested"
                },
                id.clone(),
            )
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    let response = async {
        match call {
            Call::DecideAcp { id, choice } => api
                .db
                .decide_acp(actor.id.clone(), id, choice)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST),
            Call::AnswerQuestion { .. } => api
                .db
                .answer_question(actor.id.clone(), call)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST),
            Call::ControlAgent {
                agent,
                revision,
                action,
            } => {
                if !api.agents.contains(&agent) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                api.db
                    .control_agent(actor.id.clone(), agent, revision, action, api.parallel)
                    .await
                    .map_err(|_| StatusCode::BAD_REQUEST)
            }
            Call::SubmitWithOptions {
                ref session,
                ref options,
                ..
            } => {
                let agent = api.validate_turn_options(session, options).await?;
                api.db
                    .context_call_checked(actor.id.clone(), call, Some(agent))
                    .await
                    .map_err(|_| StatusCode::BAD_REQUEST)
            }
            Call::Compose { .. }
            | Call::Memory { .. }
            | Call::DraftMemory { .. }
            | Call::Attachment { .. } => api
                .db
                .context_call(actor.id.clone(), call)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST),
            Call::Extension { action } => {
                super::extensions::dispatch(&api, actor.id.clone(), action)
                    .await
                    .map_err(|_| StatusCode::BAD_REQUEST)
            }
            Call::DevTools { action } => super::dev_tools::dispatch(&api, &actor, action).await,
            Call::Repo { action } => super::repo_jobs::dispatch(&api, &actor, action).await,
            Call::Workflow { action } => api
                .db
                .workflow_as(actor.id.clone(), action, api.agents.names())
                .await
                .map_err(|_| StatusCode::BAD_REQUEST),
            Call::Bot { action } => {
                super::bot_domain::dispatch(&api, actor.id.clone(), action).await
            }
            Call::Artifact { action } => api
                .db
                .artifact(actor.id.clone(), action)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST),
            _ => super::dispatch(&api, call, actor.id.clone()).await,
        }
    };
    tokio::pin!(response);
    loop {
        tokio::select! {
            biased;
            changed=revisions.changed(),if device.is_some()=>{
                changed.map_err(|_|StatusCode::UNAUTHORIZED)?;
                let (current,_)=authenticate(&api,transport,&headers).await?;
                if current!=actor{return Err(StatusCode::FORBIDDEN)}
            }
            reply=&mut response=>return Ok(Json(actor.role.project(reply?))),
        }
    }
}

pub async fn shared(
    State(api): State<Arc<Api>>,
    Json(request): Json<aster_protocol::SharedRead>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let doc = api
        .db
        .shared(request)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        Json(doc),
    ))
}
