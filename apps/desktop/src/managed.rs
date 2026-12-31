use anyhow::{Context, Result, bail, ensure};
use aster_host::Host;
use directories::{BaseDirs, ProjectDirs};
use std::{
    io::Write,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::mpsc,
    thread::JoinHandle,
    time::Duration,
};
use tokio::sync::oneshot;
use uuid::Uuid;

const AGENTS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "codex-app",
    "codex-cli",
    "claude-cli",
];

pub struct ManagedHost {
    pub profiles: crate::providers::Local,
    address: String,
    token: String,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl ManagedHost {
    pub fn start() -> Result<Self> {
        let root = match std::env::var_os("ASTER_DATA_DIR") {
            Some(path) => PathBuf::from(path),
            None => ProjectDirs::from("io.github", "NEO-ASTER-AI", "Aster")
                .context("无法确定 Aster 数据目录")?
                .data_local_dir()
                .join("host"),
        };
        let cwd = BaseDirs::new()
            .context("无法确定用户主目录")?
            .home_dir()
            .to_path_buf();
        Self::start_in(root, cwd)
    }

    pub(crate) fn start_in(root: PathBuf, cwd: PathBuf) -> Result<Self> {
        create_private_directory(&root)?;
        let token_path = root.join("host.token");
        let token = match std::fs::read_to_string(&token_path) {
            Ok(token) => token.trim().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                write_private(&token_path, &token)?;
                token
            }
            Err(error) => return Err(error).context("读取本机主机凭据失败"),
        };
        let config_path = root.join("host.toml");
        let (mut config, listener) = if config_path.exists() {
            let config: aster_server::Config =
                toml::from_str(&std::fs::read_to_string(&config_path)?)?;
            ensure!(config.listen().port() != 0, "本机主机端口必须固定");
            let listener = TcpListener::bind(config.listen())
                .with_context(|| format!("无法监听本机主机地址 {}", config.listen()))?;
            (config, listener)
        } else {
            let listener = TcpListener::bind("127.0.0.1:0").context("分配本机主机端口失败")?;
            let port = listener
                .local_addr()
                .context("读取本机主机端口失败")?
                .port();
            let text = initial_config(&root, &cwd, port)?;
            write_private(&config_path, &text)?;
            (toml::from_str(&text)?, listener)
        };
        config.enable_managed_project_registration();
        let address = format!("http://{}", listener.local_addr()?);
        let (shutdown, stop) = oneshot::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let server_token = token.clone();
        let worker = std::thread::Builder::new()
            .name("aster-local-host".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(async move {
                    let service =
                        match aster_server::Service::bind(config, server_token, listener).await {
                            Ok(service) => service,
                            Err(error) => {
                                let _ = ready.send(Err(error.to_string()));
                                return Ok(());
                            }
                        };
                    let profiles = match crate::providers::Local::load(
                        service.desktop_agents().context("缺少本机 Agent 管理器")?,
                        &root,
                        cwd,
                    )
                    .await
                    {
                        Ok(profiles) => profiles,
                        Err(_) => {
                            let _ = ready.send(Err("无法载入本机模型配置目录。".into()));
                            return Ok(());
                        }
                    };
                    let _ = ready.send(Ok(profiles));
                    service
                        .run_until(async move {
                            let _ = stop.await;
                        })
                        .await
                })
            })
            .context("启动本机主机线程失败")?;
        match started.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(profiles)) => Ok(Self {
                profiles,
                address,
                token,
                shutdown: Some(shutdown),
                worker: Some(worker),
            }),
            Ok(Err(message)) => {
                let _ = shutdown.send(());
                let _ = worker.join();
                bail!("本机主机初始化失败：{message}")
            }
            Err(error) => {
                let _ = shutdown.send(());
                let _ = worker.join();
                bail!("本机主机启动超时：{error}。请检查数据目录和主机配置。")
            }
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn host(&self) -> Result<Host> {
        Host::new(&self.address, self.token.clone())
    }
}

impl Drop for ManagedHost {
    fn drop(&mut self) {
        drop(self.shutdown.take());
        if let Some(worker) = self.worker.take()
            && let Ok(Err(error)) = worker.join()
        {
            eprintln!("Local host shutdown: {error}");
        }
    }
}

pub(crate) fn create_private_directory(path: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn quote(value: &Path) -> Result<String> {
    Ok(toml::Value::String(
        value
            .to_str()
            .context("Aster 数据和工作目录必须是 UTF-8 路径")?
            .to_owned(),
    )
    .to_string())
}

fn initial_config(root: &Path, cwd: &Path, port: u16) -> Result<String> {
    let agents = AGENTS
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "listen = \"127.0.0.1:{port}\"\ndatabase = {}\nparallel = 2\n\n[discovery]\ncwd = {}\nagents = [{agents}]\n",
        quote(&root.join("aster.sqlite3"))?,
        quote(cwd)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_host::HostRuntime;
    use aster_protocol::{Call, Enrollment, Reply, Role};

    #[test]
    fn managed_host_persists_pairs_devices_and_stops_on_drop() {
        let root = tempfile::tempdir().unwrap();
        let managed = ManagedHost::start_in(root.path().join("host"), root.path().into()).unwrap();
        let address = managed.address.clone();
        let host = managed.host().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reply = runtime.block_on(host.call(Call::Status)).unwrap();
        assert!(matches!(
            reply,
            Reply::Status {
                project_registration: true,
                ..
            }
        ));
        let Reply::Invitation(invite) = runtime
            .block_on(host.call(Call::Invite { role: Role::Viewer }))
            .unwrap()
        else {
            panic!()
        };
        let credential = runtime
            .block_on(host.enroll(Enrollment {
                id: invite.id,
                code: invite.code,
                name: "test phone".into(),
            }))
            .unwrap();
        let mobile = Host::new(managed.address(), credential.token).unwrap();
        assert!(runtime.block_on(mobile.call(Call::Status)).is_err());
        runtime
            .block_on(host.call(Call::AuthorizeDevice {
                id: credential.id,
                fingerprint: credential.fingerprint,
            }))
            .unwrap();
        assert!(matches!(
            runtime.block_on(mobile.call(Call::Status)).unwrap(),
            Reply::Status {
                role: Role::Viewer,
                ..
            }
        ));
        drop(managed);
        assert!(runtime.block_on(host.call(Call::Status)).is_err());
        assert!(runtime.block_on(mobile.call(Call::Status)).is_err());

        let managed = ManagedHost::start_in(root.path().join("host"), root.path().into()).unwrap();
        assert_eq!(managed.address(), address);
        drop(managed);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.path().join("host/host.token"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
