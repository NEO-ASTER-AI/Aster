//! Per-task bearer tokens for the loopback agent tool gateway.
//!
//! Tokens are short lived, bound to one task/session and stored only as
//! SHA-256 digests so a memory dump never yields a usable credential.
use aster_protocol::PermissionMode;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_SCOPES: usize = 256;
const PREFIX: &str = "aster_agent_";

/// Hex SHA-256 used for approval previews and stable tool-name suffixes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct TaskScope {
    pub task_id: String,
    pub session_id: String,
    pub agent: String,
    pub cwd: PathBuf,
    pub expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
}

impl TaskScope {
    pub fn expired(&self, now: i64) -> bool {
        self.expires_at <= now
    }
}

pub struct AgentGateway {
    endpoint: String,
    scopes: Mutex<BTreeMap<[u8; 32], TaskScope>>,
}

impl AgentGateway {
    pub fn new(endpoint: String) -> Self {
        Self {
            endpoint,
            scopes: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn digest(token: &str) -> [u8; 32] {
        Sha256::digest(token.as_bytes()).into()
    }

    fn now() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs() as i64)
            .unwrap_or_default()
    }

    /// Issue a fresh token for `scope`. Returns `None` when the table is full
    /// so the caller can skip gateway injection instead of evicting a live task.
    pub fn issue(&self, scope: TaskScope) -> Option<String> {
        self.cleanup();
        let mut scopes = self.scopes.lock().ok()?;
        if scopes.len() >= MAX_SCOPES {
            return None;
        }
        let token = aster_storage::random_agent_token();
        scopes.insert(Self::digest(&token), scope);
        Some(token)
    }

    pub fn revoke(&self, token: &str) {
        if !token.starts_with(PREFIX) {
            return;
        }
        if let Ok(mut scopes) = self.scopes.lock() {
            scopes.remove(&Self::digest(token));
        }
    }

    pub fn resolve(&self, token: &str) -> Option<TaskScope> {
        if !token.starts_with(PREFIX) {
            return None;
        }
        let now = Self::now();
        let mut scopes = self.scopes.lock().ok()?;
        scopes.retain(|_, scope| !scope.expired(now));
        scopes.get(&Self::digest(token)).cloned()
    }

    pub fn cleanup(&self) {
        let now = Self::now();
        if let Ok(mut scopes) = self.scopes.lock() {
            scopes.retain(|_, scope| !scope.expired(now));
        }
    }

    #[cfg(test)]
    fn keys(&self) -> Vec<[u8; 32]> {
        self.scopes
            .lock()
            .unwrap()
            .keys()
            .copied()
            .collect::<Vec<_>>()
    }
}

/// Revokes the issued token when the task ends by completion, error, timeout,
/// cancellation or unwinding panic.
pub struct Lease<'a> {
    gateway: &'a AgentGateway,
    token: String,
}

impl<'a> Lease<'a> {
    pub fn new(gateway: &'a AgentGateway, token: String) -> Self {
        Self { gateway, token }
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.gateway.revoke(&self.token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(task: &str, expires_at: i64) -> TaskScope {
        TaskScope {
            task_id: task.into(),
            session_id: format!("session-{task}"),
            agent: "pi".into(),
            cwd: PathBuf::from("/tmp"),
            expires_at,
            permission_mode: None,
        }
    }

    #[test]
    fn tokens_resolve_only_while_live_and_store_only_digests() {
        let gateway = AgentGateway::new("http://127.0.0.1:1/agent-mcp".into());
        let now = AgentGateway::now();
        let token = gateway.issue(scope("t1", now + 60)).unwrap();
        assert!(token.starts_with(PREFIX));
        assert_eq!(token.len(), PREFIX.len() + 64);
        assert!(
            token[PREFIX.len()..]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let keys = gateway.keys();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0], AgentGateway::digest(&token));
        assert_ne!(keys[0], AgentGateway::digest("other"));
        assert!(!format!("{:?}", keys).contains(&token));
        let resolved = gateway.resolve(&token).unwrap();
        assert_eq!(resolved.task_id, "t1");
        assert_eq!(resolved.session_id, "session-t1");
        let serialized = serde_json::to_string(&resolved).unwrap();
        assert!(!serialized.contains(&token));
        assert_eq!(gateway.resolve("aster_agent_bad"), None);
        assert_eq!(gateway.resolve("not-a-token"), None);
        assert_eq!(gateway.resolve(&format!("{token}x")), None);

        gateway.revoke(&token);
        assert_eq!(gateway.resolve(&token), None);
        assert!(gateway.keys().is_empty());
    }

    #[test]
    fn expired_and_overflowing_scopes_are_dropped() {
        let gateway = AgentGateway::new("http://127.0.0.1:1/agent-mcp".into());
        let now = AgentGateway::now();
        let expired = gateway.issue(scope("expired", now - 1)).unwrap();
        assert_eq!(gateway.resolve(&expired), None);
        let live = gateway.issue(scope("live", now + 3600)).unwrap();
        for index in 0..MAX_SCOPES - 1 {
            gateway
                .issue(scope(&format!("t{index}"), now + 3600))
                .unwrap();
        }
        assert_eq!(gateway.issue(scope("overflow", now + 3600)), None);
        assert!(gateway.resolve(&live).is_some());
        gateway.cleanup();
        assert_eq!(gateway.keys().len(), MAX_SCOPES);
        assert!(gateway.resolve(&live).is_some());
    }

    #[test]
    fn lease_revokes_on_drop_and_issued_tokens_are_unique() {
        let gateway = AgentGateway::new("http://127.0.0.1:1/agent-mcp".into());
        let now = AgentGateway::now();
        let token = gateway.issue(scope("t1", now + 60)).unwrap();
        {
            let _lease = Lease::new(&gateway, token.clone());
            assert!(gateway.resolve(&token).is_some());
        }
        assert!(gateway.resolve(&token).is_none());
        let tokens: std::collections::BTreeSet<_> = (0..32)
            .map(|index| {
                gateway
                    .issue(scope(&format!("u{index}"), now + 60))
                    .unwrap()
            })
            .collect();
        assert_eq!(tokens.len(), 32);
    }
}
