//! One OpenSSH stdio forward per pooled HTTP connection. No local listening port.
use anyhow::{Context as _, Result, ensure};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Uri,
    body::Bytes,
    rt::{Read, ReadBufCursor, Write},
};
use hyper_util::{
    client::legacy::{
        Client,
        connect::{Connected, Connection},
    },
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    future::{Ready, ready},
    io,
    pin::Pin,
    process::Stdio,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::Join,
    process::{Child, ChildStdin, ChildStdout, Command},
};
use tower_service::Service;

#[derive(Clone)]
struct Forward {
    alias: String,
    port: u16,
}

impl Forward {
    fn parse(base: &str) -> Result<Self> {
        let origin = base
            .strip_prefix("ssh://")
            .context("expected ssh://alias:8787")?;
        let origin = origin.strip_suffix('/').unwrap_or(origin);
        let (alias, port) = origin.split_once(':').unwrap_or((origin, "8787"));
        ensure!(
            alias.len() <= 253
                && alias
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && port.bytes().all(|c| c.is_ascii_digit()),
            "invalid OpenSSH host alias or server port"
        );
        let port = port.parse::<u16>()?;
        ensure!(port > 0, "invalid server port");
        Ok(Self {
            alias: alias.into(),
            port,
        })
    }
    fn open(&self) -> io::Result<Channel> {
        let mut ssh = Command::new("ssh");
        ssh.env_clear();
        for var in [
            "PATH",
            "HOME",
            "USER",
            "USERPROFILE",
            "SYSTEMROOT",
            "WINDIR",
            "SSH_AUTH_SOCK",
            "TMP",
            "TEMP",
            "LANG",
        ] {
            if let Some(value) = std::env::var_os(var) {
                ssh.env(var, value);
            }
        }
        if let Some(path) = std::env::var_os("ASTER_SSH_CONFIG") {
            ssh.arg("-F").arg(path);
        }
        let mut child = ssh
            .args([
                "-T",
                "-S",
                "none",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ForwardAgent=no",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=10",
                "-o",
                "ServerAliveCountMax=2",
                "-W",
            ])
            .arg(format!("127.0.0.1:{}", self.port))
            .arg(&self.alias)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no SSH stdout"))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no SSH stdin"))?;
        Ok(Channel {
            io: TokioIo::new(tokio::io::join(output, input)),
            _child: child,
        })
    }
}
impl Service<Uri> for Forward {
    type Response = Channel;
    type Error = io::Error;
    type Future = Ready<io::Result<Channel>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn call(&mut self, _: Uri) -> Self::Future {
        ready(self.open())
    }
}

struct Channel {
    io: TokioIo<Join<ChildStdout, ChildStdin>>,
    _child: Child,
}
impl Connection for Channel {
    fn connected(&self) -> Connected {
        Connected::new()
    }
}
impl Read for Channel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl Write for Channel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[derive(Clone)]
pub(super) struct Ssh {
    pool: Client<Forward, Full<Bytes>>,
    origin: String,
}
impl Ssh {
    pub fn new(base: &str) -> Result<Self> {
        let forward = Forward::parse(base)?;
        Ok(Self {
            origin: format!("http://127.0.0.1:{}", forward.port),
            pool: Client::builder(TokioExecutor::new())
                .pool_timer(TokioTimer::new())
                .pool_idle_timeout(Duration::from_secs(45))
                .pool_max_idle_per_host(4)
                .retry_canceled_requests(false)
                .build(forward),
        })
    }
    pub async fn post<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        token: Option<&str>,
        body: &T,
    ) -> Result<R> {
        let mut req = Request::post(format!("{}{path}", self.origin))
            .header("content-type", "application/json");
        if let Some(key) = token {
            let mut value = hyper::header::HeaderValue::from_str(&format!("Bearer {key}"))?;
            value.set_sensitive(true);
            req = req.header("authorization", value);
        }
        let req = req.body(Full::new(Bytes::from(serde_json::to_vec(body)?)))?;
        tokio::time::timeout(Duration::from_secs(35), async {
            let reply = self
                .pool
                .request(req)
                .await
                .context("SSH connection failed")?;
            ensure!(
                reply.status().is_success(),
                "Server returned {}",
                reply.status()
            );
            let content = Limited::new(reply.into_body(), 64 * 1024 * 1024)
                .collect()
                .await
                .map_err(|_| anyhow::anyhow!("SSH response truncated or too large"))?
                .to_bytes();
            Ok(serde_json::from_slice(&content)?)
        })
        .await
        .context("SSH timeout")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_aliases_and_ports() {
        for bad in [
            "-Fbad",
            "host:0",
            "user@host",
            "host:123/path",
            "host\nother",
            "host?target",
            "foo%20bar",
            "foo:65536",
            "foo:",
            "foo:12:23",
            "foo/../bar",
            "",
        ] {
            assert!(Forward::parse(&format!("ssh://{bad}")).is_err(), "{bad}");
        }
        assert_eq!(Forward::parse("ssh://prod_02").unwrap().port, 8787);
        assert_eq!(
            Forward::parse("ssh://machine.domain:8920/").unwrap().port,
            8920
        );
    }
}
