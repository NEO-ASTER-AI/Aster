use super::{ArtifactAction, Call, FlowAction, Reply, Task, WorkspaceAction as Op};
use serde::{Deserialize, Serialize};

/// A role applies to the shared host. Only the local control plane can act as Admin.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Viewer,
    Operator,
    Reviewer,
    Maintainer,
    Admin,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Reviewer => "reviewer",
            Self::Maintainer => "maintainer",
            Self::Admin => "admin",
        }
    }
    pub fn can_run(self) -> bool {
        !matches!(self, Self::Viewer)
    }
    pub fn can_review(self) -> bool {
        matches!(self, Self::Reviewer | Self::Maintainer | Self::Admin)
    }
    pub fn can_shell(self) -> bool {
        matches!(self, Self::Maintainer | Self::Admin)
    }
    pub fn permits(self, call: &Call) -> bool {
        match call {
            Call::ControlAgent { .. } => self.can_shell(),
            Call::Status
            | Call::Board
            | Call::Search { .. }
            | Call::Inbox
            | Call::MarkRead { .. }
            | Call::SetNotice { .. }
            | Call::UsageReport { .. }
            | Call::Usage { .. }
            | Call::Trash
            | Call::Sessions
            | Call::History { .. }
            | Call::Events { .. }
            | Call::Approvals { .. }
            | Call::RotateToken => true,
            Call::Memory { action, .. } => {
                use crate::MemoryAction::*;
                match action {
                    List { .. } | Get { .. } => self.can_run(),
                    Save { scope, .. } | Remove { scope, .. } | Undo { scope, .. } => {
                        if *scope == crate::MemoryScope::Session {
                            self.can_run()
                        } else {
                            self.can_shell()
                        }
                    }
                }
            }
            Call::Extension { action } => {
                use crate::ExtensionAction::*;
                match action {
                    Catalog | Routines => true,
                    UseSkill { .. } | Trigger { .. } => self.can_run(),
                    Servers | Services | Tools { .. } | Invoke { .. } | Result { .. } => {
                        self.can_review()
                    }
                    Install { .. }
                    | Uninstall { .. }
                    | Create { .. }
                    | Enable { .. }
                    | Remove { .. }
                    | Webhook { .. } => self == Self::Admin,
                }
            }
            Call::Workflow { action } => match action {
                FlowAction::List | FlowAction::Runs { .. } | FlowAction::Inspect { .. } => true,
                FlowAction::Save { .. } | FlowAction::Remove { .. } => self.can_review(),
                FlowAction::Answer { .. }
                | FlowAction::Start { .. }
                | FlowAction::Pause { .. }
                | FlowAction::Cancel { .. } => self.can_run(),
            },
            Call::Artifact { action } => match action {
                ArtifactAction::List { .. }
                | ArtifactAction::Versions { .. }
                | ArtifactAction::Read { .. } => true,
                ArtifactAction::Save { .. }
                | ArtifactAction::Comment { .. }
                | ArtifactAction::Resolve { .. } => self.can_run(),
                ArtifactAction::Publish { .. }
                | ArtifactAction::Shares { .. }
                | ArtifactAction::Revoke { .. } => self == Self::Admin,
            },
            Call::Workspace { action, .. } => match action {
                Op::List { .. }
                | Op::Read { .. }
                | Op::Find { .. }
                | Op::Download { .. }
                | Op::GitLog
                | Op::GitStatus
                | Op::GitDiff { .. }
                | Op::GitBranches
                | Op::ObserveGit { .. }
                | Op::Worktrees => true,
                Op::Write { .. }
                | Op::CreateFile { .. }
                | Op::RemoveFile { .. }
                | Op::Upload { .. }
                | Op::GitWrite { .. } => self.can_run(),
                Op::Terminals
                | Op::TerminalScreen { .. }
                | Op::ObserveTerminal { .. }
                | Op::OpenTerminal { .. }
                | Op::CloseTerminal { .. }
                | Op::Input { .. }
                | Op::Resize { .. } => self.can_shell(),
            },
            Call::Decide { .. } => self.can_review(),
            Call::Create { .. }
            | Call::WorktreeOptions { .. }
            | Call::CreateInWorktree { .. }
            | Call::Branch { .. }
            | Call::Pin { .. }
            | Call::PauseQueue { .. }
            | Call::Prioritize { .. }
            | Call::EditQueued { .. }
            | Call::Restore { .. }
            | Call::Delete { .. }
            | Call::Submit { .. }
            | Call::Steer { .. }
            | Call::AnswerQuestion { .. }
            | Call::Compose { .. }
            | Call::Attachment { .. }
            | Call::Rename { .. }
            | Call::Cancel { .. }
            | Call::Archive { .. }
            | Call::Fork { .. } => self.can_run(),
            Call::Devices
            | Call::Invite { .. }
            | Call::DeviceRole { .. }
            | Call::AuthorizeDevice { .. }
            | Call::PairStart { .. }
            | Call::PairConfirm { .. }
            | Call::PairRevoke { .. }
            | Call::Audit => self == Self::Admin,
        }
    }
    pub fn project(self, mut reply: Reply) -> Reply {
        let filter_task = |t: &mut Task| {
            if !self.can_review() {
                t.approval_details = None;
            }
            if !self.can_run() {
                t.steerable = false;
                t.questions.clear();
                t.files.clear();
                t.memories.clear();
            }
        };
        match &mut reply {
            Reply::Status { role, access, .. } => {
                *role = self;
                for caps in access.values_mut() {
                    caps.terminal &= self.can_shell();
                    caps.terminal_snapshots &= caps.terminal;
                    caps.write_files &= self.can_run();
                    caps.git_write &= self.can_run();
                    caps.worktrees &= self.can_run();
                }
            }
            Reply::History(tasks) => tasks.iter_mut().for_each(filter_task),
            Reply::Task(task) => filter_task(task),
            Reply::Events(events) => {
                for event in events {
                    // Keep the sequence so that redacted streams can still advance their cursor.
                    if (!self.can_shell() && event.kind.starts_with("Terminal"))
                        || (!self.can_review() && event.kind == "PermissionRequested")
                    {
                        event.text.clear();
                        event.kind = "Redacted".into();
                    }
                }
            }
            Reply::Approvals(items) if !self.can_review() => {
                for item in items {
                    item.details.clear();
                }
            }
            Reply::Approval(item) if !self.can_review() => item.details.clear(),
            _ => (),
        }
        reply
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invitation {
    pub id: String,
    pub code: String,
    pub role: Role,
    pub expires: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrollment {
    pub id: String,
    pub code: String,
    pub name: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub id: String,
    pub token: String,
    pub fingerprint: String,
}
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub seq: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub created: i64,
}
