use super::files;
use anyhow::{Context, Result, bail, ensure};
use aster_protocol::{GitChange as Change, Reply, WorkspaceAction as Op};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const PUSH_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct ConfigEntry {
    key: String,
    value: String,
}

#[derive(Clone)]
struct Inspection {
    root: PathBuf,
    fingerprint: String,
    risks: BTreeSet<String>,
    entries: Vec<ConfigEntry>,
    overrides: BTreeSet<(String, String)>,
}

impl Inspection {
    fn review(&self) -> serde_json::Value {
        json!({"fingerprint": self.fingerprint, "risks": self.risks})
    }
}

fn regular_file(path: &Path) -> Result<std::fs::Metadata> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "Git repository reference must be a regular file"
    );
    Ok(metadata)
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.as_os_str().to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn real_directory(path: &Path) -> Result<PathBuf> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Git repository directory must not be a symbolic link"
    );
    Ok(strip_verbatim(path.canonicalize()?))
}

fn path_reference(path: &Path, prefix: &str) -> Result<PathBuf> {
    ensure!(
        regular_file(path)?.len() <= 16 * 1024,
        "Git path reference is too large"
    );
    let mut text = String::new();
    File::open(path)?
        .take(16 * 1024 + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() <= 16 * 1024 && !text.contains('\0'),
        "invalid Git path reference"
    );
    let value = text
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(prefix)
        .context("invalid Git path reference")?;
    ensure!(!value.is_empty(), "missing Git path reference");
    Ok(path
        .parent()
        .context("missing Git path parent")?
        .join(value))
}

/// Resolve only a real repository root or a fully registered linked worktree.
/// In particular, never follow a `.git` symlink or a bare `gitdir` pointer into
/// another checkout whose configuration was not reviewed.
fn repository_root(root: &Path) -> Result<PathBuf> {
    ensure!(root.is_absolute(), "Git repository root must be absolute");
    let root = real_directory(root)?;
    let dot = root.join(".git");
    let metadata = dot
        .symlink_metadata()
        .context("workspace must be the repository root")?;
    ensure!(
        !metadata.file_type().is_symlink(),
        "symbolic link .git is not allowed"
    );
    if metadata.is_dir() {
        let admin = real_directory(&dot)?;
        ensure!(
            !admin.join("commondir").try_exists()?,
            "invalid repository common directory"
        );
        return Ok(root);
    }
    ensure!(metadata.is_file(), "invalid .git repository reference");
    let admin = real_directory(&path_reference(&dot, "gitdir: ")?)?;
    let common = real_directory(&path_reference(&admin.join("commondir"), "")?)?;
    ensure!(
        admin.parent() == Some(common.join("worktrees").as_path()),
        "Git directory is not a registered linked worktree"
    );
    let back = path_reference(&admin.join("gitdir"), "")?.canonicalize()?;
    ensure!(
        back == dot.canonicalize()?,
        "linked worktree back-pointer changed"
    );
    Ok(root)
}

fn git_command(root: &Path) -> Result<Command> {
    let root = repository_root(root)?;
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_IMPLICIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_EXEC_PATH")
        .env_remove("GIT_SSH")
        .env_remove("GIT_SSH_COMMAND")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env_remove("GIT_PROXY_COMMAND")
        .env_remove("GIT_EDITOR")
        .env_remove("GIT_SEQUENCE_EDITOR")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_AUTHOR_DATE")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL")
        .env_remove("GIT_COMMITTER_DATE")
        .env_remove("EMAIL")
        .env("GIT_SSH", "ssh")
        .env("GIT_SSH_COMMAND", "ssh")
        .env("GIT_EDITOR", ":")
        .env("GIT_SEQUENCE_EDITOR", ":")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env_remove("GIT_TRACE")
        .env_remove("GIT_TRACE_CURL")
        .env_remove("GIT_TRACE_CURL_NO_DATA")
        .env_remove("GIT_TRACE_PACKET")
        .env_remove("GIT_TRACE_PACKFILE")
        .env_remove("GIT_TRACE_SETUP")
        .env_remove("GIT_TRACE_PERFORMANCE")
        .env_remove("GIT_TRACE_SHALLOW")
        .env_remove("GIT_TRACE2")
        .env_remove("GIT_TRACE2_EVENT")
        .env_remove("GIT_TRACE2_PERF")
        .env_remove("GIT_CURL_VERBOSE")
        .args(["--no-optional-locks", "--no-pager", "--literal-pathspecs"]);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_CONFIG_KEY_")
            || key.to_string_lossy().starts_with("GIT_CONFIG_VALUE_")
        {
            command.env_remove(key);
        }
    }
    Ok(command)
}

/// Ordinary commands and `git remote` can still read the live local config
/// when `GIT_CONFIG` or `GIT_CONFIG_COUNT` is set. A shadow admin directory
/// with a materialized effective config keeps later filesystem edits out of
/// the child process while objects, refs and the index remain live.
struct FrozenRepository {
    temporary: PathBuf,
    live_head: PathBuf,
    shadow_head: PathBuf,
    original_head: Vec<u8>,
    live_worktree: PathBuf,
    shadow_worktree: PathBuf,
    live_common: PathBuf,
}

impl Drop for FrozenRepository {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temporary);
    }
}

fn link_admin_entry(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, destination)?;
    #[cfg(windows)]
    if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, destination)?;
    } else {
        std::os::windows::fs::symlink_file(source, destination)?;
    }
    Ok(())
}

fn mirror_admin(source: &Path, destination: &Path) -> Result<Vec<u8>> {
    let mut head = None;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "config" || name == "config.worktree" || name == "commondir" {
            continue;
        }
        let target = destination.join(&name);
        if name == "HEAD" {
            regular_file(&entry.path())?;
            head = Some(std::fs::read(entry.path())?);
            std::fs::write(target, head.as_deref().unwrap_or_default())?;
        } else {
            link_admin_entry(&entry.path(), &target)?;
        }
    }
    let index = source.join("index");
    let shadow_index = destination.join("index");
    if shadow_index.symlink_metadata().is_err() {
        link_admin_entry(&index, &shadow_index)?;
    }
    head.context("Git repository is missing HEAD")
}

impl FrozenRepository {
    fn new(root: &Path) -> Result<Self> {
        let root = repository_root(root)?;
        let dot = root.join(".git");
        let admin = if dot.is_dir() {
            dot
        } else {
            path_reference(&dot, "gitdir: ")?.canonicalize()?
        };
        let common = if admin.join("commondir").try_exists()? {
            path_reference(&admin.join("commondir"), "")?.canonicalize()?
        } else {
            admin.clone()
        };
        // Git resolves symlinks in worktree paths, so canonicalize TMPDIR as well
        // (macOS /var -> /private/var) before matching shadow paths in worktree lists.
        let temporary = strip_verbatim(std::env::temp_dir().canonicalize()?)
            .join(format!("aster-git-frozen-{}", uuid::Uuid::new_v4()));
        let shadow_common = temporary.join("common");
        std::fs::create_dir_all(&shadow_common)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o700))?;
        }
        let linked = admin != common;
        let shadow_admin = if linked {
            temporary.join("admin")
        } else {
            shadow_common.clone()
        };
        if linked {
            std::fs::create_dir(&shadow_admin)?;
            mirror_admin(&common, &shadow_common)?;
            let common = shadow_common
                .to_str()
                .context("non-UTF-8 frozen Git common directory")?;
            std::fs::write(shadow_admin.join("commondir"), format!("{common}\n"))?;
        }
        let original_head = mirror_admin(&admin, &shadow_admin)?;
        std::fs::write(shadow_common.join("config"), [])?;
        std::fs::write(temporary.join("empty"), [])?;
        if linked {
            std::fs::write(shadow_admin.join("config.worktree"), [])?;
        }
        Ok(Self {
            live_head: admin.join("HEAD"),
            shadow_head: shadow_admin.join("HEAD"),
            original_head,
            live_worktree: common
                .parent()
                .context("Git common directory has no worktree parent")?
                .to_path_buf(),
            shadow_worktree: shadow_common,
            live_common: common,
            temporary,
        })
    }

    fn empty_config(&self) -> PathBuf {
        self.temporary.join("empty")
    }

    fn git_dir(&self) -> PathBuf {
        if self.shadow_head.starts_with(self.temporary.join("admin")) {
            self.temporary.join("admin")
        } else {
            self.temporary.join("common")
        }
    }

    fn ensure_live_worktrees(&self) -> Result<()> {
        let live = self.live_common.join("worktrees");
        std::fs::create_dir_all(&live)?;
        let shadow = self.shadow_worktree.join("worktrees");
        if shadow.symlink_metadata().is_err() {
            link_admin_entry(&live, &shadow)?;
        }
        Ok(())
    }

    fn normalize_added_worktree(&self, worktree: &Path) -> Result<()> {
        let dot = worktree.join(".git");
        let shadow_admin = path_reference(&dot, "gitdir: ")
            .context("read added worktree .git")?
            .canonicalize()
            .context("resolve added worktree admin directory")?;
        let name = shadow_admin
            .file_name()
            .context("added worktree has no administrative name")?;
        ensure!(
            shadow_admin.parent() == Some(self.live_common.join("worktrees").as_path()),
            "added worktree escaped the live administrative directory"
        );
        let live_admin = self.live_common.join("worktrees").join(name);
        real_directory(&live_admin).context("validate live worktree admin directory")?;
        let admin_text = live_admin
            .to_str()
            .context("non-UTF-8 live worktree admin directory")?;
        let dot_text = dot.to_str().context("non-UTF-8 live worktree .git path")?;
        std::fs::write(&dot, format!("gitdir: {admin_text}\n"))
            .context("write live worktree .git pointer")?;
        std::fs::write(live_admin.join("commondir"), "../..\n")
            .context("write live worktree commondir")?;
        std::fs::write(live_admin.join("gitdir"), format!("{dot_text}\n"))
            .context("write live worktree back-pointer")?;
        Ok(())
    }

    fn normalize_worktree_list(&self, output: Vec<u8>) -> Result<Vec<u8>> {
        #[cfg(windows)]
        let normalized = {
            // Git porcelain paths use forward slashes without verbatim prefixes.
            let text = String::from_utf8(output).context("invalid worktree list encoding")?;
            let shadow = self.shadow_worktree.to_string_lossy().replace('\\', "/");
            let live = self.live_worktree.to_string_lossy().replace('\\', "/");
            text.replace(&shadow, &live).into_bytes()
        };
        #[cfg(not(windows))]
        let normalized = {
            let shadow = self.shadow_worktree.as_os_str().as_encoded_bytes();
            let live = self.live_worktree.as_os_str().as_encoded_bytes();
            let mut bytes = Vec::with_capacity(output.len());
            let mut rest = output.as_slice();
            while let Some(at) = rest
                .windows(shadow.len())
                .position(|window| window == shadow)
            {
                bytes.extend_from_slice(&rest[..at]);
                bytes.extend_from_slice(live);
                rest = &rest[at + shadow.len()..];
            }
            bytes.extend_from_slice(rest);
            bytes
        };
        ensure!(
            normalized.len() <= 4 * 1024 * 1024,
            "Git output exceeds 4 MiB"
        );
        Ok(normalized)
    }

    fn finish(&self) -> Result<()> {
        let current = std::fs::read(&self.shadow_head)?;
        if current == self.original_head {
            return Ok(());
        }
        let lock = self.live_head.with_file_name("HEAD.lock");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)?;
        let result = (|| -> Result<()> {
            ensure!(
                std::fs::read(&self.live_head)? == self.original_head,
                "repository HEAD changed during frozen Git command"
            );
            use std::io::Write;
            file.write_all(&current)?;
            file.sync_all()?;
            std::fs::rename(&lock, &self.live_head)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(lock);
        }
        result
    }
}

fn frozen_entries(
    inspection: &Inspection,
    extra: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    let entries = inspection
        .entries
        .iter()
        .map(|entry| (entry.key.clone(), entry.value.clone()))
        .chain(safety_entries())
        .chain(inspection.overrides.iter().cloned())
        .chain(extra.iter().cloned())
        .collect::<Vec<_>>();
    ensure!(entries.len() <= 4096, "too many frozen Git config entries");
    let bytes = entries.iter().try_fold(0usize, |total, (key, value)| {
        total
            .checked_add(key.len() + value.len())
            .context("frozen Git config size overflow")
    });
    ensure!(bytes? <= 512 * 1024, "frozen Git config exceeds 512 KiB");
    Ok(entries)
}

fn quoted_value(value: &str) -> Result<String> {
    let mut quoted = String::new();
    for character in value.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\u{8}' => quoted.push_str("\\b"),
            character if character.is_control() => {
                bail!("unsupported control character in Git config value")
            }
            character => quoted.push(character),
        }
    }
    Ok(quoted)
}

fn serialize_config(entries: &[(String, String)]) -> Result<String> {
    let mut text = String::new();
    for (key, value) in entries {
        let (section, rest) = key
            .split_once('.')
            .context("invalid frozen Git config key")?;
        let value = quoted_value(value)?;
        if let Some((subsection, name)) = rest.rsplit_once('.') {
            ensure!(
                !subsection.is_empty(),
                "invalid empty Git config subsection"
            );
            let mut escaped = String::new();
            for character in subsection.chars() {
                match character {
                    '\\' => escaped.push_str("\\\\"),
                    '"' => escaped.push_str("\\\""),
                    character if character.is_control() => {
                        bail!("unsupported control character in Git config subsection")
                    }
                    character => escaped.push(character),
                }
            }
            text.push_str(&format!(
                "[{section} \"{escaped}\"]\n{name} = \"{value}\"\n"
            ));
        } else {
            text.push_str(&format!("[{section}]\n{rest} = \"{value}\"\n"));
        }
    }
    Ok(text)
}

fn frozen_command(
    inspection: &Inspection,
    extra: &[(String, String)],
) -> Result<(Command, FrozenRepository)> {
    let frozen = FrozenRepository::new(&inspection.root)?;
    let entries = frozen_entries(inspection, extra)?;
    let config = serialize_config(&entries)?;
    std::fs::write(frozen.temporary.join("common/config"), config)?;
    let mut command = git_command(&inspection.root)?;
    command
        .env("GIT_DIR", frozen.git_dir())
        .env("GIT_WORK_TREE", &inspection.root)
        .env("GIT_CONFIG_GLOBAL", frozen.empty_config())
        .env("GIT_CONFIG_SYSTEM", frozen.empty_config())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "0");
    Ok((command, frozen))
}

fn safety_entries() -> Vec<(String, String)> {
    [
        ("core.fsmonitor", "false"),
        ("core.hooksPath", "/dev/null"),
        ("core.sshCommand", "ssh"),
        ("core.gitProxy", ""),
        ("core.alternateRefsCommand", ""),
        ("core.askPass", ""),
        ("core.pager", "cat"),
        ("core.editor", ":"),
        ("sequence.editor", ":"),
        ("diff.external", ""),
        ("credential.helper", ""),
        ("commit.gpgSign", "false"),
        ("tag.gpgSign", "false"),
        ("log.showSignature", "false"),
        ("gpg.ssh.defaultKeyCommand", ""),
        ("gc.recentObjectsHook", ""),
        ("uploadpack.packObjectsHook", ""),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect()
}

async fn output_inner(
    mut command: Command,
    frozen: Option<FrozenRepository>,
    normalize_worktree_list: bool,
    added_worktree: Option<PathBuf>,
) -> Result<Vec<u8>> {
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().context("missing git stdout")?;
    let output = timeout(Duration::from_secs(15), async {
        let mut output = Vec::new();
        const LIMIT: u64 = 4 * 1024 * 1024;
        stdout.take(LIMIT + 1).read_to_end(&mut output).await?;
        ensure!(output.len() as u64 <= LIMIT, "Git output exceeds 4 MiB");
        ensure!(child.wait().await?.success(), "Git command failed");
        Ok(output)
    })
    .await??;
    if let Some(frozen) = frozen {
        if let Some(worktree) = added_worktree {
            frozen.normalize_added_worktree(&worktree)?;
        }
        frozen.finish()?;
        if normalize_worktree_list {
            return frozen.normalize_worktree_list(output);
        }
    }
    Ok(output)
}

async fn output(command: Command) -> Result<Vec<u8>> {
    output_inner(command, None, false, None).await
}

/// Fetch all remotes without terminal or GUI credential prompts. Non-repositories are skipped.
pub(super) async fn fetch_remotes(root: &Path) -> Result<()> {
    if !root.join(".git").exists() {
        return Ok(());
    }
    let mut command = match git_command(root) {
        Ok(command) => command,
        Err(_) => return Ok(()),
    };
    command
        .args(["fetch", "--all", "--prune", "--quiet"])
        .stdout(Stdio::null())
        .env("GCM_INTERACTIVE", "Never");
    let status = timeout(Duration::from_secs(60), command.status()).await??;
    ensure!(status.success(), "git fetch failed");
    Ok(())
}

/// True when the workspace is a Git repository with at least one commit.
pub(super) async fn has_commit(root: &Path) -> bool {
    if !root.join(".git").exists() {
        return false;
    }
    let Ok(mut command) = git_command(root) else {
        return false;
    };
    command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    matches!(timeout(Duration::from_secs(10), command.output()).await, Ok(Ok(out)) if out.status.success())
}

fn middle_name<'a>(key: &'a str, section: &str) -> Option<&'a str> {
    key.strip_prefix(section)?
        .strip_suffix(key.rsplit_once('.')?.1)
        .and_then(|name| name.strip_suffix('.'))
        .filter(|name| !name.is_empty())
}

fn risky_key(key: &str) -> bool {
    const EXACT: &[&str] = &[
        "core.fsmonitor",
        "core.hookspath",
        "core.sshcommand",
        "core.pager",
        "core.editor",
        "core.askpass",
        "core.gitproxy",
        "core.alternaterefscommand",
        "sequence.editor",
        "diff.external",
        "credential.helper",
        "gpg.program",
        "gpg.ssh.defaultkeycommand",
        "gc.recentobjectshook",
        "uploadpack.packobjectshook",
        "protocol.allow",
    ];
    const WILDCARDS: &[&str] = &[
        "credential.*.helper",
        "gpg.*.program",
        "hook.*.command",
        "filter.*.clean",
        "filter.*.smudge",
        "filter.*.process",
        "diff.*.textconv",
        "diff.*.command",
        "merge.*.driver",
        "remote.*.uploadpack",
        "remote.*.receivepack",
        "remote.*.vcs",
        "protocol.*.allow",
    ];
    EXACT.contains(&key)
        || WILDCARDS.iter().any(|pattern| {
            let (section, last) = pattern.split_once(".*.").unwrap();
            middle_name(key, &format!("{section}."))
                .is_some_and(|_| key.ends_with(&format!(".{last}")))
        })
}

fn config_override(overrides: &mut BTreeSet<(String, String)>, key: &str) {
    let lower = key.to_ascii_lowercase();
    for (section, settings) in [
        (
            "filter.",
            &[".clean=", ".smudge=", ".process=", ".required=false"][..],
        ),
        ("diff.", &[".textconv=", ".command="][..]),
        ("merge.", &[".driver="][..]),
        ("credential.", &[".helper="][..]),
        (
            "remote.",
            &[
                ".uploadpack=git-upload-pack",
                ".receivepack=git-receive-pack",
            ][..],
        ),
        ("hook.", &[".command=", ".enabled=false"][..]),
        ("gpg.", &[".program=false"][..]),
    ] {
        if let Some(name) = middle_name(key, section) {
            let original = &key[section.len()..section.len() + name.len()];
            for setting in settings {
                let (key, value) = setting
                    .split_once('=')
                    .expect("Git override must contain a value separator");
                overrides.insert((format!("{section}{original}{key}"), value.to_owned()));
            }
        }
    }
    if lower == "core.fsmonitor" {
        overrides.insert(("core.fsmonitor".into(), "false".into()));
    }
}

fn read_source(hasher: &mut Sha256, path: &Path) -> Result<()> {
    ensure!(
        regular_file(path)?.len() <= 1024 * 1024,
        "Git config source exceeds 1 MiB"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "Git config source exceeds 1 MiB"
    );
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
    Ok(())
}

fn hook_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('.')
}

#[cfg(unix)]
fn executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_metadata: &std::fs::Metadata) -> bool {
    true
}

fn hooks(
    root: &Path,
    common: &Path,
    configured: Option<&str>,
    hasher: &mut Sha256,
    risks: &mut BTreeSet<String>,
) -> Result<()> {
    let (directory, label) = match configured.filter(|path| !path.is_empty()) {
        Some(path) if path.starts_with("~/") => (
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .context("HOME is unavailable")?
                .join(&path[2..]),
            path.trim_end_matches('/').to_owned(),
        ),
        Some(path) => (root.join(path), path.trim_end_matches('/').to_owned()),
        None => (common.join("hooks"), "hooks".into()),
    };
    if !directory.try_exists()? {
        return Ok(());
    }
    ensure!(
        real_directory(&directory).is_ok(),
        "Git hooks directory must be a real directory"
    );
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if hook_name(&name) {
            entries.push((name, entry.path()));
        }
    }
    entries.sort();
    ensure!(entries.len() <= 256, "too many Git hooks");
    for (name, path) in entries {
        let metadata = regular_file(&path)?;
        hasher.update(name.as_bytes());
        hasher.update([0]);
        read_source(hasher, &path)?;
        if executable(&metadata) {
            risks.insert(format!("{label}/{name}"));
        }
    }
    Ok(())
}

async fn inspect(root: &Path) -> Result<Inspection> {
    let command = git_command(root)?;
    inspect_command(root, command).await
}

async fn inspect_command(root: &Path, mut command: Command) -> Result<Inspection> {
    let root = repository_root(root)?;
    command.args([
        "config",
        "--list",
        "--show-scope",
        "--show-origin",
        "--includes",
        "-z",
    ]);
    let bytes = output(command)
        .await
        .context("could not inspect Git repository configuration")?;
    let mut fields = bytes.split(|byte| *byte == 0);
    let mut hasher = Sha256::new();
    let mut risks = BTreeSet::new();
    let mut entries = Vec::new();
    let mut overrides = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut configured_hooks = None;
    while let (Some(scope), Some(origin), Some(entry)) =
        (fields.next(), fields.next(), fields.next())
    {
        if scope.is_empty() && origin.is_empty() && entry.is_empty() {
            break;
        }
        ensure!(!entry.is_empty(), "invalid Git config output");
        if scope == b"command" {
            continue;
        }
        hasher.update(scope);
        hasher.update(origin);
        hasher.update(entry);
        hasher.update([0]);
        let split = entry
            .iter()
            .position(|byte| *byte == b'\n')
            .context("valueless Git config entries are not supported")?;
        let key = std::str::from_utf8(&entry[..split])?.to_owned();
        let value = std::str::from_utf8(&entry[split + 1..])?.to_owned();
        let lower = key.to_ascii_lowercase();
        config_override(&mut overrides, &key);
        let own = scope == b"local" || scope == b"worktree";
        if own {
            if risky_key(&lower) {
                risks.insert(lower.clone());
            }
            if lower == "core.hookspath" {
                configured_hooks = Some(value.clone());
            }
            if let Some(path) = origin.strip_prefix(b"file:") {
                let path = std::str::from_utf8(path)?;
                sources.insert(root.join(path));
            }
        }
        let include = lower == "include.path"
            || (lower.starts_with("includeif.") && lower.ends_with(".path"));
        if !include {
            entries.push(ConfigEntry { key, value });
        }
    }
    let dot = root.join(".git");
    let admin = if dot.is_dir() {
        dot
    } else {
        path_reference(&dot, "gitdir: ")?.canonicalize()?
    };
    let common = if admin.join("commondir").try_exists()? {
        path_reference(&admin.join("commondir"), "")?.canonicalize()?
    } else {
        admin.clone()
    };
    sources.insert(common.join("config"));
    if admin.join("config.worktree").try_exists()? {
        sources.insert(admin.join("config.worktree"));
    }
    ensure!(sources.len() <= 128, "too many Git config sources");
    for source in sources {
        hasher.update(source.to_string_lossy().as_bytes());
        hasher.update([0]);
        read_source(&mut hasher, &source)?;
    }
    hooks(
        &root,
        &common,
        configured_hooks.as_deref(),
        &mut hasher,
        &mut risks,
    )?;
    Ok(Inspection {
        root,
        fingerprint: format!("{:x}", hasher.finalize()),
        risks,
        entries,
        overrides,
    })
}

async fn run_inspected(inspection: &Inspection, args: &[&str]) -> Result<Vec<u8>> {
    let (mut command, frozen) = frozen_command(inspection, &[])?;
    let added_worktree = if args.starts_with(&["worktree", "add"]) {
        frozen.ensure_live_worktrees()?;
        Some(PathBuf::from(
            args.get(5).context("missing worktree add destination")?,
        ))
    } else {
        None
    };
    command.args(args);
    let normalize = args.starts_with(&["worktree", "list"]);
    output_inner(command, Some(frozen), normalize, added_worktree).await
}

pub(super) async fn run_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let inspection = inspect(root).await?;
    run_inspected(&inspection, args).await
}

async fn run(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run_bytes(root, args).await?).into_owned())
}

async fn run_reviewed(inspection: &Inspection, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&run_inspected(inspection, args).await?).into_owned())
}

pub async fn read(root: PathBuf, action: Op) -> Result<Reply> {
    let (action, observed) = match action {
        Op::ObserveGit { view, revision } => (view.action(), Some(revision)),
        action => (action, None),
    };
    match action {
        Op::GitHistoryPage { before } => return history_page(&root, before.as_deref()).await,
        Op::GitCommitDetail { commit } => return commit_detail(&root, &commit).await,
        Op::GitCommitFileDiff { commit, path } => {
            return commit_file_diff(&root, &commit, &path).await;
        }
        _ => (),
    }
    let args: &[&str] = match action {
        Op::GitStatus => &["status", "--short", "--branch", "--ignore-submodules=all"],
        Op::GitBranches => &["branch", "--list", "--no-color"],
        Op::GitLog => &[
            "log",
            "-80",
            "--pretty=format:%h  %ad  %an  %s",
            "--date=short",
            "--no-color",
        ],
        Op::Worktrees => &["worktree", "list", "--porcelain"],
        Op::GitDiff { staged: true } => &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--cached",
            "--",
        ],
        Op::GitDiff { staged: false } => &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=all",
            "--",
        ],
        _ => bail!("invalid Git operation"),
    };
    let text = run(&root, args).await?;
    if let Some(previous) = observed {
        let revision = format!("{:x}", Sha256::digest(text.as_bytes()));
        let text = (previous.as_ref() != Some(&revision)).then_some(text);
        Ok(Reply::GitSnapshot { revision, text })
    } else {
        Ok(Reply::Text(text))
    }
}

fn commit_id(id: &str, object_format: &str) -> Result<()> {
    let expected = match object_format {
        "sha1" => 40,
        "sha256" => 64,
        _ => bail!("unsupported Git object format"),
    };
    ensure!(
        id.len() == expected && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid commit id"
    );
    Ok(())
}

async fn validate_commit(root: &Path, id: &str) -> Result<()> {
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    commit_id(id, format.trim())?;
    run(root, &["merge-base", "--is-ancestor", id, "HEAD"]).await?;
    Ok(())
}

#[derive(serde::Serialize)]
struct CommitRow {
    id: String,
    date: String,
    author: String,
    subject: String,
}

async fn history_page(root: &Path, before: Option<&str>) -> Result<Reply> {
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    let start = if let Some(before) = before {
        commit_id(before, format.trim())?;
        validate_commit(root, before).await?;
        match run(root, &["rev-parse", "--verify", &format!("{before}^1")]).await {
            Ok(parent) => Some(parent.trim().to_owned()),
            Err(_) => {
                return Ok(Reply::Text(
                    json!({ "commits": [], "next": null }).to_string(),
                ));
            }
        }
    } else {
        None
    };
    let mut args = vec![
        "log",
        "--first-parent",
        "--format=%H%x1f%aI%x1f%<(80,trunc)%an%x1f%<(240,trunc)%s",
        "-n",
        "51",
    ];
    if let Some(start) = &start {
        args.push(start);
    }
    let output = run(root, &args).await?;
    ensure!(
        output.len() <= 512 * 1024,
        "Git history page exceeds 512 KiB"
    );
    let mut commits: Vec<CommitRow> = output
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\x1f');
            Some(CommitRow {
                id: fields.next()?.to_owned(),
                date: fields.next()?.to_owned(),
                author: fields.next()?.trim_end().to_owned(),
                subject: fields.next()?.trim_end().to_owned(),
            })
        })
        .collect();
    ensure!(commits.len() <= 51, "Git returned too many history entries");
    let next = if commits.len() > 50 {
        commits.truncate(50);
        commits.last().map(|commit| commit.id.clone())
    } else {
        None
    };
    Ok(Reply::Text(
        json!({ "commits": commits, "next": next }).to_string(),
    ))
}

async fn changed_paths(root: &Path, commit: &str) -> Result<Vec<String>> {
    let bytes = run_bytes(
        root,
        &[
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--name-only",
            "-r",
            "-z",
            "--no-renames",
            commit,
        ],
    )
    .await?;
    let paths: Vec<_> = bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    ensure!(paths.len() <= 2000, "commit has too many files to preview");
    Ok(paths)
}

async fn commit_detail(root: &Path, commit: &str) -> Result<Reply> {
    validate_commit(root, commit).await?;
    let bytes = run_bytes(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--root",
            "--format=fuller",
            "--stat",
            commit,
            "--",
        ],
    )
    .await?;
    ensure!(bytes.len() <= 1024 * 1024, "commit detail exceeds 1 MiB");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let files = changed_paths(root, commit).await?;
    Ok(Reply::Text(
        json!({ "id": commit, "text": text, "files": files }).to_string(),
    ))
}

fn valid_changed_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

async fn commit_file_diff(root: &Path, commit: &str, path: &str) -> Result<Reply> {
    validate_commit(root, commit).await?;
    ensure!(valid_changed_path(path), "invalid commit file path");
    let files = changed_paths(root, commit).await?;
    ensure!(
        files.iter().any(|changed| changed == path),
        "file is not part of this commit"
    );
    let bytes = run_bytes(
        root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--root",
            "--format=",
            commit,
            "--",
            path,
        ],
    )
    .await?;
    ensure!(bytes.len() <= 1024 * 1024, "file diff exceeds 1 MiB");
    Ok(Reply::Text(String::from_utf8_lossy(&bytes).into_owned()))
}

pub struct Prepared {
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
    push: Option<PushTarget>,
    pub details: String,
}

fn branch_name(branch: &str) -> Result<()> {
    ensure!(
        !branch.is_empty()
            && branch.len() <= 80
            && !branch.starts_with(['-', '.'])
            && !branch.contains("..")
            && !branch.ends_with(['.', ' '])
            && !branch.ends_with(".lock")
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "invalid branch"
    );
    Ok(())
}
fn location(worktrees: Option<&Path>, branch: &str) -> Result<PathBuf> {
    branch_name(branch)?;
    let base = worktrees.context("worktree management disabled")?;
    ensure!(
        base.is_absolute() && base.is_dir(),
        "missing worktree directory"
    );
    let path = base.join(branch);
    ensure!(!path.is_symlink(), "symbolic link worktree");
    Ok(path)
}

fn template_branch_name(branch: &str) -> Result<()> {
    ensure!(
        !branch.is_empty()
            && branch.len() <= 120
            && !branch.starts_with(['-', '.', '/'])
            && !branch.ends_with(['/', '.', '-'])
            && !branch.contains("..")
            && !branch.ends_with(".lock")
            && branch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-./".contains(&b)),
        "invalid branch"
    );
    Ok(())
}

pub(super) async fn branch_names(root: &Path) -> Result<Vec<String>> {
    let output = run(
        root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .await?;
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

pub(super) async fn add_worktree(
    root: &Path,
    base: &Path,
    dir_name: &str,
    branch: &str,
) -> Result<PathBuf> {
    template_branch_name(branch)?;
    ensure!(
        !dir_name.is_empty()
            && !dir_name.contains(['/', '\\'])
            && !dir_name.starts_with('-')
            && !dir_name.chars().any(char::is_control),
        "invalid worktree name"
    );
    ensure!(
        base.is_absolute() && base.is_dir(),
        "missing worktree directory"
    );
    let path = base.join(dir_name);
    ensure!(
        !path.exists() && !path.is_symlink(),
        "worktree directory already exists"
    );
    let path_text = path.to_str().context("expected UTF-8 worktree path")?;
    run(
        root,
        &["worktree", "add", "-b", branch, "--", path_text, "HEAD"],
    )
    .await?;
    Ok(path)
}

pub(super) fn removal_path(change: &Change, worktrees: Option<&Path>) -> Result<Option<PathBuf>> {
    match change {
        Change::RemoveWorktree { branch } => Ok(Some(location(worktrees, branch)?)),
        _ => Ok(None),
    }
}

#[derive(Clone)]
struct PushTarget {
    head: String,
    branch: String,
    remote: String,
    upstream_ref: String,
    push_url_sha256: String,
}

fn remote_name(remote: &str) -> Result<()> {
    ensure!(
        !remote.is_empty()
            && remote.len() <= 100
            && !remote.starts_with(['-', '.'])
            && !remote.ends_with('.')
            && !remote.ends_with(".lock")
            && !remote.contains("..")
            && remote
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        "invalid Git remote name"
    );
    Ok(())
}

fn push_url(url: &str) -> Result<()> {
    ensure!(
        !url.is_empty() && !url.chars().any(char::is_control),
        "invalid push URL"
    );
    let scheme = url.find("://").map(|index| &url[..index]).or_else(|| {
        let index = url.find("::")?;
        let scheme = &url[..index];
        (scheme
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)))
        .then_some(scheme)
    });
    if let Some(scheme) = scheme {
        ensure!(
            matches!(
                scheme.to_ascii_lowercase().as_str(),
                "file" | "git" | "http" | "https" | "ssh"
            ),
            "unsupported push URL protocol"
        );
    }
    Ok(())
}

async fn resolve_push(root: &Path) -> Result<PushTarget> {
    let branch = run(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .map_err(|_| anyhow::anyhow!("cannot push from a detached HEAD"))?;
    let branch = branch.trim().to_owned();
    ensure!(!branch.is_empty(), "cannot push from a detached HEAD");
    let format = run(root, &["rev-parse", "--show-object-format"]).await?;
    let head = run(root, &["rev-parse", "--verify", "HEAD"])
        .await
        .map_err(|_| anyhow::anyhow!("no commit to push"))?;
    let head = head.trim().to_owned();
    commit_id(&head, format.trim())?;
    let remote = run(
        root,
        &["config", "--get", &format!("branch.{branch}.remote")],
    )
    .await
    .map_err(|_| anyhow::anyhow!("current branch has no upstream"))?;
    let remote = remote.trim().to_owned();
    ensure!(!remote.is_empty(), "current branch has no upstream");
    remote_name(&remote)?;
    let upstream_ref = run(
        root,
        &["config", "--get", &format!("branch.{branch}.merge")],
    )
    .await
    .map_err(|_| anyhow::anyhow!("current branch has no upstream"))?;
    let upstream_ref = upstream_ref.trim().to_owned();
    ensure!(
        upstream_ref.starts_with("refs/heads/"),
        "unsupported upstream ref"
    );
    run(root, &["check-ref-format", &upstream_ref]).await?;
    let urls = run_bytes(root, &["remote", "get-url", "--push", "--all", &remote])
        .await
        .map_err(|_| anyhow::anyhow!("upstream remote has no push URL"))?;
    let urls = std::str::from_utf8(&urls).map_err(|_| anyhow::anyhow!("invalid push URL"))?;
    let mut urls = urls.lines();
    let url = urls
        .next()
        .ok_or_else(|| anyhow::anyhow!("upstream remote has no push URL"))?;
    ensure!(
        urls.next().is_none(),
        "multiple push URLs are not supported"
    );
    push_url(url)?;
    Ok(PushTarget {
        head,
        branch,
        remote,
        upstream_ref,
        push_url_sha256: format!("{:x}", Sha256::digest(url.as_bytes())),
    })
}

async fn execute_push(inspection: &Inspection, target: &PushTarget) -> Result<()> {
    let mirror = format!("remote.{}.mirror", target.remote);
    let refspec = format!("{}:{}", target.head, target.upstream_ref);
    let extra = [
        (mirror, "false".to_owned()),
        ("core.askPass".to_owned(), String::new()),
    ];
    let (mut command, frozen) = frozen_command(inspection, &extra)?;
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .args([
            "push",
            "--no-verify",
            "--no-force",
            "--no-follow-tags",
            "--no-tags",
            "--no-mirror",
            "--no-prune",
            "--no-signed",
            "--no-progress",
            "--recurse-submodules=no",
            "--receive-pack=git-receive-pack",
            "--",
            &target.remote,
            &refspec,
        ]);
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            // A new session gives git and its ssh/curl helpers one process
            // group to kill together and detaches any controlling terminal,
            // so OpenSSH fails instead of waiting for an interactive prompt.
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let pid = child.id();
    match timeout(PUSH_TIMEOUT, child.wait()).await {
        Ok(status) => {
            ensure!(status?.success(), "Git push failed");
            frozen.finish()?;
            Ok(())
        }
        Err(_) => {
            #[cfg(unix)]
            if let Some(pid) = pid {
                unsafe {
                    libc::killpg(pid as i32, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!("Git 推送超时，请核对远端分支是否已更新")
        }
    }
}

struct Snapshot {
    details: String,
    push: Option<PushTarget>,
    inspection: Inspection,
}

async fn snapshot(root: &Path, change: &Change, worktrees: Option<&Path>) -> Result<Snapshot> {
    let inspection = inspect(root).await?;
    let status = run(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--ignore-submodules=all",
        ],
    )
    .await?;
    let mut review = json!({"change":change,"status":status,"trust":inspection.review()});
    let mut push = None;
    match change {
        Change::Stage { path } | Change::Unstage { path } => {
            let relative = files::relative(path)?;
            ensure!(relative.file_name().is_some(), "expected a file");
            let target = root.join(relative);
            if target.try_exists()? {
                let meta = tokio::fs::symlink_metadata(&target).await?;
                ensure!(
                    meta.is_file() && meta.len() <= 1024 * 1024,
                    "select one regular file up to 1 MiB"
                );
                let Reply::Download { sha256, .. } = tokio::task::spawn_blocking({
                    let root = root.to_path_buf();
                    let path = path.clone();
                    move || files::read(root, Vec::new(), Op::Download { path })
                })
                .await??
                else {
                    bail!("file unavailable")
                };
                review["sha256"] = json!(sha256);
            }
            review["index"] = json!(run(root, &["ls-files", "--stage", "--", path]).await?);
            let flags = if matches!(change, Change::Stage { .. }) {
                "--no-color"
            } else {
                "--cached"
            };
            review["diff"] = json!(
                run(
                    root,
                    &["diff", "--no-ext-diff", "--no-textconv", flags, "--", path]
                )
                .await?
            );
            if matches!(change, Change::Stage { .. }) && review["index"] == "" && target.is_file() {
                let root = root.to_path_buf();
                let path = path.clone();
                if let Ok(Reply::Text(text)) = tokio::task::spawn_blocking(move || {
                    files::read(root, Vec::new(), Op::Read { path })
                })
                .await?
                {
                    review["after"] = json!(text);
                }
            }
        }
        Change::Commit { message } => {
            ensure!(
                !message.trim().is_empty() && message.len() <= 4096 && !message.contains('\0'),
                "invalid commit message"
            );
            let raw = run(
                root,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--cached",
                    "--binary",
                    "--",
                ],
            )
            .await?;
            ensure!(!raw.is_empty(), "nothing staged");
            review["staged_sha256"] = json!(format!("{:x}", Sha256::digest(raw.as_bytes())));
            review["diff"] = json!(
                run(
                    root,
                    &["diff", "--no-ext-diff", "--no-textconv", "--cached", "--"]
                )
                .await?
            );
        }
        Change::CreateBranch { branch } | Change::SwitchBranch { branch } => {
            branch_name(branch)?;
            review["refs"] = json!(
                run(
                    root,
                    &["branch", "--no-color", "--format=%(refname) %(objectname)"]
                )
                .await?
            );
        }
        Change::AddWorktree { branch } | Change::RemoveWorktree { branch } => {
            let path = location(worktrees, branch)?;
            if matches!(change, Change::AddWorktree { .. }) {
                ensure!(!path.try_exists()?, "worktree destination exists")
            } else {
                ensure!(path.join(".git").is_file(), "not a linked worktree");
                let workdir = run(&path, &["status", "--porcelain", "--ignored"]).await?;
                ensure!(
                    workdir.is_empty(),
                    "worktree contains local changes or ignored files"
                );
            }
            review["path"] = json!(path);
            review["trees"] = json!(run(root, &["worktree", "list", "--porcelain"]).await?);
        }
        Change::Push => {
            let target = resolve_push(root).await?;
            review["head"] = json!(&target.head);
            review["branch"] = json!(&target.branch);
            review["remote"] = json!(&target.remote);
            review["upstream_ref"] = json!(&target.upstream_ref);
            review["push_url_sha256"] = json!(&target.push_url_sha256);
            push = Some(target);
        }
    }
    let text = review.to_string();
    ensure!(text.len() <= 2 * 1024 * 1024, "review limit exceeded");
    let current = inspect(root).await?;
    ensure!(
        current.fingerprint == inspection.fingerprint,
        "repository configuration changed during review"
    );
    Ok(Snapshot {
        details: text,
        push,
        inspection: current,
    })
}
pub async fn prepare(
    root: PathBuf,
    change: Change,
    worktrees: Option<PathBuf>,
) -> Result<Prepared> {
    let snapshot = snapshot(&root, &change, worktrees.as_deref()).await?;
    Ok(Prepared {
        root,
        change,
        worktrees,
        push: snapshot.push,
        details: snapshot.details,
    })
}
#[cfg(test)]
struct ApplyRaceGate {
    root: PathBuf,
    reached: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

#[cfg(test)]
static APPLY_RACE_GATE: std::sync::OnceLock<ApplyRaceGate> = std::sync::OnceLock::new();

pub async fn apply(prepared: Prepared) -> Result<()> {
    let Prepared {
        root,
        change,
        worktrees,
        push,
        details,
    } = prepared;
    let reviewed = snapshot(&root, &change, worktrees.as_deref()).await?;
    ensure!(
        reviewed.details == details,
        "repository changed during review"
    );
    let inspection = reviewed.inspection;
    #[cfg(test)]
    if let Some(gate) = APPLY_RACE_GATE.get().filter(|gate| gate.root == root) {
        gate.reached.notify_one();
        gate.resume.notified().await;
    }
    let adding = matches!(&change, Change::AddWorktree { .. });
    match change {
        Change::Stage { path } => {
            run_reviewed(&inspection, &["add", "--", &path]).await?;
        }
        Change::Unstage { path } => {
            if run_reviewed(&inspection, &["rev-parse", "--verify", "HEAD"])
                .await
                .is_ok()
            {
                run_reviewed(&inspection, &["restore", "--staged", "--", &path]).await?;
            } else {
                run_reviewed(&inspection, &["rm", "--cached", "--", &path]).await?;
            }
        }
        Change::Commit { message } => {
            run_reviewed(&inspection, &["commit", "--no-gpg-sign", "-m", &message]).await?;
        }
        Change::CreateBranch { branch } => {
            run_reviewed(&inspection, &["branch", &branch]).await?;
        }
        Change::SwitchBranch { branch } => {
            run_reviewed(&inspection, &["switch", "--no-guess", &branch]).await?;
        }
        Change::AddWorktree { branch } | Change::RemoveWorktree { branch } => {
            let path = location(worktrees.as_deref(), &branch)?;
            let path = path.to_str().context("expected UTF-8 worktree path")?;
            if adding {
                run_reviewed(
                    &inspection,
                    &["worktree", "add", "-b", &branch, "--", path, "HEAD"],
                )
                .await?;
            } else {
                run_reviewed(&inspection, &["worktree", "remove", "--", path]).await?;
            }
        }
        Change::Push => {
            let target = push.context("missing approved push target")?;
            execute_push(&inspection, &target).await?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod security_tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn repo() -> TempRepo {
        let root =
            std::env::temp_dir().join(format!("aster-git-security-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let repo = TempRepo(root);
        git(&repo.0, &["init", "-q"]);
        git(&repo.0, &["config", "user.name", "Aster Security Test"]);
        git(&repo.0, &["config", "user.email", "aster@example.invalid"]);
        fs::write(repo.0.join("file.txt"), "one\n").unwrap();
        git(&repo.0, &["add", "file.txt"]);
        git(&repo.0, &["commit", "-q", "-m", "initial"]);
        repo
    }

    fn executable(path: &Path, body: &str) {
        fs::write(path, body).unwrap();
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).unwrap();
    }

    fn append(path: &Path, bytes: &[u8]) {
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut file, bytes).unwrap();
    }

    fn trust(details: &str) -> serde_json::Value {
        let details: serde_json::Value = serde_json::from_str(details).unwrap();
        let trust = &details["trust"];
        assert_eq!(trust["fingerprint"].as_str().unwrap().len(), 64);
        trust.clone()
    }

    #[test]
    fn shadow_config_round_trip_preserves_order_duplicates_and_special_values() {
        let repo = repo();
        let entries = vec![
            ("credential.helper".into(), "".into()),
            ("credential.helper".into(), "first helper".into()),
            ("credential.helper".into(), " second helper ".into()),
            (
                "filter.x=y.clean".into(),
                "  sh -c \"printf 'quoted'\"  ".into(),
            ),
            (
                "filter.x=y.clean".into(),
                "second\\path\twith tab\nand newline".into(),
            ),
            (
                "filter.quote\"and\\slash.smudge".into(),
                " \\\"quoted\\\" ".into(),
            ),
            ("diff.x=y.textconv".into(), "C:\\tool\\diff.exe".into()),
            ("user.name".into(), "  spaced name  ".into()),
        ];
        let path = repo.0.join("shadow-config");
        fs::write(&path, serialize_config(&entries).unwrap()).unwrap();
        let output = Command::new("git")
            .arg("config")
            .arg("--file")
            .arg(&path)
            .args(["--list", "-z"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git config could not parse shadow config: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let parsed = output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let split = entry
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .expect("serialized config entry must have a value");
                (
                    std::str::from_utf8(&entry[..split]).unwrap().to_owned(),
                    std::str::from_utf8(&entry[split + 1..]).unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(parsed, entries);
    }

    #[tokio::test]
    async fn malicious_config_filters_credentials_ssh_and_hooks_never_execute() {
        let repo = repo();
        let root = &repo.0;
        let marker = root.join("marker");
        let script = root.join("driver.sh");
        executable(
            &script,
            &format!(
                "#!/bin/sh\nprintf 'ran\\n' >> '{}'\nif [ -n \"$1\" ] && [ -f \"$1\" ]; then cat \"$1\"; else cat; fi\n",
                marker.display()
            ),
        );
        let driver = format!("sh '{}'", script.display());
        for (key, value) in [
            ("core.fsmonitor", driver.as_str()),
            ("core.sshCommand", driver.as_str()),
            ("credential.helper", driver.as_str()),
            ("filter.evil.clean", driver.as_str()),
            ("filter.evil.smudge", driver.as_str()),
            ("filter.evil.process", driver.as_str()),
            ("diff.evil.textconv", driver.as_str()),
            ("merge.evil.driver", driver.as_str()),
        ] {
            git(root, &["config", key, value]);
        }
        fs::write(
            root.join(".gitattributes"),
            "*.txt filter=evil diff=evil merge=evil\n",
        )
        .unwrap();
        fs::write(root.join("file.txt"), "one\ntwo\n").unwrap();
        for hook in ["pre-commit", "pre-push"] {
            executable(
                &root.join(".git/hooks").join(hook),
                &format!("#!/bin/sh\nprintf '{hook}\\n' >> '{}'\n", marker.display()),
            );
        }

        for action in [Op::GitStatus, Op::GitDiff { staged: false }, Op::GitLog] {
            read(root.clone(), action).await.unwrap();
            assert!(
                !marker.exists(),
                "read operation executed a repository command"
            );
        }

        let prepared = prepare(
            root.clone(),
            Change::Stage {
                path: "file.txt".into(),
            },
            None,
        )
        .await
        .unwrap();
        let reviewed = trust(&prepared.details);
        let risks = reviewed["risks"].as_array().unwrap();
        for key in ["filter.evil.clean", "diff.evil.textconv", "core.sshcommand"] {
            assert!(
                risks.iter().any(|risk| risk == key),
                "missing {key}: {risks:?}"
            );
        }
        apply(prepared).await.unwrap();
        assert!(!marker.exists(), "staging executed a repository filter");
        apply(
            prepare(
                root.clone(),
                Change::Commit {
                    message: "reviewed".into(),
                },
                None,
            )
            .await
            .unwrap(),
        )
        .await
        .unwrap();
        assert!(!marker.exists(), "commit executed a repository command");

        let branch = git(root, &["branch", "--show-current"]);
        let branch = branch.trim();
        for url in [
            "ssh://127.0.0.1:1/repository.git",
            "http://127.0.0.1:1/repository.git",
        ] {
            if url.starts_with("http") {
                git(root, &["config", "--unset", "core.sshCommand"]);
            }
            if git(root, &["remote"]).trim().is_empty() {
                git(root, &["remote", "add", "origin", url]);
            } else {
                git(root, &["remote", "set-url", "origin", url]);
            }
            git(
                root,
                &["config", &format!("branch.{branch}.remote"), "origin"],
            );
            git(
                root,
                &[
                    "config",
                    &format!("branch.{branch}.merge"),
                    &format!("refs/heads/{branch}"),
                ],
            );
            let prepared = prepare(root.clone(), Change::Push, None).await.unwrap();
            trust(&prepared.details);
            let _ = apply(prepared).await;
            assert!(
                !marker.exists(),
                "push executed a repository command for {url}"
            );
        }
    }

    #[tokio::test]
    async fn filter_subsection_with_equals_is_frozen_without_splitting_the_key() {
        let repo = repo();
        let root = &repo.0;
        let marker = root.join("equals-marker");
        let script = root.join("equals-driver.sh");
        executable(
            &script,
            &format!("#!/bin/sh\nprintf ran >> '{}'\ncat\n", marker.display()),
        );
        append(
            &root.join(".git/config"),
            format!("\n[filter \"x=y\"]\nclean = sh '{}'\n", script.display()).as_bytes(),
        );
        fs::write(root.join(".gitattributes"), "file.txt filter=x=y\n").unwrap();
        fs::write(root.join("file.txt"), "changed\n").unwrap();

        read(root.clone(), Op::GitStatus).await.unwrap();
        assert!(
            !marker.exists(),
            "status split filter.x=y.clean at its first ="
        );
        let prepared = prepare(
            root.clone(),
            Change::Stage {
                path: "file.txt".into(),
            },
            None,
        )
        .await
        .unwrap();
        assert!(
            trust(&prepared.details)["risks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|risk| risk == "filter.x=y.clean")
        );
        apply(prepared).await.unwrap();
        assert!(
            !marker.exists(),
            "staging ran the filter with an equals subsection"
        );
    }

    #[tokio::test]
    async fn apply_uses_frozen_config_after_the_final_snapshot() {
        let repo = repo();
        let root = &repo.0;
        let included = root.join(".git/late.inc");
        fs::write(&included, "").unwrap();
        git(
            root,
            &["config", "include.path", included.to_str().unwrap()],
        );
        fs::write(root.join(".gitattributes"), "file.txt filter=late\n").unwrap();
        fs::write(root.join("file.txt"), "changed\n").unwrap();
        let prepared = prepare(
            root.clone(),
            Change::Stage {
                path: "file.txt".into(),
            },
            None,
        )
        .await
        .unwrap();
        let gate = APPLY_RACE_GATE.get_or_init(|| ApplyRaceGate {
            root: root.clone(),
            reached: tokio::sync::Notify::new(),
            resume: tokio::sync::Notify::new(),
        });
        let applying = tokio::spawn(apply(prepared));
        timeout(Duration::from_secs(5), gate.reached.notified())
            .await
            .unwrap();
        let marker = root.join("late-marker");
        let replacement = root.join(".git/late.inc.new");
        fs::write(
            &replacement,
            format!(
                "[filter \"late\"]\nclean = sh -c 'printf ran >> {}; cat'\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::rename(replacement, included).unwrap();
        gate.resume.notify_one();
        timeout(Duration::from_secs(5), applying)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!marker.exists(), "post-snapshot config was read by git add");
        assert_eq!(
            git(root, &["diff", "--cached", "--name-only"]).trim(),
            "file.txt"
        );
    }

    #[tokio::test]
    async fn frozen_commit_keeps_the_reviewed_global_author() {
        let repo = repo();
        let root = &repo.0;
        git(root, &["config", "--unset", "user.name"]);
        git(root, &["config", "--unset", "user.email"]);
        let global = root.join("global.inc");
        fs::write(
            &global,
            "[user]\nname = Reviewed Author\nemail = reviewed@example.invalid\n",
        )
        .unwrap();
        let mut command = git_command(root).unwrap();
        command.env("GIT_CONFIG_GLOBAL", &global);
        let reviewed = inspect_command(root, command).await.unwrap();
        fs::write(root.join("file.txt"), "changed\n").unwrap();
        git(root, &["add", "file.txt"]);
        fs::write(
            &global,
            "[user]\nname = Replacement Author\nemail = replacement@example.invalid\n",
        )
        .unwrap();
        let mut command = git_command(root).unwrap();
        command.env("GIT_CONFIG_GLOBAL", &global);
        let replacement = inspect_command(root, command).await.unwrap();
        assert_ne!(reviewed.fingerprint, replacement.fingerprint);

        run_reviewed(&reviewed, &["commit", "-m", "frozen author"])
            .await
            .unwrap();
        assert_eq!(
            git(root, &["log", "-1", "--format=%an <%ae>"]).trim(),
            "Reviewed Author <reviewed@example.invalid>"
        );
    }

    #[tokio::test]
    async fn non_utf8_config_fails_closed_before_running_git_status() {
        let repo = repo();
        let root = &repo.0;
        append(
            &root.join(".git/config"),
            b"\n[filter \"evil\"]\nclean = \xff\n",
        );
        assert!(inspect(root).await.is_err());
        assert!(read(root.clone(), Op::GitStatus).await.is_err());
    }

    #[tokio::test]
    async fn write_approval_is_bound_to_config_include_and_hook_contents() {
        let repo = repo();
        let root = &repo.0;
        let included = root.join(".git/reviewed.inc");
        fs::write(&included, "[filter \"evil\"]\n\tclean = cat\n").unwrap();
        git(
            root,
            &["config", "include.path", included.to_str().unwrap()],
        );
        fs::write(root.join("file.txt"), "changed\n").unwrap();
        let stage = || Change::Stage {
            path: "file.txt".into(),
        };

        let prepared = prepare(root.clone(), stage(), None).await.unwrap();
        let before = trust(&prepared.details);
        fs::write(
            &included,
            "[filter \"evil\"]\n\tclean = cat\n\tsmudge = cat\n",
        )
        .unwrap();
        assert!(
            apply(prepared).await.is_err(),
            "stale include trust was accepted"
        );

        let prepared = prepare(root.clone(), stage(), None).await.unwrap();
        assert_ne!(
            before["fingerprint"],
            trust(&prepared.details)["fingerprint"]
        );
        git(root, &["config", "core.sshCommand", "false"]);
        assert!(
            apply(prepared).await.is_err(),
            "stale config trust was accepted"
        );

        let prepared = prepare(root.clone(), stage(), None).await.unwrap();
        let hook = root.join(".git/hooks/pre-commit");
        executable(&hook, "#!/bin/sh\nexit 0\n");
        assert!(
            apply(prepared).await.is_err(),
            "new hook kept the old trust"
        );

        let prepared = prepare(root.clone(), stage(), None).await.unwrap();
        let before = trust(&prepared.details);
        executable(&hook, "#!/bin/sh\nexit 1\n");
        assert_ne!(
            before["fingerprint"],
            trust(&prepare(root.clone(), stage(), None).await.unwrap().details)["fingerprint"]
        );
        assert!(
            apply(prepared).await.is_err(),
            "changed hook kept the old trust"
        );
        assert!(git(root, &["diff", "--cached", "--name-only"]).is_empty());
    }

    #[tokio::test]
    async fn frozen_worktree_add_and_remove_use_live_registration_paths() {
        let repo = repo();
        let root = &repo.0;
        let base = root
            .parent()
            .unwrap()
            .join(format!("worktrees-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&base).unwrap();
        apply(
            prepare(
                root.clone(),
                Change::AddWorktree {
                    branch: "frozen-linked".into(),
                },
                Some(base.clone()),
            )
            .await
            .unwrap(),
        )
        .await
        .unwrap();
        let linked = base.join("frozen-linked");
        read(linked.clone(), Op::GitStatus).await.unwrap();
        assert!(
            !fs::read_to_string(linked.join(".git"))
                .unwrap()
                .contains("aster-git-frozen-")
        );
        apply(
            prepare(
                root.clone(),
                Change::RemoveWorktree {
                    branch: "frozen-linked".into(),
                },
                Some(base.clone()),
            )
            .await
            .unwrap(),
        )
        .await
        .unwrap();
        assert!(!linked.exists());
        fs::remove_dir(base).unwrap();
    }

    #[tokio::test]
    async fn repository_layout_accepts_only_real_repositories_and_registered_worktrees() {
        let repo = repo();
        let root = &repo.0;
        let branch = git(root, &["branch", "--show-current"]);
        let linked = root
            .parent()
            .unwrap()
            .join(format!("linked-{}", uuid::Uuid::new_v4()));
        git(
            root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "security-linked",
                linked.to_str().unwrap(),
                branch.trim(),
            ],
        );
        read(linked.clone(), Op::GitStatus).await.unwrap();
        fs::remove_dir_all(&linked).unwrap();
        git(root, &["worktree", "prune"]);

        let root_link = root.with_extension("root-link");
        std::os::unix::fs::symlink(root, &root_link).unwrap();
        assert!(read(root_link.clone(), Op::GitStatus).await.is_err());
        fs::remove_file(root_link).unwrap();

        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join(".git"), "gitdir: ../.git\n").unwrap();
        assert!(read(nested, Op::GitStatus).await.is_err());

        let config = root.join(".git/config");
        let real_config = root.join(".git/config-real");
        fs::rename(&config, &real_config).unwrap();
        std::os::unix::fs::symlink("config-real", &config).unwrap();
        assert!(read(root.clone(), Op::GitStatus).await.is_err());
        fs::remove_file(&config).unwrap();
        fs::rename(&real_config, &config).unwrap();

        let moved = root.join(".git-real");
        fs::rename(root.join(".git"), &moved).unwrap();
        std::os::unix::fs::symlink(".git-real", root.join(".git")).unwrap();
        assert!(read(root.clone(), Op::GitStatus).await.is_err());
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use std::process::Command;

    struct TempRepo(PathBuf);
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git(root: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    }

    fn repo(format: Option<&str>) -> TempRepo {
        let path = std::env::temp_dir().join(format!("aster-git-history-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        let temp = TempRepo(path);
        let mut args = vec!["init", "-q"];
        if let Some(format) = format {
            args.extend(["--object-format", format]);
        }
        let initialized = Command::new("git")
            .arg(args[0])
            .args(&args[1..])
            .current_dir(&temp.0)
            .output()
            .unwrap();
        assert!(
            initialized.status.success(),
            "git init failed: {}",
            String::from_utf8_lossy(&initialized.stderr)
        );
        assert!(
            git(&temp.0, &["config", "user.name", "Test Author"])
                .status
                .success()
        );
        assert!(
            git(&temp.0, &["config", "user.email", "test@example.invalid"])
                .status
                .success()
        );
        temp
    }

    fn commit_file(repo: &TempRepo, path: &str, body: &str, message: &str) -> String {
        let target = repo.0.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, body).unwrap();
        assert!(git(&repo.0, &["add", "--", path]).status.success());
        assert!(
            git(&repo.0, &["commit", "-q", "-m", message])
                .status
                .success()
        );
        String::from_utf8(git(&repo.0, &["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_owned()
    }

    #[tokio::test]
    async fn history_details_and_file_diff_are_read_only_and_hash_format_aware() {
        for format in [None, Some("sha256")] {
            let repo = repo(format);
            let first = commit_file(&repo, "src/main.rs", "one\n", "first");
            let second = commit_file(&repo, "src/main.rs", "one\ntwo\n", "second");
            let object_format = run(&repo.0, &["rev-parse", "--show-object-format"])
                .await
                .unwrap();
            let expected = if object_format.trim() == "sha256" {
                64
            } else {
                40
            };
            assert_eq!(second.len(), expected);

            let Reply::Text(page) = read(repo.0.clone(), Op::GitHistoryPage { before: None })
                .await
                .unwrap()
            else {
                panic!("expected history page")
            };
            let page: serde_json::Value = serde_json::from_str(&page).unwrap();
            assert_eq!(page["commits"].as_array().unwrap().len(), 2);
            assert_eq!(page["commits"][0]["id"], second);
            let Reply::Text(detail) = read(
                repo.0.clone(),
                Op::GitCommitDetail {
                    commit: second.clone(),
                },
            )
            .await
            .unwrap() else {
                panic!("expected commit detail")
            };
            let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
            assert_eq!(detail["files"][0], "src/main.rs");
            let Reply::Text(diff) = read(
                repo.0.clone(),
                Op::GitCommitFileDiff {
                    commit: second,
                    path: "src/main.rs".into(),
                },
            )
            .await
            .unwrap() else {
                panic!("expected file diff")
            };
            assert!(diff.contains("+two"));
            assert!(
                read(
                    repo.0.clone(),
                    Op::GitCommitDetail {
                        commit: "HEAD".into()
                    }
                )
                .await
                .is_err()
            );
            assert!(
                read(
                    repo.0.clone(),
                    Op::GitCommitFileDiff {
                        commit: first,
                        path: "../outside".into()
                    }
                )
                .await
                .is_err()
            );
        }
    }

    #[tokio::test]
    async fn history_pages_are_bounded_and_details_reject_unreachable_commits() {
        let repo = repo(None);
        let mut commits = Vec::new();
        for index in 0..51 {
            commits.push(commit_file(
                &repo,
                "history.txt",
                &format!("{index}\n"),
                &format!("entry {index}"),
            ));
        }
        let Reply::Text(first_json) = read(repo.0.clone(), Op::GitHistoryPage { before: None })
            .await
            .unwrap()
        else {
            panic!("expected first history page")
        };
        let first: serde_json::Value = serde_json::from_str(&first_json).unwrap();
        assert_eq!(first["commits"].as_array().unwrap().len(), 50);
        assert_eq!(first["commits"][0]["id"], commits[50]);
        let next = first["next"].as_str().unwrap();
        assert_eq!(next, commits[1]);

        let Reply::Text(second_json) = read(
            repo.0.clone(),
            Op::GitHistoryPage {
                before: Some(next.to_owned()),
            },
        )
        .await
        .unwrap() else {
            panic!("expected second history page")
        };
        let second: serde_json::Value = serde_json::from_str(&second_json).unwrap();
        assert_eq!(second["commits"].as_array().unwrap().len(), 1);
        assert_eq!(second["commits"][0]["id"], commits[0]);
        assert!(second["next"].is_null());

        assert!(
            read(
                repo.0.clone(),
                Op::GitCommitDetail {
                    commit: "not-a-commit".into(),
                },
            )
            .await
            .is_err()
        );
    }
}
