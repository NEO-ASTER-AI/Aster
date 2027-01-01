//! Portable definitions for server-side workflows and versioned deliverables.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub revision: u32,
    pub nodes: Vec<Node>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub key: String,
    pub next: Option<String>,
    pub step: Step,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Agent {
        agent: String,
        prompt: String,
    },
    Approval {
        message: String,
        on_deny: Option<String>,
    },
    Question {
        question: String,
    },
    Condition {
        contains: String,
        otherwise: String,
    },
    Artifact {
        title: String,
        format: Format,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FlowAction {
    Save {
        workflow: Workflow,
    },
    List,
    Remove {
        id: String,
        revision: u32,
    },
    Start {
        id: String,
        session: String,
        input: String,
        request_id: String,
    },
    Runs {
        session: Option<String>,
    },
    Inspect {
        run: String,
    },
    Answer {
        run: String,
        node: String,
        text: String,
    },
    Pause {
        run: String,
        paused: bool,
    },
    Cancel {
        run: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowRun {
    pub id: String,
    pub session: String,
    pub flow: String,
    pub name: String,
    pub node: Option<String>,
    pub state: String,
    pub paused: bool,
    pub task: Option<String>,
    pub approval: Option<String>,
    pub question: Option<String>,
    pub output: String,
    pub error: Option<String>,
    pub updated: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStep {
    pub node: String,
    pub state: String,
    pub reference: Option<String>,
    pub created: i64,
    /// Derived from the immutable specification saved when this run started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<RunTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunTarget {
    Agent {
        agent: String,
        session: Option<String>,
    },
    Approval,
    Question,
    Condition,
    Artifact {
        title: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Markdown,
    Text,
    Html,
    Sheet,
    Slides,
    Canvas,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Text => "txt",
            Self::Html => "html",
            Self::Sheet => "csv",
            Self::Slides => "md",
            Self::Canvas => "json",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub session: String,
    pub title: String,
    pub format: Format,
    pub version: u32,
    pub size: u64,
    pub created: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub artifact: Artifact,
    pub content: String,
    pub comments: Vec<Comment>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub anchor: String,
    pub body: String,
    pub resolved: bool,
    pub created: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArtifactAction {
    List {
        session: Option<String>,
    },
    Save {
        session: String,
        id: Option<String>,
        expected: u32,
        title: String,
        format: Format,
        content: String,
    },
    Versions {
        id: String,
    },
    Read {
        id: String,
        version: Option<u32>,
    },
    Comment {
        id: String,
        version: u32,
        anchor: String,
        body: String,
    },
    Resolve {
        comment: String,
        resolved: bool,
    },
    Publish {
        id: String,
        version: u32,
        expires_in: u32,
        password: Option<String>,
    },
    Shares {
        id: String,
    },
    Revoke {
        share: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Share {
    pub id: String,
    pub artifact: String,
    pub version: u32,
    pub expires: i64,
    pub protected: bool,
    pub revoked: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRead {
    pub key: String,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedDocument {
    pub title: String,
    pub format: Format,
    pub version: u32,
    pub content: String,
}
