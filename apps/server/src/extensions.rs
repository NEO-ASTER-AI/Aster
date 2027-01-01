use super::*;
use anyhow::bail;
use aster_protocol::{
    ExtensionAction as Op, HookRequest, McpEndpointInput, McpService, Package, PackageSource,
    SecretString, Skill,
};
use axum::{Json, extract::State, http::HeaderMap};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub async fn dispatch(api: &Api, actor: String, op: Op) -> Result<Reply> {
    if matches!(
        op,
        Op::SetRemoteCatalog { .. } | Op::SyncRemoteCatalog | Op::RemoteCatalogStatus
    ) {
        return super::remote_catalog::handle(api, actor, op).await;
    }
    if matches!(
        op,
        Op::AddServerAdvanced { .. }
            | Op::StartMcpOAuth { .. }
            | Op::CompleteMcpOAuth { .. }
            | Op::McpOAuthStatus { .. }
    ) {
        return super::mcp_admin::handle(api, actor, op).await;
    }
    if matches!(op, Op::ScanCliHistory { .. } | Op::ImportCliHistory { .. }) {
        return super::cli_import::handle(api, actor, op).await;
    }
    if matches!(
        op,
        Op::GetProjectConfig { .. } | Op::SaveProjectConfig { .. }
    ) {
        return super::project_config::handle(api, actor, op).await;
    }
    if let Op::ModelRequests { session, limit } = &op {
        return api
            .db
            .model_requests_for_session(session.clone(), *limit)
            .await
            .map(Reply::ModelRequests);
    }
    match op {
        Op::Servers => Ok(Reply::Servers(api.mcp.names())),
        Op::Services => services_reply(api),
        Op::AddServer {
            name,
            endpoint,
            secret,
        } => add_server(api, actor, name, endpoint, secret).await,
        Op::RemoveServer { name } => remove_server(api, actor, name).await,
        Op::Catalog => catalog_reply(api, actor).await,
        Op::Install { name, digest } => install_package(api, actor, name, digest).await,
        Op::Tools { server } => {
            let service = api.mcp.get(&server).context("unknown server")?;
            Ok(Reply::Tools(service.list().await?))
        }
        Op::Invoke {
            server,
            tool,
            arguments,
            session,
        } => {
            let service = api.mcp.get(&server).context("unknown server")?;
            let definition = service.check(&tool, &arguments).await?;
            let details = json!({
                "server":server, "destination":service.destination()?, "protocol":definition.revision,
                "tool":tool, "arguments":arguments, "description":definition.tool.description,
                "mirrored_headers":service.mirrored_headers(&definition,&arguments)?,
            });
            let db = api.db.clone();
            let gate = db
                .create_approval(session.clone(), "mcp".into(), details.to_string(), None)
                .await?;
            let id = gate.id.clone();
            tokio::spawn(async move {
                if !matches!(db.wait_approval(id.clone()).await, Ok(true)) {
                    return;
                }
                if db
                    .terminal_event(session, "ToolCallStarted", id.clone())
                    .await
                    .is_err()
                {
                    return;
                }
                let result=service.invoke(&definition,&arguments).await.unwrap_or_else(|_|json!({"isError":true,"content":[{"type":"text","text":"MCP call failed or tool definition changed"}]}));
                if let Err(error) = db.tool_result(id, result).await {
                    tracing::error!(%error,"failed to save tool result")
                }
            });
            Ok(Reply::Approval(gate))
        }
        _ => api.db.extension(actor, op, api.skills.clone()).await,
    }
}

fn services(api: &Api) -> Result<Vec<McpService>> {
    api.mcp
        .snapshot()
        .into_iter()
        .map(|(name, spec)| spec.describe(&name))
        .collect()
}

fn services_reply(api: &Api) -> Result<Reply> {
    Ok(Reply::Services(services(api)?))
}

pub(super) fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.trim() == name
            && name.len() <= 128
            && !name.chars().any(char::is_control),
        "invalid MCP server name"
    );
    Ok(())
}

pub(super) fn ensure_private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "MCP private directory is unavailable"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        let metadata = std::fs::symlink_metadata(path)?;
        ensure!(
            metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.permissions().mode() & 0o077 == 0,
            "MCP private directory must be owner-only"
        );
    }
    Ok(())
}

pub(super) fn write_token_file(dir: &Path, name: &str, value: &str) -> Result<PathBuf> {
    let hash = aster_runtime::gateway::sha256_hex(name.as_bytes());
    write_private_file(dir, &format!("{hash}.token"), value)
}

/// Write an arbitrary private file atomically with owner-only permissions.
pub(super) fn write_private_file(dir: &Path, filename: &str, value: &str) -> Result<PathBuf> {
    ensure_private_dir(dir)?;
    ensure!(
        !filename.is_empty()
            && filename.len() <= 160
            && !filename.contains('/')
            && !filename.contains('\\')
            && !filename.contains("..")
            && !filename.chars().any(char::is_control),
        "invalid MCP private file name"
    );
    let target = dir.join(filename);
    let temp = dir.join(format!(
        ".{}.{}.{}.tmp",
        filename,
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::SeqCst)
    ));
    let result = (|| -> Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(value.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &target)?;
        #[cfg(unix)]
        if let Ok(directory) = std::fs::File::open(dir) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    let metadata = std::fs::symlink_metadata(&target)?;
    ensure!(
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && metadata.len() == value.len() as u64,
        "invalid MCP token file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "MCP token must be private to its owner"
        );
    }
    Ok(target)
}

/// Path of the private extra HTTP header map for a dynamic server.
pub(super) fn header_file_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(
        "{}.headers.json",
        aster_runtime::gateway::sha256_hex(name.as_bytes())
    ))
}

/// Path of the private stdio environment map for a dynamic server.
pub(super) fn env_file_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(
        "{}.env.json",
        aster_runtime::gateway::sha256_hex(name.as_bytes())
    ))
}

/// Path of the private OAuth token file for a dynamic server.
pub(super) fn oauth_file_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(
        "{}.oauth.json",
        aster_runtime::gateway::sha256_hex(name.as_bytes())
    ))
}

fn remove_private_in(dir: &Path, path: &Path) {
    if path.parent() == Some(dir) && path.file_name().is_some() {
        remove_token(path);
    }
}

fn remove_token(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not remove MCP token file")
        }
    }
}

fn remove_home(path: &Path) {
    match std::fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not remove MCP private directory")
        }
    }
}

struct Prepared {
    spec: aster_mcp::Server,
    token: Option<PathBuf>,
    home: Option<PathBuf>,
    extra: Vec<PathBuf>,
}

impl Prepared {
    fn cleanup(&self) {
        if let Some(path) = &self.token {
            remove_token(path);
        }
        if let Some(path) = &self.home {
            remove_home(path);
        }
        for path in &self.extra {
            remove_token(path);
        }
    }
}

fn parse_command(command: &str) -> Result<Vec<String>> {
    ensure!(!command.trim().is_empty(), "empty MCP command");
    ensure!(
        command.len() <= 4096 && !command.chars().any(char::is_control),
        "invalid MCP command"
    );
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote = None;
    let mut escaped = false;
    for ch in command.chars() {
        if escaped {
            current.push(ch);
            started = true;
            escaped = false;
            continue;
        }
        match quote {
            Some(active) => {
                if ch == active {
                    quote = None;
                } else if ch == '\\' && active == '"' {
                    escaped = true;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    started = true;
                } else if ch == '\\' {
                    escaped = true;
                    started = true;
                } else if ch.is_whitespace() {
                    if started {
                        args.push(std::mem::take(&mut current));
                        started = false;
                    }
                } else {
                    current.push(ch);
                    started = true;
                }
            }
        }
    }
    ensure!(
        !escaped && quote.is_none(),
        "unterminated quote in MCP command"
    );
    if started {
        args.push(current);
    }
    ensure!(!args.is_empty() && !args[0].is_empty(), "empty MCP command");
    ensure!(
        args.len() <= 64 && args.iter().all(|arg| arg.len() <= 1024),
        "too many or oversized MCP command arguments"
    );
    Ok(args)
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_program(program: &str) -> Result<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        ensure!(path.is_file(), "MCP program does not exist");
        return Ok(path.to_path_buf());
    }
    ensure!(
        !program.contains('/') && !program.contains('\\'),
        "MCP program must be an absolute path or a command name on PATH"
    );
    let search = std::env::var_os("PATH").context("PATH is unavailable for MCP command lookup")?;
    for directory in std::env::split_paths(&search) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let candidate = directory.join(program);
        if !is_executable(&candidate) {
            continue;
        }
        if let Ok(resolved) = std::fs::canonicalize(&candidate) {
            return Ok(resolved);
        }
    }
    bail!("MCP program not found on PATH")
}

fn build_prepared(
    api: &Api,
    name: &str,
    endpoint: McpEndpointInput,
    secret: Option<&SecretString>,
    headers: Option<&BTreeMap<String, String>>,
    env: Option<&BTreeMap<String, String>>,
) -> Result<Prepared> {
    let protocol = aster_mcp::Protocol::Legacy;
    let secret = secret.filter(|value| !value.is_empty());
    match endpoint {
        McpEndpointInput::Http { url } => {
            ensure!(
                env.is_none_or(BTreeMap::is_empty),
                "HTTP MCP servers do not support environment variables"
            );
            let base = aster_mcp::Server::http(url.clone(), None, None, protocol);
            base.validate()?;
            let mut token: Option<PathBuf> = None;
            let mut extra: Vec<PathBuf> = Vec::new();
            let cleanup = |token: &Option<PathBuf>, extra: &Vec<PathBuf>| {
                if let Some(path) = token {
                    remove_token(path);
                }
                for path in extra {
                    remove_token(path);
                }
            };
            let mut spec = base;
            if let Some(secret) = secret {
                let value = secret.as_str().trim_end_matches(['\n', '\r']);
                ensure!(
                    !value.is_empty()
                        && value.len() <= 8192
                        && value.bytes().all(|byte| byte.is_ascii_graphic()),
                    "invalid MCP token"
                );
                let path = write_token_file(&api.mcp.token_dir, name, value)?;
                token = Some(path.clone());
                spec = aster_mcp::Server::http(url.clone(), Some(path), None, protocol);
            }
            if let Some(headers) = headers.filter(|map| !map.is_empty()) {
                if secret.is_some()
                    && headers
                        .keys()
                        .any(|key| key.eq_ignore_ascii_case("authorization"))
                {
                    cleanup(&token, &extra);
                    bail!("MCP header file cannot override a configured Authorization credential");
                }
                let raw = match serde_json::to_string(headers) {
                    Ok(raw) => raw,
                    Err(error) => {
                        cleanup(&token, &extra);
                        return Err(error.into());
                    }
                };
                let filename = format!(
                    "{}.headers.json",
                    aster_runtime::gateway::sha256_hex(name.as_bytes())
                );
                match write_private_file(&api.mcp.token_dir, &filename, &raw) {
                    Ok(path) => {
                        extra.push(path.clone());
                        spec = spec.with_header_file(path);
                    }
                    Err(error) => {
                        cleanup(&token, &extra);
                        return Err(error);
                    }
                }
            }
            if let Err(error) = spec.validate() {
                cleanup(&token, &extra);
                return Err(error);
            }
            Ok(Prepared {
                spec,
                token,
                home: None,
                extra,
            })
        }
        McpEndpointInput::Stdio { command } => {
            ensure!(
                secret.is_none(),
                "stdio MCP servers do not support a secret"
            );
            ensure!(
                headers.is_none_or(BTreeMap::is_empty),
                "stdio MCP servers do not support custom HTTP headers"
            );
            let mut args = parse_command(&command)?;
            let program = find_program(&args.remove(0))?;
            let root = api.mcp.home_dir(name);
            let work = root.join("work");
            let home = root.join("home");
            let created = (|| -> Result<()> {
                ensure_private_dir(&api.mcp.home_root)?;
                ensure_private_dir(&root)?;
                ensure_private_dir(&work)?;
                ensure_private_dir(&home)?;
                ensure_private_dir(&home.join("npm-cache"))?;
                Ok(())
            })();
            if let Err(error) = created {
                remove_home(&root);
                return Err(error);
            }
            let mut spec = aster_mcp::Server::stdio(program, args, work, Some(home), protocol);
            let mut extra: Vec<PathBuf> = Vec::new();
            if let Some(env) = env.filter(|map| !map.is_empty()) {
                let raw = match serde_json::to_string(env) {
                    Ok(raw) => raw,
                    Err(error) => {
                        remove_home(&root);
                        return Err(error.into());
                    }
                };
                let filename = format!(
                    "{}.env.json",
                    aster_runtime::gateway::sha256_hex(name.as_bytes())
                );
                match write_private_file(&api.mcp.token_dir, &filename, &raw) {
                    Ok(path) => {
                        extra.push(path.clone());
                        spec = spec.with_env_file(path);
                    }
                    Err(error) => {
                        remove_home(&root);
                        return Err(error);
                    }
                }
            }
            if let Err(error) = spec.validate() {
                for path in &extra {
                    remove_token(path);
                }
                remove_home(&root);
                return Err(error);
            }
            Ok(Prepared {
                spec,
                token: None,
                home: Some(root),
                extra,
            })
        }
    }
}

async fn persist_server_locked(
    api: &Api,
    actor: &str,
    name: &str,
    spec: aster_mcp::Server,
    audit: &'static str,
    insert_only: bool,
) -> Result<Reply> {
    let serialized = serde_json::to_string(&spec)?;
    if insert_only {
        api.db.put_mcp_server(name.to_owned(), serialized).await?;
    } else {
        api.db
            .upsert_mcp_server(name.to_owned(), serialized)
            .await?;
    }
    if let Err(error) = api.db.log(actor.to_owned(), audit, name.to_owned()).await {
        if insert_only && let Err(remove_error) = api.db.remove_mcp_server(name.to_owned()).await {
            tracing::warn!(%remove_error, server = %name, "could not roll back MCP server");
        }
        return Err(error);
    }
    api.mcp.insert(name.to_owned(), spec);
    agent_mcp::invalidate_mcp_cache(api, name).await;
    services_reply(api)
}

/// Insert or replace a dynamic MCP server spec and register it in the live
/// registry. Shared by dynamic add and OAuth completion.
pub(super) async fn upsert_dynamic_server(
    api: &Api,
    actor: &str,
    name: &str,
    server: aster_mcp::Server,
) -> Result<Reply> {
    let _guard = api.mcp.edit.lock().await;
    validate_name(name)?;
    ensure!(
        !api.mcp.is_static(name),
        "MCP server name is reserved by static configuration"
    );
    persist_server_locked(api, actor, name, server, "mcp_oauth_authorized", false).await
}

/// Registry/DB-only variant used from background OAuth callback tasks that do
/// not hold an `&Api` reference.
pub(super) async fn upsert_dynamic_server_storage(
    db: &Store,
    mcp: &McpRegistry,
    actor: &str,
    name: &str,
    server: aster_mcp::Server,
    audit: &'static str,
) -> Result<()> {
    let _guard = mcp.edit.lock().await;
    validate_name(name)?;
    ensure!(
        !mcp.is_static(name),
        "MCP server name is reserved by static configuration"
    );
    let serialized = serde_json::to_string(&server)?;
    db.upsert_mcp_server(name.to_owned(), serialized).await?;
    if let Err(error) = db.log(actor.to_owned(), audit, name.to_owned()).await {
        tracing::warn!(%error, server = %name, "could not record MCP server audit");
    }
    mcp.insert(name.to_owned(), server);
    Ok(())
}

async fn add_server(
    api: &Api,
    actor: String,
    name: String,
    endpoint: McpEndpointInput,
    secret: Option<SecretString>,
) -> Result<Reply> {
    add_server_with(api, actor, name, endpoint, secret, None, None).await
}

pub(super) async fn add_server_with(
    api: &Api,
    actor: String,
    name: String,
    endpoint: McpEndpointInput,
    secret: Option<SecretString>,
    headers: Option<BTreeMap<String, String>>,
    env: Option<BTreeMap<String, String>>,
) -> Result<Reply> {
    let _guard = api.mcp.edit.lock().await;
    validate_name(&name)?;
    ensure!(
        !api.mcp.is_static(&name),
        "MCP server name is reserved by static configuration"
    );
    ensure!(!api.mcp.contains(&name), "MCP server already exists");
    let prepared = build_prepared(
        api,
        &name,
        endpoint,
        secret.as_ref(),
        headers.as_ref(),
        env.as_ref(),
    )?;
    match persist_server_locked(api, &actor, &name, prepared.spec.clone(), "mcp_added", true).await
    {
        Ok(reply) => Ok(reply),
        Err(error) => {
            prepared.cleanup();
            Err(error)
        }
    }
}

async fn remove_server(api: &Api, actor: String, name: String) -> Result<Reply> {
    let _guard = api.mcp.edit.lock().await;
    ensure!(
        !api.mcp.is_static(&name),
        "static MCP servers cannot be removed"
    );
    let existed_in_db = api.db.remove_mcp_server(name.clone()).await?;
    let removed = api.mcp.remove(&name);
    let existed = existed_in_db || removed.is_some();
    remove_token(&api.mcp.token_file(&name));
    remove_private_in(
        &api.mcp.token_dir,
        &header_file_path(&api.mcp.token_dir, &name),
    );
    remove_private_in(
        &api.mcp.token_dir,
        &env_file_path(&api.mcp.token_dir, &name),
    );
    remove_private_in(
        &api.mcp.token_dir,
        &oauth_file_path(&api.mcp.token_dir, &name),
    );
    remove_home(&api.mcp.home_dir(&name));
    agent_mcp::invalidate_mcp_cache(api, &name).await;
    if existed && let Err(error) = api.db.log(actor, "mcp_removed", name.clone()).await {
        tracing::warn!(%error, server = %name, "could not record MCP removal audit");
    }
    services_reply(api)
}

fn package_digest(skill: &Skill) -> Result<String> {
    Ok(aster_runtime::gateway::sha256_hex(&serde_json::to_vec(
        skill,
    )?))
}

/// Catalog reply with cached remote catalog packages appended. Existing
/// BuiltIn/Server/Installed packages are never overwritten.
async fn catalog_reply(api: &Api, actor: String) -> Result<Reply> {
    let reply = api
        .db
        .extension(actor, Op::Catalog, api.skills.clone())
        .await?;
    let Reply::Catalog(mut packages) = reply else {
        return Ok(reply);
    };
    let cached = api.db.remote_package_rows().await?;
    if cached.is_empty() {
        return Ok(Reply::Catalog(packages));
    }
    let existing: std::collections::BTreeSet<String> =
        packages.iter().map(|p| p.skill.name.clone()).collect();
    let installed: BTreeMap<String, u32> = packages
        .iter()
        .filter_map(|p| p.installed.map(|version| (p.skill.name.clone(), version)))
        .collect();
    for (name, _version, manifest, stored_digest) in cached {
        if existing.contains(&name) {
            continue;
        }
        let skill: Skill = match serde_json::from_str(&manifest) {
            Ok(skill) => skill,
            Err(error) => {
                tracing::warn!(%error, package = %name, "skipping unreadable cached remote package");
                continue;
            }
        };
        if skill.name != name {
            tracing::warn!(package = %name, "skipping mismatched cached remote package");
            continue;
        }
        let digest = match package_digest(&skill) {
            Ok(digest) => digest,
            Err(error) => {
                tracing::warn!(%error, package = %name, "skipping invalid cached remote package");
                continue;
            }
        };
        if digest != stored_digest {
            tracing::warn!(package = %name, "skipping cached remote package with stale digest");
            continue;
        }
        let installed_version = installed.get(&name).copied();
        packages.push(Package {
            installed: installed_version,
            digest,
            source: PackageSource::Remote,
            category: "公共市场".into(),
            installed_matches_catalog: installed_version
                .is_none_or(|version| version == skill.version),
            skill,
        });
    }
    Ok(Reply::Catalog(packages))
}

/// Install a package: cached remote catalog entries are verified against their
/// manifest digest and installed through the local skill import path.
async fn install_package(api: &Api, actor: String, name: String, digest: String) -> Result<Reply> {
    if let Some((row_name, _version, manifest, row_digest)) =
        api.db.remote_package_row(&name).await?
    {
        let skill: Skill =
            serde_json::from_str(&manifest).context("cached remote package manifest is invalid")?;
        ensure!(
            skill.name == name && row_name == name,
            "cached remote package does not match its name"
        );
        let computed = package_digest(&skill)?;
        ensure!(
            computed == digest && computed == row_digest,
            "package changed"
        );
        return api
            .db
            .extension(
                actor,
                Op::ImportLocalSkill {
                    skill,
                    digest: computed,
                },
                api.skills.clone(),
            )
            .await;
    }
    api.db
        .extension(actor, Op::Install { name, digest }, api.skills.clone())
        .await
}

pub async fn hook(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Json(request): Json<HookRequest>,
) -> Result<Json<Reply>, StatusCode> {
    let key = headers
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let task = api
        .db
        .webhook(key, request.request_id)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(Json(Reply::Triggered { task }))
}
