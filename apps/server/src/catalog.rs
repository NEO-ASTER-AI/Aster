//! A live catalog shared by the scheduler and the API. The mutating handle
//! stays inside the process embedding the server. Neither a paired administrator
//! nor an API caller can install an executable or change a provider.
use super::{Agent, AgentInfo, Service, Store, validate_agent};
use anyhow::{Result, ensure};
use aster_protocol::HarnessInfo;
use aster_runtime::managed_harness::{ManagedHarnesses, Package};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, RwLock},
};

#[derive(Clone)]
pub(super) struct Catalog {
    specs: Arc<RwLock<BTreeMap<String, Agent>>>,
    discovered: Arc<RwLock<BTreeSet<String>>>,
    immutable: Arc<BTreeSet<String>>,
    harnesses: Arc<RwLock<Vec<HarnessInfo>>>,
    discovery: Arc<Option<aster_runtime::Discovery>>,
    managed: Option<ManagedHarnesses>,
}

#[derive(Default)]
pub(super) struct CatalogChanges {
    pub added: Vec<(String, PathBuf)>,
    pub removed: Vec<String>,
}

impl Catalog {
    pub fn new(
        specs: BTreeMap<String, Agent>,
        discovered: BTreeSet<String>,
        harnesses: Vec<HarnessInfo>,
        discovery: Option<aster_runtime::Discovery>,
    ) -> Self {
        let immutable: BTreeSet<String> = specs
            .keys()
            .filter(|name| !discovered.contains(*name))
            .cloned()
            .collect();
        Self {
            specs: Arc::new(RwLock::new(specs)),
            discovered: Arc::new(RwLock::new(discovered)),
            immutable: Arc::new(immutable),
            harnesses: Arc::new(RwLock::new(harnesses)),
            discovery: Arc::new(discovery),
            managed: None,
        }
    }
    pub fn with_managed_harnesses(mut self, managed: Option<ManagedHarnesses>) -> Self {
        self.managed = managed;
        self
    }
    pub fn get(&self, name: &str) -> Option<Agent> {
        self.specs.read().ok()?.get(name).cloned()
    }
    pub fn contains(&self, name: &str) -> bool {
        self.specs.read().is_ok_and(|m| m.contains_key(name))
    }
    pub fn names(&self) -> Vec<String> {
        self.specs
            .read()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }
    pub fn harnesses(&self) -> Vec<HarnessInfo> {
        self.harnesses
            .read()
            .map(|items| items.clone())
            .unwrap_or_default()
    }
    fn is_discovered(&self, name: &str) -> bool {
        self.discovered
            .read()
            .is_ok_and(|names| names.contains(name))
    }
    pub fn details(&self) -> Vec<AgentInfo> {
        let Ok(specs) = self.specs.read() else {
            return Vec::new();
        };
        let discovered = self.discovered.read().ok();
        specs
            .iter()
            .map(|(name, agent)| AgentInfo {
                name: name.clone(),
                model: agent.model.clone(),
                provider: agent.provider.clone(),
                protocol: agent.protocol.as_str().into(),
                discovered: discovered
                    .as_ref()
                    .is_some_and(|names| names.contains(name)),
                runtime: None,
            })
            .collect()
    }
    pub fn scan(&self) -> Result<Option<aster_runtime::DiscoveryScan>> {
        let Some(discovery) = self.discovery.as_ref() else {
            return Ok(None);
        };
        Ok(Some(aster_runtime::scan_with_harnesses(
            discovery,
            self.managed.as_ref(),
        )?))
    }
    fn stale(&self, scan: &aster_runtime::DiscoveryScan) -> Vec<String> {
        let Ok(discovered) = self.discovered.read() else {
            return Vec::new();
        };
        discovered
            .iter()
            .filter(|name| !scan.agents.contains_key(*name))
            .cloned()
            .collect()
    }
    fn pending_additions(&self, scan: &aster_runtime::DiscoveryScan) -> Vec<(String, PathBuf)> {
        let Ok(specs) = self.specs.read() else {
            return Vec::new();
        };
        scan.agents
            .iter()
            .filter(|(name, _)| {
                !self.immutable.contains(name.as_str()) && !specs.contains_key(name.as_str())
            })
            .map(|(name, agent)| (name.clone(), agent.cwd.clone()))
            .collect()
    }
    #[cfg(test)]
    fn apply_scan(&self, scan: aster_runtime::DiscoveryScan) -> CatalogChanges {
        let removals = self.stale(&scan).into_iter().collect();
        let additions = self
            .pending_additions(&scan)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        self.commit_scan(scan, &removals, &additions)
    }
    fn commit_scan(
        &self,
        scan: aster_runtime::DiscoveryScan,
        removals: &BTreeSet<String>,
        additions: &BTreeSet<String>,
    ) -> CatalogChanges {
        let aster_runtime::DiscoveryScan {
            agents: scanned_agents,
            harnesses: scanned_harnesses,
        } = scan;
        let mut changes = CatalogChanges::default();
        let (Ok(mut specs), Ok(mut discovered)) = (self.specs.write(), self.discovered.write())
        else {
            return changes;
        };
        let stale: Vec<String> = discovered
            .iter()
            .filter(|name| removals.contains(*name) && !scanned_agents.contains_key(*name))
            .cloned()
            .collect();
        for name in stale {
            specs.remove(&name);
            discovered.remove(&name);
            changes.removed.push(name);
        }
        for (name, agent) in scanned_agents {
            // Explicit configuration and locally added manual profiles always win.
            if self.immutable.contains(&name) {
                continue;
            }
            match specs.entry(name) {
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    if discovered.contains(slot.key()) {
                        slot.insert(agent);
                    }
                }
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let name = slot.key().clone();
                    if !additions.contains(&name) {
                        continue;
                    }
                    changes.added.push((name.clone(), agent.cwd.clone()));
                    slot.insert(agent);
                    discovered.insert(name);
                }
            }
        }
        if let Ok(mut harnesses) = self.harnesses.write() {
            *harnesses = scanned_harnesses;
        }
        changes
    }
}

#[derive(Clone)]
pub struct DesktopAgents {
    catalog: Catalog,
    db: Store,
    changes: Arc<tokio::sync::Mutex<()>>,
}

impl Service {
    pub fn desktop_agents(&self) -> Option<DesktopAgents> {
        self.local_edits.as_ref().map(|changes| DesktopAgents {
            catalog: self.agents.clone(),
            db: self.db.clone(),
            changes: changes.clone(),
        })
    }
}

impl DesktopAgents {
    /// Only the owner of a bundled host can obtain this handle. A disabled
    /// discovery entry or explicit/manual profile must never be overwritten.
    pub fn managed_harness(&self, id: &str) -> Option<(ManagedHarnesses, Package, HarnessInfo)> {
        let catalog = &self.catalog;
        let managed = catalog.managed.as_ref()?;
        let package = Package::for_id(id)?;
        let discovery = catalog.discovery.as_ref().as_ref()?;
        if !discovery.agents.iter().any(|entry| entry == id)
            || (catalog.contains(id) && !catalog.is_discovered(id))
        {
            return None;
        }
        let entry = catalog
            .harnesses
            .read()
            .ok()?
            .iter()
            .find(|entry| entry.id == id && entry.supported)?
            .clone();
        Some((managed.clone(), package, entry))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.catalog.contains(name)
    }

    pub async fn add(&self, name: String, agent: Agent) -> Result<()> {
        let _change = self.changes.lock().await;
        validate_agent(&name, &agent)?;
        ensure!(!self.contains(&name), "已存在同名 Agent");
        self.db
            .set_desktop_agent_root(name.clone(), Some(agent.cwd.clone()))
            .await?;
        self.catalog
            .specs
            .write()
            .map_err(|_| anyhow::anyhow!("Agent 目录不可用"))?
            .insert(name, agent);
        Ok(())
    }

    pub async fn replace(&self, name: &str, agent: Agent) -> Result<()> {
        let _change = self.changes.lock().await;
        let existing = self.catalog.get(name);
        ensure!(
            existing.is_some()
                && !self.catalog.immutable.contains(name)
                && !self.catalog.is_discovered(name),
            "只能替换本机手动添加的 Agent"
        );
        ensure!(
            existing.as_ref().is_some_and(|spec| spec.cwd == agent.cwd),
            "替换 Agent 时不能修改工作目录"
        );
        validate_agent(name, &agent)?;
        self.catalog
            .specs
            .write()
            .map_err(|_| anyhow::anyhow!("Agent 目录不可用"))?
            .insert(name.to_owned(), agent);
        Ok(())
    }

    pub async fn remove(&self, name: &str) -> Result<()> {
        let _change = self.changes.lock().await;
        ensure!(
            self.contains(name)
                && !self.catalog.immutable.contains(name)
                && !self.catalog.is_discovered(name),
            "只能移除本机手动添加的 Agent"
        );
        self.db
            .set_desktop_agent_root(name.to_owned(), None)
            .await?;
        self.catalog
            .specs
            .write()
            .map_err(|_| anyhow::anyhow!("Agent 目录不可用"))?
            .remove(name);
        Ok(())
    }

    /// Synchronous directory scan; callers on an async worker should run it
    /// inside `spawn_blocking` so probing harness processes never stalls it.
    pub fn scan(&self) -> Result<Option<aster_runtime::DiscoveryScan>> {
        self.catalog.scan()
    }

    pub async fn rescan(&self) -> Result<()> {
        // Serialize scanning as well as publication. A slower manual refresh
        // in another pane must not undo a freshly activated installation.
        let _change = self.changes.lock().await;
        let scanner = self.clone();
        let scan = tokio::task::spawn_blocking(move || scanner.scan())
            .await
            .map_err(|error| anyhow::anyhow!("Harness 扫描任务失败：{error}"))??;
        self.apply_rescan(scan).await
    }

    /// Apply one scan result only after each database default root change
    /// succeeds; failed entries keep their old catalog spec for the next retry.
    async fn apply_rescan(&self, scan: Option<aster_runtime::DiscoveryScan>) -> Result<()> {
        let Some(scan) = scan else {
            anyhow::bail!("未配置 discovery，无法重新扫描 Harness 目录")
        };
        let mut removals = BTreeSet::new();
        let mut failures = Vec::new();
        for name in self.catalog.stale(&scan) {
            match self.db.set_desktop_agent_root(name.clone(), None).await {
                Ok(()) => {
                    removals.insert(name);
                }
                Err(error) => {
                    tracing::warn!(%name, %error, "could not remove discovered agent workspace root");
                    failures.push(format!("{name}: {error}"));
                }
            }
        }
        let mut additions = BTreeSet::new();
        for (name, cwd) in self.catalog.pending_additions(&scan) {
            match self
                .db
                .set_desktop_agent_root(name.clone(), Some(cwd))
                .await
            {
                Ok(()) => {
                    additions.insert(name);
                }
                Err(error) => {
                    tracing::warn!(%name, %error, "could not register discovered agent workspace root");
                    failures.push(format!("{name}: {error}"));
                }
            }
        }
        self.catalog.commit_scan(scan, &removals, &additions);
        if failures.is_empty() {
            Ok(())
        } else {
            anyhow::bail!(
                "{} 个 Harness 目录更新失败：{}",
                failures.len(),
                failures.join("; ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::HarnessInfo;
    use aster_runtime::Protocol;
    use std::path::{Path, PathBuf};

    fn agent(program: &str, cwd: &Path) -> Agent {
        Agent {
            program: program.into(),
            args: Vec::new(),
            cwd: cwd.to_path_buf(),
            timeout_secs: 60,
            protocol: Protocol::Text,
            model: String::new(),
            provider: String::new(),
            env: BTreeMap::new(),
            resume: false,
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        }
    }

    fn harness(id: &str) -> HarnessInfo {
        HarnessInfo {
            id: id.into(),
            label: id.into(),
            command: id.into(),
            protocol: "text".into(),
            provider: String::new(),
            supported: true,
            installed: true,
            version: "1".into(),
            path: format!("/bin/{id}"),
            install_hint: String::new(),
        }
    }

    fn scan(
        agents: Vec<(&str, Agent)>,
        harnesses: Vec<HarnessInfo>,
    ) -> aster_runtime::DiscoveryScan {
        aster_runtime::DiscoveryScan {
            agents: agents
                .into_iter()
                .map(|(name, spec)| (name.into(), spec))
                .collect(),
            harnesses,
        }
    }

    #[test]
    fn rescan_updates_discovered_removes_stale_and_keeps_explicit_and_manual() {
        let cwd = Path::new("/tmp");
        let specs = BTreeMap::from([
            ("explicit".to_owned(), agent("/explicit", cwd)),
            ("manual".to_owned(), agent("/manual", cwd)),
            ("stale".to_owned(), agent("/stale", cwd)),
        ]);
        let catalog = Catalog::new(
            specs,
            BTreeSet::from(["stale".to_owned()]),
            vec![harness("stale")],
            Some(aster_runtime::Discovery {
                cwd: cwd.into(),
                agents: vec!["explicit".into(), "stale".into()],
            }),
        );
        let changes = catalog.apply_scan(scan(
            vec![
                ("explicit", agent("/would-override", cwd)),
                ("manual", agent("/would-override-manual", cwd)),
                ("fresh", agent("/fresh", cwd)),
            ],
            vec![harness("fresh")],
        ));
        assert_eq!(changes.added.len(), 1);
        assert_eq!(changes.added[0].0, "fresh");
        assert_eq!(changes.removed, ["stale"]);
        assert_eq!(
            catalog.get("explicit").unwrap().program,
            Path::new("/explicit")
        );
        assert_eq!(catalog.get("manual").unwrap().program, Path::new("/manual"));
        assert_eq!(catalog.get("fresh").unwrap().program, Path::new("/fresh"));
        assert!(catalog.get("stale").is_none());
        assert_eq!(catalog.harnesses().len(), 1);
        assert_eq!(catalog.harnesses()[0].id, "fresh");
        let details = catalog.details();
        let state = |name: &str| {
            details
                .iter()
                .find(|item| item.name == name)
                .unwrap()
                .discovered
        };
        assert!(!state("explicit"));
        assert!(!state("manual"));
        assert!(state("fresh"));

        let changes = catalog.apply_scan(scan(Vec::new(), vec![harness("pi")]));
        assert_eq!(changes.removed, ["fresh"]);
        assert!(catalog.get("fresh").is_none());
        assert!(catalog.get("explicit").is_some());
        assert!(catalog.get("manual").is_some());
        assert_eq!(catalog.harnesses()[0].id, "pi");
    }

    #[test]
    fn explicit_discovery_name_wins_over_a_discovered_binary() {
        let cwd = Path::new("/tmp");
        let specs = BTreeMap::from([("codex-cli".to_owned(), agent("/explicit-codex", cwd))]);
        let catalog = Catalog::new(
            specs,
            BTreeSet::new(),
            Vec::new(),
            Some(aster_runtime::Discovery {
                cwd: cwd.into(),
                agents: vec!["codex-cli".into()],
            }),
        );
        let changes = catalog.apply_scan(scan(
            vec![("codex-cli", agent("/discovered-codex", cwd))],
            vec![harness("codex-cli")],
        ));
        assert!(changes.added.is_empty() && changes.removed.is_empty());
        assert_eq!(
            catalog.get("codex-cli").unwrap().program,
            Path::new("/explicit-codex")
        );
        assert!(!catalog.details()[0].discovered);
    }

    #[tokio::test]
    async fn managed_harness_handle_requires_local_opt_in_and_discovered_supported_entry() {
        let temp = tempfile::tempdir().unwrap();
        let db = aster_storage::Store::open(&temp.path().join("store.sqlite")).unwrap();
        let discovery = || {
            Some(aster_runtime::Discovery {
                cwd: temp.path().to_path_buf(),
                agents: vec!["pi".into()],
            })
        };
        let managed = ManagedHarnesses::new(temp.path().join("harnesses"));
        let make = |catalog: Catalog| DesktopAgents {
            catalog,
            db: db.clone(),
            changes: Arc::new(tokio::sync::Mutex::new(())),
        };
        let allowed = Catalog::new(
            BTreeMap::new(),
            BTreeSet::new(),
            vec![harness("pi")],
            discovery(),
        )
        .with_managed_harnesses(Some(managed.clone()));
        assert!(make(allowed).managed_harness("pi").is_some());

        let explicit = Catalog::new(
            BTreeMap::from([("pi".into(), agent("/explicit-pi", temp.path()))]),
            BTreeSet::new(),
            vec![harness("pi")],
            discovery(),
        )
        .with_managed_harnesses(Some(managed.clone()));
        assert!(
            make(explicit).managed_harness("pi").is_none(),
            "an explicit or manual profile must not be replaced by package installation"
        );

        let disabled = Catalog::new(
            BTreeMap::new(),
            BTreeSet::new(),
            vec![harness("pi")],
            Some(aster_runtime::Discovery {
                cwd: temp.path().to_path_buf(),
                agents: Vec::new(),
            }),
        )
        .with_managed_harnesses(Some(managed.clone()));
        assert!(make(disabled).managed_harness("pi").is_none());

        let mut unsupported = harness("pi");
        unsupported.supported = false;
        let unsupported = Catalog::new(
            BTreeMap::new(),
            BTreeSet::new(),
            vec![unsupported],
            discovery(),
        )
        .with_managed_harnesses(Some(managed));
        assert!(make(unsupported).managed_harness("pi").is_none());

        let no_private_engine = Catalog::new(
            BTreeMap::new(),
            BTreeSet::new(),
            vec![harness("pi")],
            discovery(),
        );
        let agents = make(no_private_engine);
        assert!(
            agents.managed_harness("pi").is_none(),
            "a stand-alone/remote server catalog has no private package manager"
        );
        assert!(agents.managed_harness("unknown").is_none());
    }

    #[tokio::test]
    async fn rescan_clears_database_root_before_updating_catalog() {
        use aster_protocol::{Call, Reply};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let db = aster_storage::Store::open(&temp.path().join("store.sqlite"))
            .unwrap()
            .with_projects(
                BTreeMap::from([("stale".to_owned(), root.clone())]),
                BTreeMap::new(),
            )
            .await
            .unwrap();
        let catalog = Catalog::new(
            BTreeMap::from([("stale".to_owned(), agent("/stale", &root))]),
            BTreeSet::from(["stale".to_owned()]),
            vec![harness("stale")],
            Some(aster_runtime::Discovery {
                cwd: root.clone(),
                agents: Vec::new(),
            }),
        );
        let agents = DesktopAgents {
            catalog: catalog.clone(),
            db: db.clone(),
            changes: Arc::new(tokio::sync::Mutex::new(())),
        };
        let Reply::Session(session) = db
            .call(Call::Create {
                title: "busy".into(),
                agent: "stale".into(),
                project: None,
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        let task = uuid::Uuid::new_v4().to_string();
        db.call(Call::Submit {
            session: session.id.clone(),
            id: task.clone(),
            prompt: "busy".into(),
        })
        .await
        .unwrap();
        let empty_scan = || {
            Some(aster_runtime::DiscoveryScan {
                agents: BTreeMap::new(),
                harnesses: vec![harness("pi")],
            })
        };
        assert!(agents.apply_rescan(empty_scan()).await.is_err());
        assert!(catalog.get("stale").is_some());
        assert!(
            catalog
                .details()
                .iter()
                .any(|item| item.name == "stale" && item.discovered)
        );
        db.complete(task, Some("cancelled".into())).await.unwrap();
        agents.apply_rescan(empty_scan()).await.unwrap();
        assert!(catalog.get("stale").is_none());
        assert_eq!(catalog.harnesses()[0].id, "pi");
        assert!(db.workspace_root_for("stale", None).is_err());

        let fresh = Some(aster_runtime::DiscoveryScan {
            agents: BTreeMap::from([("fresh".to_owned(), agent("/fresh", &root))]),
            harnesses: vec![harness("fresh")],
        });
        agents.apply_rescan(fresh).await.unwrap();
        assert_eq!(catalog.get("fresh").unwrap().program, Path::new("/fresh"));
        assert_eq!(
            db.workspace_root_for("fresh", None).unwrap(),
            root.canonicalize().unwrap()
        );

        db.set_desktop_agent_root("blocked".into(), Some(root.clone()))
            .await
            .unwrap();
        let blocked = Some(aster_runtime::DiscoveryScan {
            agents: BTreeMap::from([("blocked".to_owned(), agent("/blocked", &root))]),
            harnesses: vec![harness("blocked")],
        });
        assert!(agents.apply_rescan(blocked).await.is_err());
        assert!(catalog.get("blocked").is_none());
    }

    #[tokio::test]
    async fn replace_only_updates_manual_agents_and_preserves_workspace_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        let other = temp.path().join("other");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&other).unwrap();
        let program = std::env::current_exe().unwrap();
        let program = program.to_str().unwrap();
        let mut explicit = agent(program, &root);
        explicit.model = "explicit-old".into();
        let mut discovered = agent(program, &root);
        discovered.model = "discovered-old".into();
        let catalog = Catalog::new(
            BTreeMap::from([
                ("explicit".to_owned(), explicit),
                ("discovered".to_owned(), discovered),
            ]),
            BTreeSet::from(["discovered".to_owned()]),
            Vec::new(),
            None,
        );
        let db = aster_storage::Store::open(&temp.path().join("store.sqlite")).unwrap();
        let agents = DesktopAgents {
            catalog: catalog.clone(),
            db: db.clone(),
            changes: Arc::new(tokio::sync::Mutex::new(())),
        };
        let mut manual = agent(program, &root);
        manual.model = "manual-old".into();
        agents.add("manual".into(), manual).await.unwrap();
        assert_eq!(
            db.workspace_root_for("manual", None).unwrap(),
            root.canonicalize().unwrap()
        );
        let mut updated = agent(program, &root);
        updated.model = "manual-new".into();
        agents.replace("manual", updated).await.unwrap();
        assert_eq!(catalog.get("manual").unwrap().cwd, root);
        assert_eq!(catalog.get("manual").unwrap().model, "manual-new");
        assert_eq!(
            db.workspace_root_for("manual", None).unwrap(),
            root.canonicalize().unwrap()
        );

        let mut moved = agent(program, &other);
        moved.model = "moved".into();
        assert!(agents.replace("manual", moved).await.is_err());
        assert_eq!(catalog.get("manual").unwrap().cwd, root);
        assert_eq!(catalog.get("manual").unwrap().model, "manual-new");
        assert_eq!(
            db.workspace_root_for("manual", None).unwrap(),
            root.canonicalize().unwrap()
        );

        let mut blocked = agent(program, &root);
        blocked.model = "blocked".into();
        assert!(agents.replace("explicit", blocked.clone()).await.is_err());
        assert_eq!(catalog.get("explicit").unwrap().model, "explicit-old");
        assert!(agents.replace("discovered", blocked.clone()).await.is_err());
        assert_eq!(catalog.get("discovered").unwrap().model, "discovered-old");
        assert!(agents.replace("missing", blocked).await.is_err());
        let mut invalid = agent(program, &root);
        invalid.program = PathBuf::from("relative-program");
        invalid.model = "invalid".into();
        assert!(agents.replace("manual", invalid).await.is_err());
        assert_eq!(catalog.get("manual").unwrap().model, "manual-new");
        assert_eq!(catalog.get("manual").unwrap().cwd, root);
    }
}
