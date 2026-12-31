use crate::{Store, identity};
use anyhow::{Context, Result, ensure};
use aster_protocol::{Call, ProjectAccess, Reply};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectAccess> {
    Ok(ProjectAccess {
        read_files: row.get("read_files")?,
        write_files: row.get("write_files")?,
        git_read: row.get("git_read")?,
        git_write: row.get("git_write")?,
        terminal: row.get("terminal")?,
    })
}

fn read(db: &rusqlite::Transaction<'_>, project: &str) -> Result<ProjectAccess> {
    let stored = db
        .query_row(
            "SELECT a.read_files,a.write_files,a.git_read,a.git_write,a.terminal
             FROM registered_projects p LEFT JOIN project_access a ON a.project=p.id
             WHERE p.id=?",
            [project],
            |row| {
                Ok(ProjectAccess {
                    read_files: row.get::<_, Option<bool>>(0)?.unwrap_or(false),
                    write_files: row.get::<_, Option<bool>>(1)?.unwrap_or(false),
                    git_read: row.get::<_, Option<bool>>(2)?.unwrap_or(false),
                    git_write: row.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    terminal: row.get::<_, Option<bool>>(4)?.unwrap_or(false),
                })
            },
        )
        .optional()?
        .context("project is not registered")?;
    Ok(stored)
}

pub(super) fn handle(db: &rusqlite::Transaction<'_>, call: Call) -> Result<Reply> {
    match call {
        Call::ProjectAccess { project } => Ok(Reply::ProjectAccess {
            access: read(db, &project)?,
            project,
        }),
        Call::SetProjectAccess { project, access } => {
            ensure!(
                !access.write_files || access.read_files,
                "file writes require file reads"
            );
            ensure!(
                !access.git_write || access.git_read,
                "Git writes require Git reads"
            );
            let _: String = db.query_row(
                "SELECT id FROM registered_projects WHERE id=?",
                [&project],
                |row| row.get(0),
            )?;
            db.execute(
                "INSERT INTO project_access(project,read_files,write_files,git_read,git_write,terminal)
                 VALUES(?,?,?,?,?,?) ON CONFLICT(project) DO UPDATE SET
                 read_files=excluded.read_files,write_files=excluded.write_files,
                 git_read=excluded.git_read,git_write=excluded.git_write,terminal=excluded.terminal",
                params![project, access.read_files, access.write_files, access.git_read, access.git_write, access.terminal],
            )?;
            identity::audit(db, "admin", "project_access_changed", &project)?;
            Ok(Reply::ProjectAccess { project, access })
        }
        _ => anyhow::bail!("expected project access request"),
    }
}

impl Store {
    pub async fn project_access_override(&self, project: String) -> Result<Option<ProjectAccess>> {
        self.transaction(move |db| {
            let access = db
                .query_row(
                    "SELECT read_files,write_files,git_read,git_write,terminal FROM project_access WHERE project=?",
                    [project],
                    row,
                )
                .optional()?;
            Ok(access)
        })
        .await
    }

    pub async fn project_accesses(&self) -> Result<BTreeMap<String, ProjectAccess>> {
        self.transaction(|db| {
            let mut statement = db.prepare(
                "SELECT project,read_files,write_files,git_read,git_write,terminal
                 FROM project_access ORDER BY project",
            )?;
            let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, row(r)?)))?;
            rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
        })
        .await
    }
}
