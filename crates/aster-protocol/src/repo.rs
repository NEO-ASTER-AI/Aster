//! GitHub repository search and clone-then-register jobs on a host. Admin-only;
//! never carries GitHub tokens in URLs or replies.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoCandidate {
    pub full_name: String,
    pub url: String,
    pub description: String,
    pub private: bool,
    pub visibility: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoSearchResult {
    #[serde(default)]
    pub query: String,
    pub gh_available: bool,
    pub gh_signed_in: bool,
    pub items: Vec<RepoCandidate>,
    pub note: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoCloneKind {
    #[default]
    Idle,
    Running,
    Cloned,
    Failed,
    Cancelled,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoCloneState {
    pub kind: RepoCloneKind,
    pub id: String,
    pub root: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RepoAction {
    Search {
        query: String,
    },
    CloneStart {
        id: String,
        url: String,
        parent_dir: String,
    },
    CloneStatus {
        #[serde(default)]
        id: Option<String>,
    },
    CloneCancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepoReply {
    Search(RepoSearchResult),
    Clone(RepoCloneState),
}
