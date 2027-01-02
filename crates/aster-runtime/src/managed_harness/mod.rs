//! Desktop-only private CLI copies. The stand-alone server does not opt in,
//! and the package manager is never reachable through a protocol request.
//! A new generation is built beside the active copy, so switching versions
//! never edits a user's PATH or the files of an in-flight task.
mod npm;
#[cfg(all(test, unix))]
mod tests;

use super::discovery::{executable, search_dirs};
use anyhow::{Context, Result, bail, ensure};
use npm::Tools;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
};

/// Package and command names are local constants. In particular neither a
/// server-supplied install hint nor any user-entered command is executed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    name: &'static str,
    command: &'static str,
}

impl Package {
    pub fn for_id(id: &str) -> Option<Self> {
        let (name, command) = match id {
            "claude" => ("@agentclientprotocol/claude-agent-acp", "claude-agent-acp"),
            "codex" => ("@agentclientprotocol/codex-acp", "codex-acp"),
            "gemini" => ("@google/gemini-cli", "gemini"),
            "codex-app" | "codex-cli" => ("@openai/codex", "codex"),
            "claude-cli" => ("@anthropic-ai/claude-code", "claude"),
            "pi" => ("@earendil-works/pi-coding-agent", "pi"),
            _ => return None,
        };
        Some(Self { name, command })
    }

    pub fn name(self) -> &'static str {
        self.name
    }

    pub fn command(self) -> &'static str {
        self.command
    }
}

#[derive(Clone, Debug)]
pub struct ManagedHarnesses {
    root: PathBuf,
}

struct InstallLock(File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        // Release explicitly before closing the descriptor. This also makes
        // the lock lifetime independent of close/drop ordering on all targets.
        let _ = self.0.unlock();
    }
}

#[derive(Clone, Debug)]
pub struct Offer {
    package: Package,
    version: Version,
    previous: Option<Selection>,
    tools: Tools,
}

impl Offer {
    pub fn version(&self) -> String {
        self.version.to_string()
    }

    pub fn package(&self) -> Package {
        self.package
    }

    pub fn current_at_least(&self, version: &str) -> bool {
        version
            .split_ascii_whitespace()
            .filter_map(|word| Version::parse(word.trim_start_matches('v')).ok())
            .next()
            .is_some_and(|current| current.cmp_precedence(&self.version).is_ge())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
enum Selection {
    Private { directory: String, version: String },
    Local { path: PathBuf, target: PathBuf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    System,
    Private,
    Local,
}

/// A file picker returns a path, never an executable command line. Bind the
/// confirmation to the resolved program and the existing source selection.
#[derive(Clone, Debug)]
pub struct Choice {
    package: Package,
    previous: Option<Selection>,
    next: Option<Selection>,
    stamp: Option<(u64, std::time::SystemTime)>,
}

impl Choice {
    pub fn package(&self) -> Package {
        self.package
    }

    pub fn target(&self) -> Option<&Path> {
        match &self.next {
            Some(Selection::Local { target, .. }) => Some(target),
            _ => None,
        }
    }
}

fn local_program(path: &Path, package: Package) -> Result<Release> {
    ensure!(
        path.is_absolute() && path.to_str().is_some(),
        "请选择本机程序的完整路径。"
    );
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let name = if cfg!(windows) {
        name.strip_suffix(".exe")
            .context("请选择 .exe 可执行程序。")?
    } else {
        name
    };
    let command = if package.command == "claude-agent-acp" && name == "claude-code-acp" {
        "claude-code-acp"
    } else {
        ensure!(
            name == package.command,
            "请选择名为 {} 的可执行程序。",
            package.command
        );
        package.command
    };
    let entry = path.canonicalize().context("未找到选择的程序。")?;
    ensure!(
        executable(&entry) && entry.to_str().is_some(),
        "请选择有执行权限的本地程序。"
    );
    let is_npm_entry = entry
        .ancestors()
        .any(|p| p.ends_with(Path::new("node_modules").join(package.name)));
    ensure!(
        entry.file_name() == path.file_name() || is_npm_entry,
        "链接的目标程序与此 Harness 不匹配。请选择原始程序。"
    );
    Ok(Release {
        entry,
        node: None,
        version: None,
        command,
    })
}

fn stamp(entry: &Path) -> Result<(u64, std::time::SystemTime)> {
    let meta = entry.metadata()?;
    Ok((meta.len(), meta.modified()?))
}

#[derive(Debug)]
pub(super) struct Release {
    pub node: Option<PathBuf>,
    pub entry: PathBuf,
    pub version: Option<Version>,
    pub command: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Checking,
    Downloading,
    Verifying,
    Activating,
    Cancelled,
}

/// One atomic transition arbitrates Cancel vs. Activate. Once a switch has
/// started, the only valid actions are to finish the scan or to roll back.
#[derive(Default)]
pub struct Control(AtomicU8);

impl Control {
    pub fn phase(&self) -> Phase {
        match self.0.load(Ordering::Acquire) {
            0 => Phase::Checking,
            1 => Phase::Downloading,
            2 => Phase::Verifying,
            3 => Phase::Activating,
            _ => Phase::Cancelled,
        }
    }

    pub fn cancel(&self) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value < Phase::Activating as u8).then_some(Phase::Cancelled as u8)
            })
            .is_ok()
    }

    fn advance(&self, phase: Phase) -> Result<()> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value < Phase::Activating as u8).then_some(phase as u8)
            })
            .map_err(|_| anyhow::anyhow!("操作已取消。"))?;
        Ok(())
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= limit, "无效的程序配置。");
    let mut buf = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= limit, "程序配置过大。");
    Ok(serde_json::from_slice(&buf)?)
}

fn check_dir(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_dir(), "专用目录不可为符号链接。");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid() takes no arguments and is always valid on Unix.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
            "专用目录必须属于当前账户且不能允许他人写入。"
        );
    }
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(e) = builder.create(path)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    check_dir(path)
}

fn read_current(dir: &Path) -> Result<Option<Selection>> {
    let path = dir.join("current.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    let generation: Option<Selection> = read_json(&path, 32 * 1024)?;
    if let Some(Selection::Private { directory, .. }) = &generation {
        let suffix = directory.strip_prefix("release-").unwrap_or("");
        ensure!(
            suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_alphanumeric()),
            "无效的本机版本记录。"
        );
    }
    Ok(generation)
}

fn write_current(dir: &Path, current: Option<&Selection>) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(&current)?)?;
    file.as_file().sync_all()?;
    file.persist(dir.join("current.json"))
        .map_err(|e| e.error)?;
    Ok(())
}

/// npm's Claude wrapper would normally run a postinstall to copy a platform
/// binary. Resolve that optional dependency directly, with scripts disabled.
fn claude_native() -> Result<(String, &'static str)> {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "win32",
        _ => bail!("当前系统没有对应的 Claude Code 安装包。"),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => bail!("当前架构没有对应的 Claude Code 安装包。"),
    };
    let libc = if cfg!(target_env = "musl") {
        "-musl"
    } else {
        ""
    };
    Ok((
        format!("@anthropic-ai/claude-code-{platform}-{arch}{libc}"),
        if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        },
    ))
}

fn manifest(dir: &Path, package: &str, version: &str) -> Result<serde_json::Value> {
    let data: serde_json::Value = read_json(&dir.join("package.json"), 512 * 1024)?;
    ensure!(
        data["name"] == package && data["version"] == version,
        "下载的包名或版本与确认内容不一致。"
    );
    Ok(data)
}

fn resolve(
    release: &Path,
    package: Package,
    version: &str,
    node: Option<PathBuf>,
) -> Result<Release> {
    check_dir(release)?;
    let modules = release.join("node_modules");
    let dir = modules.join(package.name);
    let data = manifest(&dir, package.name, version)?;
    let relative = data["bin"][package.command]
        .as_str()
        .or_else(|| data["bin"].as_str())
        .context("程序包没有提供预期命令。")?;
    let relative = Path::new(relative);
    ensure!(
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        "程序入口路径无效。"
    );
    let (base, entry, node) = if package.command == "claude" && relative.ends_with("claude.exe") {
        let (native, file) = claude_native()?;
        let base = modules.join(&native);
        manifest(&base, &native, version).context("未找到与当前平台匹配的 Claude Code 程序。")?;
        (base.clone(), base.join(file), None)
    } else {
        ensure!(
            matches!(
                relative.extension().and_then(|s| s.to_str()),
                Some("js" | "cjs" | "mjs")
            ),
            "此版本的命令行入口暂不受支持。"
        );
        let node = node.context("未检测到 Node.js，请安装后重新加载环境。")?;
        (dir.clone(), dir.join(relative), Some(node))
    };
    let entry = entry.canonicalize().context("安装包缺少命令行入口。")?;
    let base = base.canonicalize()?;
    ensure!(
        base.starts_with(release.canonicalize()?)
            && entry.starts_with(base)
            && entry.to_str().is_some()
            && entry.is_file()
            && (node.is_some() || executable(&entry)),
        "程序入口无效，未切换当前版本。"
    );
    Ok(Release {
        entry,
        node,
        version: Some(Version::parse(version)?),
        command: package.command,
    })
}

impl ManagedHarnesses {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn directory(&self, package: Package) -> PathBuf {
        self.root.join(package.command)
    }

    pub fn source(&self, package: Package) -> Result<Source> {
        Ok(match read_current(&self.directory(package))? {
            Some(Selection::Local { .. }) => Source::Local,
            Some(Selection::Private { .. }) => Source::Private,
            None => Source::System,
        })
    }

    pub(super) fn active(&self, package: Package, dirs: &[PathBuf]) -> Result<Option<Release>> {
        let dir = self.directory(package);
        let Some(current) = read_current(&dir)? else {
            return Ok(None);
        };
        check_dir(&self.root)?;
        check_dir(&dir)?;
        let release = match current {
            Selection::Private { directory, version } => {
                resolve(&dir.join(directory), package, &version, npm::node(dirs))?
            }
            Selection::Local { path, target } => {
                let program = local_program(&path, package)?;
                ensure!(program.entry == target, "程序链接已变化，请重新选择。");
                program
            }
        };
        Ok(Some(release))
    }

    pub fn choose(&self, package: Package, path: Option<PathBuf>) -> Result<Choice> {
        let previous = read_current(&self.directory(package))?;
        let (next, stamp) = if let Some(path) = path {
            let target = local_program(&path, package)?.entry;
            let stamp = stamp(&target)?;
            (Some(Selection::Local { path, target }), Some(stamp))
        } else {
            (None, None)
        };
        Ok(Choice {
            package,
            previous,
            next,
            stamp,
        })
    }

    fn lock(&self, dir: &Path, previous: &Option<Selection>) -> Result<InstallLock> {
        private_dir(&self.root)?;
        private_dir(dir)?;
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let lock = options.open(dir.join("install.lock"))?;
        lock.try_lock().context("此程序正在另一个窗口更新。")?;
        ensure!(
            &read_current(dir)? == previous,
            "当前版本已变化，请重新检查。"
        );
        Ok(InstallLock(lock))
    }

    fn activate(
        dir: &Path,
        previous: Option<&Selection>,
        next: Option<&Selection>,
        mut refresh: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        write_current(dir, next)?;
        if let Err(error) = refresh() {
            write_current(dir, previous).context("目录刷新失败，请重新加载环境。")?;
            let _ = refresh();
            return Err(error.context("无法刷新目录，已恢复原版本。"));
        }
        Ok(())
    }

    pub fn apply_choice(
        &self,
        choice: &Choice,
        control: &Control,
        refresh: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let dir = self.directory(choice.package);
        let _lock = self.lock(&dir, &choice.previous)?;
        if let Some(Selection::Local { path, target }) = &choice.next {
            let current = local_program(path, choice.package)?;
            ensure!(
                &current.entry == target && Some(stamp(&current.entry)?) == choice.stamp,
                "选择的程序已变化，请重新确认。"
            );
        }
        control.advance(Phase::Activating)?;
        Self::activate(
            &dir,
            choice.previous.as_ref(),
            choice.next.as_ref(),
            refresh,
        )
    }

    pub fn check(&self, package: Package, control: &Control) -> Result<Offer> {
        let dirs = search_dirs(&std::env::var_os("PATH").unwrap_or_default());
        let tools = Tools::locate(&dirs)?;
        self.check_with(package, control, tools)
    }

    fn check_with(&self, package: Package, control: &Control, tools: Tools) -> Result<Offer> {
        let previous = read_current(&self.directory(package))?;
        let version = tools.latest(package, control)?;
        Ok(Offer {
            package,
            version,
            previous,
            tools,
        })
    }

    /// The same fixed package is installed at the exact version shown during
    /// confirmation. A failed registration restores the original selection.
    pub fn install(
        &self,
        offer: &Offer,
        control: &Control,
        refresh: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let package = offer.package;
        let dir = self.directory(package);
        let _lock = self.lock(&dir, &offer.previous)?;
        let staging = tempfile::Builder::new()
            .prefix("release-")
            .rand_bytes(16)
            .tempdir_in(&dir)?;
        control.advance(Phase::Downloading)?;
        offer.tools.install(offer, staging.path(), control)?;
        control.advance(Phase::Verifying)?;
        let version = offer.version();
        let release = resolve(
            staging.path(),
            package,
            &version,
            Some(offer.tools.node.clone()),
        )?;
        offer.tools.verify(&release, control)?;
        control.advance(Phase::Activating)?;
        let current = Selection::Private {
            directory: staging
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            version,
        };
        let result = Self::activate(&dir, offer.previous.as_ref(), Some(&current), refresh);
        // If rolling the pointer back failed, keep the referenced files live.
        if result.is_ok() || read_current(&dir).is_ok_and(|v| v.as_ref() == Some(&current)) {
            let _ = staging.keep();
        }
        result
    }
}
