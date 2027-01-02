//! Server-hosted Bot domain persistence, workspace management and routine bridge.
use super::*;
use aster_protocol::{
    BotAuditItem, BotCreateOptions, BotDetail, BotFileItem, BotMemoryItem, BotRunItem,
    BotSessionItem, BotSettings, BotSummary, Reply, bot_handle_valid, bot_role_summary,
    normalize_bot_handle,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Transaction;
use std::{
    collections::HashSet,
    path::{Component, Path as FsPath, PathBuf},
    sync::{Mutex, OnceLock},
    time::UNIX_EPOCH,
};

const MAX_SEND_CHARS: usize = 32_000;
const MAX_MEMORY_KEY_CHARS: usize = 200;
const MAX_MEMORY_BODY_CHARS: usize = 20_000;
const MAX_PROMPT_BYTES: usize = 65_000;
const DEFAULT_ROLE_TEMPLATE: &str =
    "你是这个 Bot 的角色负责人。请先确认目标与边界，再执行任务，并诚实汇报结果与未确认项。";
const DEFAULT_WEBHOOK_TEXT: &str = "Webhook 触发了该 Bot，请根据职责继续处理当前任务。";

fn epoch_now(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT unixepoch()", [], |r| r.get(0))?)
}

fn current_hostname() -> String {
    if let Ok(value) = std::env::var("HOSTNAME")
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    if let Ok(value) = std::fs::read_to_string("/etc/hostname")
        && !value.trim().is_empty()
    {
        return value.trim().to_string();
    }
    "localhost".into()
}

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn truncate_bytes(value: &str, max: usize) -> String {
    if value.len() <= max {
        return value.to_string();
    }
    let mut end = max;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

fn validate_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    ensure!(!trimmed.is_empty(), "请填写 Bot 名称");
    ensure!(
        trimmed.chars().count() <= 128 && !trimmed.chars().any(char::is_control),
        "Bot 名称过长或包含控制字符"
    );
    Ok(trimmed.to_string())
}

fn validate_role(role_md: &str) -> Result<String> {
    ensure!(
        role_md.len() <= 65_536 && !role_md.chars().any(|c| c == '\0'),
        "角色说明过长"
    );
    if role_md.trim().is_empty() {
        Ok(DEFAULT_ROLE_TEMPLATE.to_string())
    } else {
        Ok(role_md.to_string())
    }
}

fn validate_request_id(request_id: &str) -> Result<()> {
    ensure!(
        !request_id.trim().is_empty()
            && request_id.len() <= 128
            && !request_id.chars().any(char::is_control),
        "invalid request id"
    );
    Ok(())
}

fn slug_alias(name: &str, id: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        format!("bot-{}", id.chars().take(8).collect::<String>())
    } else {
        slug.chars()
            .take(48)
            .collect::<String>()
            .trim_matches('-')
            .to_string()
    }
}

fn alias_taken(db: &Connection, alias: &str) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM bots WHERE alias=?")?
        .exists([alias])?)
}

fn validate_bot_projects(
    store: &Store,
    agent: &str,
    projects: &[String],
    existing: &[String],
) -> Result<Vec<String>> {
    let mut normalized = Vec::new();
    for raw in projects {
        let id = raw.trim();
        ensure!(!id.is_empty(), "项目标识不能为空");
        if normalized.iter().any(|item| item == id) {
            continue;
        }
        if !existing.iter().any(|item| item == id) {
            store.workspace_root_for(agent, Some(id)).map_err(|_| {
                anyhow::anyhow!(format!("项目 {id} 不存在、目录不可用或当前 Agent 不支持"))
            })?;
        }
        normalized.push(id.to_string());
    }
    Ok(normalized)
}

fn unique_alias(db: &Connection, name: &str, id: &str) -> Result<String> {
    let base = slug_alias(name, id);
    let mut alias = base.clone();
    let mut suffix = 1u32;
    loop {
        let taken: bool = db
            .prepare("SELECT 1 FROM bots WHERE alias=?")?
            .exists([&alias])?;
        if !taken {
            return Ok(alias);
        }
        suffix += 1;
        alias = format!("{base}-{suffix}");
    }
}

fn name_taken(db: &Connection, name: &str, excluding: Option<&str>) -> Result<bool> {
    let mut stmt = db.prepare("SELECT id,name FROM bots")?;
    let mut rows = stmt.query([])?;
    let wanted = name.trim().to_lowercase();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if excluding == Some(id.as_str()) {
            continue;
        }
        let existing: String = row.get(1)?;
        if existing.trim().to_lowercase() == wanted {
            return Ok(true);
        }
    }
    Ok(false)
}

fn data_dir(db: &Connection) -> Result<PathBuf> {
    let mut stmt = db.prepare("PRAGMA database_list")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == "main" {
            let file: String = row.get(2)?;
            if !file.trim().is_empty() {
                let path = PathBuf::from(file);
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    return Ok(parent.to_path_buf());
                }
                return Ok(PathBuf::from("."));
            }
        }
    }
    Ok(std::env::current_dir()?.join("aster-data"))
}

fn bot_home_dir(db: &Connection, bot_id: &str) -> Result<PathBuf> {
    Ok(data_dir(db)?.join("bots").join(bot_id))
}

fn workspace_dir(db: &Connection, bot_id: &str) -> Result<PathBuf> {
    Ok(bot_home_dir(db, bot_id)?.join("workspace"))
}

fn create_private_dir(path: &FsPath) -> Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_role_file(workspace: &FsPath, role_md: &str) -> Result<()> {
    if !workspace.exists() {
        create_private_dir(workspace)?;
    }
    std::fs::write(workspace.join("ROLE.md"), role_md.as_bytes())?;
    Ok(())
}

fn create_custom_workspace_dir(path: &FsPath) -> Result<()> {
    let existed = path.exists();
    std::fs::create_dir_all(path).context("无法创建自定义工作区目录")?;
    ensure!(path.is_dir(), "自定义工作区路径不是目录");
    if !existed {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn paths_overlap(a: &FsPath, b: &FsPath) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn ensure_no_running_bot_tasks(db: &Connection, bot_id: &str) -> Result<()> {
    let running: i64 = db.query_row(
        "SELECT count(*) FROM tasks t JOIN bot_sessions bs ON bs.session=t.session
         WHERE bs.bot=? AND t.state IN ('queued','running','cancelling')",
        [bot_id],
        |r| r.get(0),
    )?;
    ensure!(
        running == 0,
        "该 Bot 有正在排队或执行的任务，完成或取消后再切换工作区"
    );
    Ok(())
}

fn resolve_bot_workspace(
    db: &Connection,
    bot_id: &str,
    requested: Option<&str>,
    role_md: &str,
    current_workspace: Option<&str>,
) -> Result<(String, Option<String>)> {
    let Some(raw) = requested else {
        let path = workspace_dir(db, bot_id)?;
        create_private_dir(&path)?;
        let canonical = path.canonicalize()?;
        return Ok((canonical.to_string_lossy().into_owned(), None));
    };
    let raw = raw.trim();
    ensure!(
        !raw.is_empty() && raw.chars().count() <= 4096 && !raw.chars().any(char::is_control),
        "自定义工作区路径无效"
    );
    let requested_path = PathBuf::from(raw);
    ensure!(
        requested_path.is_absolute(),
        "自定义工作区须为 Bot 所在电脑上的绝对路径"
    );
    create_custom_workspace_dir(&requested_path)?;
    let canonical = std::fs::canonicalize(&requested_path)?;
    ensure!(
        canonical.parent().is_some(),
        "不能把文件系统根目录设为 Bot 工作区"
    );

    let data = data_dir(db)?;
    let data_canon = std::fs::canonicalize(&data).unwrap_or(data);
    ensure!(
        !paths_overlap(&canonical, &data_canon),
        "自定义工作区不能与 Aster 数据目录重叠"
    );

    let mut stmt = db.prepare("SELECT workspace FROM bots WHERE id<>?")?;
    let mut rows = stmt.query([bot_id])?;
    while let Some(row) = rows.next()? {
        let other: String = row.get(0)?;
        let other_path = PathBuf::from(other);
        let other_canon = other_path.canonicalize().unwrap_or(other_path);
        ensure!(
            !paths_overlap(&canonical, &other_canon),
            "自定义工作区不能与其他 Bot 的工作区重叠"
        );
    }

    let current_canon = current_workspace
        .map(FsPath::new)
        .and_then(|path| std::fs::canonicalize(path).ok());
    let role_path = canonical.join("ROLE.md");
    if current_canon.as_deref() != Some(canonical.as_path()) && role_path.exists() {
        let existing =
            std::fs::read_to_string(&role_path).context("无法读取目标目录已有的 ROLE.md")?;
        ensure!(
            existing == role_md,
            "目标目录已存在其他 ROLE.md，请先备份并移走后再设为工作区"
        );
    }

    let value = canonical.to_string_lossy().into_owned();
    Ok((value.clone(), Some(value)))
}

fn parse_settings(raw: &str) -> Result<BotSettings> {
    serde_json::from_str(raw).context("invalid bot settings")
}

fn serialize_settings(settings: &BotSettings) -> Result<String> {
    Ok(serde_json::to_string(settings)?)
}

struct BotRow {
    id: String,
    name: String,
    alias: String,
    role_md: String,
    avatar: String,
    agent: String,
    model: Option<String>,
    workspace: String,
    status: String,
    settings: BotSettings,
    created: i64,
    updated: i64,
}

fn load_bot(db: &Connection, id: &str) -> Result<BotRow> {
    let row = db.query_row(
        "SELECT id,name,alias,role_md,avatar,agent,model,workspace,status,settings,created,updated
         FROM bots WHERE id=?",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        },
    )?;
    Ok(BotRow {
        id: row.0,
        name: row.1,
        alias: row.2,
        role_md: row.3,
        avatar: row.4,
        agent: row.5,
        model: row.6,
        workspace: row.7,
        status: row.8,
        settings: parse_settings(&row.9)?,
        created: row.10,
        updated: row.11,
    })
}

fn summary_row(row: &Row<'_>) -> rusqlite::Result<BotSummary> {
    Ok(BotSummary {
        id: row.get("id")?,
        name: row.get("name")?,
        alias: row.get("alias")?,
        avatar: row.get("avatar")?,
        agent: row.get("agent")?,
        model: row.get("model")?,
        status: row.get("status")?,
        workspace: row.get("workspace")?,
        session_count: row.get("session_count")?,
        task_count: row.get("task_count")?,
        running_count: row.get("running_count")?,
        updated: row.get("updated")?,
    })
}

const SUMMARY_SELECT: &str = "SELECT b.id,b.name,b.alias,b.avatar,b.agent,b.model,b.status,b.workspace,b.updated,
 (SELECT count(*) FROM bot_sessions bs WHERE bs.bot=b.id) AS session_count,
 (SELECT count(*) FROM bot_sessions bs JOIN tasks t ON t.session=bs.session WHERE bs.bot=b.id) AS task_count,
 (SELECT count(*) FROM bot_sessions bs JOIN tasks t ON t.session=bs.session WHERE bs.bot=b.id AND t.state IN ('queued','running','cancelling')) AS running_count
 FROM bots b";

fn bot_summary(db: &Connection, id: &str) -> Result<BotSummary> {
    let sql = format!("{SUMMARY_SELECT} WHERE b.id=?");
    Ok(db.query_row(&sql, [id], summary_row)?)
}

fn bot_detail(db: &Connection, id: &str) -> Result<BotDetail> {
    let bot = load_bot(db, id)?;
    let summary = bot_summary(db, id)?;
    let webhook_enabled = db
        .prepare("SELECT 1 FROM bot_webhooks WHERE bot=?")?
        .exists([id])?;
    Ok(BotDetail {
        bot: summary,
        role_md: bot.role_md,
        settings: bot.settings,
        created: bot.created,
        webhook_enabled,
    })
}

fn bot_sessions(db: &Connection, bot_id: &str) -> Result<Vec<BotSessionItem>> {
    let mut stmt = db.prepare(
        "SELECT bs.session,s.title,bs.kind,bs.created,
         (SELECT t.state FROM tasks t WHERE t.session=bs.session ORDER BY t.seq DESC LIMIT 1) AS last_state
         FROM bot_sessions bs JOIN sessions s ON s.id=bs.session
         WHERE bs.bot=? AND s.deleted=0 ORDER BY bs.created DESC, bs.session",
    )?;
    Ok(stmt
        .query_map([bot_id], |r| {
            Ok(BotSessionItem {
                session: r.get(0)?,
                title: r.get(1)?,
                kind: r.get(2)?,
                created: r.get(3)?,
                last_state: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn bot_runs(db: &Connection, bot_id: &str) -> Result<Vec<BotRunItem>> {
    let mut stmt = db.prepare(
        "SELECT r.id,r.session,r.task,r.source,r.prompt,r.created,
         coalesce(t.state,'unknown') AS state, coalesce(t.output,'') AS output, t.error,
         CASE WHEN t.state IN ('queued','running','cancelling') OR t.id IS NULL THEN NULL
              ELSE max(0, coalesce((SELECT max(e.created) FROM events e WHERE e.task=t.id), r.created) - r.created)
         END AS duration_secs
         FROM bot_runs r LEFT JOIN tasks t ON t.id=r.task
         WHERE r.bot=? ORDER BY r.created DESC, r.rowid DESC LIMIT 100",
    )?;
    Ok(stmt
        .query_map([bot_id], |r| {
            let output: String = r.get(7)?;
            let error: Option<String> = r.get(8)?;
            Ok(BotRunItem {
                id: r.get(0)?,
                session: r.get(1)?,
                task: r.get(2)?,
                source: r.get(3)?,
                prompt: r.get(4)?,
                created: r.get(5)?,
                state: r.get(6)?,
                output: truncate_chars(&output, 4000),
                error: error.map(|value| truncate_chars(&value, 1000)),
                duration_secs: r.get(9)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn bot_memories(db: &Connection, bot_id: &str) -> Result<Vec<BotMemoryItem>> {
    let mut stmt = db.prepare(
        "SELECT id,key,body,revision,updated,previous IS NOT NULL FROM bot_memories
         WHERE bot=? ORDER BY key ASC",
    )?;
    Ok(stmt
        .query_map([bot_id], |r| {
            Ok(BotMemoryItem {
                id: r.get(0)?,
                key: r.get(1)?,
                body: r.get(2)?,
                revision: r.get(3)?,
                updated: r.get(4)?,
                can_undo: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn collect_workspace_files(root: &FsPath) -> Vec<BotFileItem> {
    fn walk(dir: &FsPath, rel: &str, depth: usize, out: &mut Vec<BotFileItem>) {
        if depth > 4 || out.len() >= 500 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if out.len() >= 500 {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let rel_path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                .map(|value| value.as_secs() as i64)
                .unwrap_or(0);
            if meta.is_dir() {
                out.push(BotFileItem {
                    path: rel_path.clone(),
                    size: 0,
                    modified,
                    is_dir: true,
                });
                walk(&path, &rel_path, depth + 1, out);
            } else if meta.is_file() {
                out.push(BotFileItem {
                    path: rel_path,
                    size: meta.len(),
                    modified,
                    is_dir: false,
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", 1, &mut out);
    out
}

fn collect_export_files(root: &FsPath) -> Vec<(String, Vec<u8>)> {
    fn walk(dir: &FsPath, rel: &str, depth: usize, out: &mut Vec<(String, Vec<u8>)>) {
        if depth > 16 || out.len() >= 500 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if out.len() >= 500 {
                break;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let rel_path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if meta.is_dir() {
                walk(&path, &rel_path, depth + 1, out);
            } else if meta.is_file()
                && meta.len() <= 10 * 1024 * 1024
                && let Ok(bytes) = std::fs::read(&path)
            {
                out.push((format!("workspace/{rel_path}"), bytes));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", 1, &mut out);
    out
}

fn main_session(db: &Transaction, bot: &BotRow) -> Result<String> {
    let existing: Option<String> = db
        .query_row(
            "SELECT bs.session FROM bot_sessions bs JOIN sessions s ON s.id=bs.session
             WHERE bs.bot=? AND bs.kind='main' AND s.deleted=0 AND s.archived=0
             ORDER BY bs.created DESC, bs.session LIMIT 1",
            [&bot.id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(session) = existing {
        return Ok(session);
    }
    let title = truncate_chars(&format!("{} 主会话", bot.name), 200);
    let session = create(db, title, bot.agent.clone(), None, None)?;
    db.execute(
        "INSERT INTO bot_sessions(bot,session,kind,own_workspace) VALUES(?,?,'main',1)",
        params![bot.id, session.id],
    )?;
    Ok(session.id)
}

fn build_bot_prompt(
    db: &Connection,
    bot: &BotRow,
    settings: &BotSettings,
    text: &str,
) -> Result<String> {
    let mut prompt = String::new();
    prompt.push_str("# 角色职责\n");
    prompt.push_str(&truncate_bytes(&bot.role_md, 16_000));
    prompt.push_str("\n\n");

    let mut memories = String::new();
    let mut stmt = db.prepare("SELECT key,body FROM bot_memories WHERE bot=? ORDER BY key")?;
    let mut rows = stmt.query([&bot.id])?;
    let mut used = 0usize;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let body: String = row.get(1)?;
        let line = format!("- {key}: {body}\n");
        let remaining = 8000usize.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        let piece = truncate_chars(&line, remaining);
        used += piece.chars().count();
        memories.push_str(&piece);
    }
    if !memories.is_empty() {
        prompt.push_str("# 记忆\n");
        prompt.push_str(&memories);
        prompt.push('\n');
    }

    let mut skills = String::new();
    let mut skill_used = 0usize;
    for name in &settings.skill_names {
        let Some(manifest) = db
            .query_row("SELECT manifest FROM skills WHERE name=?", [name], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        else {
            continue;
        };
        let Ok(skill) = serde_json::from_str::<aster_protocol::Skill>(&manifest) else {
            continue;
        };
        let body = truncate_chars(&skill.instructions, 2000);
        let piece = format!("### {}\n{}\n", skill.name, body);
        let remaining = 16_000usize.saturating_sub(skill_used);
        if remaining == 0 {
            break;
        }
        let piece = truncate_chars(&piece, remaining);
        skill_used += piece.chars().count();
        skills.push_str(&piece);
    }
    if !skills.is_empty() {
        prompt.push_str("# 技能指引\n");
        prompt.push_str(&skills);
        prompt.push('\n');
    }

    if !settings.mcp_servers.is_empty() {
        prompt.push_str("# 优先使用的 MCP 服务\n");
        for name in &settings.mcp_servers {
            prompt.push_str(&format!("- {name}\n"));
        }
        prompt.push('\n');
    }

    // Keep context bounded so role/memory/skill text can never crowd out the task itself.
    if prompt.len() > 44_000 {
        prompt = truncate_bytes(&prompt, 44_000);
        prompt.push_str("\n\n");
    }

    if !settings.authorized_projects.is_empty() {
        let mut block = String::from("# 已授权项目\n");
        for project in &settings.authorized_projects {
            if let Some(root) = db
                .query_row(
                    "SELECT root FROM project_roots WHERE id=?",
                    [project],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                block.push_str(&format!("- {project}: {root}\n"));
            }
        }
        block.push('\n');
        let remaining = 52_000usize.saturating_sub(prompt.len());
        prompt.push_str(&truncate_bytes(&block, remaining));
    }

    let ssh_host = settings.ssh_host.trim();
    if !ssh_host.is_empty() {
        let target = if settings.ssh_user.trim().is_empty() {
            ssh_host.to_string()
        } else {
            format!("{}@{ssh_host}", settings.ssh_user.trim())
        };
        let block = format!(
            "# 已授权 SSH 服务器\n可通过本机 OpenSSH 使用已配置的密钥连接，例如：`ssh -o BatchMode=yes -p {} {target}`。仅在任务需要时使用，破坏性命令仍遵守当前权限审批。\n\n",
            settings.ssh_port
        );
        let remaining = 52_000usize.saturating_sub(prompt.len());
        prompt.push_str(&truncate_bytes(&block, remaining));
    }

    prompt.push_str("# 本次任务\n");
    let remaining = MAX_PROMPT_BYTES.saturating_sub(prompt.len());
    prompt.push_str(&truncate_bytes(text.trim(), remaining));
    Ok(prompt)
}

fn enqueue_bot_tx(
    db: &Transaction,
    bot_id: &str,
    text: &str,
    source: &str,
    session_opt: Option<String>,
    request_id: &str,
) -> Result<(String, String, BotSettings)> {
    validate_request_id(request_id)?;
    let bot = load_bot(db, bot_id)?;
    let settings = bot.settings.clone();

    if let Some((existing_bot, session, task)) = db
        .query_row(
            "SELECT bot,session,task FROM bot_runs WHERE id=?",
            [request_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    {
        ensure!(existing_bot == bot_id, "request id belongs to another bot");
        return Ok((session, task, settings));
    }

    ensure!(bot.status == "active", "Bot 已暂停，恢复后才能执行任务");
    let host = current_hostname();
    if !settings.primary_host.trim().is_empty() && settings.primary_host.trim() != host {
        bail!(
            "该 Bot 绑定主电脑 {}，当前主机为 {}",
            settings.primary_host.trim(),
            host
        );
    }
    let text = text.trim();
    ensure!(!text.is_empty(), "请输入任务内容");
    ensure!(
        text.chars().count() <= MAX_SEND_CHARS,
        "任务内容不能超过 {MAX_SEND_CHARS} 个字符"
    );

    let session = match session_opt {
        Some(session) => {
            let owned = db
                .prepare("SELECT 1 FROM bot_sessions WHERE bot=? AND session=?")?
                .exists(params![bot_id, session])?;
            ensure!(owned, "会话不属于该 Bot");
            session
        }
        None => main_session(db, &bot)?,
    };

    let running: i64 = db.query_row(
        "SELECT count(*) FROM tasks t JOIN bot_sessions bs ON bs.session=t.session
         WHERE bs.bot=? AND t.state IN ('queued','running','cancelling')",
        [bot_id],
        |r| r.get(0),
    )?;
    ensure!(
        running < i64::from(settings.max_concurrent),
        "已达到 Bot 同时在做上限 {}",
        settings.max_concurrent
    );
    let today: i64 = db.query_row(
        "SELECT count(*) FROM bot_runs WHERE bot=? AND created >= unixepoch('now','start of day')",
        [bot_id],
        |r| r.get(0),
    )?;
    ensure!(
        today < i64::from(settings.max_daily),
        "已达到 Bot 每日任务上限 {}",
        settings.max_daily
    );

    let prompt = build_bot_prompt(db, &bot, &settings, text)?;
    let task_id = Uuid::new_v4().to_string();
    let options = aster_protocol::TurnOptions {
        model: settings
            .model
            .clone()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        reasoning_effort: settings
            .reasoning_effort
            .clone()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        permission_mode: None,
    };
    crate::context::submit(
        db,
        crate::memory::Scopes {
            session: Some(&session),
            project: "",
        },
        task_id.clone(),
        prompt,
        Vec::new(),
        Vec::new(),
        options,
    )?;
    db.execute(
        "INSERT INTO bot_runs(id,bot,session,task,source,prompt) VALUES(?,?,?,?,?,?)",
        params![request_id, bot_id, session, task_id, source, text],
    )?;
    emit(
        db,
        &session,
        Some(&task_id),
        "BotRunCreated",
        &format!("{bot_id}:{request_id}"),
    )?;
    Ok((session, task_id, settings))
}

/// Called from routine `trigger` when `routines.bot` is set. Returns `(session_id, task_id)`.
pub(crate) fn trigger_for_routine(
    db: &Transaction,
    bot_id: &str,
    fallback_session: &str,
    prompt: &str,
) -> Result<(String, String)> {
    let _ = fallback_session;
    let request_id = Uuid::new_v4().to_string();
    let (session, task, _) = enqueue_bot_tx(db, bot_id, prompt, "routine", None, &request_id)?;
    Ok((session, task))
}

fn remove_bot_directory(data_dir: &FsPath, bot_id: &str) {
    // Only the managed Bot home is removed; custom workspaces belong to the user.
    let root = data_dir.join("bots");
    let home = root.join(bot_id);
    let Ok(root_canon) = std::fs::canonicalize(&root) else {
        return;
    };
    let Ok(home_canon) = std::fs::canonicalize(&home) else {
        return;
    };
    if home_canon.parent() != Some(root_canon.as_path())
        || home_canon.file_name().and_then(|name| name.to_str()) != Some(bot_id)
    {
        return;
    }
    if let Err(error) = std::fs::remove_dir_all(&home_canon) {
        eprintln!("warning: failed to remove bot workspace: {error}");
    }
}

fn mark_notified(key: &str) -> bool {
    static NOTIFIED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut set = NOTIFIED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    set.insert(key.to_string())
}

fn mark_timeout(key: &str) -> bool {
    static TIMED_OUT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut set = TIMED_OUT
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    set.insert(key.to_string())
}

impl Store {
    pub async fn bot_list(&self) -> Result<Reply> {
        self.bot_list_visible(true).await
    }

    pub async fn bot_list_visible(&self, include_restricted: bool) -> Result<Reply> {
        self.transaction(move |db| {
            let filter = if include_restricted {
                ""
            } else {
                " WHERE COALESCE(json_extract(b.settings,'$.private_bot'),0)=0
                  AND COALESCE(json_extract(b.settings,'$.local_only'),0)=0"
            };
            let sql =
                format!("{SUMMARY_SELECT}{filter} ORDER BY b.updated DESC, b.created DESC, b.id");
            let mut stmt = db.prepare(&sql)?;
            let items = stmt
                .query_map([], summary_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Reply::Bots(items))
        })
        .await
    }

    pub async fn bot_get(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| Ok(Reply::BotDetail(bot_detail(db, &id)?)))
            .await
    }

    pub async fn bot_settings(&self, id: String) -> Result<BotSettings> {
        self.transaction(move |db| Ok(load_bot(db, &id)?.settings))
            .await
    }

    pub async fn bot_workspace_for_session(&self, session_id: String) -> Result<Option<PathBuf>> {
        self.transaction(move |db| {
            let raw: Option<String> = db
                .query_row(
                    "SELECT b.workspace FROM bot_sessions bs
                     JOIN bots b ON b.id=bs.bot JOIN sessions s ON s.id=bs.session
                     WHERE bs.session=?1 AND bs.own_workspace=1
                       AND s.project IS NULL AND s.checkout IS NULL AND s.deleted=0 LIMIT 1",
                    [&session_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(raw) = raw else {
                return Ok(None);
            };
            let settings_raw: String = db.query_row(
                "SELECT b.settings FROM bot_sessions bs JOIN bots b ON b.id=bs.bot
                 WHERE bs.session=?1",
                [&session_id],
                |r| r.get(0),
            )?;
            let settings = parse_settings(&settings_raw)?;
            let workspace = PathBuf::from(raw);
            if let Some(custom) = settings.workspace_path.as_deref() {
                let custom_path = PathBuf::from(custom);
                ensure!(custom_path.is_absolute(), "自定义 Bot 工作区须为绝对路径");
                if !workspace.is_dir() {
                    create_custom_workspace_dir(&workspace)?;
                }
                let canonical = workspace.canonicalize()?;
                let custom_canon = custom_path.canonicalize()?;
                let data = data_dir(db)?;
                let data_canon = std::fs::canonicalize(&data).unwrap_or(data);
                ensure!(
                    custom_canon == canonical
                        && canonical.parent().is_some()
                        && !paths_overlap(&canonical, &data_canon),
                    "Bot workspace escapes configured custom directory"
                );
                return Ok(Some(canonical));
            }
            let bots_root = data_dir(db)?.join("bots");
            create_private_dir(&bots_root)?;
            let bots_canon = bots_root.canonicalize()?;
            if !workspace.is_dir() {
                create_private_dir(&workspace)?;
            }
            let canonical = workspace.canonicalize()?;
            ensure!(
                canonical.starts_with(&bots_canon),
                "Bot workspace escapes managed bots directory"
            );
            Ok(Some(canonical))
        })
        .await
    }

    pub async fn bot_restricted(&self, id: String) -> Result<bool> {
        self.transaction(move |db| {
            let settings = load_bot(db, &id)?.settings;
            Ok(settings.local_only || settings.private_bot)
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn bot_create(
        &self,
        actor: String,
        name: String,
        role_md: String,
        agent: String,
        model: Option<String>,
        avatar: Option<String>,
        options: Option<BotCreateOptions>,
    ) -> Result<Reply> {
        let workspaces = self.clone();
        self.transaction(move |db| {
            let options = options.unwrap_or_default();
            let name = validate_name(&name)?;
            ensure!(!name_taken(db, &name, None)?, "已存在同名 Bot");
            let role_md = validate_role(&role_md)?;
            let agent = agent.trim().to_string();
            ensure!(!agent.is_empty(), "请选择 Agent");
            let id = Uuid::new_v4().to_string();
            let alias = match options.handle.as_deref() {
                Some(raw) => {
                    let handle = normalize_bot_handle(raw);
                    ensure!(
                        bot_handle_valid(&handle),
                        "代号只能用小写字母、数字、- 和 _，且以字母或数字开头"
                    );
                    ensure!(!alias_taken(db, &handle)?, "代号已被其他 Bot 使用");
                    handle
                }
                None => unique_alias(db, &name, &id)?,
            };
            let model = model
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let reasoning_effort = options
                .reasoning_effort
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let description = options
                .description
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| bot_role_summary(&role_md));
            let authorized_projects =
                validate_bot_projects(&workspaces, &agent, &options.authorized_projects, &[])?;
            let mut settings = BotSettings {
                description,
                primary_host: current_hostname(),
                model: model.clone(),
                reasoning_effort,
                authorized_projects,
                workspace_path: options.workspace_path.clone(),
                ssh_host: options.ssh_host.trim().to_string(),
                ssh_user: options.ssh_user.trim().to_string(),
                ssh_port: options.ssh_port,
                ..BotSettings::default()
            };
            settings.validate().map_err(anyhow::Error::msg)?;
            let (workspace, custom_key) = resolve_bot_workspace(
                db,
                &id,
                settings.workspace_path.as_deref(),
                &role_md,
                None,
            )?;
            settings.workspace_path = custom_key;
            write_role_file(FsPath::new(&workspace), &role_md)?;
            let now = epoch_now(db)?;
            db.execute(
                "INSERT INTO bots(id,name,alias,role_md,avatar,agent,model,workspace,status,settings,created,updated)
                 VALUES(?,?,?,?,?,?,?,?,'active',?,?,?)",
                params![
                    id,
                    name,
                    alias,
                    role_md,
                    avatar.unwrap_or_default(),
                    agent,
                    model,
                    workspace,
                    serialize_settings(&settings)?,
                    now,
                    now
                ],
            )?;
            let title = truncate_chars(&format!("{name} 主会话"), 200);
            let session = create(db, title, agent.clone(), None, None)?;
            db.execute(
                "INSERT INTO bot_sessions(bot,session,kind,own_workspace) VALUES(?,?,'main',1)",
                params![id, session.id],
            )?;
            identity::audit(db, &actor, "bot_create", &id)?;
            Ok(Reply::BotDetail(bot_detail(db, &id)?))
        })
        .await
    }

    pub async fn bot_update(
        &self,
        actor: String,
        id: String,
        name: String,
        role_md: String,
        avatar: Option<String>,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            let name = validate_name(&name)?;
            ensure!(!name_taken(db, &name, Some(&id))?, "已存在同名 Bot");
            let role_md = validate_role(&role_md)?;
            let avatar = avatar.unwrap_or(bot.avatar);
            let now = epoch_now(db)?;
            db.execute(
                "UPDATE bots SET name=?,role_md=?,avatar=?,updated=? WHERE id=?",
                params![name, role_md, avatar, now, id],
            )?;
            let workspace = PathBuf::from(&bot.workspace);
            write_role_file(&workspace, &role_md)?;
            identity::audit(db, &actor, "bot_update", &id)?;
            Ok(Reply::BotDetail(bot_detail(db, &id)?))
        })
        .await
    }

    pub async fn bot_save_settings(
        &self,
        actor: String,
        id: String,
        mut settings: BotSettings,
    ) -> Result<Reply> {
        let workspaces = self.clone();
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            settings.authorized_projects = validate_bot_projects(
                &workspaces,
                &bot.agent,
                &settings.authorized_projects,
                &bot.settings.authorized_projects,
            )?;
            settings
                .validate()
                .map_err(|error| anyhow::anyhow!(error))?;
            let requested_workspace = settings
                .workspace_path
                .as_deref()
                .map(str::trim)
                .map(str::to_string);
            let (workspace, custom_key) = resolve_bot_workspace(
                db,
                &id,
                requested_workspace.as_deref(),
                &bot.role_md,
                Some(&bot.workspace),
            )?;
            settings.workspace_path = custom_key;
            let current_workspace = std::fs::canonicalize(&bot.workspace)
                .unwrap_or_else(|_| PathBuf::from(&bot.workspace));
            let workspace_changed = current_workspace.as_path() != FsPath::new(&workspace);
            if workspace_changed {
                ensure_no_running_bot_tasks(db, &id)?;
                db.execute(
                    "DELETE FROM native_sessions WHERE session IN (
                        SELECT bs.session FROM bot_sessions bs
                        JOIN sessions s ON s.id=bs.session
                        WHERE bs.bot=? AND bs.own_workspace=1
                          AND s.project IS NULL AND s.checkout IS NULL
                    )",
                    [&id],
                )?;
            }
            if workspace_changed || !FsPath::new(&workspace).join("ROLE.md").is_file() {
                write_role_file(FsPath::new(&workspace), &bot.role_md)?;
            }
            let now = epoch_now(db)?;
            db.execute(
                "UPDATE bots SET workspace=?,settings=?,updated=? WHERE id=?",
                params![workspace, serialize_settings(&settings)?, now, id],
            )?;
            identity::audit(db, &actor, "bot_settings", &id)?;
            Ok(Reply::BotDetail(bot_detail(db, &id)?))
        })
        .await
    }

    pub async fn bot_set_agent(
        &self,
        actor: String,
        id: String,
        agent: String,
        model: Option<String>,
        reasoning_effort: Option<String>,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            let mut bot = load_bot(db, &id)?;
            let agent = agent.trim().to_string();
            ensure!(!agent.is_empty(), "请选择 Agent");
            let model = model
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let reasoning_effort = reasoning_effort
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            bot.settings.model = model.clone();
            bot.settings.reasoning_effort = reasoning_effort.clone();
            bot.settings
                .validate()
                .map_err(|error| anyhow::anyhow!(error))?;
            let now = epoch_now(db)?;
            db.execute(
                "UPDATE bots SET agent=?,model=?,settings=?,updated=? WHERE id=?",
                params![agent, model, serialize_settings(&bot.settings)?, now, id],
            )?;
            identity::audit(db, &actor, "bot_set_agent", &id)?;
            Ok(Reply::BotDetail(bot_detail(db, &id)?))
        })
        .await
    }

    pub async fn bot_set_status(&self, actor: String, id: String, paused: bool) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            let status = if paused { "paused" } else { "active" };
            let now = epoch_now(db)?;
            db.execute(
                "UPDATE bots SET status=?,updated=? WHERE id=?",
                params![status, now, id],
            )?;
            identity::audit(db, &actor, "bot_status", &id)?;
            Ok(Reply::BotDetail(bot_detail(db, &id)?))
        })
        .await
    }

    pub async fn bot_delete(&self, actor: String, id: String) -> Result<Reply> {
        let data = {
            let id_for_tx = id.clone();
            let actor_for_tx = actor.clone();
            self.transaction(move |db| {
                load_bot(db, &id_for_tx)?;
                let data = data_dir(db)?;
                db.execute("UPDATE routines SET bot=NULL WHERE bot=?", [&id_for_tx])?;
                db.execute(
                    "UPDATE sessions SET archived=1 WHERE id IN (SELECT session FROM bot_sessions WHERE bot=?)",
                    [&id_for_tx],
                )?;
                db.execute("DELETE FROM bots WHERE id=?", [&id_for_tx])?;
                identity::audit(db, &actor_for_tx, "bot_delete", &id_for_tx)?;
                Ok(data)
            })
            .await?
        };
        remove_bot_directory(&data, &id);
        Ok(Reply::BotActionResult {
            ok: true,
            message: id,
        })
    }

    pub async fn bot_send(
        &self,
        actor: String,
        id: String,
        text: String,
        request_id: String,
        session: Option<String>,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            validate_request_id(&request_id)?;
            ensure!(!text.trim().is_empty(), "请输入任务内容");
            ensure!(
                text.trim().chars().count() <= MAX_SEND_CHARS,
                "任务内容不能超过 {MAX_SEND_CHARS} 个字符"
            );
            enqueue_bot_tx(db, &id, &text, "chat", session, &request_id)?;
            identity::audit(db, &actor, "bot_send", &id)?;
            Ok(Reply::BotTasks(bot_runs(db, &id)?))
        })
        .await
    }

    pub async fn bot_new_session(
        &self,
        id: String,
        title: String,
        project: Option<String>,
    ) -> Result<Reply> {
        let workspaces = self.clone();
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            let title = title.trim().to_string();
            validate_title(&title)?;
            let project = project
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            if let Some(project_id) = &project {
                ensure!(
                    bot.settings
                        .authorized_projects
                        .iter()
                        .any(|item| item == project_id),
                    "该项目未授权给此 Bot"
                );
                workspaces
                    .workspace_root_for(&bot.agent, Some(project_id))
                    .map_err(|_| anyhow::anyhow!("项目当前不可用或 Agent 不支持"))?;
            }
            let session = create(db, title, bot.agent.clone(), project, None)?;
            db.execute(
                "INSERT INTO bot_sessions(bot,session,kind,own_workspace) VALUES(?,?,'task',1)",
                params![id, session.id],
            )?;
            Ok(Reply::BotSessions(bot_sessions(db, &id)?))
        })
        .await
    }

    pub async fn bot_sessions_for(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            Ok(Reply::BotSessions(bot_sessions(db, &id)?))
        })
        .await
    }

    pub async fn bot_tasks(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            Ok(Reply::BotTasks(bot_runs(db, &id)?))
        })
        .await
    }

    pub async fn bot_memory_list(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            Ok(Reply::BotMemories(bot_memories(db, &id)?))
        })
        .await
    }

    pub async fn bot_memory_save(&self, id: String, key: String, body: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            let key = key.trim().to_string();
            ensure!(
                !key.is_empty() && key.chars().count() <= MAX_MEMORY_KEY_CHARS,
                "记忆键不能为空且不超过 {MAX_MEMORY_KEY_CHARS} 个字符"
            );
            ensure!(
                body.chars().count() <= MAX_MEMORY_BODY_CHARS,
                "记忆内容不能超过 {MAX_MEMORY_BODY_CHARS} 个字符"
            );
            let now = epoch_now(db)?;
            if let Some((memory_id, old_body, revision)) = db
                .query_row(
                    "SELECT id,body,revision FROM bot_memories WHERE bot=? AND key=?",
                    params![id, key],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?
            {
                db.execute(
                    "UPDATE bot_memories SET body=?,previous=?,revision=?,updated=? WHERE id=?",
                    params![body, old_body, revision + 1, now, memory_id],
                )?;
            } else {
                let memory_id = Uuid::new_v4().to_string();
                db.execute(
                    "INSERT INTO bot_memories(id,bot,key,body,previous,revision,updated)
                     VALUES(?,?,?,?,NULL,1,?)",
                    params![memory_id, id, key, body, now],
                )?;
            }
            Ok(Reply::BotMemories(bot_memories(db, &id)?))
        })
        .await
    }

    pub async fn bot_memory_remove(&self, id: String, memory_id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            let changed = db.execute(
                "DELETE FROM bot_memories WHERE id=? AND bot=?",
                params![memory_id, id],
            )?;
            ensure!(changed == 1, "记忆不存在");
            Ok(Reply::BotMemories(bot_memories(db, &id)?))
        })
        .await
    }

    pub async fn bot_memory_undo(&self, id: String, memory_id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            let (body, previous, revision): (String, Option<String>, i64) = db
                .query_row(
                    "SELECT body,previous,revision FROM bot_memories WHERE id=? AND bot=?",
                    params![memory_id, id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .context("记忆不存在")?;
            let previous = previous.context("没有可撤销的记忆版本")?;
            let now = epoch_now(db)?;
            db.execute(
                "UPDATE bot_memories SET body=?,previous=NULL,revision=?,updated=? WHERE id=?",
                params![previous, revision + 1, now, memory_id],
            )?;
            let _ = body;
            Ok(Reply::BotMemories(bot_memories(db, &id)?))
        })
        .await
    }

    pub async fn bot_files(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            let workspace = PathBuf::from(&bot.workspace);
            let items = if workspace.is_dir() {
                collect_workspace_files(&workspace)
            } else {
                Vec::new()
            };
            Ok(Reply::BotFiles(items))
        })
        .await
    }

    pub async fn bot_file_read(&self, id: String, path: String) -> Result<Reply> {
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            ensure!(!path.trim().is_empty(), "invalid file path");
            ensure!(!path.chars().any(char::is_control), "invalid file path");
            let relative = FsPath::new(&path);
            ensure!(
                !relative.is_absolute()
                    && relative
                        .components()
                        .all(|component| matches!(component, Component::Normal(_))),
                "invalid file path"
            );
            let workspace = PathBuf::from(&bot.workspace);
            let workspace_canon = std::fs::canonicalize(&workspace).context("Bot 工作区不存在")?;
            let target = workspace.join(relative);
            let meta = std::fs::symlink_metadata(&target).context("文件不存在")?;
            ensure!(
                !meta.file_type().is_symlink() && meta.is_file(),
                "只能读取普通文件"
            );
            ensure!(meta.len() <= 512 * 1024, "文件超过 512 KiB 预览上限");
            let target_canon = std::fs::canonicalize(&target)?;
            ensure!(
                target_canon.starts_with(&workspace_canon),
                "path outside workspace"
            );
            let bytes = std::fs::read(&target_canon)?;
            let text = String::from_utf8(bytes).context("文件不是 UTF-8 文本")?;
            Ok(Reply::BotActionResult {
                ok: true,
                message: text,
            })
        })
        .await
    }

    pub async fn bot_webhook(
        &self,
        actor: String,
        id: String,
        enabled: bool,
        rotate: bool,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            let mut bot = load_bot(db, &id)?;
            let now = epoch_now(db)?;
            if enabled {
                let key = format!(
                    "bhook_{}",
                    rand::random::<[u8; 24]>()
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>()
                );
                let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
                db.execute(
                    "INSERT INTO bot_webhooks(bot,hash,last_hook) VALUES(?,?,NULL)
                     ON CONFLICT(bot) DO UPDATE SET hash=excluded.hash,last_hook=NULL",
                    params![id, hash],
                )?;
                bot.settings.webhook_enabled = true;
                db.execute(
                    "UPDATE bots SET settings=?,updated=? WHERE id=?",
                    params![serialize_settings(&bot.settings)?, now, id],
                )?;
                identity::audit(
                    db,
                    &actor,
                    if rotate {
                        "bot_webhook_rotate"
                    } else {
                        "bot_webhook_enable"
                    },
                    &id,
                )?;
                Ok(Reply::BotWebhook {
                    bot: id,
                    key: Some(key),
                    enabled: true,
                })
            } else {
                db.execute("DELETE FROM bot_webhooks WHERE bot=?", [&id])?;
                bot.settings.webhook_enabled = false;
                db.execute(
                    "UPDATE bots SET settings=?,updated=? WHERE id=?",
                    params![serialize_settings(&bot.settings)?, now, id],
                )?;
                identity::audit(db, &actor, "bot_webhook_disable", &id)?;
                Ok(Reply::BotWebhook {
                    bot: id,
                    key: None,
                    enabled: false,
                })
            }
        })
        .await
    }

    pub async fn bot_hook(
        &self,
        key: String,
        request_id: String,
        text: Option<String>,
    ) -> Result<Reply> {
        self.transaction(move |db| {
            ensure!(
                key.len() == 54
                    && key.starts_with("bhook_")
                    && key[6..].bytes().all(|byte| byte.is_ascii_hexdigit()),
                "invalid bot webhook key"
            );
            validate_request_id(&request_id)?;
            let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
            let (bot_id, status, settings_raw, last_hook): (String, String, String, Option<i64>) =
                db.query_row(
                    "SELECT w.bot,b.status,b.settings,w.last_hook FROM bot_webhooks w
                     JOIN bots b ON b.id=w.bot WHERE w.hash=?",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .context("invalid bot webhook key")?;
            let settings = parse_settings(&settings_raw)?;
            ensure!(status == "active", "Bot 已暂停");
            ensure!(settings.webhook_enabled, "Webhook 未启用");
            ensure!(!settings.local_only, "该 Bot 仅本机可触发");

            if let Some((existing_bot, task)) = db
                .query_row(
                    "SELECT bot,task FROM bot_runs WHERE id=?",
                    [&request_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            {
                ensure!(existing_bot == bot_id, "request id conflict");
                return Ok(Reply::BotActionResult {
                    ok: true,
                    message: task,
                });
            }

            let now = epoch_now(db)?;
            if let Some(last) = last_hook
                && now - last < 60
            {
                bail!("bot hook rate limit");
            }
            let text = text
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| DEFAULT_WEBHOOK_TEXT.to_string());
            let (_, task, _) = enqueue_bot_tx(db, &bot_id, &text, "webhook", None, &request_id)?;
            db.execute(
                "UPDATE bot_webhooks SET last_hook=? WHERE bot=?",
                params![now, bot_id],
            )?;
            Ok(Reply::BotActionResult {
                ok: true,
                message: task,
            })
        })
        .await
    }

    pub async fn bot_export(&self, actor: String, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let bot = load_bot(db, &id)?;
            let now = epoch_now(db)?;
            let metadata = serde_json::json!({
                "id": bot.id,
                "name": bot.name,
                "alias": bot.alias,
                "avatar": bot.avatar,
                "agent": bot.agent,
                "model": bot.model,
                "workspace": bot.workspace,
                "status": bot.status,
                "settings": bot.settings,
                "created": bot.created,
                "updated": bot.updated,
                "exported_at": now,
            });
            let memories: Vec<serde_json::Value> = {
                let mut stmt = db.prepare(
                    "SELECT id,key,body,previous,revision,updated FROM bot_memories WHERE bot=? ORDER BY key",
                )?;
                let rows = stmt.query_map([&id], |r| {
                    Ok(serde_json::json!({
                        "id": r.get::<_, String>(0)?,
                        "key": r.get::<_, String>(1)?,
                        "body": r.get::<_, String>(2)?,
                        "previous": r.get::<_, Option<String>>(3)?,
                        "revision": r.get::<_, i64>(4)?,
                        "updated": r.get::<_, i64>(5)?,
                    }))
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let sessions: Vec<serde_json::Value> = {
                let mut stmt = db.prepare(
                    "SELECT bs.session,s.title,bs.kind,bs.created FROM bot_sessions bs
                     JOIN sessions s ON s.id=bs.session WHERE bs.bot=? ORDER BY bs.created, bs.session",
                )?;
                let rows = stmt.query_map([&id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })?;
                let mut out = Vec::new();
                for row in rows {
                    let (session_id, title, kind, created) = row?;
                    let mut tasks_stmt = db.prepare(
                        "SELECT id,prompt,output,state,error FROM tasks WHERE session=? AND rewound=0 ORDER BY seq",
                    )?;
                    let tasks = tasks_stmt
                        .query_map([&session_id], |r| {
                            Ok(serde_json::json!({
                                "id": r.get::<_, String>(0)?,
                                "prompt": r.get::<_, String>(1)?,
                                "output": r.get::<_, String>(2)?,
                                "state": r.get::<_, String>(3)?,
                                "error": r.get::<_, Option<String>>(4)?,
                            }))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    out.push(serde_json::json!({
                        "id": session_id,
                        "title": title,
                        "kind": kind,
                        "created": created,
                        "tasks": tasks,
                    }));
                }
                out
            };
            let mut entries: Vec<(String, Vec<u8>)> = vec![
                (
                    "bot.json".into(),
                    serde_json::to_vec_pretty(&metadata)?,
                ),
                ("ROLE.md".into(), bot.role_md.as_bytes().to_vec()),
                (
                    "memories.json".into(),
                    serde_json::to_vec_pretty(&memories)?,
                ),
                (
                    "sessions.json".into(),
                    serde_json::to_vec_pretty(&sessions)?,
                ),
            ];
            let workspace = PathBuf::from(&bot.workspace);
            if workspace.is_dir() {
                entries.extend(collect_export_files(&workspace));
            }
            let bytes = aster_artifact::zip_entries(&entries)?;
            let sha256 = format!("{:x}", Sha256::digest(&bytes));
            let filename = format!("bot-{}-{now}.zip", bot.alias);
            identity::audit(db, &actor, "bot_export", &id)?;
            Ok(Reply::BotExport {
                filename,
                base64: STANDARD.encode(&bytes),
                sha256,
            })
        })
        .await
    }

    pub async fn bot_audit(&self, id: String) -> Result<Reply> {
        self.transaction(move |db| {
            let _bot = load_bot(db, &id)?;
            let mut stmt = db.prepare(
                "SELECT action,target,created FROM audit
                 WHERE target LIKE ?1 OR (action LIKE 'bot_%' AND target LIKE ?2)
                 ORDER BY seq DESC LIMIT 50",
            )?;
            let items = stmt
                .query_map(params![format!("{id}%"), format!("%{id}%")], |r| {
                    Ok(BotAuditItem {
                        action: r.get(0)?,
                        target: r.get(1)?,
                        created: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Reply::BotAudit(items))
        })
        .await
    }

    pub async fn bot_maintenance_tick(&self) -> Result<()> {
        let expired = self
            .transaction(|db| {
                let now = epoch_now(db)?;
                let mut stmt = db.prepare(
                    "SELECT r.task,r.bot,coalesce((SELECT min(e.created) FROM events e WHERE e.task=r.task),r.created),b.settings
                     FROM bot_runs r JOIN bots b ON b.id=r.bot JOIN tasks t ON t.id=r.task
                     WHERE t.state IN ('queued','running')",
                )?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut expired = Vec::new();
                for (task, bot, start, settings_raw) in rows {
                    let Ok(settings) = parse_settings(&settings_raw) else {
                        continue;
                    };
                    if settings.session_time_limit_secs == 0 {
                        continue;
                    }
                    if now - start >= i64::from(settings.session_time_limit_secs)
                        && mark_timeout(&format!("{bot}:{task}"))
                    {
                        expired.push((task, bot));
                    }
                }
                Ok(expired)
            })
            .await?;
        for (task, bot) in expired {
            let _ = self.call(Call::Cancel { id: task.clone() }).await;
            let _ = self
                .log("bot".into(), "bot_task_timeout", format!("{bot}:{task}"))
                .await;
        }

        self.transaction(|db| {
            let mut stmt = db.prepare(
                "SELECT r.bot,r.session,r.task,coalesce(t.state,'unknown'),coalesce(t.error,''),b.settings
                 FROM bot_runs r JOIN bots b ON b.id=r.bot LEFT JOIN tasks t ON t.id=r.task",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (bot, session, task, state, error, settings_raw) in rows {
                let Ok(settings) = parse_settings(&settings_raw) else {
                    continue;
                };
                match state.as_str() {
                    "completed" if settings.notify_done => {
                        let key = format!("{bot}:{task}:done");
                        if mark_notified(&key) {
                            emit(db, &session, Some(&task), "TaskCompleted", "")?;
                        }
                    }
                    "failed" | "interrupted" | "cancelled" if settings.notify_failed => {
                        let key = format!("{bot}:{task}:failed");
                        if mark_notified(&key) {
                            emit(
                                db,
                                &session,
                                Some(&task),
                                "TaskFailed",
                                if error.is_empty() { &state } else { &error },
                            )?;
                        }
                    }
                    "running" if settings.notify_waiting => {
                        if let Some((approval_id, kind, details)) = db
                            .query_row(
                                "SELECT id,kind,details FROM approvals WHERE task=? AND state='pending'
                                 ORDER BY created DESC LIMIT 1",
                                [&task],
                                |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, String>(2)?,
                                    ))
                                },
                            )
                            .optional()?
                        {
                            let key = format!("{bot}:{task}:waiting:approval:{approval_id}");
                            if mark_notified(&key) {
                                let text = serde_json::json!({
                                    "id": approval_id,
                                    "kind": kind,
                                    "details": details,
                                });
                                emit(
                                    db,
                                    &session,
                                    Some(&task),
                                    "PermissionRequested",
                                    &text.to_string(),
                                )?;
                            }
                        } else if let Some(question_id) = db
                            .query_row(
                                "SELECT id FROM task_questions WHERE task=? AND state='pending' LIMIT 1",
                                [&task],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()?
                        {
                            let key = format!("{bot}:{task}:waiting:question:{question_id}");
                            if mark_notified(&key) {
                                emit(
                                    db,
                                    &session,
                                    Some(&task),
                                    "AgentQuestion",
                                    &question_id,
                                )?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aster_protocol::{BotAction, BotSettings, Call, ExtensionAction as Op, Reply, Skill};

    async fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).unwrap();
        (dir, store)
    }

    async fn create_bot(store: &Store, name: &str, agent: &str) -> BotDetail {
        let Reply::BotDetail(detail) = store
            .bot_create(
                "admin".into(),
                name.into(),
                "你是测试角色，请如实回答。".into(),
                agent.into(),
                None,
                None,
                None,
            )
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        detail
    }

    async fn save_settings(store: &Store, id: &str, settings: BotSettings) {
        let Reply::BotDetail(detail) = store
            .bot_save_settings("admin".into(), id.into(), settings)
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        let _ = detail;
    }

    #[tokio::test]
    async fn create_makes_private_workspace_and_role_file() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "Code Reviewer", "echo").await;
        assert_eq!(detail.bot.name, "Code Reviewer");
        assert_eq!(detail.bot.alias, "code-reviewer");
        assert_eq!(detail.bot.status, "active");
        assert!(!detail.settings.primary_host.is_empty());
        let workspace = PathBuf::from(&detail.bot.workspace);
        assert!(workspace.is_dir());
        assert!(workspace.join("ROLE.md").is_file());
        assert!(
            std::fs::read_to_string(workspace.join("ROLE.md"))
                .unwrap()
                .contains("测试角色")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&workspace).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let Reply::BotSessions(sessions) =
            store.bot_sessions_for(detail.bot.id.clone()).await.unwrap()
        else {
            panic!("expected BotSessions")
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].kind, "main");

        // A Chinese-only name still gets a stable ASCII alias.
        let chinese = create_bot(&store, "研究员", "echo").await;
        assert!(chinese.bot.alias.starts_with("bot-"));
        assert_eq!(chinese.bot.alias.len(), 12);

        let Reply::Bots(items) = store.bot_list().await.unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 2);
    }

    #[tokio::test]
    async fn create_options_bind_handle_summary_grants_and_ssh_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let default_root = dir.path().join("default");
        let north = dir.path().join("north");
        let south = dir.path().join("south");
        for path in [&default_root, &north, &south] {
            std::fs::create_dir_all(path).unwrap();
        }
        let store = Store::open(&dir.path().join("db"))
            .unwrap()
            .with_projects(
                std::collections::BTreeMap::from([("echo".into(), default_root.clone())]),
                std::collections::BTreeMap::from([
                    (
                        "north".into(),
                        crate::ProjectConfig {
                            title: Some("North".into()),
                            cwd: north.clone(),
                            agents: vec!["echo".into()],
                        },
                    ),
                    (
                        "south".into(),
                        crate::ProjectConfig {
                            title: Some("South".into()),
                            cwd: south,
                            agents: vec!["echo".into()],
                        },
                    ),
                ]),
            )
            .await
            .unwrap();
        let Reply::BotDetail(detail) = store
            .bot_create(
                "admin".into(),
                "审查员".into(),
                "# 职责\n你负责代码审查，给出证据。不要直接修改。".into(),
                "echo".into(),
                Some("review-model".into()),
                Some("🦉".into()),
                Some(BotCreateOptions {
                    handle: Some(" @Review_Bot ".into()),
                    reasoning_effort: Some("high".into()),
                    authorized_projects: vec!["north".into(), "north".into()],
                    ssh_host: "example.internal".into(),
                    ssh_user: "dev".into(),
                    ssh_port: 2222,
                    ..Default::default()
                }),
            )
            .await
            .unwrap()
        else {
            panic!("BotDetail")
        };
        assert_eq!(detail.bot.alias, "review_bot");
        assert_eq!(detail.bot.avatar, "🦉");
        assert_eq!(detail.settings.description, "你负责代码审查，给出证据。");
        assert_eq!(detail.settings.authorized_projects, vec!["north"]);
        assert_eq!(detail.settings.reasoning_effort.as_deref(), Some("high"));

        for (handle, projects) in [
            (Some("review_bot".into()), Vec::new()),
            (Some("bad handle".into()), Vec::new()),
            (Some("other-handle".into()), vec!["ghost".into()]),
        ] {
            let result = store
                .bot_create(
                    "admin".into(),
                    format!("另一个-{handle:?}"),
                    "职责".into(),
                    "echo".into(),
                    None,
                    None,
                    Some(BotCreateOptions {
                        handle,
                        authorized_projects: projects,
                        ..Default::default()
                    }),
                )
                .await;
            assert!(result.is_err(), "invalid create options must fail");
        }

        let Reply::BotSessions(sessions) =
            store.bot_sessions_for(detail.bot.id.clone()).await.unwrap()
        else {
            panic!("BotSessions")
        };
        let main_id = sessions
            .iter()
            .find(|s| s.kind == "main")
            .unwrap()
            .session
            .clone();
        assert_eq!(
            store
                .bot_workspace_for_session(main_id)
                .await
                .unwrap()
                .as_deref(),
            Some(
                PathBuf::from(&detail.bot.workspace)
                    .canonicalize()
                    .unwrap()
                    .as_path()
            )
        );

        assert!(
            store
                .bot_new_session(
                    detail.bot.id.clone(),
                    "未授权项目".into(),
                    Some("south".into())
                )
                .await
                .is_err()
        );
        let Reply::BotSessions(with_project) = store
            .bot_new_session(
                detail.bot.id.clone(),
                "North 工作".into(),
                Some("north".into()),
            )
            .await
            .unwrap()
        else {
            panic!("BotSessions")
        };
        let north_session_id = with_project
            .iter()
            .find(|s| s.kind == "task")
            .unwrap()
            .session
            .clone();
        let north_session = store.workspace(north_session_id.clone()).await.unwrap();
        assert_eq!(north_session.project.as_deref(), Some("north"));
        assert!(
            store
                .bot_workspace_for_session(north_session_id)
                .await
                .unwrap()
                .is_none(),
            "project-backed Bot sessions keep their project root"
        );

        let mut bad_settings = detail.settings.clone();
        bad_settings.authorized_projects.push("south".into());
        bad_settings.authorized_projects.push("missing".into());
        assert!(
            store
                .bot_save_settings("admin".into(), detail.bot.id.clone(), bad_settings)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .bot_settings(detail.bot.id.clone())
                .await
                .unwrap()
                .authorized_projects,
            vec!["north"]
        );

        store
            .bot_send(
                "admin".into(),
                detail.bot.id.clone(),
                "检查 SSH 目标".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap();
        let prompt: String = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT prompt FROM tasks ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert!(prompt.contains("dev@example.internal"), "{prompt}");
        assert!(prompt.contains("-p 2222"), "{prompt}");
        assert!(
            prompt.contains(&north.to_string_lossy().to_string()),
            "{prompt}"
        );
    }

    #[tokio::test]
    async fn custom_bot_workspace_lifecycle_and_safety() {
        let (data_dir, store) = store().await;
        let custom_root = tempfile::tempdir().unwrap();
        let custom_a = custom_root.path().join("a");
        std::fs::create_dir_all(&custom_a).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&custom_a, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let canonical_a = custom_a.canonicalize().unwrap();
        let Reply::BotDetail(created) = store
            .bot_create(
                "admin".into(),
                "目录助手".into(),
                "你负责自定义目录".into(),
                "echo".into(),
                None,
                None,
                Some(BotCreateOptions {
                    workspace_path: Some(canonical_a.to_string_lossy().into_owned()),
                    ..Default::default()
                }),
            )
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        let id = created.bot.id.clone();
        assert_eq!(PathBuf::from(&created.bot.workspace), canonical_a);
        assert_eq!(
            created.settings.workspace_path.as_deref(),
            canonical_a.to_str()
        );
        assert_eq!(
            std::fs::read_to_string(canonical_a.join("ROLE.md")).unwrap(),
            "你负责自定义目录"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&canonical_a)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o777,
                0o755,
                "existing custom dir permissions preserved"
            );
        }
        std::fs::write(canonical_a.join("keep.txt"), b"user data").unwrap();

        let Reply::BotSessions(sessions) = store.bot_sessions_for(id.clone()).await.unwrap() else {
            panic!("expected BotSessions")
        };
        let main_session = sessions
            .iter()
            .find(|session| session.kind == "main")
            .unwrap()
            .session
            .clone();
        assert_eq!(
            store
                .bot_workspace_for_session(main_session.clone())
                .await
                .unwrap()
                .as_deref(),
            Some(canonical_a.as_path())
        );

        let other = create_bot(&store, "另一个 Bot", "echo").await;
        let foreign_dir = custom_root.path().join("foreign-role");
        std::fs::create_dir_all(&foreign_dir).unwrap();
        std::fs::write(foreign_dir.join("ROLE.md"), "别人的职责").unwrap();
        let fs_root = canonical_a.ancestors().last().unwrap().to_path_buf();
        for invalid in [
            PathBuf::from("relative-workspace"),
            fs_root,
            data_dir.path().to_path_buf(),
            PathBuf::from(&other.bot.workspace),
            foreign_dir.clone(),
        ] {
            let mut settings = created.settings.clone();
            settings.workspace_path = Some(invalid.to_string_lossy().into_owned());
            assert!(
                store
                    .bot_save_settings("admin".into(), id.clone(), settings)
                    .await
                    .is_err(),
                "expected rejection for {}",
                invalid.display()
            );
        }
        assert_eq!(
            std::fs::read_to_string(foreign_dir.join("ROLE.md")).unwrap(),
            "别人的职责"
        );

        // Running/queued tasks pin the workspace until they finish.
        store
            .bot_send(
                "admin".into(),
                id.clone(),
                "先做一件事".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap();
        let custom_b = custom_root.path().join("b");
        let mut to_b = created.settings.clone();
        to_b.workspace_path = Some(custom_b.to_string_lossy().into_owned());
        assert!(
            store
                .bot_save_settings("admin".into(), id.clone(), to_b.clone())
                .await
                .is_err(),
            "cannot switch workspace while a task is queued"
        );
        assert_eq!(
            store.bot_settings(id.clone()).await.unwrap().workspace_path,
            created.settings.workspace_path
        );

        let tx_id = id.clone();
        let tx_session = main_session.clone();
        store
            .transaction(move |db| {
                db.execute("UPDATE tasks SET state='completed'", [])?;
                let task_id: String = db.query_row(
                    "SELECT task FROM bot_runs WHERE bot=?1 LIMIT 1",
                    [&tx_id],
                    |row| row.get(0),
                )?;
                db.execute(
                    "INSERT INTO native_sessions(session,adapter,external_id,last_task)
                     VALUES(?1,'pi','native-in-old-dir',?2)",
                    params![tx_session, task_id],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let Reply::BotDetail(at_b) = store
            .bot_save_settings("admin".into(), id.clone(), to_b)
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        let canonical_b = custom_b.canonicalize().unwrap();
        assert_eq!(PathBuf::from(&at_b.bot.workspace), canonical_b);
        assert!(canonical_b.join("ROLE.md").is_file());
        assert_eq!(
            store
                .bot_workspace_for_session(main_session.clone())
                .await
                .unwrap()
                .as_deref(),
            Some(canonical_b.as_path())
        );
        let bindings: i64 = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM native_sessions WHERE session=?1",
                    [main_session],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            bindings, 0,
            "native cwd-bound sessions reset on workspace change"
        );

        // Switching back to a previously used custom directory and then Auto keeps user files.
        let mut back_a = at_b.settings.clone();
        back_a.workspace_path = Some(canonical_a.to_string_lossy().into_owned());
        assert!(
            store
                .bot_save_settings("admin".into(), id.clone(), back_a)
                .await
                .is_ok()
        );
        let mut auto = created.settings.clone();
        auto.workspace_path = None;
        let Reply::BotDetail(at_auto) = store
            .bot_save_settings("admin".into(), id.clone(), auto)
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        assert_eq!(at_auto.settings.workspace_path, None);
        let managed_home = PathBuf::from(&at_auto.bot.workspace)
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(managed_home.starts_with(data_dir.path().join("bots")));

        let mut use_a_again = at_auto.settings.clone();
        use_a_again.workspace_path = Some(canonical_a.to_string_lossy().into_owned());
        let Reply::BotDetail(final_detail) = store
            .bot_save_settings("admin".into(), id.clone(), use_a_again)
            .await
            .unwrap()
        else {
            panic!("expected BotDetail")
        };
        assert_eq!(PathBuf::from(&final_detail.bot.workspace), canonical_a);

        store.bot_delete("admin".into(), id).await.unwrap();
        assert!(canonical_a.join("keep.txt").is_file());
        assert!(canonical_a.join("ROLE.md").is_file());
        assert!(!managed_home.exists(), "managed bot home still cleaned up");
    }

    #[tokio::test]
    async fn oversized_bot_context_never_crowds_out_task_text() {
        let (_dir, store) = store().await;
        let big_role = "界".repeat(20_000);
        let Reply::BotDetail(detail) = store
            .bot_create(
                "admin".into(),
                "大上下文".into(),
                big_role,
                "echo".into(),
                None,
                None,
                None,
            )
            .await
            .unwrap()
        else {
            panic!("BotDetail")
        };
        let mut settings = detail.settings.clone();
        let mut skill_names = Vec::new();
        for index in 0..8 {
            let name = format!("big-skill-{index}");
            let skill = Skill {
                name: name.clone(),
                version: 1,
                description: "压力测试".into(),
                instructions: "技".repeat(2_000),
            };
            skill_names.push(name.clone());
            store
                .transaction(move |db| {
                    db.execute(
                        "INSERT INTO skills(name,version,manifest,source) VALUES(?1,1,?2,'local')",
                        params![name, serde_json::to_string(&skill)?],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        settings.skill_names = skill_names;
        save_settings(&store, &detail.bot.id, settings).await;
        for index in 0..20 {
            store
                .bot_memory_save(
                    detail.bot.id.clone(),
                    format!("memory-{index:02}"),
                    "忆".repeat(500),
                )
                .await
                .unwrap();
        }

        let Reply::BotTasks(runs) = store
            .bot_send(
                "admin".into(),
                detail.bot.id.clone(),
                "必须保留的任务标记XYZ".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap()
        else {
            panic!("BotTasks")
        };
        let session_id = runs[0].session.clone();
        let Reply::History(tasks) = store
            .call(Call::History {
                session: session_id,
            })
            .await
            .unwrap()
        else {
            panic!("History")
        };
        let prompt = &tasks.last().unwrap().prompt;
        assert!(
            prompt.len() <= MAX_PROMPT_BYTES,
            "prompt bytes {}",
            prompt.len()
        );
        assert!(prompt.ends_with("必须保留的任务标记XYZ"));
    }

    #[tokio::test]
    async fn restricted_bots_are_hidden_from_non_local_list_projection() {
        let (_dir, store) = store().await;
        let open = create_bot(&store, "公开 Bot", "echo").await;
        let private = create_bot(&store, "私密 Bot", "echo").await;
        let local = create_bot(&store, "仅本机 Bot", "echo").await;
        let mut private_settings = private.settings.clone();
        private_settings.private_bot = true;
        save_settings(&store, &private.bot.id, private_settings).await;
        let mut local_settings = local.settings.clone();
        local_settings.local_only = true;
        save_settings(&store, &local.bot.id, local_settings).await;

        let Reply::Bots(all) = store.bot_list().await.unwrap() else {
            panic!("Bots")
        };
        assert_eq!(all.len(), 3);
        let Reply::Bots(visible) = store.bot_list_visible(false).await.unwrap() else {
            panic!("Bots")
        };
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, open.bot.id);
    }

    #[tokio::test]
    async fn legacy_bot_sessions_keep_existing_cwd_binding_after_migration() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "新旧混合", "pi").await;
        let bot_id = detail.bot.id.clone();
        let legacy_session = store
            .transaction(move |db| {
                // A link written before v27 gets the column's default (0).
                let session = crate::create(db, "旧 Bot 会话".into(), "pi".into(), None, None)?;
                db.execute(
                    "INSERT INTO bot_sessions(bot,session,kind) VALUES(?1,?2,'main')",
                    params![bot_id, session.id],
                )?;
                Ok(session.id)
            })
            .await
            .unwrap();
        assert!(
            store
                .bot_workspace_for_session(legacy_session)
                .await
                .unwrap()
                .is_none(),
            "pre-upgrade links default to own_workspace=0 and keep legacy cwd"
        );
    }

    #[tokio::test]
    async fn send_injects_role_memories_skills_and_records_run() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "研究员", "echo").await;
        let id = detail.bot.id.clone();
        store
            .bot_memory_save(id.clone(), "偏好".into(), "记忆内容ABC".into())
            .await
            .unwrap();
        let skill = Skill {
            name: "review".into(),
            version: 1,
            description: "审查".into(),
            instructions: "技能指引XYZ".into(),
        };
        store
            .transaction(move |db| {
                db.execute(
                    "INSERT INTO skills(name,version,manifest,source) VALUES('review',1,?,'local')",
                    params![serde_json::to_string(&skill)?],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let mut settings = detail.settings.clone();
        settings.skill_names = vec!["review".into()];
        settings.mcp_servers = vec!["files".into()];
        save_settings(&store, &id, settings).await;

        let request_id = Uuid::new_v4().to_string();
        let Reply::BotTasks(runs) = store
            .bot_send(
                "admin".into(),
                id.clone(),
                "任务内容XYZ".into(),
                request_id.clone(),
                None,
            )
            .await
            .unwrap()
        else {
            panic!("expected BotTasks")
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, request_id);
        assert_eq!(runs[0].source, "chat");
        let Reply::History(tasks) = store
            .call(Call::History {
                session: runs[0].session.clone(),
            })
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(tasks.len(), 1);
        let prompt = &tasks[0].prompt;
        assert!(prompt.contains("测试角色"), "{prompt}");
        assert!(prompt.contains("记忆内容ABC"), "{prompt}");
        assert!(prompt.contains("技能指引XYZ"), "{prompt}");
        assert!(prompt.contains("files"), "{prompt}");
        assert!(prompt.contains("任务内容XYZ"), "{prompt}");

        // Replaying the same request id returns the existing run and does not duplicate.
        let Reply::BotTasks(replayed) = store
            .bot_send("admin".into(), id, "任务内容XYZ".into(), request_id, None)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].task, runs[0].task);
    }

    #[tokio::test]
    async fn paused_concurrency_and_daily_limits_are_enforced() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "限额测试", "echo").await;
        let id = detail.bot.id.clone();
        let mut settings = detail.settings.clone();
        settings.max_concurrent = 1;
        settings.max_daily = 10;
        save_settings(&store, &id, settings).await;
        store
            .bot_send(
                "admin".into(),
                id.clone(),
                "第一个任务".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap();
        let error = store
            .bot_send(
                "admin".into(),
                id.clone(),
                "第二个任务".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("同时在做上限"), "{error}");

        store
            .bot_set_status("admin".into(), id.clone(), true)
            .await
            .unwrap();
        let paused = create_bot(&store, "暂停测试", "echo").await;
        store
            .bot_set_status("admin".into(), paused.bot.id.clone(), true)
            .await
            .unwrap();
        let error = store
            .bot_send(
                "admin".into(),
                paused.bot.id.clone(),
                "暂停时发送".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("暂停"), "{error}");

        let daily = create_bot(&store, "每日测试", "echo").await;
        let mut settings = daily.settings.clone();
        settings.max_concurrent = 10;
        settings.max_daily = 1;
        save_settings(&store, &daily.bot.id, settings).await;
        store
            .bot_send(
                "admin".into(),
                daily.bot.id.clone(),
                "今天第一个".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap();
        let error = store
            .bot_send(
                "admin".into(),
                daily.bot.id.clone(),
                "今天第二个".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("每日任务上限"), "{error}");
    }

    #[tokio::test]
    async fn cross_bot_session_and_primary_host_mismatch_are_rejected() {
        let (_dir, store) = store().await;
        let first = create_bot(&store, "一号", "echo").await;
        let second = create_bot(&store, "二号", "echo").await;
        let Reply::BotSessions(sessions) = store
            .bot_new_session(second.bot.id.clone(), "二号任务".into(), None)
            .await
            .unwrap()
        else {
            panic!()
        };
        let foreign = sessions
            .iter()
            .find(|item| item.kind == "task")
            .unwrap()
            .session
            .clone();
        let error = store
            .bot_send(
                "admin".into(),
                first.bot.id.clone(),
                "借用别人会话".into(),
                Uuid::new_v4().to_string(),
                Some(foreign),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("不属于"), "{error}");

        let mut settings = first.settings.clone();
        settings.primary_host = "definitely-another-host".into();
        save_settings(&store, &first.bot.id, settings).await;
        let error = store
            .bot_send(
                "admin".into(),
                first.bot.id.clone(),
                "跨机任务".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("主电脑"), "{error}");
    }

    #[tokio::test]
    async fn memory_overwrite_undo_and_remove_round_trip() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "记忆测试", "echo").await;
        let id = detail.bot.id.clone();
        let Reply::BotMemories(items) = store
            .bot_memory_save(id.clone(), "key".into(), "第一版".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].body, "第一版");
        assert_eq!(items[0].revision, 1);
        assert!(!items[0].can_undo);
        let memory_id = items[0].id.clone();
        let Reply::BotMemories(items) = store
            .bot_memory_save(id.clone(), "key".into(), "第二版".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(items[0].body, "第二版");
        assert_eq!(items[0].revision, 2);
        assert!(items[0].can_undo);
        let Reply::BotMemories(items) = store
            .bot_memory_undo(id.clone(), memory_id.clone())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(items[0].body, "第一版");
        assert_eq!(items[0].revision, 3);
        assert!(!items[0].can_undo);
        let Reply::BotMemories(items) = store.bot_memory_remove(id, memory_id).await.unwrap()
        else {
            panic!()
        };
        assert!(items.is_empty());
    }

    #[tokio::test]
    async fn workspace_files_read_and_escape_rejection() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "文件测试", "echo").await;
        let id = detail.bot.id.clone();
        let workspace = PathBuf::from(&detail.bot.workspace);
        std::fs::create_dir_all(workspace.join("notes")).unwrap();
        std::fs::write(workspace.join("notes/a.txt"), "hello workspace").unwrap();
        let Reply::BotFiles(items) = store.bot_files(id.clone()).await.unwrap() else {
            panic!()
        };
        assert!(
            items
                .iter()
                .any(|item| item.path == "notes/a.txt" && !item.is_dir)
        );
        assert!(items.iter().any(|item| item.path == "notes" && item.is_dir));
        let Reply::BotActionResult { ok, message } = store
            .bot_file_read(id.clone(), "notes/a.txt".into())
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(ok);
        assert_eq!(message, "hello workspace");
        assert!(
            store
                .bot_file_read(id.clone(), "../escape".into())
                .await
                .is_err()
        );
        assert!(store.bot_file_read(id, "/etc/passwd".into()).await.is_err());
    }

    #[tokio::test]
    async fn trigger_for_routine_creates_real_bot_task() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "定时角色", "echo").await;
        let id = detail.bot.id.clone();
        let id_for_tx = id.clone();
        let (session, task) = store
            .transaction(move |db| {
                trigger_for_routine(db, &id_for_tx, "fallback-session", "例行任务ABC")
            })
            .await
            .unwrap();
        assert_ne!(session, "fallback-session");
        let Reply::BotTasks(runs) = store.bot_tasks(id.clone()).await.unwrap() else {
            panic!()
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].source, "routine");
        assert_eq!(runs[0].task, task);
        let Reply::History(tasks) = store.call(Call::History { session }).await.unwrap() else {
            panic!()
        };
        assert_eq!(tasks[0].id, task);
        assert!(tasks[0].prompt.contains("例行任务ABC"));
        assert!(tasks[0].prompt.contains("测试角色"));
    }

    #[tokio::test]
    async fn export_zip_contains_metadata_memories_sessions_and_workspace() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "导出测试", "echo").await;
        let id = detail.bot.id.clone();
        let workspace = PathBuf::from(&detail.bot.workspace);
        std::fs::write(workspace.join("notes.txt"), "workspace payload").unwrap();
        store
            .bot_memory_save(id.clone(), "偏好".into(), "记忆导出".into())
            .await
            .unwrap();
        store
            .bot_send(
                "admin".into(),
                id.clone(),
                "导出任务".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap();
        let Reply::BotExport {
            filename,
            base64,
            sha256,
        } = store.bot_export("admin".into(), id.clone()).await.unwrap()
        else {
            panic!("expected BotExport")
        };
        assert!(filename.starts_with("bot-"));
        assert!(filename.ends_with(".zip"));
        let bytes = STANDARD.decode(&base64).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&bytes)), sha256);
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(&bytes);
        for name in [
            "bot.json",
            "ROLE.md",
            "memories.json",
            "sessions.json",
            "workspace/notes.txt",
        ] {
            assert!(text.contains(name), "missing zip member {name}");
        }
        let Reply::BotAudit(audit) = store.bot_audit(id).await.unwrap() else {
            panic!()
        };
        assert!(audit.iter().any(|item| item.action == "bot_export"));
    }

    #[tokio::test]
    async fn webhook_enable_rotate_rate_limit_and_idempotency() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "Webhook 测试", "echo").await;
        let id = detail.bot.id.clone();
        let Reply::BotWebhook { bot, key, enabled } = store
            .bot_webhook("admin".into(), id.clone(), true, false)
            .await
            .unwrap()
        else {
            panic!("expected BotWebhook")
        };
        assert_eq!(bot, id);
        assert!(enabled);
        let key = key.unwrap();
        assert!(key.starts_with("bhook_"));
        assert_eq!(key.len(), 54);
        let Reply::BotActionResult { ok, message: task } = store
            .bot_hook(key.clone(), "req-1".into(), Some("来自 webhook".into()))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(ok);
        let Reply::BotActionResult {
            message: replay, ..
        } = store
            .bot_hook(key.clone(), "req-1".into(), Some("来自 webhook".into()))
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(replay, task);
        let error = store
            .bot_hook(key.clone(), "req-2".into(), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("rate limit"), "{error}");
        assert!(
            store
                .bot_hook("bhook_".to_string() + &"0".repeat(48), "req-3".into(), None)
                .await
                .is_err()
        );
        let Reply::BotWebhook {
            key: rotated,
            enabled: true,
            ..
        } = store
            .bot_webhook("admin".into(), id.clone(), true, true)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert_ne!(rotated.unwrap(), key);
        let Reply::BotWebhook {
            key: none,
            enabled: false,
            ..
        } = store
            .bot_webhook("admin".into(), id.clone(), false, false)
            .await
            .unwrap()
        else {
            panic!()
        };
        assert!(none.is_none());
        assert!(store.bot_hook(key, "req-4".into(), None).await.is_err());
    }

    #[tokio::test]
    async fn delete_unbinds_routines_archives_sessions_and_removes_workspace() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "删除测试", "echo").await;
        let id = detail.bot.id.clone();
        let workspace = PathBuf::from(&detail.bot.workspace);
        let Reply::BotSessions(sessions) = store.bot_sessions_for(id.clone()).await.unwrap() else {
            panic!()
        };
        let session = sessions[0].session.clone();
        let routine_id = Uuid::new_v4().to_string();
        store
            .transaction({
                let id = id.clone();
                let session = session.clone();
                let routine_id = routine_id.clone();
                move |db| {
                    db.execute(
                        "INSERT INTO routines(id,name,session,prompt,seconds,bot) VALUES(?,?,?,?,60,?)",
                        params![routine_id, "绑定任务", session, "prompt", id],
                    )?;
                    Ok(())
                }
            })
            .await
            .unwrap();
        let Reply::BotActionResult { ok, message } =
            store.bot_delete("admin".into(), id.clone()).await.unwrap()
        else {
            panic!()
        };
        assert!(ok);
        assert_eq!(message, id);
        let Reply::Bots(items) = store.bot_list().await.unwrap() else {
            panic!()
        };
        assert!(items.is_empty());
        assert!(!workspace.exists());
        assert!(store.bot_memory_list(id.clone()).await.is_err());
        let bound: Option<String> = store
            .transaction(move |db| {
                Ok(
                    db.query_row("SELECT bot FROM routines WHERE id=?", [routine_id], |r| {
                        r.get::<_, Option<String>>(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert!(bound.is_none());
        let archived: bool = store
            .transaction(move |db| {
                Ok(
                    db.query_row("SELECT archived FROM sessions WHERE id=?", [session], |r| {
                        r.get::<_, bool>(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert!(archived);
    }

    #[tokio::test]
    async fn maintenance_tick_times_out_bot_tasks_and_notifies_inbox() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "巡检测试", "echo").await;
        let id = detail.bot.id.clone();
        let mut settings = detail.settings.clone();
        settings.session_time_limit_secs = 30;
        settings.notify_done = true;
        save_settings(&store, &id, settings).await;
        let Reply::BotTasks(runs) = store
            .bot_send(
                "admin".into(),
                id.clone(),
                "慢任务".into(),
                Uuid::new_v4().to_string(),
                None,
            )
            .await
            .unwrap()
        else {
            panic!()
        };
        let task_id = runs[0].task.clone();
        let session = runs[0].session.clone();
        store
            .transaction({
                let task_id = task_id.clone();
                move |db| {
                    db.execute("UPDATE tasks SET state='running' WHERE id=?", [&task_id])?;
                    db.execute(
                        "UPDATE events SET created=created-120 WHERE task=?",
                        [&task_id],
                    )?;
                    Ok(())
                }
            })
            .await
            .unwrap();
        store.bot_maintenance_tick().await.unwrap();
        let state = store
            .transaction({
                let task_id = task_id.clone();
                move |db| {
                    Ok(
                        db.query_row("SELECT state FROM tasks WHERE id=?", [task_id], |r| {
                            r.get::<_, String>(0)
                        })?,
                    )
                }
            })
            .await
            .unwrap();
        assert_eq!(state, "cancelling");
        let Reply::BotAudit(audit) = store.bot_audit(id.clone()).await.unwrap() else {
            panic!()
        };
        assert!(audit.iter().any(|item| item.action == "bot_task_timeout"));

        // Complete the task and verify the notification switch writes an inbox notice once.
        store
            .transaction({
                let task_id = task_id.clone();
                move |db| {
                    db.execute("UPDATE tasks SET state='completed' WHERE id=?", [task_id])?;
                    Ok(())
                }
            })
            .await
            .unwrap();
        store.bot_maintenance_tick().await.unwrap();
        store.bot_maintenance_tick().await.unwrap();
        let count: i64 = store
            .transaction(move |db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM events WHERE session=? AND task=? AND kind='TaskCompleted'",
                    params![session, task_id],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert!(count >= 1);
    }

    #[tokio::test]
    async fn routine_trigger_rejects_paused_bot_and_routine_schedule_bridge_compiles() {
        let (_dir, store) = store().await;
        let detail = create_bot(&store, "暂停触发", "echo").await;
        let id = detail.bot.id.clone();
        store
            .bot_set_status("admin".into(), id.clone(), true)
            .await
            .unwrap();
        let id_for_tx = id.clone();
        let error = store
            .transaction(move |db| trigger_for_routine(db, &id_for_tx, "fallback", "不应运行"))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("暂停"), "{error}");
        // Keep the Op import exercised so the routine protocol bridge stays checked.
        let action = Op::Routines;
        assert!(matches!(action, Op::Routines));
        let _ = BotAction::List;
    }
}
