use crate::{Agent, Protocol};
use anyhow::{Result, bail};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    pub cwd: PathBuf,
    pub agents: Vec<String>,
}

struct Candidate {
    name: &'static str,
    command: &'static str,
    args: &'static [&'static str],
    protocol: Protocol,
    provider: &'static str,
}

const CANDIDATES: &[Candidate] = &[
    Candidate {
        name: "claude",
        command: "claude-code-acp",
        args: &[],
        protocol: Protocol::Acp,
        provider: "",
    },
    Candidate {
        name: "codex",
        command: "codex-acp",
        args: &[],
        protocol: Protocol::Acp,
        provider: "",
    },
    Candidate {
        name: "gemini",
        command: "gemini",
        args: &["--experimental-acp"],
        protocol: Protocol::Acp,
        provider: "",
    },
    // Keep ACP and vendor CLI identifiers separate. Installing an unrelated
    // executable must never change the runtime for an existing session.
    Candidate {
        name: "codex-app",
        command: "codex",
        args: &["app-server", "--listen", "stdio://"],
        protocol: Protocol::CodexApp,
        provider: "OpenAI",
    },
    Candidate {
        name: "codex-cli",
        command: "codex",
        args: &[
            "exec",
            "--json",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "--no-subagents",
            "--ignore-user-config",
            "--no-read-memories",
            "--web-search",
            "disabled",
        ],
        protocol: Protocol::Codex,
        provider: "OpenAI",
    },
    Candidate {
        name: "claude-cli",
        command: "claude",
        args: &[
            "-p",
            "--verbose",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--safe-mode",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--tools",
            "",
        ],
        protocol: Protocol::Claude,
        provider: "Anthropic",
    },
];

fn executable(path: &Path) -> bool {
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

fn find(command: &str, path: &OsStr) -> Option<PathBuf> {
    for directory in std::env::split_paths(path) {
        if !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(command);
        if executable(&candidate) {
            return std::fs::canonicalize(candidate).ok();
        }
        #[cfg(windows)]
        for extension in std::env::var_os("PATHEXT")
            .unwrap_or_else(|| ".EXE;.CMD;.BAT".into())
            .to_string_lossy()
            .split(';')
        {
            let candidate = directory.join(format!("{command}{}", extension.to_lowercase()));
            if executable(&candidate) {
                return std::fs::canonicalize(candidate).ok();
            }
        }
    }
    None
}

fn discover_in(config: &Discovery, path: &OsStr) -> Result<BTreeMap<String, Agent>> {
    let mut found = BTreeMap::new();
    let mut requested = BTreeSet::new();
    for name in &config.agents {
        if !requested.insert(name) {
            bail!("duplicate discoverable agent {name}");
        }
        let candidate = CANDIDATES
            .iter()
            .find(|candidate| candidate.name == name)
            .ok_or_else(|| anyhow::anyhow!("unknown discoverable agent {name}"))?;
        let Some(program) = find(candidate.command, path) else {
            continue;
        };
        let agent = Agent {
            program,
            args: candidate.args.iter().map(|arg| (*arg).into()).collect(),
            cwd: config.cwd.clone(),
            timeout_secs: 600,
            protocol: candidate.protocol,
            model: String::new(),
            provider: candidate.provider.into(),
            env: BTreeMap::new(),
            resume: matches!(candidate.protocol, Protocol::Acp),
            model_allowlist: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            base_url: String::new(),
            api_key_file: None,
            stream: true,
        };
        found.insert(candidate.name.to_owned(), agent);
    }
    Ok(found)
}

pub fn discover(config: &Discovery) -> Result<BTreeMap<String, Agent>> {
    discover_in(config, &std::env::var_os("PATH").unwrap_or_default())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reject_repeated_missing_candidates_and_skip_relative_path_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex-cli".into(), "codex-cli".into()],
        };
        assert!(discover_in(&config, dir.path().as_os_str()).is_err());
        config.agents.pop();
        let path = std::env::join_paths([Path::new("."), Path::new(""), dir.path()]).unwrap();
        assert!(discover_in(&config, &path).unwrap().is_empty());
    }

    #[test]
    fn finds_only_requested_executable_agents() {
        let dir = tempfile::tempdir().unwrap();
        let command = dir.path().join("codex-acp");
        std::fs::write(&command, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.path().join("gemini"), "not executable").unwrap();
        let config = Discovery {
            cwd: dir.path().into(),
            agents: vec!["codex".into(), "gemini".into()],
        };
        let found = discover_in(&config, dir.path().as_os_str()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found["codex"].program, command.canonicalize().unwrap());
        assert!(found["codex"].args.is_empty());
        assert!(
            discover_in(
                &Discovery {
                    cwd: dir.path().into(),
                    agents: vec!["unknown".into()]
                },
                dir.path().as_os_str()
            )
            .is_err()
        );
    }
}
