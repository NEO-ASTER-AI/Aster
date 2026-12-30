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
use std::{
    collections::BTreeMap, future::Future, net::SocketAddr, path::PathBuf, sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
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
    #[serde(default)]
    projects: BTreeMap<String, aster_storage::ProjectConfig>,
    discovery: Option<aster_runtime::Discovery>,
    #[serde(default)]
    relay: Vec<aster_relay::Link>,
}

impl Config {
    pub fn listen(&self) -> SocketAddr {
        self.listen
    }
}

struct Api {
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
                projects: api.db.projects(),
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
        Call::WorktreeOptions { .. }
        | Call::CreateInWorktree { .. }
        | Call::Fork { .. }
        | Call::Branch { .. }
        | Call::Archive { .. }
        | Call::Restore { .. } => {
            return api
                .execution
                .session_call(call)
                .await
                .map_err(|_| StatusCode::BAD_REQUEST);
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

pub struct Service {
    listener: TcpListener,
    router: Router,
    db: Store,
    execution: aster_execution::Execution,
    agents: BTreeMap<String, Agent>,
    parallel: usize,
    relay: Vec<aster_relay::Link>,
}

impl Service {
    pub async fn bind(
        config: Config,
        token: String,
        listener: std::net::TcpListener,
    ) -> Result<Self> {
        ensure!(
            config.listen.ip().is_loopback(),
            "use a TLS proxy or relay for non-loopback access"
        );
        ensure!(
            (1..=64).contains(&config.parallel),
            "configure 1..64 workers"
        );
        ensure!(
            token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
            "use a random token of at least 32 ASCII characters"
        );
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let mut agents = config.agents.clone();
        let mut discovered = std::collections::BTreeSet::new();
        if let Some(discovery) = &config.discovery {
            for (name, agent) in aster_runtime::discover(discovery)? {
                if let std::collections::btree_map::Entry::Vacant(slot) = agents.entry(name.clone())
                {
                    slot.insert(agent);
                    discovered.insert(name);
                }
            }
        }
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
        let db = Store::open(&config.database)?
            .with_projects(
                agents
                    .iter()
                    .map(|(name, spec)| (name.clone(), spec.cwd.clone()))
                    .collect(),
                config.projects,
            )
            .await?;
        let execution = aster_execution::Execution::new(db.clone(), config.access)?;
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
        let state = Api {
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
        Ok(Self {
            listener,
            router,
            db,
            execution,
            agents,
            parallel: config.parallel,
            relay: config.relay,
        })
    }

    pub async fn run(self) -> Result<()> {
        self.run_until(std::future::pending()).await
    }

    pub async fn run_until(self, shutdown: impl Future<Output = ()> + Send) -> Result<()> {
        let Self {
            listener,
            router,
            db,
            execution,
            agents,
            parallel,
            relay,
        } = self;
        for link in relay {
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
            _ = shutdown => Ok(()),
            timers=db.schedule_routines()=>timers,
            flows=db.drive_flows()=>flows,
            run=schedule(db.clone(),execution,agents,parallel)=>run,
            serving=axum::serve(listener,router)=>Ok(serving?),
        }
    }
}

pub async fn listen(config: Config, token: String) -> Result<()> {
    ensure!(
        config.listen.ip().is_loopback(),
        "use a TLS proxy or relay for non-loopback access"
    );
    let listener = std::net::TcpListener::bind(config.listen)
        .with_context(|| format!("bind {}", config.listen))?;
    Service::bind(config, token, listener).await?.run().await
}
