use crate::{
    Agent, Protocol,
    harness::{HARNESSES, Harness, harness},
    managed_harness::{ManagedHarnesses, Package},
};
use anyhow::{Result, bail};
use aster_protocol::HarnessInfo;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const VERSION_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    pub cwd: PathBuf,
    #[serde(default)]
    pub agents: Vec<String>,
}

/// Result of one directory scan: runnable agents for configured supported
/// harnesses, plus the registry catalog with install/version state.
#[derive(Clone)]
pub struct DiscoveryScan {
    pub agents: BTreeMap<String, Agent>,
    pub harnesses: Vec<HarnessInfo>,
}

pub type Scan = DiscoveryScan;

pub(super) fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                let mut combined = drive;
                combined.push(path);
                Some(PathBuf::from(combined))
            })
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }
}

fn user_bin_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let Some(home) = home.filter(|home| home.is_absolute()) else {
        return Vec::new();
    };
    let dirs = vec![
        home.join(".local/bin"),
        home.join("bin"),
        home.join(".npm-global/bin"),
        home.join(".bun/bin"),
        home.join(".volta/bin"),
        home.join(".cargo/bin"),
        #[cfg(unix)]
        home.join(".local/share/mise/shims"),
    ];
    #[cfg(target_os = "macos")]
    let dirs = dirs
        .into_iter()
        .chain([home.join("Library/pnpm")])
        .collect();
    dirs
}

fn search_dirs_with_home(path: &OsStr, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push = |dir: PathBuf| {
        if !dir.is_absolute() {
            return;
        }
        let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if seen.insert(key) {
            dirs.push(dir);
        }
    };
    for dir in std::env::split_paths(path) {
        push(dir);
    }
    for dir in user_bin_dirs(home) {
        push(dir);
    }
    dirs
}

pub(super) fn search_dirs(path: &OsStr) -> Vec<PathBuf> {
    search_dirs_with_home(path, home_dir().as_deref())
}

fn find(command: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for directory in dirs {
        if !directory.is_absolute() {
            continue;
        }
        #[cfg(unix)]
        {
            // Dispatchers such as mise use argv[0] to select the tool. Resolve
            // the directory only, so both probes and turns still invoke "pi".
            if executable(&directory.join(command))
                && let Ok(path) = directory.canonicalize()
            {
                return Some(path.join(command));
            }
        }
        #[cfg(windows)]
        // Package shims ship an extensionless POSIX script alongside .cmd/.exe.
        // Windows cannot spawn the shell script directly (os error 193).
        for extension in std::env::var_os("PATHEXT")
            .unwrap_or_else(|| ".EXE;.CMD;.BAT".into())
            .to_string_lossy()
            .split(';')
            .filter(|extension| !extension.is_empty())
        {
            let candidate = directory.join(format!("{command}{}", extension.to_lowercase()));
            if executable(&candidate)
                && let Ok(path) = std::fs::canonicalize(candidate)
            {
                return Some(path);
            }
        }
    }
    None
}

pub(super) fn stop_probe(child: &mut Child) {
    // On Unix the child leads its own process group, so descendants that
    // inherited stdout are terminated with it.
    #[cfg(unix)]
    {
        let pid = child.id();
        if pid != 0 {
            unsafe {
                libc::killpg(pid as i32, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Probe a fixed `--version` invocation without a shell and with a short
/// timeout. Any failure degrades to no version rather than failing discovery.
fn probe_version(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command
        .arg("--version")
        .env_remove("ASTER_TOKEN")
        .env_remove("ASTER_RELAY_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().ok()?;
    let Some(stdout) = child.stdout.take() else {
        stop_probe(&mut child);
        return None;
    };
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut stdout = stdout;
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if bytes.len() < 4096 {
                        let take = (4096 - bytes.len()).min(read);
                        bytes.extend_from_slice(&buffer[..take]);
                    }
                }
            }
        }
        let _ = sender.send(bytes);
    });
    let deadline = Instant::now() + VERSION_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                stop_probe(&mut child);
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                stop_probe(&mut child);
                return None;
            }
        }
    };
    if !status.success() {
        stop_probe(&mut child);
        return None;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    let bytes = match receiver.recv_timeout(remaining) {
        Ok(bytes) => {
            let _ = reader.join();
            bytes
        }
        Err(_) => {
            stop_probe(&mut child);
            return None;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let version: String = line
        .chars()
        .filter(|character| !character.is_control())
        .take(120)
        .collect();
    (!version.is_empty()).then_some(version)
}

fn validate_requested(config: &Discovery) -> Result<Vec<&'static Harness>> {
    let mut requested = BTreeSet::new();
    let mut harnesses = Vec::new();
    for name in &config.agents {
        if !requested.insert(name) {
            bail!("duplicate discoverable agent {name}");
        }
        let candidate =
            harness(name).ok_or_else(|| anyhow::anyhow!("unknown discoverable agent {name}"))?;
        harnesses.push(candidate);
    }
    Ok(harnesses)
}

#[cfg(all(test, unix))]
fn scan_with_dirs(config: &Discovery, dirs: &[PathBuf]) -> Result<DiscoveryScan> {
    scan_directories(config, dirs, None)
}

pub(super) fn scan_directories(
    config: &Discovery,
    dirs: &[PathBuf],
    managed: Option<&ManagedHarnesses>,
) -> Result<DiscoveryScan> {
    let requested = validate_requested(config)?;
    let mut copies = BTreeMap::new();
    if let Some(managed) = managed {
        for harness in &requested {
            if let Some(package) = Package::for_id(harness.id) {
                copies
                    .entry(harness.command)
                    .or_insert_with(|| managed.active(package, dirs));
            }
        }
    }
    let copy = |command: &str| {
        copies
            .get(command)
            .and_then(|copy| copy.as_ref().ok()?.as_ref())
    };
    let found: Vec<Option<PathBuf>> = HARNESSES
        .iter()
        .map(|harness| {
            // A broken explicit choice must not silently run a different
            // executable with the same name from PATH.
            match copies.get(harness.command) {
                Some(Err(_)) => None,
                Some(Ok(Some(release))) => Some(release.entry.clone()),
                _ => find(harness.command, dirs),
            }
        })
        .collect();
    let requested_ids: BTreeSet<&str> = requested.iter().map(|harness| harness.id).collect();
    let probe: BTreeSet<PathBuf> = HARNESSES
        .iter()
        .zip(&found)
        .filter(|(harness, _)| {
            requested_ids.contains(harness.id)
                && copy(harness.command).is_none_or(|r| r.version.is_none())
        })
        .filter_map(|(_, path)| path.clone())
        .collect();
    let versions: BTreeMap<PathBuf, String> = std::thread::scope(|scope| {
        let handles: Vec<_> = probe
            .iter()
            .cloned()
            .map(|path| {
                scope.spawn(move || {
                    let version = probe_version(&path).unwrap_or_default();
                    (path, version)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    });
    let harnesses = HARNESSES
        .iter()
        .zip(&found)
        .map(|(harness, path)| {
            let path = path.as_ref();
            let release = copy(harness.command);
            HarnessInfo {
                id: harness.id.to_owned(),
                label: harness.label.to_owned(),
                command: release.map_or(harness.command, |r| r.command).to_owned(),
                protocol: harness.protocol.to_owned(),
                provider: harness.provider.to_owned(),
                supported: harness.supported,
                installed: path.is_some(),
                version: release
                    .and_then(|r| r.version.as_ref().map(ToString::to_string))
                    .or_else(|| path.and_then(|path| versions.get(path).cloned()))
                    .unwrap_or_default(),
                path: path
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                install_hint: harness.install_hint.to_owned(),
            }
        })
        .collect::<Vec<_>>();
    let mut agents = BTreeMap::new();
    for candidate in requested {
        if !candidate.supported {
            continue;
        }
        let Some(protocol) = candidate.protocol_kind() else {
            continue;
        };
        let index = HARNESSES
            .iter()
            .position(|harness| harness.id == candidate.id)
            .expect("requested harness belongs to registry");
        let Some(program) = &found[index] else {
            continue;
        };
        let mut args = Vec::new();
        let program = match copy(candidate.command) {
            Some(release) => {
                if let Some(node) = &release.node {
                    args.push(release.entry.to_string_lossy().into_owned());
                    node
                } else {
                    program
                }
            }
            None => program,
        };
        if candidate.id == "gemini" && copy(candidate.command).is_some() {
            args.push("--acp".into());
        } else {
            args.extend(candidate.args.iter().map(|arg| (*arg).to_owned()));
        }
        let agent = Agent {
            program: program.clone(),
            args,
            cwd: config.cwd.clone(),
            timeout_secs: 600,
            protocol,
            model: String::new(),
            provider: candidate.provider.into(),
            env: BTreeMap::new(),
            resume: matches!(protocol, Protocol::Acp | Protocol::PiRpc),
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        agents.insert(candidate.id.to_owned(), agent);
    }
    Ok(DiscoveryScan { agents, harnesses })
}

pub fn scan(config: &Discovery) -> Result<DiscoveryScan> {
    scan_with_harnesses(config, None)
}

/// Managed copies are only enabled by a desktop embedding its own server.
pub fn scan_with_harnesses(
    config: &Discovery,
    managed: Option<&ManagedHarnesses>,
) -> Result<DiscoveryScan> {
    let dirs = search_dirs(&std::env::var_os("PATH").unwrap_or_default());
    scan_directories(config, &dirs, managed)
}

pub fn discover(config: &Discovery) -> Result<BTreeMap<String, Agent>> {
    Ok(scan(config)?.agents)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn reject_repeated_missing_candidates_and_skip_relative_path_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex-cli".into(), "codex-cli".into()],
        };
        assert!(scan_with_dirs(&config, &[dir.path().to_path_buf()]).is_err());
        config.agents.pop();
        let path = std::env::join_paths([Path::new("."), Path::new(""), dir.path()]).unwrap();
        let dirs = search_dirs_with_home(&path, Some(dir.path()));
        assert!(dirs.iter().all(|dir| dir.is_absolute()));
        assert!(!dirs.contains(&PathBuf::new()));
        assert!(
            scan_with_dirs(&config, &[PathBuf::from("relative")])
                .unwrap()
                .agents
                .is_empty()
        );
        assert!(
            scan_with_dirs(
                &Discovery {
                    cwd: dir.path().into(),
                    agents: vec!["unknown".into()]
                },
                dirs.as_slice()
            )
            .is_err()
        );
    }

    #[test]
    fn finds_only_requested_executable_agents() {
        let dir = tempfile::tempdir().unwrap();
        let command = script(dir.path(), "codex-acp", "printf '1.2.3\\n'");
        std::fs::write(dir.path().join("gemini"), "not executable").unwrap();
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex".into(), "gemini".into()],
        };
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        assert_eq!(found.agents.len(), 1);
        assert_eq!(
            found.agents["codex"].program,
            command.canonicalize().unwrap()
        );
        assert!(found.agents["codex"].args.is_empty());
        let codex = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "codex")
            .unwrap();
        assert!(codex.installed && codex.supported);
        assert_eq!(
            codex.path,
            command.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(codex.version, "1.2.3");
    }

    #[test]
    fn search_path_appends_deduped_user_bin_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let local = home.join(".local/bin");
        std::fs::create_dir_all(&local).unwrap();
        let path = std::env::join_paths([Path::new("relative"), local.as_path(), local.as_path()])
            .unwrap();
        let dirs = search_dirs_with_home(&path, Some(&home));
        assert_eq!(dirs.iter().filter(|dir| **dir == local).count(), 1);
        assert!(dirs.iter().any(|dir| *dir == home.join("bin")));
        assert!(dirs.iter().all(|dir| dir.is_absolute()));

        script(&local, "claude", "printf '4.5.6\\n'");
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["claude-cli".into()],
        };
        let found = scan_with_dirs(&config, &dirs).unwrap();
        assert_eq!(
            found.agents["claude-cli"].program,
            local.join("claude").canonicalize().unwrap()
        );
        let claude = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "claude-cli")
            .unwrap();
        assert_eq!(claude.version, "4.5.6");
    }

    #[test]
    fn discovery_agents_default_to_empty_and_unrequested_binaries_are_not_spawned() {
        let config: Discovery = serde_json::from_str(r#"{"cwd":"/tmp"}"#).unwrap();
        assert!(config.agents.is_empty());

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("probed");
        script(
            dir.path(),
            "pi",
            &format!("printf x > '{}'; printf '1.2.3\\n'", marker.display()),
        );
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex-cli".into()],
        };
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        assert!(found.agents.is_empty());
        let pi = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "pi")
            .unwrap();
        assert!(pi.installed);
        assert_eq!(
            pi.path,
            dir.path()
                .join("pi")
                .canonicalize()
                .unwrap()
                .to_string_lossy()
        );
        assert!(pi.version.is_empty());
        assert!(
            !marker.exists(),
            "unrequested harness must only be stat up to find"
        );
    }

    #[test]
    fn large_version_output_is_drained_concurrently() {
        let dir = tempfile::tempdir().unwrap();
        script(
            dir.path(),
            "pi",
            "printf '7.8.9\\n'; yes x | head -c 200000",
        );
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["pi".into()],
        };
        let started = Instant::now();
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        let pi = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "pi")
            .unwrap();
        assert_eq!(pi.version, "7.8.9");
    }

    #[test]
    fn version_failures_degrade_without_hiding_installed_program() {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), "codex", "exit 7");
        script(
            dir.path(),
            "gemini",
            "printf 'still running'; sleep 5 & wait",
        );
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex-cli".into(), "gemini".into()],
        };
        let started = Instant::now();
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(found.agents.len(), 2);
        let codex = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "codex-cli")
            .unwrap();
        assert!(codex.installed);
        assert!(codex.version.is_empty());
        let gemini = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "gemini")
            .unwrap();
        assert!(gemini.installed);
        assert!(gemini.version.is_empty());
    }

    #[tokio::test]
    async fn pi_shim_keeps_its_command_name_for_versions_and_model_discovery() {
        let home = tempfile::tempdir().unwrap();
        let shims = home.path().join(".local/share/mise/shims");
        std::fs::create_dir_all(&shims).unwrap();
        let dispatcher = script(
            home.path(),
            "mise",
            r#"
            [ "${0##*/}" = pi ] || exit 1
            if [ "$1" = --version ]; then echo 1.12.0; exit; fi
            read -r models && read -r levels && read -r state || exit 1
            echo '{"type":"response","id":"models","success":true,"data":{"models":[{"provider":"local","id":"gateway/auto/model","name":"Local"}]}}'
            echo '{"type":"response","id":"levels","success":true,"data":{"levels":[]}}'
            echo '{"type":"response","id":"state","success":true,"data":{"model":{"provider":"local","id":"gateway/auto/model"}}}'
            "#,
        );
        std::os::unix::fs::symlink(dispatcher, shims.join("pi")).unwrap();
        let config = Discovery {
            cwd: home.path().into(),
            agents: vec!["pi".into()],
        };
        let dirs = search_dirs_with_home(OsStr::new(""), Some(home.path()));
        let found = scan_with_dirs(&config, &dirs).unwrap();
        let pi = &found.agents["pi"];
        assert_eq!(pi.program, shims.canonicalize().unwrap().join("pi"));
        let info = found.harnesses.iter().find(|h| h.id == "pi").unwrap();
        assert_eq!(info.version, "1.12.0");
        let choices = crate::turn_choices("pi", pi).await.unwrap();
        assert_eq!(choices.models.len(), 1);
        assert_eq!(choices.models[0].model, "local/gateway/auto/model");
        assert!(choices.models[0].is_default);
        std::fs::remove_file(&pi.program).unwrap();
        assert!(crate::turn_choices("pi", pi).await.is_err());
    }

    #[test]
    fn pi_uses_rpc_profile_with_native_resume() {
        let dir = tempfile::tempdir().unwrap();
        let pi = script(
            dir.path(),
            "pi",
            "test \"$#\" = 1 && test \"$1\" = --version && printf '0.9.1\\n'",
        );
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["pi".into(), "codex-cli".into()],
        };
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        let agent = &found.agents["pi"];
        assert_eq!(agent.protocol, Protocol::PiRpc);
        assert_eq!(agent.args, ["--mode", "rpc"]);
        assert!(agent.resume);
        let info = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "pi")
            .unwrap();
        assert!(info.supported);
        assert!(info.installed);
        assert_eq!(info.version, "0.9.1");
        assert_eq!(info.path, pi.canonicalize().unwrap().to_string_lossy());
        assert_eq!(info.command, "pi");
        assert_eq!(info.protocol, "pi-rpc");
        assert_eq!(info.label, "Pi");
        assert!(info.install_hint.contains("RPC"));
    }

    #[test]
    fn harness_scan_lists_registry_entries_even_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["pi".into()],
        };
        let found = scan_with_dirs(&config, &[dir.path().to_path_buf()]).unwrap();
        assert!(found.agents.is_empty());
        assert_eq!(found.harnesses.len(), HARNESSES.len());
        let pi = found
            .harnesses
            .iter()
            .find(|harness| harness.id == "pi")
            .unwrap();
        assert!(!pi.installed);
        assert!(pi.version.is_empty());
        assert!(pi.path.is_empty());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn extensionless_shell_script_alone_is_not_a_windows_executable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pi"),
            "#!/bin/sh\nexec node \"$0-launcher.js\" \"$@\"\n",
        )
        .unwrap();
        let dirs = [dir.path().to_path_buf()];
        assert!(find("pi", &dirs).is_none());
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["pi".into()],
        };
        let found = scan_directories(&config, &dirs, None).unwrap();
        assert!(found.agents.is_empty());
        assert!(
            !found
                .harnesses
                .iter()
                .find(|h| h.id == "pi")
                .unwrap()
                .installed
        );
    }

    #[tokio::test]
    async fn cmd_shim_wins_over_extensionless_script_for_version_and_models() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("pi"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            dir.path().join("pi.cmd"),
            r#"@echo off
if "%~1"=="--version" (
  echo 1.12.0
  exit /b 0
)
echo {"type":"response","id":"models","success":true,"data":{"models":[{"provider":"local","id":"test-model","name":"Test Model"}]}}
echo {"type":"response","id":"levels","success":true,"data":{"levels":[]}}
echo {"type":"response","id":"state","success":true,"data":{"model":{"provider":"local","id":"test-model"}}}
ping -n 2 127.0.0.1 >nul
"#,
        )
        .unwrap();
        let dirs = [dir.path().to_path_buf()];
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["pi".into()],
        };
        let found = scan_directories(&config, &dirs, None).unwrap();
        let pi = &found.agents["pi"];
        assert_eq!(
            pi.program,
            dir.path().join("pi.cmd").canonicalize().unwrap()
        );
        let info = found.harnesses.iter().find(|h| h.id == "pi").unwrap();
        assert_eq!(info.version, "1.12.0");
        let choices = crate::turn_choices("pi", pi).await.unwrap();
        assert_eq!(choices.models.len(), 1);
        assert_eq!(choices.models[0].model, "local/test-model");
        assert!(choices.models[0].is_default);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
