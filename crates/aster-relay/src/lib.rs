use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::{crypto::CryptoProvider, version::TLS13};

// Match reqwest's ring backend across the client and both TLS layers.
#[allow(deprecated)]
fn default_provider() -> CryptoProvider {
    tokio_rustls::rustls::crypto::ring::default_provider()
}
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsAcceptor, TlsConnector,
    rustls::{
        ClientConfig, RootCertStore, ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
        server::WebPkiClientVerifier,
    },
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
}
impl Identity {
    fn trust(&self) -> Result<RootCertStore> {
        let mut store = RootCertStore::empty();
        store.add(CertificateDer::from_pem_file(&self.ca)?)?;
        Ok(store)
    }
    fn chain(&self) -> Result<Vec<CertificateDer<'static>>> {
        Ok(CertificateDer::pem_file_iter(&self.cert)?.collect::<Result<Vec<_>, _>>()?)
    }
    pub fn acceptor(&self) -> Result<TlsAcceptor> {
        self.server(false)
    }
    fn server(&self, optional: bool) -> Result<TlsAcceptor> {
        let provider = Arc::new(default_provider());
        let verifier =
            WebPkiClientVerifier::builder_with_provider(Arc::new(self.trust()?), provider.clone());
        let verifier = if optional {
            verifier.allow_unauthenticated()
        } else {
            verifier
        }
        .build()?;
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(self.chain()?, PrivateKeyDer::from_pem_file(&self.key)?)?;
        config.send_tls13_tickets = 0;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
    fn connector(&self) -> Result<TlsConnector> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&TLS13])?
            .with_root_certificates(self.trust()?)
            .with_client_auth_cert(self.chain()?, PrivateKeyDer::from_pem_file(&self.key)?)?;
        Ok(TlsConnector::from(Arc::new(config)))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub register: String,
    pub name: String,
    outer: Identity,
    inner: Identity,
    devices: Vec<PathBuf>,
    #[serde(default)]
    allow_tokens: bool,
}

pub fn certificate_fingerprint(pem: &str) -> Result<String> {
    let certificate =
        CertificateDer::from_pem_slice(pem.as_bytes()).context("invalid device certificate")?;
    Ok(format!("{:x}", Sha256::digest(certificate.as_ref())))
}

pub type DeviceStream = tokio_rustls::server::TlsStream<tokio_rustls::client::TlsStream<TcpStream>>;

#[derive(Clone)]
pub struct Peer {
    pub certificate: Option<String>,
    pub listed: bool,
}

impl Link {
    pub async fn run<F, Fut>(self, serve: F) -> Result<()>
    where
        F: Fn(Peer, DeviceStream) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send,
    {
        ensure!(
            self.inner.ca != self.outer.ca
                && tokio::fs::read(&self.inner.ca).await?
                    != tokio::fs::read(&self.outer.ca).await?,
            "configure distinct trust roots"
        );
        let connector = self.outer.connector()?;
        let acceptor = self.inner.server(self.allow_tokens)?;
        let name = ServerName::try_from(self.name.clone())?;
        let mut pool = tokio::task::JoinSet::new();
        let link = Arc::new(self);
        for _ in 0..8 {
            let (connector, acceptor, name, link, serve) = (
                connector.clone(),
                acceptor.clone(),
                name.clone(),
                link.clone(),
                serve.clone(),
            );
            pool.spawn(async move {
                loop {
                    if let Err(error) = link
                        .forward(&connector, &acceptor, name.clone(), &serve)
                        .await
                    {
                        tracing::warn!(%error,"relay connection failed");
                        sleep(Duration::from_secs(3)).await;
                    }
                }
            });
        }
        pool.join_next().await.context("empty relay pool")??;
        Ok(())
    }
    async fn forward<F, Fut>(
        &self,
        connector: &TlsConnector,
        acceptor: &TlsAcceptor,
        name: ServerName<'static>,
        serve: &F,
    ) -> Result<()>
    where
        F: Fn(Peer, DeviceStream) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send,
    {
        let mut relay = timeout(Duration::from_secs(10), async {
            connector
                .connect(name, TcpStream::connect(&self.register).await?)
                .await
        })
        .await??;
        let mut marker = [0];
        match timeout(Duration::from_secs(32), relay.read(&mut marker)).await? {
            Ok(0) => return Ok(()),
            Ok(1) if marker == [1] => (),
            _ => anyhow::bail!("relay disconnected"),
        }
        let stream = timeout(Duration::from_secs(10), acceptor.accept(relay)).await??;
        let cert = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first());
        let certificate = cert.map(|c| format!("{:x}", Sha256::digest(c.as_ref())));
        let mut listed = false;
        if let Some(cert) = cert {
            for path in &self.devices {
                if let Ok(bytes) = tokio::fs::read(path).await
                    && CertificateDer::from_pem_slice(&bytes).is_ok_and(|c| &c == cert)
                {
                    listed = true;
                    break;
                }
            }
        } else {
            ensure!(self.allow_tokens, "a device certificate is required");
        }
        // The host serves HTTP on the authenticated inner stream. Client-supplied
        // headers cannot impersonate the TLS peer or a loopback connection.
        serve(
            Peer {
                certificate,
                listed,
            },
            stream,
        )
        .await
    }
}
