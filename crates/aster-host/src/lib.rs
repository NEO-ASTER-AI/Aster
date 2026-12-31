mod ssh;
use anyhow::{Result, ensure};
use aster_protocol::{Call, Credential, Enrollment, Reply};
use reqwest::{Client, Url, redirect::Policy};
use std::{net::IpAddr, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostType {
    Local,
    Remote,
}

pub trait HostRuntime: Send + Sync {
    fn kind(&self) -> HostType;
    fn call(&self, call: Call) -> impl Future<Output = Result<Reply>> + Send;
}

#[derive(Clone)]
pub struct Host {
    transport: Transport,
    kind: HostType,
    token: String,
}
#[derive(Clone)]
enum Transport {
    Http(Client, Url),
    Ssh(Box<ssh::Ssh>),
}
impl Host {
    pub fn new(base: &str, token: String) -> Result<Self> {
        if base.starts_with("ssh://") {
            return Ok(Self {
                transport: Transport::Ssh(Box::new(ssh::Ssh::new(base)?)),
                kind: HostType::Remote,
                token,
            });
        }
        Self::build(base, token, Client::builder())
    }
    async fn post<T: serde::Serialize + Sync, R: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        auth: bool,
        body: &T,
    ) -> Result<R> {
        let key = auth.then_some(self.token.as_str());
        match &self.transport {
            Transport::Ssh(ssh) => ssh.post(path, key, body).await,
            Transport::Http(client, base) => {
                let mut url = base.clone();
                url.set_path(path);
                let mut request = client.post(url);
                if let Some(key) = key {
                    request = request.bearer_auth(key);
                }
                Ok(request
                    .json(body)
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?)
            }
        }
    }
    pub async fn screen(
        &self,
        request: aster_protocol::ScreenRequest,
    ) -> Result<aster_protocol::ScreenReply> {
        self.post("/v1/desktop", true, &request).await
    }
    pub async fn enroll(&self, request: Enrollment) -> Result<Credential> {
        let reply: Reply = self.post("/v1/pair", false, &request).await?;
        let Reply::Credential(key) = reply else {
            anyhow::bail!("unexpected pairing response")
        };
        Ok(key)
    }
    pub async fn read_share(
        &self,
        request: aster_protocol::SharedRead,
    ) -> Result<aster_protocol::SharedDocument> {
        self.post("/v1/shared", false, &request).await
    }
    pub fn paired(base: &str, token: String, ca: &[u8], identity: &[u8]) -> Result<Self> {
        ensure!(base.starts_with("https://"), "paired hosts require HTTPS");
        let client = Client::builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(ca)?)
            .identity(reqwest::Identity::from_pem(identity)?);
        Self::build(base, token, client)
    }
    fn build(base: &str, token: String, builder: reqwest::ClientBuilder) -> Result<Self> {
        let endpoint = Url::parse(base)?;
        ensure!(
            endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && endpoint.path() == "/",
            "expected server origin"
        );
        let host = endpoint
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']']);
        let local = host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        ensure!(
            endpoint.scheme() == "https" || local && endpoint.scheme() == "http",
            "remote hosts require HTTPS"
        );
        let mut builder = builder
            .timeout(Duration::from_secs(35))
            .redirect(Policy::none());
        if local {
            builder = builder.no_proxy();
        }
        Ok(Self {
            transport: Transport::Http(builder.build()?, endpoint),
            kind: if local {
                HostType::Local
            } else {
                HostType::Remote
            },
            token,
        })
    }
}
impl HostRuntime for Host {
    fn kind(&self) -> HostType {
        self.kind
    }
    async fn call(&self, call: Call) -> Result<Reply> {
        self.post("/v1/call", true, &call).await
    }
}
