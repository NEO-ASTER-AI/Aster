use anyhow::{Context, Result, ensure};
use aster_relay::Identity;
use axum::{Router, routing::get};
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncWriteExt, copy_bidirectional},
    net::TcpListener,
    sync::Semaphore,
    time::timeout,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    monitor: Option<SocketAddr>,
    register: SocketAddr,
    devices: SocketAddr,
    identity: Identity,
}

#[derive(Default)]
struct Metrics {
    active: AtomicU64,
    accepted: AtomicU64,
    completed: AtomicU64,
}

async fn monitor(address: SocketAddr, metrics: Arc<Metrics>) -> Result<()> {
    ensure!(address.ip().is_loopback(), "monitor must bind to loopback");
    let listener = TcpListener::bind(address).await?;
    let router=Router::new().route("/healthz",get(||async{"ok"})).route("/metrics",get(move||async move{
        format!("aster_relay_active {}\naster_relay_accepted_total {}\naster_relay_completed_total {}\n",
            metrics.active.load(Relaxed),metrics.accepted.load(Relaxed),metrics.completed.load(Relaxed))
    }));
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router).await {
            tracing::error!(%error,"monitor stopped");
        }
    });
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_ansi(false).init();
    let file = std::env::args_os()
        .nth(1)
        .context("usage: aster-relay-server relay.toml")?;
    let config: Config = toml::from_str(&std::fs::read_to_string(file)?)?;
    let acceptor = config.identity.acceptor()?;
    let register = TcpListener::bind(config.register).await?;
    let devices = Arc::new(TcpListener::bind(config.devices).await?);
    let limit = Arc::new(Semaphore::new(128));
    let metrics = Arc::new(Metrics::default());
    if let Some(address) = config.monitor {
        monitor(address, metrics.clone()).await?;
    }
    tracing::info!(register=%config.register,devices=%config.devices,"relay ready");
    loop {
        let permit = limit.clone().acquire_owned().await?;
        let (socket, _) = register.accept().await?;
        let acceptor = acceptor.clone();
        let devices = devices.clone();
        let metrics = metrics.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(mut host)) = timeout(Duration::from_secs(8), acceptor.accept(socket)).await
            else {
                return;
            };
            let Ok(Ok((mut device, _))) = timeout(Duration::from_secs(25), devices.accept()).await
            else {
                let _ = host.shutdown().await;
                return;
            };
            if host.write_all(&[1]).await.is_err() {
                return;
            }
            metrics.active.fetch_add(1, Relaxed);
            metrics.accepted.fetch_add(1, Relaxed);
            let result = timeout(
                Duration::from_secs(3600),
                copy_bidirectional(&mut host, &mut device),
            )
            .await;
            metrics.active.fetch_sub(1, Relaxed);
            if matches!(result, Ok(Ok(_))) {
                metrics.completed.fetch_add(1, Relaxed);
            }
        });
    }
}
