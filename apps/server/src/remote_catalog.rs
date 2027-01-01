//! Configurable public remote skill catalog: JSON config persistence in the
//! server data directory, bounded sync into the `remote_packages` cache, and
//! status replies. A failed sync never deletes already cached packages.
use super::*;
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{ExtensionAction as Op, RemoteCatalogInfo, Reply, Skill};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;
const SYNC_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REDIRECTS: usize = 3;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct CatalogConfig {
    url: Option<String>,
    enabled: bool,
    last_sync: Option<i64>,
    last_error: Option<String>,
}

fn config_path(api: &Api) -> Result<PathBuf> {
    let dir = api
        .mcp
        .token_dir
        .parent()
        .context("server data directory is unavailable")?;
    Ok(dir.join("remote-catalog-config.json"))
}

fn load_config(path: &Path) -> Result<CatalogConfig> {
    match std::fs::read(path) {
        Ok(bytes) => {
            ensure!(bytes.len() <= 65536, "remote catalog config is too large");
            let config: CatalogConfig =
                serde_json::from_slice(&bytes).context("invalid remote catalog config")?;
            Ok(config)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CatalogConfig::default()),
        Err(error) => Err(error.into()),
    }
}

fn save_config(path: &Path, config: &CatalogConfig) -> Result<()> {
    let dir = path
        .parent()
        .context("invalid remote catalog config path")?;
    std::fs::create_dir_all(dir)?;
    let raw = serde_json::to_vec_pretty(config)?;
    let temp = dir.join(format!(
        ".remote-catalog-config.{}.{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::SeqCst)
    ));
    let result = (|| -> Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&raw)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

async fn state_reply(api: &Api, config: &CatalogConfig) -> Result<Reply> {
    let count = api.db.remote_package_rows().await?.len();
    Ok(Reply::RemoteCatalogState(RemoteCatalogInfo {
        url: config.url.clone(),
        enabled: config.enabled,
        last_sync: config.last_sync,
        error: config.last_error.clone(),
        count,
    }))
}

fn summarize(raw: &str) -> String {
    let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    match clean.char_indices().nth(300) {
        Some((end, _)) => format!("{}…", &clean[..end]),
        None => clean,
    }
}

#[derive(Deserialize)]
struct CatalogEntry {
    name: String,
    version: u32,
    description: String,
    instructions: String,
    #[serde(default)]
    #[allow(dead_code)]
    category: Option<String>,
    #[serde(default)]
    digest: Option<String>,
}

fn valid_remote_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

struct RemotePackage {
    name: String,
    version: i64,
    manifest: String,
    digest: String,
}

fn parse_package(item: &serde_json::Value) -> Result<RemotePackage> {
    let entry: CatalogEntry = serde_json::from_value(item.clone()).context("目录条目字段不完整")?;
    let skill = Skill {
        name: entry.name,
        version: entry.version,
        description: entry.description,
        instructions: entry.instructions,
    };
    ensure!(valid_remote_name(&skill.name), "远程技能名称不合法");
    aster_storage::validate_catalog(std::slice::from_ref(&skill))
        .context("远程技能内容不符合技能规范")?;
    let digest = aster_runtime::gateway::sha256_hex(&serde_json::to_vec(&skill)?);
    if let Some(declared) = entry
        .digest
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        ensure!(
            declared.eq_ignore_ascii_case(&digest),
            "digest 校验失败，已跳过"
        );
    }
    let manifest = serde_json::to_string(&skill)?;
    Ok(RemotePackage {
        name: skill.name,
        version: i64::from(skill.version),
        manifest,
        digest,
    })
}

fn parse_catalog(body: &[u8]) -> Result<Vec<RemotePackage>> {
    let value: serde_json::Value =
        serde_json::from_slice(body).context("目录清单不是有效的 JSON")?;
    let items = match &value {
        serde_json::Value::Array(items) => items.as_slice(),
        serde_json::Value::Object(map) => map
            .get("packages")
            .and_then(serde_json::Value::as_array)
            .context("目录清单缺少 packages 数组")?
            .as_slice(),
        _ => bail!("目录清单格式无效"),
    };
    ensure!(items.len() <= 512, "目录清单条目过多");
    let mut rows = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for item in items {
        match parse_package(item) {
            Ok(row) => {
                if names.insert(row.name.clone()) {
                    rows.push(row);
                } else {
                    tracing::warn!(package = %row.name, "skipping duplicate remote package name");
                }
            }
            Err(error) => {
                let name = item
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("?");
                tracing::warn!(%error, package = %name, "skipping invalid remote package");
            }
        }
    }
    Ok(rows)
}

async fn sync_catalog_state(api: &Api, config: &mut CatalogConfig) -> Result<Reply> {
    let url = config
        .url
        .clone()
        .filter(|value| !value.is_empty())
        .context("公共市场目录尚未配置地址")?;
    ensure!(config.enabled, "公共市场目录未开启");
    let path = config_path(api)?;
    let fetched =
        aster_mcp::remote::fetch_json(&url, SYNC_TIMEOUT, MAX_CATALOG_BYTES, MAX_REDIRECTS).await;
    let body = match fetched {
        Ok(body) => body,
        Err(error) => {
            config.last_error = Some(summarize(&format!("{error:#}")));
            save_config(&path, config)?;
            return state_reply(api, config).await;
        }
    };
    match parse_catalog(&body) {
        Ok(rows) => {
            let now = aster_mcp::oauth::unix_now();
            let rows = rows
                .into_iter()
                .map(|row| (row.name, row.version, row.manifest, row.digest))
                .collect();
            api.db
                .upsert_remote_packages(url.clone(), rows, now)
                .await?;
            config.last_sync = Some(now);
            config.last_error = None;
            save_config(&path, config)?;
            state_reply(api, config).await
        }
        Err(error) => {
            config.last_error = Some(summarize(&format!("{error:#}")));
            save_config(&path, config)?;
            state_reply(api, config).await
        }
    }
}

async fn set_catalog(
    api: &Api,
    actor: String,
    url: Option<String>,
    enabled: bool,
) -> Result<Reply> {
    let path = config_path(api)?;
    let mut config = load_config(&path)?;
    if enabled {
        let url = url
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .context("请填写公共市场目录地址")?;
        aster_mcp::remote::validate_http_url(&url)
            .context("公共市场目录地址必须以 http:// 或 https:// 开头")?;
        config.url = Some(url);
        config.enabled = true;
        config.last_error = None;
        save_config(&path, &config)?;
        let reply = sync_catalog_state(api, &mut config).await?;
        if let Err(error) = api
            .db
            .log(
                actor,
                "remote_catalog_enabled",
                config.url.clone().unwrap_or_default(),
            )
            .await
        {
            tracing::warn!(%error, "could not record remote catalog audit");
        }
        Ok(reply)
    } else {
        config.enabled = false;
        config.last_error = None;
        if let Some(url) = url
            .map(|value| value.trim().to_owned())
            .filter(|v| !v.is_empty())
        {
            config.url = Some(url);
        }
        save_config(&path, &config)?;
        if let Err(error) = api
            .db
            .log(
                actor,
                "remote_catalog_disabled",
                config.url.clone().unwrap_or_default(),
            )
            .await
        {
            tracing::warn!(%error, "could not record remote catalog audit");
        }
        state_reply(api, &config).await
    }
}

async fn sync_now(api: &Api, actor: String) -> Result<Reply> {
    let path = config_path(api)?;
    let mut config = load_config(&path)?;
    ensure!(config.enabled, "公共市场目录未开启");
    ensure!(
        config.url.as_deref().is_some_and(|value| !value.is_empty()),
        "公共市场目录尚未配置地址"
    );
    let reply = sync_catalog_state(api, &mut config).await?;
    if let Err(error) = api
        .db
        .log(
            actor,
            "remote_catalog_synced",
            config.url.clone().unwrap_or_default(),
        )
        .await
    {
        tracing::warn!(%error, "could not record remote catalog audit");
    }
    Ok(reply)
}

async fn status(api: &Api) -> Result<Reply> {
    let path = config_path(api)?;
    let config = load_config(&path)?;
    state_reply(api, &config).await
}

pub async fn handle(api: &Api, actor: String, op: Op) -> Result<Reply> {
    match op {
        Op::SetRemoteCatalog { url, enabled } => set_catalog(api, actor, url, enabled).await,
        Op::SyncRemoteCatalog => sync_now(api, actor).await,
        Op::RemoteCatalogStatus => status(api).await,
        _ => bail!("unsupported remote catalog action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_catalog_accepts_array_and_object_with_digest_check() {
        let skill = Skill {
            name: "remote-review".into(),
            version: 2,
            description: "Remote review".into(),
            instructions: "Review {{input}}".into(),
        };
        let digest = aster_runtime::gateway::sha256_hex(&serde_json::to_vec(&skill).unwrap());
        let body = serde_json::json!({
            "packages": [
                {
                    "name": skill.name,
                    "version": skill.version,
                    "description": skill.description,
                    "instructions": skill.instructions,
                    "digest": digest,
                },
                {
                    "name": "tampered",
                    "version": 1,
                    "description": "Bad digest",
                    "instructions": "Do something",
                    "digest": "deadbeef",
                },
                {
                    "name": "Bad Name",
                    "version": 1,
                    "description": "Invalid name",
                    "instructions": "Do something",
                }
            ]
        });
        let rows = parse_catalog(&serde_json::to_vec(&body).unwrap()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "remote-review");
        assert_eq!(rows[0].digest, digest);
        assert_eq!(rows[0].version, 2);

        let array = serde_json::json!([{
            "name": "plain-skill",
            "version": 1,
            "description": "No digest",
            "instructions": "Do work"
        }]);
        let rows = parse_catalog(&serde_json::to_vec(&array).unwrap()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "plain-skill");

        assert!(parse_catalog(b"not json").is_err());
        assert!(
            parse_catalog(&serde_json::to_vec(&serde_json::json!({"other": []})).unwrap()).is_err()
        );
    }

    #[test]
    fn config_roundtrips_and_summarizes_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-catalog-config.json");
        assert!(!load_config(&path).unwrap().enabled);
        let config = CatalogConfig {
            url: Some("https://example.test/catalog.json".into()),
            enabled: true,
            last_sync: Some(42),
            last_error: Some("boom".into()),
        };
        save_config(&path, &config).unwrap();
        let back = load_config(&path).unwrap();
        assert_eq!(back.url, config.url);
        assert!(back.enabled);
        assert_eq!(back.last_sync, Some(42));
        assert_eq!(back.last_error.as_deref(), Some("boom"));
        assert!(summarize("  a \n b  ").starts_with("a b"));
        let long = "x".repeat(400);
        assert!(summarize(&long).chars().count() <= 301);
    }
}
