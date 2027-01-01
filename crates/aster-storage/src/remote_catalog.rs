//! Remote skill catalog cache persistence (`remote_packages`). The catalog
//! configuration itself lives in a data-directory JSON file owned by the
//! server; this module only persists validated package rows.
use super::*;

/// One cached remote package row: `(name, version, manifest, digest)`.
pub type RemotePackageRow = (String, i64, String, String);

impl Store {
    pub async fn remote_package_rows(&self) -> Result<Vec<RemotePackageRow>> {
        self.transaction(|db| {
            let mut stmt = db.prepare(
                "SELECT name,version,manifest,digest FROM remote_packages ORDER BY name",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    pub async fn remote_package_row(&self, name: &str) -> Result<Option<RemotePackageRow>> {
        let name = name.to_owned();
        self.transaction(move |db| {
            Ok(db
                .query_row(
                    "SELECT name,version,manifest,digest FROM remote_packages WHERE name=?",
                    [name],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?)
        })
        .await
    }

    /// Upsert validated packages from one successful catalog sync.
    pub async fn upsert_remote_packages(
        &self,
        origin_url: String,
        packages: Vec<RemotePackageRow>,
        fetched: i64,
    ) -> Result<()> {
        self.transaction(move |db| {
            let mut stmt = db.prepare(
                "INSERT INTO remote_packages(name,version,manifest,digest,origin_url,fetched) VALUES(?,?,?,?,?,?) ON CONFLICT(name) DO UPDATE SET version=excluded.version,manifest=excluded.manifest,digest=excluded.digest,origin_url=excluded.origin_url,fetched=excluded.fetched",
            )?;
            for (name, version, manifest, digest) in &packages {
                stmt.execute(params![name, version, manifest, digest, origin_url, fetched])?;
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remote_packages_upsert_by_name_and_survive_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("catalog.db");
        let store = Store::open(&path)?;
        assert!(store.remote_package_rows().await?.is_empty());
        assert!(store.remote_package_row("review").await?.is_none());
        let first = (
            "review".to_owned(),
            1i64,
            r#"{"name":"review","version":1}"#.to_owned(),
            "aaa".to_owned(),
        );
        store
            .upsert_remote_packages(
                "https://catalog.example/packages.json".into(),
                vec![
                    first.clone(),
                    (
                        "brief".into(),
                        2,
                        r#"{"name":"brief","version":2}"#.into(),
                        "bbb".into(),
                    ),
                ],
                100,
            )
            .await?;
        let rows = store.remote_package_rows().await?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "brief");
        assert_eq!(rows[1], first);
        store
            .upsert_remote_packages(
                "https://catalog.example/packages.json".into(),
                vec![("review".into(), 3, first.2.clone(), "ccc".into())],
                200,
            )
            .await?;
        let updated = store.remote_package_row("review").await?.unwrap();
        assert_eq!(updated.1, 3);
        assert_eq!(updated.3, "ccc");
        assert_eq!(store.remote_package_rows().await?.len(), 2);
        drop(store);

        let store = Store::open(&path)?;
        let rows = store.remote_package_rows().await?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].3, "ccc");
        Ok(())
    }
}
