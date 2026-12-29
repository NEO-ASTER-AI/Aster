//! Explicit, immutable context for a single turn. Never accept client file paths.
use serde::{Deserialize, Serialize};

pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_MEMORIES: usize = 12;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentInput {
    pub name: String,
    pub base64: String,
    pub sha256: String,
}

impl std::fmt::Debug for AttachmentInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentInput")
            .field("encoded_bytes", &self.base64.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Session,
    Project,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRef {
    pub id: String,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub revision: i64,
    pub scope: MemoryScope,
    pub title: String,
    pub text: String,
    pub deleted: bool,
    pub updated: i64,
}

impl Memory {
    pub fn reference(&self) -> MemoryRef {
        MemoryRef {
            id: self.id.clone(),
            revision: self.revision,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryAction {
    List {
        #[serde(default)]
        query: String,
        #[serde(default)]
        deleted: bool,
    },
    Get {
        id: String,
    },
    Save {
        scope: MemoryScope,
        previous: Option<MemoryRef>,
        title: String,
        text: String,
    },
    Remove {
        scope: MemoryScope,
        previous: MemoryRef,
    },
    Undo {
        scope: MemoryScope,
        previous: MemoryRef,
    },
}
