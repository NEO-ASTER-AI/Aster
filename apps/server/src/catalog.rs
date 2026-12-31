//! A live catalog shared by the scheduler and the API. The mutating handle
//! stays inside the process embedding the server. Neither a paired administrator
//! nor an API caller can install an executable or change a provider.
use super::{Agent, AgentInfo, Service, Store, validate_agent};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock},
};

#[derive(Clone)]
pub(super) struct Catalog {
    specs: Arc<RwLock<BTreeMap<String, Agent>>>,
    discovered: Arc<BTreeSet<String>>,
    immutable: Arc<BTreeSet<String>>,
}
impl Catalog {
    pub fn new(specs: BTreeMap<String, Agent>, discovered: BTreeSet<String>) -> Self {
        Self {
            immutable: Arc::new(specs.keys().cloned().collect()),
            specs: Arc::new(RwLock::new(specs)),
            discovered: Arc::new(discovered),
        }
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
    pub fn details(&self) -> Vec<AgentInfo> {
        let Ok(specs) = self.specs.read() else {
            return Vec::new();
        };
        specs
            .iter()
            .map(|(name, agent)| AgentInfo {
                name: name.clone(),
                model: agent.model.clone(),
                provider: agent.provider.clone(),
                protocol: agent.protocol.as_str().into(),
                discovered: self.discovered.contains(name),
                runtime: None,
            })
            .collect()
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

    pub async fn remove(&self, name: &str) -> Result<()> {
        let _change = self.changes.lock().await;
        ensure!(
            self.contains(name) && !self.catalog.immutable.contains(name),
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
}
