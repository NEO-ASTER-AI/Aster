use super::{Store, get_session};
use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Project, ProjectLocation, Session};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub title: Option<String>,
    pub cwd: PathBuf,
    pub agents: Vec<String>,
}

#[derive(Clone)]
struct Workspace {
    info: Project,
    /// Canonical and currently usable root. Missing or ambiguous directories
    /// remain visible through `path`, but cannot run sessions.
    root: Option<PathBuf>,
    path: PathBuf,
    registered: bool,
}

#[derive(Clone, Default)]
pub(super) struct Workspaces {
    defaults: BTreeMap<String, PathBuf>,
    named: BTreeMap<String, Workspace>,
    extra_roots: BTreeMap<String, Vec<PathBuf>>,
}

fn directory(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute() && path.is_dir(),
        "expected an existing absolute directory"
    );
    let root = path.canonicalize()?;
    ensure!(root.to_str().is_some(), "project directory must be UTF-8");
    Ok(root)
}

fn same_root(left: &Path, right: &Path) -> bool {
    left == right
}

fn ensure_project_idle(db: &Transaction, id: &str) -> Result<()> {
    let sessions = {
        let mut statement = db.prepare("SELECT id FROM sessions WHERE project=?")?;
        statement
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for session in sessions {
        super::sessions::idle(db, &session)?;
    }
    Ok(())
}

impl Workspaces {
    fn new(
        defaults: BTreeMap<String, PathBuf>,
        configured: BTreeMap<String, ProjectConfig>,
    ) -> Result<Self> {
        let defaults = defaults
            .into_iter()
            .map(|(agent, path)| {
                Ok((
                    agent.clone(),
                    directory(&path).with_context(|| format!("agent {agent}"))?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut named = BTreeMap::new();
        for (id, config) in configured {
            ensure!(
                (1..=64).contains(&id.len())
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
                "invalid project id {id:?}"
            );
            let title = config.title.as_deref().unwrap_or(&id).trim().to_owned();
            ensure!(
                !title.is_empty() && title.len() <= 128 && !title.chars().any(char::is_control),
                "invalid title for project {id}"
            );
            let mut agents = config.agents;
            ensure!(
                !agents.is_empty() && agents.iter().all(|a| defaults.contains_key(a)),
                "unknown or missing agent in project {id}"
            );
            agents.sort();
            agents.dedup();
            let root = directory(&config.cwd).with_context(|| format!("project {id}"))?;
            named.insert(
                id.clone(),
                Workspace {
                    info: Project { id, title, agents },
                    root: Some(root.clone()),
                    path: root,
                    registered: false,
                },
            );
        }
        Ok(Self {
            defaults,
            named,
            extra_roots: BTreeMap::new(),
        })
    }

    fn named(&self, id: &str) -> Result<&Workspace> {
        self.named.get(id).context("project is unavailable")
    }

    fn project_root(&self, id: &str, agent: &str) -> Result<PathBuf> {
        let project = self.named(id)?;
        ensure!(
            self.defaults.contains_key(agent)
                && project.info.agents.iter().any(|name| name == agent),
            "agent is unavailable in this project"
        );
        project
            .root
            .clone()
            .context("project directory is unavailable")
    }

    pub(super) fn root(&self, session: &Session) -> Result<PathBuf> {
        self.root_for(&session.agent, session.project.as_deref())
    }

    pub(super) fn has_project(&self, id: &str) -> bool {
        self.named.contains_key(id)
    }

    pub(super) fn project_root_by_id(&self, id: &str) -> Option<PathBuf> {
        self.named.get(id).and_then(|project| project.root.clone())
    }

    pub(super) fn extra_roots(&self, project: Option<&str>) -> Vec<PathBuf> {
        project
            .and_then(|id| self.extra_roots.get(id).cloned())
            .unwrap_or_default()
    }

    pub(super) fn root_for(&self, agent: &str, project: Option<&str>) -> Result<PathBuf> {
        match project {
            Some(id) => self.project_root(id, agent),
            None => Ok(self
                .defaults
                .get(agent)
                .context("unknown workspace agent")?
                .clone()),
        }
    }

    pub(super) fn agents<'a>(
        &'a self,
        session: &Session,
        defaults: &'a [String],
    ) -> Result<Vec<String>> {
        if let Some(id) = &session.project {
            self.project_root(id, &session.agent)?;
            Ok(self
                .named(id)?
                .info
                .agents
                .iter()
                .filter(|agent| self.defaults.contains_key(*agent))
                .cloned()
                .collect())
        } else {
            Ok(defaults.to_vec())
        }
    }

    fn register(&mut self, info: Project, root: PathBuf) -> Result<()> {
        ensure!(
            !self.named.contains_key(&info.id),
            "project ID is already registered"
        );
        ensure!(
            info.agents
                .iter()
                .all(|agent| self.defaults.contains_key(agent)),
            "unknown or unavailable project agent"
        );
        let duplicate_named = self.named.values().any(|project| {
            project
                .root
                .as_ref()
                .is_some_and(|existing| same_root(existing, &root))
        });
        ensure!(!duplicate_named, "project directory is already registered");
        self.named.insert(
            info.id.clone(),
            Workspace {
                info,
                root: Some(root.clone()),
                path: root,
                registered: true,
            },
        );
        Ok(())
    }

    pub(super) fn validate(&self, db: &Connection, call: &Call) -> Result<()> {
        match call {
            Call::Create {
                project: Some(id),
                agent,
                ..
            } => {
                self.project_root(id, agent)?;
            }
            Call::Branch { session, agent, .. } => {
                let parent = get_session(db, session)?;
                if let Some(id) = parent.project.as_deref() {
                    self.root(&parent)?;
                    self.project_root(id, agent)?;
                }
            }
            Call::Submit { session, .. }
            | Call::ForkAt { session, .. }
            | Call::Fork { session, .. } => {
                let session = get_session(db, session)?;
                if session.project.is_some() {
                    self.root(&session)?;
                }
            }
            Call::SetSideAgent { session, agent, .. } => {
                let session = get_session(db, session)?;
                if let Some(id) = session.project.as_deref() {
                    self.project_root(id, agent)?;
                } else {
                    let old = self.root_for(&session.agent, None)?;
                    let new = self.root_for(agent, None)?;
                    ensure!(
                        old == new,
                        "switching agents would change the session working directory"
                    );
                }
            }
            _ => (),
        }
        Ok(())
    }
}

impl Store {
    pub async fn with_projects(
        mut self,
        defaults: BTreeMap<String, PathBuf>,
        configured: BTreeMap<String, ProjectConfig>,
    ) -> Result<Self> {
        let mut workspaces = Workspaces::new(defaults, configured)?;
        let bindings = workspaces.clone();
        let registered = self
            .transaction(move |db| {
                for (id, project) in &bindings.named {
                    ensure!(
                        !db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM registered_projects WHERE id=?)",
                            [id],
                            |row| row.get::<_, bool>(0),
                        )?,
                        "configured project conflicts with registered project {id}"
                    );
                    let root = project
                        .root
                        .as_deref()
                        .context("invalid configured project directory")?
                        .to_str()
                        .context("invalid project directory")?;
                    let previous = db
                        .query_row("SELECT root FROM project_roots WHERE id=?", [id], |row| {
                            row.get::<_, String>(0)
                        })
                        .optional()?;
                    if let Some(previous) = previous {
                        ensure!(
                            previous == root,
                            "project {id} changed directory; use a new project id"
                        );
                    } else {
                        db.execute(
                            "INSERT INTO project_roots(id,root) VALUES(?,?)",
                            params![id, root],
                        )?;
                    }
                }
                let mut statement = db.prepare(
                    "SELECT p.id,r.root,p.title,p.agents FROM registered_projects p \
                 JOIN project_roots r ON r.id=p.id ORDER BY p.id",
                )?;
                Ok(statement
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        let mut registered = registered
            .into_iter()
            .map(|(id, root, title, agents)| {
                ensure!(
                    !workspaces.named.contains_key(&id),
                    "registered project ID conflicts with config"
                );
                let agents: Vec<String> = serde_json::from_str(&agents)?;
                validate_registered_project(&id, &title, &agents)?;
                let stored = PathBuf::from(root);
                let root = directory(&stored)
                    .ok()
                    .filter(|canonical| canonical == &stored);
                Ok((id, title, agents, root, stored))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut duplicates = std::collections::BTreeSet::new();
        for (id, _, _, root, _) in &registered {
            if root.as_ref().is_some_and(|root| {
                workspaces.named.values().any(|project| {
                    project
                        .root
                        .as_ref()
                        .is_some_and(|existing| same_root(existing, root))
                })
            }) {
                duplicates.insert(id.clone());
            }
        }
        for left in 0..registered.len() {
            for right in left + 1..registered.len() {
                let (left_id, _, _, left_root, _) = &registered[left];
                let (right_id, _, _, right_root, _) = &registered[right];
                if left_root
                    .as_ref()
                    .zip(right_root.as_ref())
                    .is_some_and(|(a, b)| same_root(a, b))
                {
                    duplicates.insert(left_id.clone());
                    duplicates.insert(right_id.clone());
                }
            }
        }
        for (id, title, agents, mut root, stored) in registered.drain(..) {
            if duplicates.contains(&id) {
                root = None;
            }
            workspaces.named.insert(
                id.clone(),
                Workspace {
                    info: Project { id, title, agents },
                    root,
                    path: stored,
                    registered: true,
                },
            );
        }
        self.set_workspaces(workspaces);
        let configured = self
            .transaction(|db| {
                let mut statement = db.prepare("SELECT project,body FROM project_configs")?;
                Ok(statement
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        let mut workspaces = self.workspace_snapshot();
        for (project, body) in configured {
            let Ok(config) = serde_json::from_str::<aster_protocol::ProjectFeatureConfig>(&body)
            else {
                continue;
            };
            let roots: Vec<PathBuf> = config
                .extra_roots
                .into_iter()
                .filter_map(|path| {
                    let canonical = PathBuf::from(path).canonicalize().ok()?;
                    (canonical.is_dir() && canonical.parent().is_some()).then_some(canonical)
                })
                .collect();
            if !roots.is_empty() {
                workspaces.extra_roots.insert(project, roots);
            }
        }
        self.set_workspaces(workspaces);
        Ok(self)
    }

    pub fn project_at(&self, path: &Path) -> Result<Project> {
        let root = directory(path)?;
        let workspaces = self.workspace_snapshot();
        let mut matches = workspaces.named.values().filter(|p| {
            p.root
                .as_ref()
                .is_some_and(|existing| same_root(existing, &root))
        });
        let mut info = matches.next().context("unknown project")?.info.clone();
        ensure!(matches.next().is_none(), "ambiguous project directory");
        info.agents.retain(|a| workspaces.defaults.contains_key(a));
        Ok(info)
    }

    pub fn projects(&self) -> Vec<Project> {
        let workspaces = self.workspace_snapshot();
        workspaces
            .named
            .values()
            .map(|p| {
                let mut info = p.info.clone();
                info.agents
                    .retain(|agent| workspaces.defaults.contains_key(agent));
                info
            })
            .collect()
    }

    pub fn project_locations(&self) -> BTreeMap<String, ProjectLocation> {
        self.workspace_snapshot()
            .named
            .values()
            .map(|project| {
                (
                    project.info.id.clone(),
                    ProjectLocation {
                        root: project.path.to_string_lossy().into_owned(),
                        available: project.root.as_deref().is_some_and(|root| root.is_dir()),
                        registered: project.registered,
                    },
                )
            })
            .collect()
    }

    /// A snapshot used to close project terminals before a root mutation.
    pub async fn project_session_ids(&self, project: String) -> Result<Vec<String>> {
        self.transaction(move |db| {
            let mut statement = db.prepare("SELECT id FROM sessions WHERE project=?")?;
            Ok(statement
                .query_map([project], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    /// Rename or move one dynamically registered project without replacing its
    /// agent allowlist or ProjectAccess override. Configured projects are not
    /// mutable through this path.
    pub async fn update_project(
        &self,
        id: String,
        title: String,
        root: PathBuf,
        expected_root: String,
    ) -> Result<(Project, ProjectLocation)> {
        let _registration = self.project_registry.lock().await;
        let root = directory(&root)?;
        let mut workspaces = self.workspace_snapshot();
        let existing = workspaces
            .named
            .get(&id)
            .context("project is unavailable")?;
        ensure!(
            existing.registered,
            "configured projects are edited in host.toml"
        );
        ensure!(
            existing.path.to_str() == Some(expected_root.as_str()),
            "project directory changed; review the latest settings before saving"
        );
        let title = title.trim().to_owned();
        validate_registered_project(&id, &title, &existing.info.agents)?;
        ensure!(
            !workspaces.named.values().any(|other| {
                other.info.id != id
                    && (other.path == root
                        || other.root.as_deref().is_some_and(|path| path == root))
            }),
            "project directory is already registered"
        );
        let moving = existing.path != root;
        let mut info = existing.info.clone();
        info.title = title;
        let stored_root = root.to_string_lossy().into_owned();
        let transaction_id = id.clone();
        let transaction_info = info.clone();
        let transaction_expected = expected_root.clone();
        let transaction_root = stored_root.clone();
        self.transaction(move |db| {
            let current: String = db.query_row(
                "SELECT r.root FROM registered_projects p JOIN project_roots r ON r.id=p.id WHERE p.id=?",
                [&transaction_id],
                |row| row.get(0),
            )?;
            ensure!(
                current == transaction_expected,
                "project registration changed; review the latest settings before saving"
            );
            ensure_project_idle(db, &transaction_id)?;
            if moving {
                let worktrees: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE project=? AND checkout IS NOT NULL
                        AND json_extract(checkout,'$.path') IS NOT NULL)",
                    [&transaction_id],
                    |row| row.get(0),
                )?;
                ensure!(!worktrees, "move worktree sessions before changing the project root");
            }
            ensure!(
                db.execute(
                    "UPDATE registered_projects SET title=? WHERE id=?",
                    params![transaction_info.title, &transaction_id],
                )? == 1,
                "project registration changed"
            );
            ensure!(
                db.execute(
                    "UPDATE project_roots SET root=? WHERE id=?",
                    params![transaction_root, &transaction_id],
                )? == 1,
                "project root registration changed"
            );
            db.execute(
                "INSERT INTO events(session,kind,text) VALUES(NULL,'AgentControlChanged',?)",
                [serde_json::json!({"project":transaction_id,"catalog":false}).to_string()],
            )?;
            Ok(())
        })
        .await?;
        let location = ProjectLocation {
            root: stored_root,
            available: true,
            registered: true,
        };
        let existing = workspaces
            .named
            .get_mut(&id)
            .expect("project checked above");
        existing.info = info.clone();
        existing.root = Some(root.clone());
        existing.path = root;
        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
        Ok((info, location))
    }

    /// Soft-delete project sessions and remove only host registrations. No
    /// checkout, project file, or worktree directory is deleted.
    pub async fn remove_project(&self, id: String, expected_root: String) -> Result<()> {
        let _registration = self.project_registry.lock().await;
        let mut workspaces = self.workspace_snapshot();
        let existing = workspaces
            .named
            .get(&id)
            .context("project is unavailable")?;
        ensure!(
            existing.registered,
            "configured projects cannot be removed here"
        );
        ensure!(
            existing.path.to_str() == Some(expected_root.as_str()),
            "project directory changed; review the latest settings before removing"
        );
        let transaction_id = id.clone();
        let transaction_expected = expected_root.clone();
        self.transaction(move |db| {
            let current: String = db.query_row(
                "SELECT r.root FROM registered_projects p JOIN project_roots r ON r.id=p.id WHERE p.id=?",
                [&transaction_id],
                |row| row.get(0),
            )?;
            ensure!(
                current == transaction_expected,
                "project registration changed; review the latest settings before removing"
            );
            ensure_project_idle(db, &transaction_id)?;
            db.execute(
                "UPDATE sessions SET deleted=1,archived=1,pinned_seq=0 WHERE project=?",
                [&transaction_id],
            )?;
            db.execute("DELETE FROM project_access WHERE project=?", [&transaction_id])?;
            ensure!(
                db.execute("DELETE FROM registered_projects WHERE id=?", [&transaction_id])? == 1,
                "project registration changed"
            );
            // Keep project_roots as an unreachable historical FK tombstone.
            // Re-registering this ID stays forbidden, so a restored deleted
            // session can never bind to an unrelated new project.
            db.execute(
                "INSERT INTO events(session,kind,text) VALUES(NULL,'AgentControlChanged',?)",
                [serde_json::json!({"project":transaction_id,"catalog":false}).to_string()],
            )?;
            Ok(())
        })
        .await?;
        workspaces.named.remove(&id);
        workspaces.extra_roots.remove(&id);
        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
        Ok(())
    }

    pub fn workspace_root(&self, session: &Session) -> Result<PathBuf> {
        self.workspace_snapshot().root(session)
    }

    pub fn workspace_root_for(&self, agent: &str, project: Option<&str>) -> Result<PathBuf> {
        self.workspace_snapshot().root_for(agent, project)
    }

    pub fn project_extra_roots(&self, project: Option<&str>) -> Vec<PathBuf> {
        self.workspace_snapshot().extra_roots(project)
    }

    pub(super) fn set_project_extra_roots(&self, project: &str, roots: Vec<PathBuf>) {
        let mut workspaces = self.workspace_snapshot();
        if roots.is_empty() {
            workspaces.extra_roots.remove(project);
        } else {
            workspaces.extra_roots.insert(project.to_owned(), roots);
        }
        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
    }

    pub fn agent_roots(&self, agent: &str) -> Vec<PathBuf> {
        let workspaces = self.workspace_snapshot();
        workspaces
            .defaults
            .get(agent)
            .cloned()
            .into_iter()
            .chain(workspaces.named.values().filter_map(move |project| {
                (project.root.is_some() && project.info.agents.iter().any(|name| name == agent))
                    .then(|| project.root.clone())
                    .flatten()
            }))
            .collect()
    }

    pub(super) fn workspace_snapshot(&self) -> Workspaces {
        self.workspaces
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set_workspaces(&mut self, workspaces: Workspaces) {
        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
    }

    /// Changes the default directory of an agent owned by the embedding
    /// desktop. Named projects keep their explicit allowlists.
    pub async fn set_desktop_agent_root(&self, name: String, path: Option<PathBuf>) -> Result<()> {
        let _registration = self.project_registry.lock().await;
        let root = path.as_deref().map(directory).transpose()?;
        let removing = root.is_none();
        let mut workspaces = self.workspace_snapshot();
        if let Some(root) = root {
            ensure!(
                workspaces.defaults.insert(name.clone(), root).is_none(),
                "Agent 名称已存在"
            );
        } else {
            ensure!(workspaces.defaults.remove(&name).is_some(), "Agent 不存在");
        }
        self.transaction(move|db|{
            if removing {
                let busy:bool=db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks t JOIN sessions s ON t.session=s.id WHERE s.agent=? AND t.state IN ('queued','running','cancelling'))",
                    [&name], |r|r.get(0))?;
                ensure!(!busy,"此 Agent 有排队或运行中的任务，请等待任务结束后再移除");
            }
            let detail=serde_json::json!({"agent":name,"catalog":true,"removed":removing});
            db.execute("INSERT INTO events(session,kind,text) VALUES(NULL,'AgentControlChanged',?)",[detail.to_string()])?;
            Ok(())
        }).await?;
        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
        Ok(())
    }

    pub async fn register_project(
        &self,
        id: String,
        title: String,
        root: PathBuf,
        agents: Vec<String>,
    ) -> Result<Project> {
        let _registration = self.project_registry.lock().await;
        let root = directory(&root)?;
        let mut info = Project { id, title, agents };
        validate_registered_project(&info.id, &info.title, &info.agents)?;
        info.title = info.title.trim().to_owned();
        info.agents.sort();
        info.agents.dedup();
        let mut workspaces = self.workspace_snapshot();
        workspaces.register(info.clone(), root.clone())?;
        let stored_root = root.clone();
        let root_string = stored_root
            .to_str()
            .context("invalid project directory")?
            .to_owned();
        let inserted = info.clone();
        self.transaction(move |db| {
            ensure!(
                !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_roots WHERE id=?)",
                    [&inserted.id],
                    |row| row.get::<_, bool>(0),
                )?,
                "project ID is already registered"
            );
            ensure!(
                !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM registered_projects p JOIN project_roots r ON r.id=p.id WHERE r.root=?)",
                    [&root_string],
                    |row| row.get::<_, bool>(0),
                )?,
                "project directory is already registered"
            );
            db.execute(
                "INSERT INTO project_roots(id,root) VALUES(?,?)",
                params![inserted.id, root_string],
            )?;
            db.execute(
                "INSERT INTO registered_projects(id,title,agents) VALUES(?,?,?)",
                params![
                    inserted.id,
                    inserted.title,
                    serde_json::to_string(&inserted.agents)?
                ],
            )?;
            Ok(())
        })
        .await?;

        *self
            .workspaces
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = workspaces;
        Ok(info)
    }
}

fn validate_registered_project(id: &str, title: &str, agents: &[String]) -> Result<()> {
    ensure!(
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "invalid project ID"
    );
    let title = title.trim();
    ensure!(
        !title.is_empty() && title.len() <= 128 && !title.chars().any(char::is_control),
        "invalid project title"
    );
    ensure!(!agents.is_empty(), "select at least one project agent");
    let mut unique = std::collections::BTreeSet::new();
    for agent in agents {
        ensure!(
            !agent.trim().is_empty()
                && agent.len() <= 128
                && !agent.chars().any(char::is_control)
                && unique.insert(agent),
            "invalid or duplicate project agent"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::Reply;

    async fn configured_store(
        database: &Path,
        default_root: &Path,
        agents: &[&str],
    ) -> Result<Store> {
        let defaults = agents
            .iter()
            .map(|agent| ((*agent).to_owned(), default_root.to_path_buf()))
            .collect();
        Store::open(database)?
            .with_projects(defaults, BTreeMap::new())
            .await
    }

    #[tokio::test]
    async fn registered_project_is_live_persistent_and_immutable() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let project_root = temporary.path().join("review");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&project_root)?;
        std::fs::write(project_root.join("marker.txt"), "review root")?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        let project = store
            .register_project(
                "review".into(),
                " Review ".into(),
                project_root.clone(),
                vec!["agent".into()],
            )
            .await?;
        assert_eq!(project.title, "Review");
        assert_eq!(store.projects()[0].id, project.id);
        assert_eq!(store.projects()[0].agents[0], "agent");
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "review session".into(),
                agent: "agent".into(),
                project: Some(project.id.clone()),
            })
            .await?
        else {
            panic!("project session was not created")
        };
        assert_eq!(
            store.workspace_root(&session)?,
            project_root.canonicalize()?
        );

        let other_root = temporary.path().join("other");
        std::fs::create_dir(&other_root)?;
        assert!(
            store
                .register_project(
                    "review".into(),
                    "Changed root".into(),
                    other_root,
                    vec!["agent".into()],
                )
                .await
                .is_err()
        );
        assert!(
            store
                .register_project(
                    "alias".into(),
                    "Alias".into(),
                    project_root.clone(),
                    vec!["agent".into()],
                )
                .await
                .is_err()
        );
        #[cfg(unix)]
        {
            let alias_root = temporary.path().join("review-link");
            std::os::unix::fs::symlink(&project_root, &alias_root)?;
            assert!(
                store
                    .register_project(
                        "symlink-alias".into(),
                        "Symlink alias".into(),
                        alias_root,
                        vec!["agent".into()],
                    )
                    .await
                    .is_err()
            );
        }
        drop(store);

        let restored = configured_store(&database, &default_root, &["agent"]).await?;
        assert_eq!(restored.projects()[0].id, project.id);
        assert_eq!(
            restored.workspace_root(&session)?,
            project_root.canonicalize()?
        );
        Ok(())
    }

    #[tokio::test]
    async fn unavailable_registered_project_is_retained_but_cannot_run() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let project_root = temporary.path().join("project");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&project_root)?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        store
            .register_project(
                "project".into(),
                "Project".into(),
                project_root.clone(),
                vec!["agent".into()],
            )
            .await?;
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "project session".into(),
                agent: "agent".into(),
                project: Some("project".into()),
            })
            .await?
        else {
            panic!("project session was not created")
        };
        drop(store);
        std::fs::remove_dir_all(&project_root)?;

        let missing_root = configured_store(&database, &default_root, &["agent"]).await?;
        assert_eq!(missing_root.projects().len(), 1);
        assert!(!missing_root.project_locations()["project"].available);
        assert!(missing_root.workspace_root(&session).is_err());
        drop(missing_root);

        std::fs::create_dir(&project_root)?;
        let unavailable_agent = configured_store(&database, &default_root, &[]).await?;
        assert_eq!(unavailable_agent.projects().len(), 1);
        assert!(unavailable_agent.projects()[0].agents.is_empty());
        assert!(unavailable_agent.workspace_root(&session).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn registration_transaction_rolls_back_root_when_project_insert_fails() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let project_root = temporary.path().join("project");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&project_root)?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        let db = Connection::open(&database)?;
        db.execute_batch(
            "CREATE TRIGGER reject_registered_project BEFORE INSERT ON registered_projects
             BEGIN SELECT RAISE(ABORT, 'injected persistence failure'); END;",
        )?;

        assert!(
            store
                .register_project(
                    "rollback".into(),
                    "Rollback".into(),
                    project_root.clone(),
                    vec!["agent".into()],
                )
                .await
                .is_err()
        );
        assert!(store.projects().is_empty());
        assert!(store.workspace_root_for("agent", Some("rollback")).is_err());
        assert_eq!(
            db.query_row("SELECT count(*) FROM project_roots", [], |row| row
                .get::<_, i64>(0))?,
            0
        );

        db.execute_batch("DROP TRIGGER reject_registered_project;")?;
        store
            .register_project(
                "rollback".into(),
                "Rollback".into(),
                project_root,
                vec!["agent".into()],
            )
            .await?;
        assert_eq!(store.projects().len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn settings_updates_are_project_scoped_and_preserve_access() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        // Settings compare the canonical project paths returned by the store.
        let base = temporary.path().canonicalize()?;
        let default_root = base.join("default");
        let north_root = base.join("north");
        let south_root = base.join("south");
        let moved_root = base.join("moved");
        for path in [&default_root, &north_root, &south_root, &moved_root] {
            std::fs::create_dir(path)?;
        }
        std::fs::write(moved_root.join("keep.txt"), "untouched")?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        for (id, root) in [("north", &north_root), ("south", &south_root)] {
            store
                .register_project(id.into(), id.into(), root.clone(), vec!["agent".into()])
                .await?;
        }
        store
            .call(Call::SetProjectAccess {
                project: "north".into(),
                access: aster_protocol::ProjectAccess {
                    read_files: true,
                    git_read: true,
                    ..Default::default()
                },
            })
            .await?;
        let Reply::Session(session) = store
            .call(Call::Create {
                title: "north session".into(),
                agent: "agent".into(),
                project: Some("north".into()),
            })
            .await?
        else {
            panic!("project session was not created")
        };

        assert!(
            store
                .update_project(
                    "north".into(),
                    "Wrong stale write".into(),
                    moved_root.clone(),
                    south_root.to_string_lossy().into_owned(),
                )
                .await
                .is_err()
        );
        let (updated, location) = store
            .update_project(
                "north".into(),
                "North renamed".into(),
                moved_root.clone(),
                north_root.to_string_lossy().into_owned(),
            )
            .await?;
        assert_eq!(updated.title, "North renamed");
        assert_eq!(location.root, moved_root.to_string_lossy());
        assert_eq!(store.workspace_root(&session)?, moved_root);
        assert!(
            store
                .project_access_override("north".into())
                .await?
                .is_some_and(|access| access.read_files && access.git_read)
        );
        assert!(
            store
                .update_project(
                    "south".into(),
                    "South alias".into(),
                    moved_root.clone(),
                    south_root.to_string_lossy().into_owned(),
                )
                .await
                .is_err()
        );
        assert!(
            store
                .remove_project("north".into(), north_root.to_string_lossy().into_owned(),)
                .await
                .is_err()
        );
        store
            .remove_project("north".into(), moved_root.to_string_lossy().into_owned())
            .await?;
        assert_eq!(store.projects().len(), 1);
        assert_eq!(store.projects()[0].id, "south");
        assert_eq!(
            store.workspace_root_for("agent", Some("south"))?,
            south_root
        );
        assert!(store.workspace_root_for("agent", Some("north")).is_err());
        let Reply::Sessions(sessions) = store.call(Call::Sessions).await? else {
            panic!("sessions reply expected")
        };
        assert!(
            !sessions
                .iter()
                .any(|session| session.project.as_deref() == Some("north"))
        );
        assert_eq!(
            std::fs::read_to_string(moved_root.join("keep.txt"))?,
            "untouched"
        );
        store
            .register_project(
                "north-new-id".into(),
                "North reopened".into(),
                moved_root,
                vec!["agent".into()],
            )
            .await?;
        assert!(
            store
                .projects()
                .iter()
                .any(|project| project.id == "north-new-id")
        );
        assert!(store.workspace_root_for("agent", Some("north")).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn dynamic_project_roots_allow_default_and_named_nesting() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let default_child = default_root.join("child");
        let project_root = temporary.path().join("project");
        let child_root = project_root.join("child");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&default_child)?;
        std::fs::create_dir(&project_root)?;
        std::fs::create_dir(&child_root)?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        store
            .register_project(
                "default-child".into(),
                "Default child".into(),
                default_child,
                vec!["agent".into()],
            )
            .await?;
        store
            .register_project(
                "parent".into(),
                "Parent".into(),
                project_root,
                vec!["agent".into()],
            )
            .await?;
        store
            .register_project(
                "child".into(),
                "Child".into(),
                child_root.clone(),
                vec!["agent".into()],
            )
            .await?;
        assert!(
            store
                .register_project(
                    "child-alias".into(),
                    "Child alias".into(),
                    child_root,
                    vec!["agent".into()],
                )
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn duplicate_legacy_roots_are_unavailable_after_restart() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let project_root = temporary.path().join("legacy-parent");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&project_root)?;
        let store = configured_store(&database, &default_root, &["agent"]).await?;
        let db = Connection::open(&database)?;
        for id in ["legacy-parent", "legacy-child"] {
            db.execute(
                "INSERT INTO project_roots(id,root) VALUES(?,?)",
                params![id, project_root.to_str().unwrap()],
            )?;
            db.execute(
                "INSERT INTO registered_projects(id,title,agents) VALUES(?,?,?)",
                params![id, id, "[\"agent\"]"],
            )?;
        }
        drop(db);
        drop(store);

        let restored = configured_store(&database, &default_root, &["agent"]).await?;
        assert_eq!(restored.projects().len(), 2);
        assert!(
            restored
                .project_locations()
                .values()
                .all(|location| !location.available)
        );
        assert!(
            restored
                .workspace_root_for("agent", Some("legacy-parent"))
                .is_err()
        );
        assert!(
            restored
                .workspace_root_for("agent", Some("legacy-child"))
                .is_err()
        );
        Ok(())
    }
}
