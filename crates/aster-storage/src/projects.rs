use super::{Store, get_session};
use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Project, Session};
use rusqlite::{Connection, OptionalExtension, params};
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
    root: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub(super) struct Workspaces {
    defaults: BTreeMap<String, PathBuf>,
    named: BTreeMap<String, Workspace>,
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
                    root: Some(root),
                },
            );
        }
        Ok(Self { defaults, named })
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
                root: Some(root),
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
            Call::Submit { session, .. } | Call::Fork { session, .. } => {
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
                Ok((id, title, agents, root))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut duplicates = std::collections::BTreeSet::new();
        for (id, _, _, root) in &registered {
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
                let (left_id, _, _, left_root) = &registered[left];
                let (right_id, _, _, right_root) = &registered[right];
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
        for (id, title, agents, mut root) in registered.drain(..) {
            if duplicates.contains(&id) {
                root = None;
            }
            workspaces.named.insert(
                id.clone(),
                Workspace {
                    info: Project { id, title, agents },
                    root,
                },
            );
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
            .filter(|project| project.root.is_some())
            .map(|p| {
                let mut info = p.info.clone();
                info.agents
                    .retain(|agent| workspaces.defaults.contains_key(agent));
                info
            })
            .collect()
    }

    pub fn workspace_root(&self, session: &Session) -> Result<PathBuf> {
        self.workspace_snapshot().root(session)
    }

    pub fn workspace_root_for(&self, agent: &str, project: Option<&str>) -> Result<PathBuf> {
        self.workspace_snapshot().root_for(agent, project)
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
                    "SELECT EXISTS(SELECT 1 FROM project_roots WHERE root=?)",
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
        assert!(missing_root.projects().is_empty());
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
        assert!(restored.projects().is_empty());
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
