mod access;
mod register;
use super::*;
pub(crate) use access::{AccessEditor, SettingsTab};
pub use register::Registration;

pub fn includes(project: &str, session: &Session) -> bool {
    project.is_empty() || session.project.as_deref() == Some(project)
}

impl View {
    pub(crate) fn project_capabilities(&self, project: &str, agent: &str) -> Capabilities {
        if self.configured_projects.contains(project) {
            self.project_access.get(project)
        } else {
            self.permissions.get(agent)
        }
        .copied()
        .unwrap_or_default()
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn project_agents(&self, project: &str) -> &[String] {
        if project.is_empty() {
            &self.agents
        } else {
            self.project(project).map_or(&[], |p| &p.agents)
        }
    }

    pub fn workspace_available(&self, session: &Session) -> bool {
        (self.version.is_empty() || self.agents.contains(&session.agent))
            && session
                .project
                .as_deref()
                .is_none_or(|id| self.project_agents(id).contains(&session.agent))
    }
}

impl Desktop {
    pub fn project_picker(&mut self, ui: &mut Ui<'_>) {
        let mut options = vec![(String::new(), "所有项目")];
        options.extend(
            self.view
                .projects
                .iter()
                .filter(|p| !self.nav.layout.project_archived(&p.id))
                .map(|p| (p.id.clone(), p.title.as_str())),
        );
        if crate::navigation::popup_select!(ui, ui.select(&mut self.project, &options).w_fill())
            .changed()
        {
            self.select_project(self.project.clone());
        }
    }

    pub fn select_project(&mut self, project: String) {
        self.project = project;
        if self.view.active.is_none() {
            self.new_project.clone_from(&self.project);
        }
        self.hits = None;
        self.board.project_changed();
        if self.page == Page::Thread
            && self
                .view
                .active
                .as_ref()
                .is_some_and(|s| !includes(&self.project, s))
        {
            self.open(Page::Overview);
        }
    }

    pub fn open_new_session(&mut self, ui: &mut Ui<'_>, agent: Option<&str>) {
        self.new_project = if !self.project.is_empty() {
            self.project.clone()
        } else if self.page == Page::Thread {
            self.view
                .active
                .as_ref()
                .filter(|s| self.view.workspace_available(s))
                .and_then(|s| s.project.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        if agent.is_none()
            && let Some(current) = self.view.active.as_ref().map(|s| &s.agent)
            && self
                .view
                .project_agents(&self.new_project)
                .contains(current)
        {
            self.agent.clone_from(current);
        }
        if let Some(agent) = agent {
            self.agent = agent.to_owned();
            if !self
                .view
                .project_agents(&self.new_project)
                .contains(&self.agent)
            {
                self.new_project.clear();
            }
        }
        ui.open_dialog(("new", self.pane));
    }
}
