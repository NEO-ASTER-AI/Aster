//! Invoke npm through Node directly. No shell, global prefix, inherited npm
//! config, project directory, authentication or lifecycle scripts.
use super::{
    super::discovery::stop_probe, Control, Offer, Package, Phase, Release, Version, executable,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const NODE: &str = if cfg!(windows) { "node.exe" } else { "node" };

pub(super) fn node(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(NODE))
        .find(|candidate| executable(candidate))
        .and_then(|path| path.canonicalize().ok())
}

#[derive(Clone, Debug)]
pub(super) struct Tools {
    pub(super) node: PathBuf,
    pub(super) npm: PathBuf,
}

impl Tools {
    pub(super) fn locate(dirs: &[PathBuf]) -> Result<Self> {
        let node =
            node(dirs).context("未找到 Node.js。请安装包含 npm 的 Node.js 并重新启动 Aster。")?;
        let bin = node.parent().context("Node.js 路径无效。")?;
        let mut candidates = vec![
            bin.join("node_modules/npm/bin/npm-cli.js"),
            bin.join("../lib/node_modules/npm/bin/npm-cli.js"),
            bin.join("../share/nodejs/npm/bin/npm-cli.js"),
        ];
        // Homebrew, nvm and distribution packages may link the CLI into bin.
        for dir in dirs.iter().filter(|path| path.is_absolute()) {
            candidates.push(dir.join("npm"));
            candidates.push(dir.join("node_modules/npm/bin/npm-cli.js"));
        }
        let npm = candidates
            .into_iter()
            .filter_map(|path| path.canonicalize().ok())
            .find(|path| path.ends_with("npm/bin/npm-cli.js") && path.is_file())
            .context("未找到 npm，请检查 Node.js 的安装方式或手动安装程序。")?;
        Ok(Self { node, npm })
    }

    fn command(&self, home: &Path, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("PATH", self.node.parent().unwrap_or(Path::new("")))
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("TMPDIR", home)
            .env("TMP", home)
            .env("TEMP", home)
            .env("XDG_CONFIG_HOME", home)
            .env("XDG_CACHE_HOME", home)
            .env("APPDATA", home)
            .env("LOCALAPPDATA", home)
            .env("NO_COLOR", "1")
            .env("CI", "true")
            .current_dir(home)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
            if let Some(system) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", system);
            }
        }
        cmd
    }

    fn npm(&self, home: &Path) -> Result<Command> {
        let user = home.join("user.npmrc");
        let global = home.join("global.npmrc");
        fs::write(&user, "")?;
        fs::write(&global, "")?;
        let mut cmd = self.command(home, &self.node);
        cmd.arg(&self.npm)
            .arg("--userconfig")
            .arg(user)
            .arg("--globalconfig")
            .arg(global)
            .arg("--cache")
            .arg(home.join("cache"))
            .args([
                "--registry=https://registry.npmjs.org/",
                "--strict-ssl",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--no-progress",
                "--no-update-notifier",
                "--fetch-retries=1",
                "--fetch-retry-mintimeout=1000",
                "--fetch-timeout=30000",
                "--json",
            ]);
        Ok(cmd)
    }

    pub(super) fn latest(&self, package: Package, control: &Control) -> Result<Version> {
        let home = tempfile::tempdir()?;
        let mut cmd = self.npm(home.path())?;
        cmd.args(["view", &format!("{}@latest", package.name), "version"]);
        let data = run(&mut cmd, control, Duration::from_secs(40))?;
        let text: String = serde_json::from_slice(&data).context("npm 未返回可识别的版本号。")?;
        let version = Version::parse(&text).context("npm 返回的版本号无效。")?;
        ensure!(
            text.len() <= 128 && version.pre.is_empty() && version.build.is_empty(),
            "未获取到可安装的正式版。"
        );
        Ok(version)
    }

    pub(super) fn install(&self, offer: &Offer, dir: &Path, control: &Control) -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut cmd = self.npm(home.path())?;
        cmd.arg("--prefix")
            .arg(dir)
            .args([
                "--global=false",
                "--no-save",
                "--package-lock=false",
                "--engine-strict",
                "--include=optional",
                "install",
            ])
            .arg(format!("{}@{}", offer.package.name, offer.version));
        run(&mut cmd, control, Duration::from_secs(300))?;
        Ok(())
    }

    pub(super) fn verify(&self, release: &Release, control: &Control) -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut cmd = self.command(home.path(), release.node.as_ref().unwrap_or(&release.entry));
        let acp = matches!(release.command, "codex-acp" | "claude-agent-acp");
        if release.node.is_some() {
            // Some ACP stdio programs enter the read loop even with --version.
            if acp {
                cmd.arg("--check");
            }
            cmd.arg(&release.entry);
        }
        if !acp {
            cmd.arg("--version");
        }
        let out = run(&mut cmd, control, Duration::from_secs(15))
            .context("程序自检失败。请检查 Node.js 版本或手动安装。")?;
        if !acp {
            let version = release
                .version
                .as_ref()
                .context("缺少程序包版本。")?
                .to_string();
            ensure!(
                String::from_utf8_lossy(&out)
                    .split_ascii_whitespace()
                    .any(|word| word.trim_start_matches('v') == version),
                "命令返回的版本与安装包不一致。"
            );
        }
        Ok(())
    }
}

fn failure(output: &[u8]) -> &'static str {
    // Never render raw subprocess output; npm may include URLs, tokens or
    // local paths in its diagnostics.
    let data = serde_json::from_slice::<serde_json::Value>(output).unwrap_or_default();
    match data["error"]["code"].as_str() {
        Some("EBADENGINE") => "Node.js 版本不兼容。请更新 Node.js 后重试。",
        Some("ENOSPC") => "磁盘空间不足。请释放空间后重试。",
        Some("EACCES" | "EPERM") => "无法写入 Aster 专用目录，请检查目录权限。",
        Some("E404" | "ETARGET") => "未找到该程序版本。请重新检查。",
        Some("EBADPLATFORM") => "当前系统或处理器架构不受支持。",
        Some("ETIMEDOUT" | "ECONNRESET" | "EAI_AGAIN" | "ENOTFOUND" | "ECONNREFUSED") => {
            "无法连接 npm 官方源。请检查网络后重试。"
        }
        _ => "命令执行失败。请检查网络、npm 和 Node.js 版本后重试。",
    }
}

fn run(cmd: &mut Command, control: &Control, timeout: Duration) -> Result<Vec<u8>> {
    ensure!(control.phase() != Phase::Cancelled, "操作已取消。");
    let mut output = tempfile::tempfile()?;
    let mut child = cmd
        .stdout(output.try_clone()?)
        .spawn()
        .context("无法启动程序。")?;
    let started = Instant::now();
    let status = loop {
        if control.phase() == Phase::Cancelled {
            stop_probe(&mut child);
            bail!("操作已取消。")
        }
        if started.elapsed() >= timeout {
            stop_probe(&mut child);
            bail!("操作超时，请检查网络或稍后重试。")
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(error) => {
                stop_probe(&mut child);
                return Err(error).context("读取程序状态失败。");
            }
        }
    };
    let bytes = output_bytes(&mut output)?;
    ensure!(status.success(), "{}", failure(&bytes));
    Ok(bytes)
}

fn output_bytes(output: &mut File) -> Result<Vec<u8>> {
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(16384).read_to_end(&mut bytes)?;
    Ok(bytes)
}
