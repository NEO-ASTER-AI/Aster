mod auth;
mod extensions;
use anyhow::{Context, Result, ensure};
use aster_protocol::{AgentInfo, Call, Reply};
use aster_runtime::{Agent, schedule};
use aster_storage::Store;
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    skills: Vec<aster_protocol::Skill>,
    #[serde(default)]
    mcp: BTreeMap<String, aster_mcp::Server>,
    #[serde(default)]
    access: BTreeMap<String, aster_execution::Access>,
    listen: SocketAddr,
    database: PathBuf,
    parallel: usize,
    #[serde(default)]
    agents: BTreeMap<String, Agent>,
    discovery: Option<aster_runtime::Discovery>,
    #[serde(default)]
    relay: Vec<aster_relay::Link>,
}
struct Api {
    projects: Arc<BTreeMap<String, String>>,
    skills: Arc<Vec<aster_protocol::Skill>>,
    mcp: BTreeMap<String, aster_mcp::Server>,
    execution: aster_execution::Execution,
    db: Store,
    auth: String,
    agents: Vec<String>,
    agent_details: Vec<AgentInfo>,
    parallel: u16,
}
async fn dispatch(api: &Api, call: Call) -> Result<Reply, StatusCode> {
    if let Call::Workspace { session, action } = call {
        return api
            .execution
            .call(session, action)
            .await
            .map_err(|_| StatusCode::BAD_REQUEST);
    }
    match &call {
        Call::Status => {
            let (cursor, agent_details) = api
                .db
                .agent_snapshot(api.agent_details.clone(), api.parallel)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(Reply::Status {
                role: aster_protocol::Role::Viewer,
                cursor,
                version: env!("CARGO_PKG_VERSION").into(),
                agents: api.agents.clone(),
                access: api.execution.capabilities(),
                agent_details,
            });
        }
        Call::PairStart { name, certificate } => {
            let fingerprint = aster_relay::certificate_fingerprint(certificate)
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            let (device, code) = api
                .db
                .pair_start(name.clone(), fingerprint)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            return Ok(Reply::Pairing { device, code });
        }
        Call::Create { agent, .. } | Call::Branch { agent, .. } if !api.agents.contains(agent) => {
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
        if matches!(&call, Call::PairConfirm { .. })
            && matches!(&result, Reply::Device(device) if device.state != "active")
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        if !matches!(&result,Reply::Events(v) if v.is_empty())
            || Instant::now() >= deadline
            || timeout_at(deadline, changes.changed()).await.is_err()
        {
            return Ok(result);
        }
    }
}
#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_ansi(false).init();
    let path = std::env::args_os()
        .nth(1)
        .context("usage: aster-server <config.toml>")?;
    if path == "backup" || path == "restore" {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        ensure!(
            args.len() == 2,
            "usage: aster-server backup|restore <source.sqlite> <new-file.sqlite>"
        );
        return aster_storage::copy_database(args[0].as_ref(), args[1].as_ref(), path == "restore");
    }
    let config: Config = toml::from_str(&std::fs::read_to_string(path)?)?;
    ensure!(
        config.listen.ip().is_loopback(),
        "use a TLS proxy for non-loopback access"
    );
    let mut agents = config.agents.clone();
    let mut discovered = std::collections::BTreeSet::new();
    if let Some(discovery) = &config.discovery {
        for (name, agent) in aster_runtime::discover(discovery)? {
            if let std::collections::btree_map::Entry::Vacant(slot) = agents.entry(name.clone()) {
                slot.insert(agent);
                discovered.insert(name);
            }
        }
    }
    ensure!(
        (1..=64).contains(&config.parallel) && !agents.is_empty(),
        "configure or discover agents and 1..64 workers"
    );
    for (name, agent) in &agents {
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
    let execution = aster_execution::Execution::new(
        db.clone(),
        config.access,
        agents
            .iter()
            .map(|(name, spec)| (name.clone(), spec.cwd.clone()))
            .collect(),
    )?;
    let agent_details = agents
        .iter()
        .map(|(name, agent)| AgentInfo {
            name: name.clone(),
            model: agent.model.clone(),
            provider: agent.provider.clone(),
            protocol: agent.protocol.as_str().into(),
            discovered: discovered.contains(name),
            runtime: None,
        })
        .collect();
    aster_storage::validate_catalog(&config.skills)?;
    for (name, spec) in &config.mcp {
        ensure!(
            !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
            "invalid MCP server name"
        );
        spec.validate()?
    }
    let projects = agents
        .iter()
        .map(|(name, spec)| {
            let root = spec.cwd.canonicalize()?;
            Ok((
                name.clone(),
                root.to_str()
                    .context("project path must be UTF-8")?
                    .to_owned(),
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let state = Api {
        projects: Arc::new(projects),
        skills: Arc::new(config.skills),
        mcp: config.mcp,
        execution: execution.clone(),
        db: db.clone(),
        auth: format!("Bearer {token}"),
        agents: agents.keys().cloned().collect(),
        agent_details,
        parallel: config.parallel as u16,
    };
    let router = Router::new()
        .route(
            "/v1/hook",
            post(extensions::hook).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/v1/shared",
            post(auth::shared).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/v1/call",
            post(auth::call).layer(DefaultBodyLimit::max(14 * 1024 * 1024)),
        )
        .route(
            "/v1/pair",
            post(auth::enroll).layer(DefaultBodyLimit::max(4096)),
        )
        .layer(axum::middleware::map_response(
            |mut response: axum::response::Response| async move {
                response.headers_mut().insert(
                    "cache-control",
                    axum::http::HeaderValue::from_static("no-store"),
                );
                response
            },
        ))
        .with_state(Arc::new(state));
    for link in config.relay {
        let routes = router.clone();
        let db = db.clone();
        tokio::spawn(async move {
            if let Err(error) = link
                .run(move |peer, stream| auth::serve(db.clone(), routes.clone(), peer, stream))
                .await
            {
                tracing::error!(%error,"relay link unavailable");
            }
        });
    }
    tracing::info!(address=%listener.local_addr()?,"Aster ready");
    tokio::select! {
        timers=db.schedule_routines()=>timers,
        flows=db.drive_flows()=>flows,
        run=schedule(db.clone(),execution,agents,config.parallel)=>run,
        serving=axum::serve(listener,router)=>Ok(serving?),
    }
}
