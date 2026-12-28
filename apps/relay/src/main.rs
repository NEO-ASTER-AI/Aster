use anyhow::{Context, Result};
use aster_relay::Identity;
use serde::Deserialize;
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
    register: SocketAddr,
    devices: SocketAddr,
    identity: Identity,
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
    tracing::info!(register=%config.register,devices=%config.devices,"relay ready");
    loop {
        let permit = limit.clone().acquire_owned().await?;
        let (socket, _) = register.accept().await?;
        let acceptor = acceptor.clone();
        let devices = devices.clone();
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
            let _ = timeout(
                Duration::from_secs(3600),
                copy_bidirectional(&mut host, &mut device),
            )
            .await;
        });
    }
}
