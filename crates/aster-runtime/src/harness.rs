use crate::Protocol;

/// One launch profile in the single source of truth for agent runtimes.
/// Discovery and managed-host defaults derive from this table; UI catalogs
/// group launch profiles of one program by `product` and show the concise
/// product `label` (transport details belong in protocol metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Harness {
    pub id: &'static str,
    pub label: &'static str,
    /// Logical product/program this launch profile drives.
    pub product: &'static str,
    /// Preference order inside `product` (lower is preferred).
    pub product_rank: u8,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub protocol: &'static str,
    pub provider: &'static str,
    pub supported: bool,
    pub install_hint: &'static str,
}

impl Harness {
    pub fn protocol_kind(&self) -> Option<Protocol> {
        match self.protocol {
            "text" => Some(Protocol::Text),
            "acp" => Some(Protocol::Acp),
            "codex-app-server" => Some(Protocol::CodexApp),
            "codex" => Some(Protocol::Codex),
            "claude" => Some(Protocol::Claude),
            "pi-rpc" => Some(Protocol::PiRpc),
            _ => None,
        }
    }
}

/// Registry order is stable and keeps the historical six entries first; Pi
/// is appended as an RPC harness.
pub const HARNESSES: &[Harness] = &[
    Harness {
        id: "claude",
        label: "Claude Code",
        product: "claude",
        product_rank: 1,
        command: "claude-code-acp",
        args: &[],
        protocol: "acp",
        provider: "",
        supported: true,
        install_hint: "安装 claude-code-acp 并确保其在 PATH 中",
    },
    Harness {
        id: "codex",
        label: "Codex",
        product: "codex",
        product_rank: 2,
        command: "codex-acp",
        args: &[],
        protocol: "acp",
        provider: "",
        supported: true,
        install_hint: "安装 codex-acp 并确保其在 PATH 中",
    },
    Harness {
        id: "gemini",
        label: "Gemini",
        product: "gemini",
        product_rank: 0,
        command: "gemini",
        args: &["--experimental-acp"],
        protocol: "acp",
        provider: "",
        supported: true,
        install_hint: "安装 Gemini CLI 并确保其在 PATH 中",
    },
    // Keep launch profile identifiers separate so existing sessions keep
    // their runtime; `product` still groups them under one Harness entry.
    Harness {
        id: "codex-app",
        label: "Codex",
        product: "codex",
        product_rank: 0,
        command: "codex",
        args: &["app-server", "--listen", "stdio://"],
        protocol: "codex-app-server",
        provider: "OpenAI",
        supported: true,
        install_hint: "安装 Codex CLI 并确保其在 PATH 中",
    },
    Harness {
        id: "codex-cli",
        label: "Codex",
        product: "codex",
        product_rank: 1,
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
        protocol: "codex",
        provider: "OpenAI",
        supported: true,
        install_hint: "安装 Codex CLI 并确保其在 PATH 中",
    },
    Harness {
        id: "claude-cli",
        label: "Claude Code",
        product: "claude",
        product_rank: 0,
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
        protocol: "claude",
        provider: "Anthropic",
        supported: true,
        install_hint: "安装 Claude Code CLI 并确保其在 PATH 中",
    },
    // Pi RPC runs one long-lived JSONL process per turn. Tool flags,
    // extensions and session arguments are appended by the runtime from
    // the effective Aster access policy.
    Harness {
        id: "pi",
        label: "Pi",
        product: "pi",
        product_rank: 0,
        command: "pi",
        args: &["--mode", "rpc"],
        protocol: "pi-rpc",
        provider: "Pi",
        supported: true,
        install_hint: "安装 pi 并确保其在 PATH 中；使用 RPC（--mode rpc）驱动，工具与会话由 Aster 权限和运行时管理",
    },
];

pub fn harness(id: &str) -> Option<&'static Harness> {
    HARNESSES.iter().find(|harness| harness.id == id)
}

pub fn harnesses() -> &'static [Harness] {
    HARNESSES
}

/// Managed hosts scan every registry entry by default.
pub fn default_discovery_agents() -> Vec<String> {
    HARNESSES
        .iter()
        .map(|harness| harness.id.to_owned())
        .collect()
}

/// Supported entries, including basic-text profiles such as Pi.
pub fn supported_discovery_agents() -> Vec<String> {
    HARNESSES
        .iter()
        .filter(|harness| harness.supported)
        .map(|harness| harness.id.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn registry_has_unique_harnesses_and_all_supported_entries_have_drivers() {
        let mut ids = BTreeSet::new();
        for harness in HARNESSES {
            assert!(ids.insert(harness.id), "duplicate harness {}", harness.id);
            assert!(!harness.label.is_empty());
            assert!(!harness.command.is_empty());
            assert!(!harness.install_hint.is_empty());
            assert_eq!(
                harness.protocol_kind().is_some(),
                harness.supported,
                "{} protocol/support mismatch",
                harness.id
            );
        }
        assert!(harnesses().contains(harness("pi").unwrap()));
        let pi = harness("pi").unwrap();
        assert!(pi.supported);
        assert_eq!(pi.command, "pi");
        assert_eq!(pi.protocol_kind(), Some(Protocol::PiRpc));
        assert_eq!(pi.args, ["--mode", "rpc"]);
        assert_eq!(pi.label, "Pi");
        assert!(pi.install_hint.contains("RPC"));
        let products: BTreeSet<&str> = HARNESSES.iter().map(|harness| harness.product).collect();
        assert_eq!(products.len(), 4);
        for entry in HARNESSES {
            for transport in ["ACP", "RPC", "App Server", "CLI"] {
                assert!(
                    !entry.label.contains(transport),
                    "{} label carries {transport}",
                    entry.id
                );
            }
        }
        assert_eq!(default_discovery_agents().len(), HARNESSES.len());
        assert!(supported_discovery_agents().contains(&"pi".into()));
    }
}
