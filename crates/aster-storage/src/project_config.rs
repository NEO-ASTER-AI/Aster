//! Per-project multi-root, skill/MCP selection, and worktree template persistence.
use super::Store;
use anyhow::{Context, Result, ensure};
use aster_protocol::ProjectFeatureConfig;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

/// Load the stored config for an internal project lookup. Missing rows and
/// unreadable JSON both fall back to the default configuration.
pub(crate) fn load_project_config_sync(db: &Connection, project: &str) -> ProjectFeatureConfig {
    load_project_config_row_sync(db, project).unwrap_or_default()
}

/// Like [`load_project_config_sync`] but distinguishes an absent row.
pub(crate) fn load_project_config_row_sync(
    db: &Connection,
    project: &str,
) -> Option<ProjectFeatureConfig> {
    let body: Option<String> = db
        .query_row(
            "SELECT body FROM project_configs WHERE project=?",
            [project],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    body.and_then(|body| serde_json::from_str(&body).ok())
}

fn validate_branch_template(template: &str) -> Result<()> {
    ensure!(
        !template.is_empty() && template.chars().count() <= 200,
        "分支名模板长度必须在 1 到 200 个字符之间"
    );
    ensure!(
        !template.chars().any(char::is_control),
        "分支名模板不能包含控制字符"
    );
    ensure!(
        template.trim() == template,
        "分支名模板不能以空格开头或结尾"
    );
    ensure!(!template.contains(".."), "分支名模板不能包含 ..");
    ensure!(
        !template
            .chars()
            .any(|c| matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\' | '`')),
        "分支名模板包含 Git 不允许的字符"
    );
    ensure!(
        !template.starts_with('/') && !template.starts_with('.'),
        "分支名模板不能以 / 或 . 开头"
    );
    ensure!(!template.ends_with(".lock"), "分支名模板不能以 .lock 结尾");
    Ok(())
}

fn validate_copy_file(path: &str) -> Result<()> {
    let value = path.trim();
    ensure!(!value.is_empty(), "要复制的文件路径不能为空");
    ensure!(
        !value.contains('\0') && !Path::new(value).is_absolute() && !value.starts_with('/'),
        "要复制的文件必须是相对路径"
    );
    let mut components = Path::new(value).components().peekable();
    ensure!(components.peek().is_some(), "要复制的文件路径不能为空");
    ensure!(
        components.all(|component| matches!(component, Component::Normal(_) | Component::CurDir)),
        "要复制的文件路径不能包含 .."
    );
    Ok(())
}

fn validate_unique(values: Vec<String>, label: &str) -> Result<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for raw in values {
        let value = raw.trim();
        ensure!(!value.is_empty(), "{label}不能为空");
        if seen.insert(value.to_owned()) {
            result.push(value.to_owned());
        }
    }
    Ok(result)
}

fn validate_config(
    mut config: ProjectFeatureConfig,
    main_root: Option<&Path>,
) -> Result<ProjectFeatureConfig> {
    let main_root =
        main_root.map(|root| root.canonicalize().unwrap_or_else(|_| root.to_path_buf()));
    let mut seen_roots = BTreeSet::new();
    let mut extra_roots = Vec::with_capacity(config.extra_roots.len());
    for raw in config.extra_roots.drain(..) {
        let value = raw.trim();
        ensure!(!value.is_empty(), "额外授权目录不能为空");
        let path = Path::new(value);
        ensure!(path.is_absolute(), "额外授权目录必须是绝对路径");
        let canonical = path
            .canonicalize()
            .with_context(|| format!("额外授权目录不存在或不可访问：{value}"))?;
        ensure!(
            canonical.is_dir(),
            "额外授权目录必须是已存在的目录：{value}"
        );
        ensure!(
            canonical.parent().is_some(),
            "额外授权目录不能是根目录：{value}"
        );
        ensure!(
            main_root.as_deref() != Some(canonical.as_path()),
            "额外授权目录不能与项目主目录相同：{value}"
        );
        let text = canonical
            .to_str()
            .context("额外授权目录名称必须是 UTF-8")?
            .to_owned();
        if seen_roots.insert(text.clone()) {
            extra_roots.push(text);
        }
    }
    config.extra_roots = extra_roots;

    validate_branch_template(&config.worktree.branch_template)?;
    let mut copy_files = Vec::with_capacity(config.worktree.copy_files.len());
    for path in config.worktree.copy_files.drain(..) {
        validate_copy_file(&path)?;
        copy_files.push(path.trim().to_owned());
    }
    config.worktree.copy_files = copy_files;
    ensure!(
        config.worktree.init_command.chars().count() <= 2000,
        "初始化命令不能超过 2000 个字符"
    );
    ensure!(
        !config.worktree.init_command.contains('\0'),
        "初始化命令不能包含空字节"
    );

    config.skill_names = validate_unique(config.skill_names, "技能名称")?;
    config.mcp_servers = validate_unique(config.mcp_servers, "MCP 服务名称")?;
    Ok(config)
}

impl Store {
    pub async fn project_feature_config(
        &self,
        project: String,
    ) -> Result<(i64, ProjectFeatureConfig)> {
        self.transaction(move |db| {
            let updated: Option<i64> = db
                .query_row(
                    "SELECT updated FROM project_configs WHERE project=?",
                    [&project],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(match updated {
                Some(updated) => (updated, load_project_config_sync(db, &project)),
                None => (0, ProjectFeatureConfig::default()),
            })
        })
        .await
    }

    pub async fn save_project_feature_config(
        &self,
        project: String,
        expected_updated: i64,
        config: ProjectFeatureConfig,
    ) -> Result<(i64, ProjectFeatureConfig)> {
        let workspaces = self.workspace_snapshot();
        let known = workspaces.has_project(&project);
        let main_root = match workspaces.project_root_by_id(&project) {
            Some(root) => Some(root),
            None => {
                let lookup = project.clone();
                self.transaction(move |db| {
                    Ok(db
                        .query_row(
                            "SELECT root FROM project_roots WHERE id=?",
                            [&lookup],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()?)
                })
                .await?
                .map(PathBuf::from)
            }
        };
        let config = validate_config(config, main_root.as_deref())?;
        let stored_project = project.clone();
        let stored_config = config.clone();
        let (updated, saved) = self
            .transaction(move |db| {
                let known_in_db: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_roots WHERE id=?1) OR EXISTS(SELECT 1 FROM registered_projects WHERE id=?1)",
                    [&stored_project],
                    |row| row.get(0),
                )?;
                ensure!(
                    known || known_in_db,
                    "项目不存在：{}",
                    stored_project
                );
                let existing: Option<i64> = db
                    .query_row(
                        "SELECT updated FROM project_configs WHERE project=?",
                        [&stored_project],
                        |row| row.get(0),
                    )
                    .optional()?;
                match existing {
                    None => ensure!(
                        expected_updated == 0,
                        "项目配置已被修改，请刷新后重试"
                    ),
                    Some(current) => ensure!(
                        expected_updated == current,
                        "项目配置已被修改，请刷新后重试"
                    ),
                }
                let now: i64 = db.query_row("SELECT unixepoch()", [], |row| row.get(0))?;
                let updated = now.max(existing.unwrap_or(0) + 1);
                let body = serde_json::to_string(&stored_config)?;
                db.execute(
                    "INSERT INTO project_configs(project,body,updated) VALUES(?,?,?)
                     ON CONFLICT(project) DO UPDATE SET body=excluded.body,updated=excluded.updated",
                    params![stored_project, body, updated],
                )?;
                Ok((updated, stored_config))
            })
            .await?;
        let roots = saved
            .extra_roots
            .iter()
            .filter_map(|path| PathBuf::from(path).canonicalize().ok())
            .filter(|path| path.is_dir() && path.parent().is_some())
            .collect();
        self.set_project_extra_roots(&project, roots);
        Ok((updated, saved))
    }
}

impl Store {
    /// Strict MCP policy read for the gateway: no row is `None` (unrestricted), while
    /// DB errors or corrupt JSON return `Err` so callers can fail closed.
    pub async fn project_mcp_config_strict(
        &self,
        project: String,
    ) -> Result<Option<ProjectFeatureConfig>> {
        self.transaction(move |db| {
            let row = db
                .query_row(
                    "SELECT body FROM project_configs WHERE project=?",
                    [&project],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            match row {
                None => Ok(None),
                Some(raw) => Ok(Some(serde_json::from_str(&raw)?)),
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    async fn store_with_project() -> Result<(tempfile::TempDir, Store, PathBuf)> {
        let temporary = tempfile::tempdir()?;
        let database = temporary.path().join("store.sqlite");
        let default_root = temporary.path().join("default");
        let project_root = temporary.path().join("north");
        std::fs::create_dir(&default_root)?;
        std::fs::create_dir(&project_root)?;
        let store = Store::open(&database)?
            .with_projects(
                BTreeMap::from([("agent".to_owned(), default_root)]),
                BTreeMap::new(),
            )
            .await?;
        let project_root = project_root.canonicalize()?;
        store
            .register_project(
                "north".into(),
                "North".into(),
                project_root.clone(),
                vec!["agent".into()],
            )
            .await?;
        Ok((temporary, store, project_root))
    }

    #[tokio::test]
    async fn missing_config_loads_defaults_and_save_roundtrips() -> Result<()> {
        let (_temporary, store, project_root) = store_with_project().await?;
        let (updated, config) = store.project_feature_config("north".into()).await?;
        assert_eq!(updated, 0);
        assert_eq!(config, ProjectFeatureConfig::default());

        let extra = project_root.parent().unwrap().join("extra");
        std::fs::create_dir(&extra)?;
        let extra_canonical = extra.canonicalize()?.to_string_lossy().into_owned();
        let worktree = aster_protocol::WorktreeTemplate {
            branch_template: "kettu/{type}-{slug}".into(),
            copy_files: vec!["notes.txt".into(), "docs/guide.md".into()],
            init_command: "printf ok".into(),
            wait_init: false,
            new_session_workspace: None,
        };
        let config = ProjectFeatureConfig {
            extra_roots: vec![extra_canonical.clone(), extra_canonical.clone()],
            skill_names: vec!["writer".into(), "writer".into(), " reviewer ".into()],
            skills_restricted: true,
            mcp_servers: vec!["docs".into(), "docs".into()],
            mcp_restricted: true,
            worktree,
        };

        let (saved_at, saved) = store
            .save_project_feature_config("north".into(), 0, config.clone())
            .await?;
        assert!(saved_at > 0);
        assert_eq!(saved.extra_roots, vec![extra_canonical]);
        assert_eq!(saved.skill_names, vec!["writer", "reviewer"]);
        assert_eq!(saved.mcp_servers, vec!["docs"]);
        assert_eq!(saved.worktree, config.worktree);
        assert_eq!(
            store.project_extra_roots(Some("north")),
            vec![extra.canonicalize()?]
        );

        let (loaded_at, loaded) = store.project_feature_config("north".into()).await?;
        assert_eq!(loaded_at, saved_at);
        assert_eq!(loaded, saved);
        Ok(())
    }

    #[tokio::test]
    async fn optimistic_lock_rejects_stale_and_allows_next_version() -> Result<()> {
        let (_temporary, store, _) = store_with_project().await?;
        let (first, _) = store
            .save_project_feature_config("north".into(), 0, ProjectFeatureConfig::default())
            .await?;
        let mut changed = ProjectFeatureConfig::default();
        changed.worktree.branch_template = "team/{slug}".into();
        let error = store
            .save_project_feature_config("north".into(), 0, changed.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("项目配置已被修改"));
        let (second, _) = store
            .save_project_feature_config("north".into(), first, changed)
            .await?;
        assert!(second > first);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_extra_roots_are_rejected_without_persisting() -> Result<()> {
        let (_temporary, store, project_root) = store_with_project().await?;
        let sibling = project_root.parent().unwrap().join("other");
        std::fs::create_dir(&sibling)?;
        let missing = project_root.parent().unwrap().join("missing");
        for roots in [
            vec!["/".to_owned()],
            vec![project_root.to_string_lossy().into_owned()],
            vec![missing.to_string_lossy().into_owned()],
            vec!["relative/path".to_owned()],
        ] {
            let config = ProjectFeatureConfig {
                extra_roots: roots,
                ..Default::default()
            };
            assert!(
                store
                    .save_project_feature_config("north".into(), 0, config)
                    .await
                    .is_err()
            );
            let (updated, _) = store.project_feature_config("north".into()).await?;
            assert_eq!(updated, 0);
        }
        let sibling_text = sibling.canonicalize()?.to_string_lossy().into_owned();
        let config = ProjectFeatureConfig {
            extra_roots: vec![sibling_text.clone(), sibling_text.clone()],
            ..Default::default()
        };
        let (_, saved) = store
            .save_project_feature_config("north".into(), 0, config)
            .await?;
        assert_eq!(saved.extra_roots, vec![sibling_text]);
        Ok(())
    }

    #[tokio::test]
    async fn invalid_templates_and_copy_paths_are_rejected() -> Result<()> {
        let (_temporary, store, _) = store_with_project().await?;
        for template in [
            "",
            ".hidden/{slug}",
            "/leading/{slug}",
            "bad~name",
            "bad:name",
            "bad\\name",
            "contains..dots",
            "branch.lock",
            "bad[glob]",
        ] {
            let mut config = ProjectFeatureConfig::default();
            config.worktree.branch_template = template.into();
            assert!(
                store
                    .save_project_feature_config("north".into(), 0, config)
                    .await
                    .is_err(),
                "template {template:?} should fail"
            );
        }
        for path in ["", "../secret", "/absolute/file", "dir/../file"] {
            let mut config = ProjectFeatureConfig::default();
            config.worktree.copy_files = vec![path.into()];
            assert!(
                store
                    .save_project_feature_config("north".into(), 0, config)
                    .await
                    .is_err(),
                "copy path {path:?} should fail"
            );
        }
        let mut config = ProjectFeatureConfig::default();
        config.worktree.init_command = "x".repeat(2001);
        assert!(
            store
                .save_project_feature_config("north".into(), 0, config)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn unknown_project_is_rejected() -> Result<()> {
        let (_temporary, store, _) = store_with_project().await?;
        let error = store
            .save_project_feature_config("missing".into(), 0, ProjectFeatureConfig::default())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("项目不存在"));
        Ok(())
    }

    #[tokio::test]
    async fn project_skill_allowlist_is_enforced_on_use_skill() {
        use aster_protocol::ExtensionAction;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        let sk = |name: &str| aster_protocol::Skill {
            name: name.into(),
            version: 1,
            description: "test skill".into(),
            instructions: "Do {{input}}".into(),
        };
        store.transaction(move |db| {
            db.execute("INSERT INTO project_roots(id,root) VALUES('proj-skill','/tmp/proj-skill')", [])?;
            db.execute("INSERT INTO sessions(id,title,agent,project) VALUES('sess-skill','t','test','proj-skill')", [])?;
            for name in ["alpha-skill", "beta-skill"] {
                let m = serde_json::to_string(&sk(name)).unwrap();
                db.execute("INSERT INTO skills(name,version,manifest,source) VALUES(?1,1,?2,'local')", rusqlite::params![name, m])?;
            }
            Ok(())
        }).await.unwrap();
        // Without restriction both skills work.
        store
            .extension(
                "admin".into(),
                ExtensionAction::UseSkill {
                    name: "beta-skill".into(),
                    session: "sess-skill".into(),
                    input: "hello".into(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                },
                std::sync::Arc::new(vec![]),
            )
            .await
            .unwrap();
        // Save project config restricting to alpha-skill only.
        let cfg = ProjectFeatureConfig {
            skill_names: vec!["alpha-skill".into()],
            skills_restricted: true,
            ..Default::default()
        };
        store
            .save_project_feature_config("proj-skill".into(), 0, cfg)
            .await
            .unwrap();
        // Allowed skill still works.
        store
            .extension(
                "admin".into(),
                ExtensionAction::UseSkill {
                    name: "alpha-skill".into(),
                    session: "sess-skill".into(),
                    input: "world".into(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                },
                std::sync::Arc::new(vec![]),
            )
            .await
            .unwrap();
        // Disallowed skill is rejected and does NOT create a queued task.
        let rejected = store
            .extension(
                "admin".into(),
                ExtensionAction::UseSkill {
                    name: "beta-skill".into(),
                    session: "sess-skill".into(),
                    input: "nope".into(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                },
                std::sync::Arc::new(vec![]),
            )
            .await;
        assert!(
            rejected.is_err(),
            "beta-skill must be blocked by project allowlist"
        );
        let count: i64 = store
            .transaction(|db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM tasks WHERE session='sess-skill'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(count, 2, "only the allowed skill tasks must exist");
    }
}
