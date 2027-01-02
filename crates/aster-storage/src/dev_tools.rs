use super::{Store, identity};
use anyhow::Result;
use aster_protocol::{DevToolsSettings, NewSessionWorkspace};
use rusqlite::{OptionalExtension, params};

impl Store {
    pub async fn dev_tools_settings(&self) -> Result<DevToolsSettings> {
        self.transaction(|db| {
            let body: Option<String> = db
                .query_row(
                    "SELECT settings FROM host_dev_tools WHERE id=1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(body
                .and_then(|body| serde_json::from_str(&body).ok())
                .unwrap_or_default())
        })
        .await
    }

    pub async fn save_dev_tools_settings(
        &self,
        settings: DevToolsSettings,
        actor: String,
    ) -> Result<()> {
        let body = serde_json::to_string(&settings)?;
        self.transaction(move |db| {
            db.execute(
                "INSERT INTO host_dev_tools(id,settings) VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET settings=excluded.settings",
                params![body],
            )?;
            identity::audit(db, &actor, "dev_tools_settings_saved", "host")?;
            Ok(())
        })
        .await
    }

    /// Last workspace choice for a project; defaults to the local directory.
    pub async fn project_workspace_choice(&self, project: String) -> Result<NewSessionWorkspace> {
        self.transaction(move |db| {
            let mode: Option<String> = db
                .query_row(
                    "SELECT mode FROM project_workspace_choices WHERE project=?",
                    [project],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(match mode.as_deref() {
                Some("worktree") => NewSessionWorkspace::Worktree,
                _ => NewSessionWorkspace::Local,
            })
        })
        .await
    }

    pub async fn set_project_workspace_choice(
        &self,
        project: String,
        mode: NewSessionWorkspace,
    ) -> Result<()> {
        let mode = match mode {
            NewSessionWorkspace::Worktree => "worktree",
            _ => "local",
        };
        self.transaction(move |db| {
            db.execute(
                "INSERT INTO project_workspace_choices(project,mode) VALUES(?,?)
                 ON CONFLICT(project) DO UPDATE SET mode=excluded.mode",
                params![project, mode],
            )?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dev_tools_settings_and_project_choices_persist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dev.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.dev_tools_settings().await.unwrap(),
            DevToolsSettings::default()
        );
        assert_eq!(
            store.project_workspace_choice("p".into()).await.unwrap(),
            NewSessionWorkspace::Local
        );

        let settings = DevToolsSettings {
            background_fetch: true,
            new_session_workspace: NewSessionWorkspace::Remember,
            worktree_root: Some("/tmp/aster-worktrees".into()),
            shell_path: Some("/bin/sh".into()),
            ctrl_copy_paste: true,
        };
        store
            .save_dev_tools_settings(settings.clone(), "admin".into())
            .await
            .unwrap();
        store
            .set_project_workspace_choice("p".into(), NewSessionWorkspace::Worktree)
            .await
            .unwrap();
        drop(store);

        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.dev_tools_settings().await.unwrap(), settings);
        assert_eq!(
            reopened.project_workspace_choice("p".into()).await.unwrap(),
            NewSessionWorkspace::Worktree
        );
        let audits: i64 = reopened
            .transaction(|db| {
                Ok(db.query_row(
                    "SELECT COUNT(*) FROM audit WHERE action='dev_tools_settings_saved'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(audits, 1);
    }
}
