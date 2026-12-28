use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Reply};
use aster_runtime::{Agent, schedule};
use aster_storage::Store;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::Deserialize;
use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    access: BTreeMap<String, aster_execution::Access>,
    listen: SocketAddr,
    database: PathBuf,
    parallel: usize,
    agents: BTreeMap<String, Agent>,
    #[serde(default)]
    relay: Vec<aster_relay::Link>,
}
struct Api {
    execution: aster_execution::Execution,
    db: Store,
    auth: String,
    agents: Vec<String>,
}
async fn call(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Json(call): Json<Call>,
) -> Result<Json<Reply>, StatusCode> {
    let supplied = headers
        .get("authorization")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !bool::from(api.auth.as_bytes().ct_eq(supplied.as_bytes())) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if let Call::Workspace { session, action } = call {
        return api
            .execution
            .call(session, action)
            .await
            .map(Json)
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    match &call {
        Call::Status => {
            return Ok(Json(Reply::Status {
                version: env!("CARGO_PKG_VERSION").into(),
                agents: api.agents.clone(),
                access: api.execution.capabilities(),
            }));
        }
        Call::Create { agent, .. } if !api.agents.contains(agent) => {
            return Err(StatusCode::BAD_REQUEST);
        }
        _ => (),
    }
    let mut changes = api.db.subscribe();
    let wait = match &call {
        Call::Events { wait_ms, .. } => *wait_ms,
        _ => 0,
    };
    let deadline = Instant::now() + Duration::from_millis(wait.min(25000));
    loop {
        let result = api
            .db
            .call(call.clone())
            .await
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        if !matches!(&result,Reply::Events(v) if v.is_empty())
            || Instant::now() >= deadline
            || timeout_at(deadline, changes.changed()).await.is_err()
        {
            return Ok(Json(result));
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_ansi(false).init();
    let path = std::env::args_os()
        .nth(1)
        .context("usage: aster-server <config.toml>")?;
    let config: Config = toml::from_str(&std::fs::read_to_string(path)?)?;
    ensure!(
        config.listen.ip().is_loopback(),
        "use a TLS proxy for non-loopback access"
    );
    ensure!(
        (1..=64).contains(&config.parallel) && !config.agents.is_empty(),
        "configure agents and 1..64 workers"
    );
    for (name, agent) in &config.agents {
        ensure!(
            !name.trim().is_empty()
                && agent.cwd.is_absolute()
                && agent.cwd.is_dir()
                && agent.program.is_absolute()
                && agent.program.is_file()
                && (1..=86400).contains(&agent.timeout_secs),
            "invalid agent {name}"
        );
    }
    let token = std::env::var("ASTER_TOKEN").context("set ASTER_TOKEN")?;
    ensure!(
        token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
        "use a random token of at least 32 ASCII characters"
    );
    let listener = TcpListener::bind(config.listen).await?;
    let db = Store::open(&config.database)?;
    for link in config.relay {
        let local = listener.local_addr()?;
        tokio::spawn(async move {
            if let Err(error) = link.run(local).await {
                tracing::error!(%error,"relay link unavailable");
            }
        });
    }
    let state = Api {
        execution: aster_execution::Execution::new(
            db.clone(),
            config.access,
            config
                .agents
                .iter()
                .map(|(name, spec)| (name.clone(), spec.cwd.clone()))
                .collect(),
        )?,
        db: db.clone(),
        auth: format!("Bearer {token}"),
        agents: config.agents.keys().cloned().collect(),
    };
    let router = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/call", post(call))
        .with_state(Arc::new(state));
    tracing::info!(address=%listener.local_addr()?,"Aster ready");
    tokio::select! {
        run=schedule(db,config.agents,config.parallel)=>run,
        serving=axum::serve(listener,router)=>Ok(serving?),
    }
}
