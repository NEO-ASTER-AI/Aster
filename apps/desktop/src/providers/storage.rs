//! Profiles for the bundled host are separate from the user's host.toml and
//! remote connection preferences. Secrets are never serialized into profiles.
use anyhow::{Context, Result, ensure};
use aster_runtime::{Agent, Protocol};
use aster_server::DesktopAgents;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
use tokio::sync::Mutex;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Chat,
    Acp,
    Text,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub kind: Kind,
    pub base_url: String,
    pub models: Vec<String>,
    pub efforts: Vec<String>,
    pub stream: bool,
    pub keyed: bool,
    pub program: PathBuf,
    pub args: Vec<String>,
}

fn valid_name(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && !s.trim().is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.'))
}

fn check_private(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "无效的配置文件");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "此配置文件只能由当前账户读取"
        );
    }
    Ok(())
}

fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("无效的配置目录")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("无效的配置目录")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn read_private(path: &Path, limit: usize) -> Result<Vec<u8>> {
    check_private(path)?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "配置文件过大。");
    Ok(bytes)
}

/// Explicit secret edits for an existing profile. The stored key is never
/// returned to the UI; only an internal caller may reuse it for discovery.
pub enum SecretUpdate {
    Keep,
    Replace(String),
    Clear,
}

enum KeyPlan {
    Keep,
    Replace(String),
    Remove,
}

impl Profile {
    fn filename(&self, root: &Path) -> PathBuf {
        let digest = Sha256::digest(self.name.as_bytes());
        root.join(format!("agent-{digest:x}.json"))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            valid_name(&self.name),
            "名称需在 96 字节内，只使用中文、字母、数字、空格、点、横线或下划线。"
        );
        match self.kind {
            Kind::Chat => {
                validate_url(&self.base_url)?;
                ensure!(!self.models.is_empty(), "请填写至少一个模型 ID。");
                ensure!(
                    self.program.as_os_str().is_empty() && self.args.is_empty(),
                    "模型服务不能包含程序参数。"
                );
            }
            Kind::Acp | Kind::Text => {
                ensure!(
                    !self.keyed
                        && self.base_url.is_empty()
                        && self.models.is_empty()
                        && self.efforts.is_empty(),
                    "程序配置不可使用模型凭据。"
                );
                ensure!(
                    self.program.is_absolute() && self.program.is_file(),
                    "请指定可执行程序的绝对路径。"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    ensure!(
                        self.program.metadata()?.permissions().mode() & 0o111 != 0,
                        "此文件不可执行。"
                    );
                }
                ensure!(
                    self.args.len() <= 64
                        && self
                            .args
                            .iter()
                            .all(|arg| arg.len() <= 1024 && !arg.contains('\0')),
                    "程序参数过多或过长。"
                );
            }
        }
        Ok(())
    }
    fn agent(&self, cwd: &Path, path: &Path) -> Result<Agent> {
        self.validate()?;
        let key = self.keyed.then(|| path.with_extension("key"));
        if let Some(file) = &key {
            check_private(file)?;
        }
        let spec = Agent {
            protocol: match self.kind {
                Kind::Chat => Protocol::OpenAiChat,
                Kind::Acp => Protocol::Acp,
                Kind::Text => Protocol::Text,
            },
            cwd: cwd.to_owned(),
            env: Default::default(),
            resume: false,
            provider: if self.kind == Kind::Chat {
                self.name.clone()
            } else {
                String::new()
            },
            model: self.models.first().cloned().unwrap_or_default(),
            model_allowlist: self.models.clone(),
            reasoning_efforts: self.efforts.clone(),
            default_reasoning_effort: None,
            program: self.program.clone(),
            args: self.args.clone(),
            timeout_secs: 900,
            base_url: self.base_url.clone(),
            api_key_file: key,
            stream: self.stream,
        };
        aster_server::validate_agent(&self.name, &spec)?;
        Ok(spec)
    }
}

pub fn validate_url(base: &str) -> Result<()> {
    ensure!(
        base.len() <= 2048
            && !base.chars().any(char::is_whitespace)
            && aster_runtime::validate_chat_base_url(base).is_ok(),
        "服务地址须以 /v1 结尾，使用 HTTPS 或本机 HTTP。请移除账号、查询参数和片段。"
    );
    Ok(())
}
pub fn validate_secret(key: &str) -> Result<()> {
    ensure!(
        key.len() <= 4096 && key.bytes().all(|v| v.is_ascii_graphic()),
        "密钥过长或包含无效字符。"
    );
    Ok(())
}

#[derive(Clone)]
pub struct Local {
    agents: DesktopAgents,
    root: PathBuf,
    cwd: PathBuf,
    state: Arc<RwLock<BTreeMap<String, Profile>>>,
    edit: Arc<Mutex<()>>,
    pub skipped: usize,
}

impl Local {
    pub async fn load(agents: DesktopAgents, host: &Path, cwd: PathBuf) -> Result<Self> {
        let root = host.join("providers");
        crate::managed::create_private_directory(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "模型配置目录无效");
        let mut profiles = BTreeMap::new();
        let mut skipped = 0;
        for file in fs::read_dir(&root)? {
            let path = file?.path();
            if path.extension().and_then(|v| v.to_str()) != Some("json") {
                continue;
            }
            let loaded = async {
                ensure!(profiles.len() < 128, "本机手动添加的 Agent 已达上限");
                check_private(&path)?;
                let mut bytes = Vec::new();
                fs::File::open(&path)?
                    .take(256 * 1024 + 1)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= 256 * 1024, "配置过大。");
                let profile: Profile = serde_json::from_slice(&bytes)?;
                ensure!(
                    path == profile.filename(&root),
                    "配置文件名与 Agent 不匹配。"
                );
                let spec = profile.agent(&cwd, &path)?;
                agents.add(profile.name.clone(), spec).await?;
                profiles.insert(profile.name.clone(), profile);
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if loaded.is_err() {
                skipped += 1
            }
        }
        Ok(Self {
            root,
            cwd,
            agents,
            skipped,
            state: Arc::new(RwLock::new(profiles)),
            edit: Default::default(),
        })
    }
    pub fn contains(&self, name: &str) -> bool {
        self.state.read().is_ok_and(|s| s.contains_key(name))
    }
    /// Handle used by the background worker to rescan the bundled host's
    /// Harness directory without exposing provider profiles.
    pub fn desktop_agents(&self) -> DesktopAgents {
        self.agents.clone()
    }
    pub(crate) fn provider_summaries(&self) -> Vec<(String, usize)> {
        self.state
            .read()
            .map(|profiles| {
                profiles
                    .values()
                    .filter(|profile| profile.kind == Kind::Chat)
                    .map(|profile| (profile.name.clone(), profile.models.len()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn profile(&self, name: &str) -> Option<Profile> {
        self.state.read().ok()?.get(name).cloned()
    }

    pub async fn stored_key(&self, name: &str) -> Result<String> {
        let _edit = self.edit.lock().await;
        let profile = self.profile(name).context("找不到本机配置。")?;
        ensure!(profile.kind == Kind::Chat && profile.keyed, "未配置密钥。");
        let path = profile.filename(&self.root).with_extension("key");
        let bytes = read_private(&path, 4096)?;
        let key = String::from_utf8(bytes).context("密钥文件格式无效。")?;
        let key = key.trim().to_owned();
        ensure!(!key.is_empty(), "未配置密钥。");
        validate_secret(&key)?;
        Ok(key)
    }

    pub async fn update(
        &self,
        name: &str,
        expected: &Profile,
        profile: Profile,
        secret: SecretUpdate,
    ) -> Result<()> {
        let _edit = self.edit.lock().await;
        let old = self.profile(name).context("找不到本机配置。")?;
        ensure!(&old == expected, "配置已在其他窗口修改，请关闭后重新打开。");
        ensure!(
            profile.name == old.name && profile.kind == old.kind,
            "名称和类型不可修改。"
        );
        profile.validate()?;
        let mut key_plan = KeyPlan::Keep;
        if profile.kind != Kind::Chat {
            ensure!(
                matches!(secret, SecretUpdate::Keep),
                "程序配置不可使用密钥。"
            );
            ensure!(!profile.keyed, "程序配置不可使用密钥。");
        } else {
            let base_changed = old.base_url != profile.base_url;
            match (&old.keyed, secret) {
                (true, SecretUpdate::Keep) => {
                    ensure!(
                        !base_changed,
                        "服务地址已变更，请输入新密钥或显式清除旧密钥。"
                    );
                    ensure!(profile.keyed, "请检查密钥。");
                }
                (true, SecretUpdate::Replace(key)) => {
                    ensure!(!key.is_empty(), "请输入新密钥。");
                    validate_secret(&key)?;
                    ensure!(profile.keyed, "请检查密钥。");
                    key_plan = KeyPlan::Replace(key);
                }
                (true, SecretUpdate::Clear) => {
                    ensure!(!profile.keyed, "请检查密钥。");
                    key_plan = KeyPlan::Remove;
                }
                (false, SecretUpdate::Keep) => ensure!(!profile.keyed, "请检查密钥。"),
                (false, SecretUpdate::Replace(key)) => {
                    ensure!(!key.is_empty(), "请输入新密钥。");
                    validate_secret(&key)?;
                    ensure!(profile.keyed, "请检查密钥。");
                    key_plan = KeyPlan::Replace(key);
                }
                (false, SecretUpdate::Clear) => ensure!(!profile.keyed, "请检查密钥。"),
            }
        }
        let path = old.filename(&self.root);
        check_private(&path)?;
        let key_path = path.with_extension("key");
        let retired = path.with_extension("retired");
        ensure!(!retired.try_exists()?, "配置状态异常，请检查配置目录。");
        let old_config = read_private(&path, 256 * 1024)?;
        let bytes = serde_json::to_vec(&profile)?;
        ensure!(bytes.len() <= 256 * 1024, "配置过大。");
        let old_key = match &key_plan {
            KeyPlan::Keep => None,
            _ if key_path.try_exists()? => Some(read_private(&key_path, 4096)?),
            _ => None,
        };
        let mut key_changed = false;
        let mut config_written = false;
        let result = async {
            match &key_plan {
                KeyPlan::Keep => {}
                KeyPlan::Replace(key) => {
                    replace_file(&key_path, key.as_bytes())?;
                    key_changed = true;
                }
                KeyPlan::Remove => match fs::remove_file(&key_path) {
                    Ok(()) => key_changed = true,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).context("删除旧密钥失败。"),
                },
            }
            let spec = profile.agent(&self.cwd, &path)?;
            replace_file(&path, &bytes)?;
            config_written = true;
            self.agents.replace(name, spec).await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            let mut rollback = Ok(());
            if config_written {
                rollback = replace_file(&path, &old_config);
            }
            if rollback.is_ok() && key_changed {
                rollback = match &old_key {
                    Some(bytes) => replace_file(&key_path, bytes),
                    None => match fs::remove_file(&key_path) {
                        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                            Err(error.into())
                        }
                        _ => Ok(()),
                    },
                };
            }
            return Err(match rollback {
                Ok(()) => error,
                Err(rollback) => anyhow::anyhow!("{error}；恢复旧配置失败：{rollback}"),
            });
        }
        self.state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name.to_owned(), profile);
        Ok(())
    }

    pub async fn install(&self, profile: Profile, key: String) -> Result<String> {
        let _edit = self.edit.lock().await;
        profile.validate()?;
        validate_secret(&key)?;
        ensure!(profile.keyed == !key.is_empty(), "请检查密钥。");
        let name = profile.name.clone();
        ensure!(!self.agents.contains(&name), "此名称已被占用。");
        ensure!(
            self.state.read().is_ok_and(|s| s.len() < 128),
            "已达到本机 Agent 数量上限。"
        );
        let path = profile.filename(&self.root);
        let token = path.with_extension("key");
        ensure!(
            !path.try_exists()? && !path.with_extension("retired").try_exists()?,
            "此名称已有会话记录，请使用其他名称。"
        );
        let bytes = serde_json::to_vec(&profile)?;
        ensure!(bytes.len() <= 256 * 1024, "配置过大。");
        if profile.keyed {
            save(&token, key.as_bytes())?;
        }
        let result = async {
            let spec = profile.agent(&self.cwd, &path)?;
            save(&path, &bytes)?;
            if let Err(error) = self.agents.add(name.clone(), spec).await {
                let _ = fs::remove_file(&path);
                return Err(error);
            }
            Ok(())
        }
        .await;
        if let Err(err) = result {
            if profile.keyed {
                let _ = fs::remove_file(token);
            }
            return Err(err);
        }
        self.state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name.clone(), profile);
        Ok(name)
    }
    pub async fn remove(&self, name: &str) -> Result<()> {
        let _edit = self.edit.lock().await;
        let profile = self.profile(name).context("找不到本机配置。")?;
        let path = profile.filename(&self.root);
        check_private(&path)?;
        // Never silently rebind old sessions or pending workflows to another
        // endpoint by reusing the agent's name.
        let retired = path.with_extension("retired");
        fs::rename(&path, &retired)?;
        if let Err(err) = self.agents.remove(name).await {
            fs::rename(retired, &path)?;
            return Err(err);
        }
        self.state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(name);
        fs::write(&retired, [])?;
        if profile.keyed {
            match fs::remove_file(path.with_extension("key")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).context("配置已移除，请检查本机密钥文件。");
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed::ManagedHost;
    use aster_host::HostRuntime;
    use aster_protocol::{Call, Reply};

    fn model() -> Profile {
        Profile {
            name: "本地测试".into(),
            kind: Kind::Chat,
            base_url: "http://127.0.0.1:11434/v1".into(),
            models: vec!["small".into(), "large".into()],
            efforts: vec!["low".into(), "high".into()],
            stream: true,
            keyed: true,
            program: Default::default(),
            args: vec![],
        }
    }

    #[test]
    fn enrollment_limits_reject_addresses_and_cross_protocol_secrets() {
        for bad in [
            "http://example.com/v1",
            "https://name:pass@example.org/v1",
            "https://example.org/v1?k",
            "http://127.0.0.1:80/v1#frag",
            "file:///v1",
        ] {
            assert!(validate_url(bad).is_err(), "{bad}");
        }
        assert!(validate_url("http://[::1]:3000/v1").is_ok());
        assert!(validate_url("https://example.org/api/v1").is_ok());
        let mut malformed = model();
        malformed.name = "../unsafe".into();
        assert!(malformed.validate().is_err());
        let mut malformed = model();
        malformed.kind = Kind::Acp;
        malformed.program = std::env::current_exe().unwrap();
        assert!(malformed.validate().is_err());
        assert!(validate_secret("has\ncontrol").is_err());
    }

    #[tokio::test]
    async fn managed_profiles_are_live_private_persistent_and_removable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("host");
        let start = || ManagedHost::start_in(root.clone(), temp.path().to_owned()).unwrap();
        let secret = "fixture-only-value";
        let profile = model();
        let file = profile.filename(&root.join("providers"));
        let key = file.with_extension("key");
        let first = start();
        let config = std::fs::read(root.join("host.toml")).unwrap();
        let added = first
            .profiles
            .install(profile.clone(), secret.into())
            .await
            .unwrap();
        assert!(
            first
                .profiles
                .install(profile.clone(), "new".into())
                .await
                .is_err()
        );
        assert!(!std::fs::read_to_string(&file).unwrap().contains(secret));
        assert_eq!(std::fs::read_to_string(&key).unwrap(), secret);
        check_private(&key).unwrap();
        let host = first.host().unwrap();
        let status = host.call(Call::Status).await.unwrap();
        assert!(!serde_json::to_string(&status).unwrap().contains(secret));
        let Reply::Status {
            agents,
            agent_details,
            ..
        } = status
        else {
            panic!()
        };
        assert!(agents.contains(&added));
        assert!(agent_details.iter().any(|item| item.name == added
            && item.model == "small"
            && item.protocol == "openai-chat"));
        let Reply::Session(session) = host
            .call(Call::Create {
                agent: added.clone(),
                project: None,
                title: "新会话".into(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        drop(first);

        let second = start();
        assert!(second.profiles.contains(&added));
        let host = second.host().unwrap();
        let Reply::TurnChoices(choices) = host
            .call(Call::TurnChoices {
                agent: added.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(choices.models.len(), 2);
        assert_eq!(choices.models[1].reasoning_efforts, ["low", "high"]);
        second.profiles.remove(&added).await.unwrap();
        assert!(!file.exists() && !key.exists());
        assert!(host.call(Call::TurnChoices { agent: added }).await.is_err());
        assert!(
            host.call(Call::History {
                session: session.id
            })
            .await
            .is_ok()
        );
        assert_eq!(std::fs::read(root.join("host.toml")).unwrap(), config);
        assert!(
            second
                .profiles
                .install(profile, secret.into())
                .await
                .is_err()
        );
    }

    struct CapturedRequest {
        path: String,
        authorization: Option<String>,
        body: serde_json::Value,
    }

    async fn chat_server(
        listener: tokio::net::TcpListener,
        count: usize,
    ) -> (
        tokio::sync::mpsc::UnboundedReceiver<CapturedRequest>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            for _ in 0..count {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let read = socket.read(&mut buffer).await.unwrap();
                    assert_ne!(read, 0);
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break index + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&request[..header_end]).to_string();
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap();
                while request.len() < header_end + length {
                    let read = socket.read(&mut buffer).await.unwrap();
                    assert_ne!(read, 0);
                    request.extend_from_slice(&buffer[..read]);
                }
                let path = headers
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                let authorization = headers.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("authorization")
                        .then(|| value.trim().to_owned())
                });
                let body: serde_json::Value =
                    serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                let stream = body["stream"].as_bool().unwrap_or(false);
                let model = body["model"].as_str().unwrap_or("model");
                let (content_type, response_body) = if stream {
                    (
                        "text/event-stream",
                        format!(
                            "data: {{\"model\":\"{model}\",\"choices\":[{{\"delta\":{{\"content\":\"stream reply\"}}}}]}}\n\ndata: [DONE]\n\n"
                        ),
                    )
                } else {
                    (
                        "application/json",
                        format!(
                            "{{\"model\":\"{model}\",\"choices\":[{{\"message\":{{\"content\":\"sync reply\"}}}}],\"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}"
                        ),
                    )
                };
                tx.send(CapturedRequest {
                    path,
                    authorization,
                    body,
                })
                .unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{response_body}",
                    response_body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        (rx, handle)
    }

    async fn submit_and_wait(
        host: &aster_host::Host,
        session: &str,
        prompt: &str,
        expected: usize,
    ) -> Vec<aster_protocol::Task> {
        host.call(Call::Submit {
            session: session.to_owned(),
            id: uuid::Uuid::new_v4().to_string(),
            prompt: prompt.to_owned(),
        })
        .await
        .unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let Reply::History(items) = host
                .call(Call::History {
                    session: session.to_owned(),
                })
                .await
                .unwrap()
            else {
                panic!()
            };
            if items.len() >= expected && items.last().unwrap().state == "completed" {
                return items;
            }
            assert!(
                !items.iter().any(|item| item.state == "failed"),
                "task failed: {items:?}"
            );
            assert!(tokio::time::Instant::now() < deadline, "task timeout");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    async fn next_request(
        requests: &mut tokio::sync::mpsc::UnboundedReceiver<CapturedRequest>,
    ) -> CapturedRequest {
        tokio::time::timeout(std::time::Duration::from_secs(5), requests.recv())
            .await
            .unwrap()
            .unwrap()
    }

    fn provider_files(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(root.join("providers"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn profile_edit_updates_live_specs_and_persists_across_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("host");
        let start = || ManagedHost::start_in(root.clone(), temp.path().to_owned()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (mut requests, server) = chat_server(listener, 4).await;
        let first = start();
        let mut profile = model();
        profile.base_url = format!("http://{addr}/old/v1");
        let name = first
            .profiles
            .install(profile.clone(), "old-fixture-secret".into())
            .await
            .unwrap();
        let file = profile.filename(&root.join("providers"));
        let key = file.with_extension("key");
        assert_eq!(
            first.profiles.stored_key(&name).await.unwrap(),
            "old-fixture-secret"
        );
        let host = first.host().unwrap();
        let Reply::Session(session) = host
            .call(Call::Create {
                agent: name.clone(),
                project: None,
                title: "编辑测试".into(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let first_history = submit_and_wait(&host, &session.id, "before edit", 1).await;
        assert_eq!(first_history[0].output, "stream reply");
        let request = next_request(&mut requests).await;
        assert_eq!(request.path, "/old/v1/chat/completions");
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer old-fixture-secret")
        );
        assert_eq!(request.body["model"], "small");
        assert_eq!(request.body["stream"], true);

        let mut kept = profile.clone();
        kept.models = vec!["small".into(), "large".into(), "kept".into()];
        kept.efforts = vec!["low".into(), "medium".into()];
        kept.stream = false;
        first
            .profiles
            .update(&name, &profile, kept.clone(), SecretUpdate::Keep)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&key).unwrap(), "old-fixture-secret");
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("old-fixture-secret")
        );
        check_private(&key).unwrap();
        let Reply::TurnChoices(choices) = host
            .call(Call::TurnChoices {
                agent: name.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            choices
                .models
                .iter()
                .map(|item| item.model.as_str())
                .collect::<Vec<_>>(),
            ["small", "large", "kept"]
        );
        assert_eq!(choices.models[0].reasoning_efforts, ["low", "medium"]);
        let history = submit_and_wait(&host, &session.id, "after keep", 2).await;
        assert_eq!(history[0].prompt, "before edit");
        assert_eq!(history[0].output, "stream reply");
        assert_eq!(history[1].output, "sync reply");
        let request = next_request(&mut requests).await;
        assert_eq!(request.path, "/old/v1/chat/completions");
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer old-fixture-secret")
        );
        assert_eq!(request.body["model"], "small");
        assert_eq!(request.body["stream"], false);

        let mut moved = kept.clone();
        moved.base_url = format!("http://{addr}/new/v1");
        moved.models = vec!["new-one".into(), "new-two".into()];
        let error = first
            .profiles
            .update(&name, &kept, moved.clone(), SecretUpdate::Keep)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("服务地址已变更"), "{error}");
        assert!(!error.to_string().contains("old-fixture-secret"));
        assert_eq!(fs::read_to_string(&key).unwrap(), "old-fixture-secret");
        assert_eq!(first.profiles.profile(&name).unwrap().models, kept.models);

        let mut replaced = moved.clone();
        replaced.efforts = vec!["high".into()];
        replaced.stream = true;
        first
            .profiles
            .update(
                &name,
                &kept,
                replaced.clone(),
                SecretUpdate::Replace("new-fixture-secret".into()),
            )
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&key).unwrap(), "new-fixture-secret");
        check_private(&key).unwrap();
        let Reply::TurnChoices(choices) = host
            .call(Call::TurnChoices {
                agent: name.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            choices
                .models
                .iter()
                .map(|item| item.model.as_str())
                .collect::<Vec<_>>(),
            ["new-one", "new-two"]
        );
        assert_eq!(choices.models[0].reasoning_efforts, ["high"]);
        let history = submit_and_wait(&host, &session.id, "after replace", 3).await;
        assert_eq!(history[0].output, "stream reply");
        assert_eq!(history[1].output, "sync reply");
        assert_eq!(history[2].output, "stream reply");
        let request = next_request(&mut requests).await;
        assert_eq!(request.path, "/new/v1/chat/completions");
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer new-fixture-secret")
        );
        assert_eq!(request.body["model"], "new-one");
        assert_eq!(request.body["stream"], true);

        let mut cleared = replaced.clone();
        cleared.models = vec!["new-one".into()];
        cleared.efforts = vec![];
        cleared.stream = false;
        cleared.keyed = false;
        first
            .profiles
            .update(&name, &replaced, cleared.clone(), SecretUpdate::Clear)
            .await
            .unwrap();
        assert!(!key.exists());
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("new-fixture-secret")
        );
        assert!(first.profiles.stored_key(&name).await.is_err());
        let Reply::TurnChoices(choices) = host
            .call(Call::TurnChoices {
                agent: name.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(choices.models.len(), 1);
        assert_eq!(choices.models[0].model, "new-one");
        assert!(choices.models[0].reasoning_efforts.is_empty());
        let history = submit_and_wait(&host, &session.id, "after clear", 4).await;
        assert_eq!(history[0].output, "stream reply");
        assert_eq!(history[1].output, "sync reply");
        assert_eq!(history[2].output, "stream reply");
        assert_eq!(history[3].output, "sync reply");
        let request = next_request(&mut requests).await;
        assert_eq!(request.path, "/new/v1/chat/completions");
        assert_eq!(request.authorization, None);
        assert_eq!(request.body["model"], "new-one");
        let entries = provider_files(&root);
        assert_eq!(entries.len(), 1);
        assert!(entries.iter().all(|name| !name.contains("retired")));

        drop(first);
        let second = start();
        assert!(second.profiles.contains(&name));
        let host = second.host().unwrap();
        let Reply::TurnChoices(choices) = host
            .call(Call::TurnChoices {
                agent: name.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(choices.models.len(), 1);
        assert_eq!(choices.models[0].model, "new-one");
        assert!(choices.models[0].reasoning_efforts.is_empty());
        let Reply::History(history) = host
            .call(Call::History {
                session: session.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(history.len(), 4);
        assert_eq!(history[0].output, "stream reply");
        second.profiles.remove(&name).await.unwrap();
        assert!(
            second
                .profiles
                .install(cleared, String::new())
                .await
                .is_err()
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn profile_edit_rejects_invalid_changes_and_rolls_back_failed_replace() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("host");
        let start = || ManagedHost::start_in(root.clone(), temp.path().to_owned()).unwrap();
        let first = start();
        let profile = model();
        let name = first
            .profiles
            .install(profile.clone(), "fixture-only-value".into())
            .await
            .unwrap();
        let file = profile.filename(&root.join("providers"));
        let key = file.with_extension("key");
        let original_config = fs::read(&file).unwrap();
        let original_key = fs::read(&key).unwrap();
        let entries = provider_files(&root);

        let mut renamed = profile.clone();
        renamed.name = "另一个".into();
        assert!(
            first
                .profiles
                .update(&name, &profile, renamed, SecretUpdate::Keep)
                .await
                .is_err()
        );
        let mut changed_kind = profile.clone();
        changed_kind.kind = Kind::Acp;
        changed_kind.program = std::env::current_exe().unwrap();
        changed_kind.base_url = String::new();
        changed_kind.models.clear();
        changed_kind.efforts.clear();
        changed_kind.keyed = false;
        assert!(
            first
                .profiles
                .update(&name, &profile, changed_kind, SecretUpdate::Keep)
                .await
                .is_err()
        );
        let mut moved = profile.clone();
        moved.base_url = "http://127.0.0.1:9/v1".into();
        let error = first
            .profiles
            .update(&name, &profile, moved, SecretUpdate::Keep)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("服务地址已变更"), "{error}");
        assert!(!error.to_string().contains("fixture-only-value"));
        let mut invalid = profile.clone();
        invalid.models.clear();
        assert!(
            first
                .profiles
                .update(
                    &name,
                    &profile,
                    invalid,
                    SecretUpdate::Replace("new-key".into())
                )
                .await
                .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), original_config);
        assert_eq!(fs::read(&key).unwrap(), original_key);
        assert_eq!(provider_files(&root), entries);

        first.profiles.agents.remove(&name).await.unwrap();
        let mut updated = profile.clone();
        updated.models = vec!["changed".into()];
        updated.efforts = vec!["high".into()];
        updated.stream = false;
        let error = first
            .profiles
            .update(
                &name,
                &profile,
                updated,
                SecretUpdate::Replace("replacement-key".into()),
            )
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("replacement-key"));
        assert!(!error.to_string().contains("fixture-only-value"));
        assert_eq!(fs::read(&file).unwrap(), original_config);
        assert_eq!(fs::read(&key).unwrap(), original_key);
        check_private(&key).unwrap();
        assert_eq!(provider_files(&root), entries);
        let stored = first.profiles.profile(&name).unwrap();
        assert_eq!(stored.models, profile.models);
        assert_eq!(stored.efforts, profile.efforts);
        assert!(stored.stream);

        let spec = profile.agent(&first.profiles.cwd, &file).unwrap();
        first.profiles.agents.add(name.clone(), spec).await.unwrap();
        first.profiles.agents.remove(&name).await.unwrap();
        let mut cleared = profile.clone();
        cleared.models = vec!["cleared".into()];
        cleared.keyed = false;
        let error = first
            .profiles
            .update(&name, &profile, cleared, SecretUpdate::Clear)
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("fixture-only-value"));
        assert_eq!(fs::read(&file).unwrap(), original_config);
        assert_eq!(fs::read(&key).unwrap(), original_key);
        assert_eq!(provider_files(&root), entries);
        assert!(
            provider_files(&root)
                .iter()
                .all(|name| !name.contains("retired"))
        );

        let error = first
            .profiles
            .update("不存在", &profile, profile.clone(), SecretUpdate::Keep)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("找不到"));
    }

    #[tokio::test]
    async fn stale_snapshot_is_rejected_without_touching_saved_result() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("host");
        let first = ManagedHost::start_in(root.clone(), temp.path().to_owned()).unwrap();
        let profile = model();
        let name = first
            .profiles
            .install(profile.clone(), "old-fixture-secret".into())
            .await
            .unwrap();
        let file = profile.filename(&root.join("providers"));
        let key = file.with_extension("key");
        let opened = profile.clone();
        let mut saved = profile.clone();
        saved.models = vec!["a-model".into()];
        saved.efforts = vec!["high".into()];
        saved.stream = false;
        first
            .profiles
            .update(&name, &opened, saved.clone(), SecretUpdate::Keep)
            .await
            .unwrap();
        let after_config = fs::read(&file).unwrap();
        let after_key = fs::read(&key).unwrap();
        let entries = provider_files(&root);

        let mut stale = profile.clone();
        stale.models = vec!["b-model".into()];
        let error = first
            .profiles
            .update(
                &name,
                &opened,
                stale,
                SecretUpdate::Replace("new-fixture-secret".into()),
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("配置已在其他窗口修改，请关闭后重新打开"),
            "{error}"
        );
        assert_eq!(fs::read(&file).unwrap(), after_config);
        assert_eq!(fs::read(&key).unwrap(), after_key);
        assert_eq!(provider_files(&root), entries);
        assert!(first.profiles.profile(&name).unwrap() == saved);
        let Reply::TurnChoices(choices) = first
            .host()
            .unwrap()
            .call(Call::TurnChoices {
                agent: name.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(choices.models[0].model, "a-model");
        assert_eq!(choices.models[0].reasoning_efforts, ["high"]);
    }

    #[tokio::test]
    async fn program_profile_edit_updates_args_and_rejects_secret() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("host");
        let first = ManagedHost::start_in(root.clone(), temp.path().to_owned()).unwrap();
        let profile = Profile {
            name: "本机文本".into(),
            kind: Kind::Text,
            base_url: String::new(),
            models: vec![],
            efforts: vec![],
            stream: true,
            keyed: false,
            program: std::env::current_exe().unwrap(),
            args: vec!["old".into()],
        };
        let name = first
            .profiles
            .install(profile.clone(), String::new())
            .await
            .unwrap();
        let mut updated = profile.clone();
        updated.args = vec!["new".into(), "two".into()];
        first
            .profiles
            .update(&name, &profile, updated.clone(), SecretUpdate::Keep)
            .await
            .unwrap();
        let stored = first.profiles.profile(&name).unwrap();
        assert!(matches!(stored.kind, Kind::Text));
        assert_eq!(stored.args, ["new", "two"]);
        assert!(!stored.keyed);
        let file = profile.filename(&root.join("providers"));
        assert!(!file.with_extension("key").exists());
        assert!(!file.with_extension("retired").exists());
        let mut keyed = updated.clone();
        keyed.keyed = true;
        let error = first
            .profiles
            .update(
                &name,
                &updated,
                keyed,
                SecretUpdate::Replace("secret".into()),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("程序配置不可使用"));
        let error = first
            .profiles
            .update(
                &name,
                &updated,
                updated.clone(),
                SecretUpdate::Replace("secret".into()),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("程序配置不可使用密钥"));
        assert_eq!(first.profiles.profile(&name).unwrap().args, ["new", "two"]);
    }
}
