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
    client: Client,
    kind: HostType,
    endpoint: Url,
    token: String,
}
impl Host {
    pub fn new(base: &str, token: String) -> Result<Self> {
        Self::build(base, token, Client::builder())
    }
    pub async fn enroll(&self, request: Enrollment) -> Result<Credential> {
        let mut url = self.endpoint.clone();
        url.set_path("/v1/pair");
        let reply: Reply = self
            .client
            .post(url)
            .json(&request)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let Reply::Credential(key) = reply else {
            anyhow::bail!("unexpected pairing response")
        };
        Ok(key)
    }
    pub async fn read_share(
        &self,
        request: aster_protocol::SharedRead,
    ) -> Result<aster_protocol::SharedDocument> {
        let mut url = self.endpoint.clone();
        url.set_path("/v1/shared");
        Ok(self
            .client
            .post(url)
            .json(&request)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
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
        let mut endpoint = Url::parse(base)?;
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
        endpoint.set_path("/v1/call");
        let mut builder = builder
            .timeout(Duration::from_secs(35))
            .redirect(Policy::none());
        if local {
            builder = builder.no_proxy();
        }
        Ok(Self {
            client: builder.build()?,
            kind: if local {
                HostType::Local
            } else {
                HostType::Remote
            },
            endpoint,
            token,
        })
    }
}
impl HostRuntime for Host {
    fn kind(&self) -> HostType {
        self.kind
    }
    async fn call(&self, call: Call) -> Result<Reply> {
        Ok(self
            .client
            .post(self.endpoint.clone())
            .bearer_auth(&self.token)
            .json(&call)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}
