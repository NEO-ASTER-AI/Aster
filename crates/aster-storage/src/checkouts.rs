use super::{Store, create, session};
use anyhow::Result;
use aster_protocol::{Reply, Session};
use rusqlite::{Connection, Row};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Keep the serialized form of existing Git selections byte-for-byte intact:
// WorktreeOption IDs are derived from the serialized Git checkout.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Checkout {
    Git(GitCheckout),
    Isolated { lane: String },
}
impl Checkout {
    pub(super) fn name(self) -> String {
        match self {
            Self::Git(git) => git.name,
            Self::Isolated { lane } => {
                format!("并行目录 · {}", lane.chars().take(8).collect::<String>())
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GitCheckout {
    pub name: String,
    pub path: PathBuf,
    pub repository: PathBuf,
    pub git_dir: PathBuf,
    pub identity: String,
}

pub(super) fn decode(row: &Row<'_>) -> rusqlite::Result<Option<Checkout>> {
    let column = row.as_ref().column_index("checkout")?;
    let value: Option<String> = row.get(column)?;
    value
        .map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
}

pub(super) fn get(db: &Connection, id: &str) -> Result<Option<Checkout>> {
    Ok(db.query_row("SELECT checkout FROM sessions WHERE id=?", [id], decode)?)
}

impl Store {
    pub async fn checkout(&self, id: String) -> Result<Option<Checkout>> {
        self.transaction(move |db| get(db, &id)).await
    }

    pub async fn session_for_workspace_change(&self, id: String) -> Result<Session> {
        self.transaction(move |db| {
            Ok(db.query_row("SELECT * FROM sessions WHERE id=?", [id], session)?)
        })
        .await
    }

    pub async fn create_in_worktree(
        &self,
        title: String,
        agent: String,
        project: Option<String>,
        checkout: Checkout,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            Ok(Reply::Session(create(
                db,
                title,
                agent,
                project,
                Some(checkout),
            )?))
        })
        .await
    }

    pub async fn active_checkout(&self, path: PathBuf) -> Result<bool> {
        self.transaction(move |db| {
            Ok(db
                .prepare(
                    "SELECT 1 FROM sessions WHERE checkout IS NOT NULL AND archived=0 AND deleted=0
                 AND json_extract(checkout,'$.path')=?",
                )?
                .exists([path.to_str()])?)
        })
        .await
    }
}
