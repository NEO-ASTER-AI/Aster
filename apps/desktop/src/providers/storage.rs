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

#[derive(Clone, Serialize, Deserialize)]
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
    pub fn profile(&self, name: &str) -> Option<Profile> {
        self.state.read().ok()?.get(name).cloned()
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
}
