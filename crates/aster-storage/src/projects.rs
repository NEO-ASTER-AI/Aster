use super::{Store, get_session};
use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, Project, Session};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub title: Option<String>,
    pub cwd: PathBuf,
    pub agents: Vec<String>,
}

struct Workspace {
    info: Project,
    root: PathBuf,
}

#[derive(Default)]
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
                    root,
                },
            );
        }
        Ok(Self { defaults, named })
    }

    fn named(&self, id: &str) -> Result<&Workspace> {
        self.named.get(id).context("project is unavailable")
    }

    fn project_root(&self, id: &str, agent: &str) -> Result<&Path> {
        let project = self.named(id)?;
        ensure!(
            project.info.agents.iter().any(|name| name == agent),
            "agent is unavailable in this project"
        );
        Ok(&project.root)
    }

    pub(super) fn root(&self, session: &Session) -> Result<&Path> {
        self.root_for(&session.agent, session.project.as_deref())
    }

    fn root_for(&self, agent: &str, project: Option<&str>) -> Result<&Path> {
        match project {
            Some(id) => self.project_root(id, agent),
            None => Ok(self
                .defaults
                .get(agent)
                .context("unknown workspace agent")?),
        }
    }

    pub(super) fn agents<'a>(
        &'a self,
        session: &Session,
        defaults: &'a [String],
    ) -> Result<&'a [String]> {
        if let Some(id) = &session.project {
            self.project_root(id, &session.agent)?;
            Ok(&self.named(id)?.info.agents)
        } else {
            Ok(defaults)
        }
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
        let workspaces = Arc::new(Workspaces::new(defaults, configured)?);
        let bindings = workspaces.clone();
        self.transaction(move |db| {
            for (id, project) in &bindings.named {
                let root = project.root.to_str().context("invalid project directory")?;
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
            Ok(())
        })
        .await?;
        self.workspaces = workspaces;
        Ok(self)
    }

    pub fn projects(&self) -> Vec<Project> {
        self.workspaces
            .named
            .values()
            .map(|p| p.info.clone())
            .collect()
    }

    pub fn workspace_root(&self, session: &Session) -> Result<&Path> {
        self.workspaces.root(session)
    }

    pub fn workspace_root_for(&self, agent: &str, project: Option<&str>) -> Result<&Path> {
        self.workspaces.root_for(agent, project)
    }

    pub fn agent_roots<'a>(&'a self, agent: &'a str) -> impl Iterator<Item = &'a Path> + 'a {
        self.workspaces
            .defaults
            .get(agent)
            .map(PathBuf::as_path)
            .into_iter()
            .chain(self.workspaces.named.values().filter_map(move |p| {
                p.info
                    .agents
                    .iter()
                    .any(|a| a == agent)
                    .then_some(p.root.as_path())
            }))
    }
}
