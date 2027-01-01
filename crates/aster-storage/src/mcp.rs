//! Dynamically added MCP servers. The spec never contains bearer secrets:
//! HTTP entries persist only the absolute path of the private token file.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerRow {
    pub name: String,
    pub spec: String,
    pub created: i64,
}

impl Store {
    pub async fn mcp_servers(&self) -> Result<Vec<McpServerRow>> {
        self.transaction(|db| {
            let mut stmt = db.prepare("SELECT name,spec,created FROM mcp_servers ORDER BY name")?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(McpServerRow {
                        name: row.get(0)?,
                        spec: row.get(1)?,
                        created: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn put_mcp_server(&self, name: String, spec: String) -> Result<()> {
        self.transaction(move |db| {
            let inserted = db.execute(
                "INSERT OR IGNORE INTO mcp_servers(name,spec) VALUES(?,?)",
                params![name, spec],
            )?;
            ensure!(inserted == 1, "MCP server already exists");
            Ok(())
        })
        .await
    }

    pub async fn remove_mcp_server(&self, name: String) -> Result<bool> {
        self.transaction(move |db| {
            Ok(db.execute("DELETE FROM mcp_servers WHERE name=?", [name])? > 0)
        })
        .await
    }

    /// Replace an existing dynamic MCP server spec (used when OAuth credentials
    /// are attached to a server that was already added without them).
    pub async fn upsert_mcp_server(&self, name: String, spec: String) -> Result<()> {
        self.transaction(move |db| {
            db.execute(
                "INSERT INTO mcp_servers(name,spec) VALUES(?,?) ON CONFLICT(name) DO UPDATE SET spec=excluded.spec",
                params![name, spec],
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
    async fn mcp_servers_persist_across_restarts_and_reject_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.db");
        let store = Store::open(&path).unwrap();
        assert!(store.mcp_servers().await.unwrap().is_empty());
        let spec = r#"{"url":"http://127.0.0.1:9/mcp","bearer_file":"/tmp/private.token"}"#;
        store
            .put_mcp_server("remote".into(), spec.into())
            .await
            .unwrap();
        assert!(
            store
                .put_mcp_server("remote".into(), "{}".into())
                .await
                .is_err(),
            "primary key conflicts must not overwrite"
        );
        let rows = store.mcp_servers().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "remote");
        assert_eq!(rows[0].spec, spec);
        assert!(rows[0].created > 0);
        assert!(!rows[0].spec.contains("secret-token-value"));
        drop(store);

        let store = Store::open(&path).unwrap();
        let rows = store.mcp_servers().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].spec, spec);
        assert!(store.remove_mcp_server("remote".into()).await.unwrap());
        assert!(!store.remove_mcp_server("remote".into()).await.unwrap());
        drop(store);

        let store = Store::open(&path).unwrap();
        assert!(store.mcp_servers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn upsert_mcp_server_replaces_existing_spec_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("upsert.db");
        let store = Store::open(&path)?;
        store
            .put_mcp_server(
                "remote".into(),
                r#"{"url":"http://127.0.0.1:9/mcp"}"#.into(),
            )
            .await?;
        let updated = r#"{"url":"http://127.0.0.1:9/mcp","oauth_file":"/tmp/private.oauth.json"}"#;
        store
            .upsert_mcp_server("remote".into(), updated.into())
            .await?;
        let rows = store.mcp_servers().await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].spec, updated);
        store
            .upsert_mcp_server(
                "fresh".into(),
                r#"{"url":"http://127.0.0.1:9/other"}"#.into(),
            )
            .await?;
        assert_eq!(store.mcp_servers().await?.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn migrates_v22_database_to_v23_with_crud() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("v22.db");
        let db = Connection::open(&path)?;
        for migration in [
            include_str!("schema.sql"),
            include_str!("migration-v2.sql"),
            include_str!("migration-v3.sql"),
            include_str!("migration-v4.sql"),
            include_str!("migration-v5.sql"),
            include_str!("migration-v6.sql"),
            include_str!("migration-v7.sql"),
            include_str!("migration-v8.sql"),
            include_str!("migration-v9.sql"),
            include_str!("migration-v10.sql"),
            include_str!("migration-v11.sql"),
            include_str!("migration-v12.sql"),
            include_str!("migration-v13.sql"),
            include_str!("migration-v14.sql"),
            include_str!("migration-v15.sql"),
            include_str!("migration-v16.sql"),
            include_str!("migration-v17.sql"),
            include_str!("migration-v18.sql"),
            include_str!("migration-v19.sql"),
            include_str!("migration-v20.sql"),
            include_str!("migration-v21.sql"),
            include_str!("migration-v22.sql"),
        ] {
            db.execute_batch(migration)?;
        }
        db.execute(
            "INSERT INTO sessions(id,title,agent) VALUES('s','Before','text')",
            [],
        )?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        assert_eq!(version, 22);
        drop(db);

        let store = Store::open(&path)?;
        store
            .put_mcp_server("added".into(), r#"{"program":"/bin/true"}"#.into())
            .await?;
        store
            .transaction(|tx| {
                assert_eq!(
                    tx.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?,
                    crate::SCHEMA_VERSION
                );
                let title: String =
                    tx.query_row("SELECT title FROM sessions WHERE id='s'", [], |row| {
                        row.get(0)
                    })?;
                assert_eq!(title, "Before");
                Ok(())
            })
            .await?;
        let rows = store.mcp_servers().await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "added");
        assert_eq!(rows[0].spec, r#"{"program":"/bin/true"}"#);
        Ok(())
    }
}
