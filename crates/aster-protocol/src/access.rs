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
            Call::DevTools { action } => match action {
                crate::DevToolAction::Status | crate::DevToolAction::LoginStatus { .. } => true,
                crate::DevToolAction::Save { .. }
                | crate::DevToolAction::LoginStart
                | crate::DevToolAction::LoginToken { .. }
                | crate::DevToolAction::LoginCancel
                | crate::DevToolAction::Logout { .. } => self == Self::Admin,
            },
            Call::Status
            | Call::Board
            | Call::Search { .. }
            | Call::Inbox
            | Call::Later { .. }
            | Call::LaterList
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
            Call::DraftMemory { action, .. } => {
                use crate::MemoryAction::*;
                match action {
                    List { .. } | Get { .. } => self.can_run(),
                    Save { scope, .. } | Remove { scope, .. } | Undo { scope, .. } => {
                        *scope != crate::MemoryScope::Session && self.can_shell()
                    }
                }
            }
            Call::Extension { action } => {
                use crate::ExtensionAction::*;
                match action {
                    Catalog | Routines => true,
                    UseSkill { .. } | Trigger { .. } => self.can_run(),
                    RoutineRuns { .. }
                    | Servers
                    | Services
                    | Tools { .. }
                    | Invoke { .. }
                    | Result { .. } => self.can_review(),
                    AddServer { .. } | RemoveServer { .. } => self == Self::Admin,
                    Install { .. }
                    | ImportLocalSkill { .. }
                    | Uninstall { .. }
                    | Create { .. }
                    | UpdateRoutine { .. }
                    | Enable { .. }
                    | Remove { .. }
                    | Webhook { .. } => self == Self::Admin,
                    PreviewSchedule { .. } | RemoteCatalogStatus | McpOAuthStatus { .. } => true,
                    ModelRequests { .. } | ScanCliHistory { .. } | SearchCount { .. } => {
                        self.can_review()
                    }
                    GetProjectConfig { .. } => self.can_run(),
                    ImportCliHistory { .. } => self.can_run(),
                    AddServerAdvanced { .. }
                    | StartMcpOAuth { .. }
                    | CompleteMcpOAuth { .. }
                    | SaveRoutine { .. }
                    | SetRemoteCatalog { .. }
                    | SyncRemoteCatalog
                    | SaveProjectConfig { .. } => self == Self::Admin,
                }
            }
            Call::Workflow { action } => match action {
                FlowAction::List | FlowAction::Runs { .. } | FlowAction::Inspect { .. } => true,
                FlowAction::Save { .. } | FlowAction::Remove { .. } => self.can_review(),
                FlowAction::Answer { .. }
                | FlowAction::AnswerStep { .. }
                | FlowAction::Retry { .. }
                | FlowAction::Start { .. }
                | FlowAction::Pause { .. }
                | FlowAction::Cancel { .. }
                | FlowAction::Rerun { .. } => self.can_run(),
                FlowAction::Policies | FlowAction::FeatureDetail { .. } => true,
                FlowAction::ApproveVersion { .. } | FlowAction::SetApprovalPolicy { .. } => {
                    self.can_review()
                }
            },
            Call::Bot { action } => match action {
                crate::BotAction::List
                | crate::BotAction::Get { .. }
                | crate::BotAction::Sessions { .. }
                | crate::BotAction::Tasks { .. }
                | crate::BotAction::MemoryList { .. }
                | crate::BotAction::Files { .. }
                | crate::BotAction::FileRead { .. }
                | crate::BotAction::AuditLog { .. } => true,
                crate::BotAction::Send { .. }
                | crate::BotAction::NewSession { .. }
                | crate::BotAction::MemorySave { .. }
                | crate::BotAction::MemoryRemove { .. }
                | crate::BotAction::MemoryUndo { .. } => self.can_run(),
                crate::BotAction::Create { .. }
                | crate::BotAction::BrowseWorkspace { .. }
                | crate::BotAction::Update { .. }
                | crate::BotAction::SaveSettings { .. }
                | crate::BotAction::SetAgent { .. }
                | crate::BotAction::Delete { .. }
                | crate::BotAction::SetStatus { .. }
                | crate::BotAction::Webhook { .. }
                | crate::BotAction::TestSsh { .. }
                | crate::BotAction::Export { .. } => self == Self::Admin,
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
                | Op::GitHistoryPage { .. }
                | Op::GitCommitDetail { .. }
                | Op::GitCommitFileDiff { .. }
                | Op::GitStatus
                | Op::GitDiff { .. }
                | Op::GitBranches
                | Op::ObserveGit { .. }
                | Op::Worktrees => true,
                Op::Write { .. }
                | Op::CreateFile { .. }
                | Op::RemoveFile { .. }
                | Op::RestoreFileChange { .. }
                | Op::PreviewTurnFiles { .. }
                | Op::RestoreTurnFiles { .. }
                | Op::RestoreTurnWithConversation { .. }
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
            // Project-rooted workspace writes apply immediately (no session approval
            // row exists), so they require can_review() rather than can_run() to
            // prevent Operator callers from bypassing review.
            Call::ProjectWorkspace { action, .. } => match action {
                Op::List { .. }
                | Op::Read { .. }
                | Op::Find { .. }
                | Op::Download { .. }
                | Op::GitLog
                | Op::GitHistoryPage { .. }
                | Op::GitCommitDetail { .. }
                | Op::GitCommitFileDiff { .. }
                | Op::GitStatus
                | Op::GitDiff { .. }
                | Op::GitBranches
                | Op::ObserveGit { .. }
                | Op::Worktrees => true,
                Op::Write { .. }
                | Op::CreateFile { .. }
                | Op::RemoveFile { .. }
                | Op::Upload { .. }
                | Op::GitWrite { .. } => self.can_review(),
                Op::RestoreFileChange { .. }
                | Op::PreviewTurnFiles { .. }
                | Op::RestoreTurnFiles { .. }
                | Op::RestoreTurnWithConversation { .. } => false,
                Op::Terminals
                | Op::TerminalScreen { .. }
                | Op::ObserveTerminal { .. }
                | Op::OpenTerminal { .. }
                | Op::CloseTerminal { .. }
                | Op::Input { .. }
                | Op::Resize { .. } => self.can_shell(),
            },
            Call::Decide { .. } => self.can_review(),
            Call::DecideAcp { choice, .. } => {
                self.can_review()
                    && (self == Self::Admin || !choice.kind().is_some_and(|kind| kind.persistent()))
            }
            Call::Create { .. }
            | Call::WorktreeOptions { .. }
            | Call::CreateInWorktree { .. }
            | Call::Branch { .. }
            | Call::SetSideAgent { .. }
            | Call::Pin { .. }
            | Call::PauseQueue { .. }
            | Call::Prioritize { .. }
            | Call::EditQueued { .. }
            | Call::Restore { .. }
            | Call::Rewind { .. }
            | Call::RewindTurns { .. }
            | Call::Redo { .. }
            | Call::RedoTurns { .. }
            | Call::Rewound { .. }
            | Call::ListFileChanges { .. }
            | Call::SubmitWithOptions { .. }
            | Call::TurnChoices { .. }
            | Call::RateLimits { .. }
            | Call::Delete { .. }
            | Call::Submit { .. }
            | Call::Steer { .. }
            | Call::AnswerQuestion { .. }
            | Call::Compose { .. }
            | Call::Attachment { .. }
            | Call::Rename { .. }
            | Call::Cancel { .. }
            | Call::Archive { .. }
            | Call::ForkAt { .. }
            | Call::Fork { .. } => self.can_run(),
            Call::Purge { .. } => self == Self::Admin,
            Call::Repo { .. } => self == Self::Admin,
            Call::Devices
            | Call::Invite { .. }
            | Call::FindProject { .. }
            | Call::RegisterProject { .. }
            | Call::UpdateProject { .. }
            | Call::RemoveProject { .. }
            | Call::ProjectAccess { .. }
            | Call::SetProjectAccess { .. }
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
            Reply::Status {
                role,
                access,
                project_access,
                managed_project_access,
                harnesses,
                ..
            } => {
                *role = self;
                if !self.can_shell() {
                    for harness in harnesses.iter_mut() {
                        harness.path.clear();
                    }
                }
                for caps in access.values_mut() {
                    caps.terminal &= self.can_shell();
                    caps.terminal_snapshots &= caps.terminal;
                    caps.write_files &= self.can_run();
                    caps.git_write &= self.can_run();
                    caps.worktrees &= self.can_run();
                    caps.worktree_sessions &= self.can_run();
                }
                for caps in project_access.values_mut() {
                    caps.files &= self.can_run();
                    caps.write_files &= self.can_run();
                    caps.git &= self.can_run();
                    caps.git_updates &= self.can_run();
                    caps.git_write &= self.can_run();
                    caps.terminal &= self.can_shell();
                    caps.terminal_snapshots &= caps.terminal;
                    caps.worktrees = false;
                    caps.worktree_sessions = false;
                }
                *managed_project_access &= self == Role::Admin;
            }
            Reply::History(tasks) => tasks.iter_mut().for_each(filter_task),
            Reply::Rewound(state) => {
                if let Some(task) = &mut state.redo {
                    filter_task(task);
                }
            }
            Reply::FileChanges(changes) if !self.can_run() => changes.clear(),
            Reply::TurnFiles(preview) if !self.can_run() => {
                preview.files.clear();
                preview.fingerprint = None;
            }
            Reply::TurnFiles(preview) if !self.can_review() => {
                for file in &mut preview.files {
                    file.diff = None;
                }
            }
            Reply::Task(task) => filter_task(task),
            Reply::Events(events) => {
                for event in events {
                    // Keep the sequence so that redacted streams can still advance their cursor.
                    if (!self.can_shell() && event.kind.starts_with("Terminal"))
                        || (!self.can_review()
                            && matches!(
                                event.kind.as_str(),
                                "PermissionRequested" | "AcpPermissionDecided"
                            ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Capabilities;
    use std::collections::BTreeMap;

    #[test]
    fn viewer_cannot_see_write_or_worktree_session_capabilities() {
        let capabilities = Capabilities {
            files: true,
            write_files: true,
            git: true,
            git_updates: true,
            git_write: true,
            worktrees: true,
            worktree_sessions: true,
            terminal: true,
            terminal_snapshots: true,
        };
        let reply = Role::Viewer.project(Reply::Status {
            role: Role::Admin,
            cursor: 0,
            version: "test".into(),
            platform: "linux".into(),
            agents: vec![],
            access: BTreeMap::from([("codex".into(), capabilities)]),
            agent_details: vec![],
            harnesses: vec![crate::HarnessInfo {
                id: "pi".into(),
                label: "Pi".into(),
                command: "pi".into(),
                protocol: "text".into(),
                provider: "Pi".into(),
                supported: true,
                installed: true,
                version: "1.0.0".into(),
                path: "/home/alice/.local/bin/pi".into(),
                install_hint: String::new(),
            }],
            projects: vec![],
            project_locations: BTreeMap::new(),
            configured_projects: vec![],
            acp_permission_choices: true,
            later: true,
            now: 1_700_000_000,
            terminal_ctrl_copy_paste: false,
            project_registration: true,
            side_agent_switch: true,
            fork_at: true,
            managed_project_access: true,
            project_access: BTreeMap::from([("project".into(), capabilities)]),
            project_grants: BTreeMap::new(),
        });
        let Reply::Status {
            access,
            project_access,
            harnesses,
            ..
        } = reply
        else {
            panic!()
        };
        assert!(harnesses[0].path.is_empty());
        assert_eq!(harnesses[0].version, "1.0.0");
        let caps = access["codex"];
        assert!(!caps.write_files && !caps.git_write && !caps.worktrees);
        assert!(!caps.worktree_sessions && !caps.terminal && !caps.terminal_snapshots);
        assert!(caps.files && caps.git && caps.git_updates);
        let project = project_access["project"];
        assert!(!project.files && !project.write_files && !project.git);
        assert!(!project.terminal && !project.worktrees);
    }

    #[test]
    fn project_status_keeps_harness_path_only_for_shell_capable_roles() {
        for role in [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
            Role::Admin,
        ] {
            let reply = role.project(Reply::Status {
                role: Role::Admin,
                cursor: 0,
                version: "test".into(),
                platform: "linux".into(),
                agents: vec![],
                access: BTreeMap::new(),
                agent_details: vec![],
                harnesses: vec![crate::HarnessInfo {
                    id: "pi".into(),
                    label: "Pi".into(),
                    command: "pi".into(),
                    protocol: "text".into(),
                    provider: "Pi".into(),
                    supported: true,
                    installed: true,
                    version: "1.0.0".into(),
                    path: "/home/alice/.local/bin/pi".into(),
                    install_hint: String::new(),
                }],
                projects: vec![],
                project_locations: BTreeMap::new(),
                configured_projects: vec![],
                acp_permission_choices: false,
                later: false,
                now: 0,
                terminal_ctrl_copy_paste: false,
                project_registration: false,
                side_agent_switch: false,
                fork_at: false,
                managed_project_access: false,
                project_access: BTreeMap::new(),
                project_grants: BTreeMap::new(),
            });
            let Reply::Status { harnesses, .. } = reply else {
                panic!()
            };
            assert_eq!(
                harnesses[0].path.is_empty(),
                !role.can_shell(),
                "{}",
                role.name()
            );
        }
    }

    #[test]
    fn draft_memory_role_matrix() {
        use crate::{MemoryAction as M, MemoryRef, MemoryScope as Scope};
        let roles = [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
            Role::Admin,
        ];
        let draft = |action: M| Call::DraftMemory {
            agent: "cli".into(),
            project: Some("north".into()),
            action,
        };
        let reference = MemoryRef {
            id: "note".into(),
            revision: 1,
        };
        for role in roles {
            let readable = role != Role::Viewer;
            for action in [
                M::List {
                    query: String::new(),
                    deleted: false,
                },
                M::Get { id: "note".into() },
            ] {
                assert_eq!(
                    role.permits(&draft(action)),
                    readable,
                    "{} read",
                    role.name()
                );
            }
            for scope in [Scope::Session, Scope::Project, Scope::Host] {
                let writable =
                    scope != Scope::Session && matches!(role, Role::Maintainer | Role::Admin);
                for action in [
                    M::Save {
                        scope,
                        previous: None,
                        title: "title".into(),
                        text: "text".into(),
                    },
                    M::Remove {
                        scope,
                        previous: reference.clone(),
                    },
                    M::Undo {
                        scope,
                        previous: reference.clone(),
                    },
                ] {
                    assert_eq!(
                        role.permits(&draft(action)),
                        writable,
                        "{} {:?}",
                        role.name(),
                        scope
                    );
                }
            }
        }
    }

    #[test]
    fn later_calls_are_available_to_every_role() {
        let roles = [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
            Role::Admin,
        ];
        for role in roles {
            assert!(role.permits(&Call::LaterList), "{}", role.name());
            assert!(
                role.permits(&Call::Later {
                    seq: 1,
                    until: Some(1_700_000_000),
                }),
                "{}",
                role.name()
            );
            assert!(
                role.permits(&Call::Later {
                    seq: 1,
                    until: None,
                }),
                "{}",
                role.name()
            );
        }
    }

    #[test]
    fn legacy_status_without_later_fields_defaults_to_unsupported() {
        let legacy = serde_json::json!({
            "type": "status",
            "data": {
                "version": "0.1.0",
                "agents": ["cli"]
            }
        });
        let Reply::Status {
            later,
            now,
            harnesses,
            ..
        } = serde_json::from_value(legacy).unwrap()
        else {
            panic!()
        };
        assert!(!later);
        assert_eq!(now, 0);
        assert!(harnesses.is_empty());
        let current = Reply::Status {
            version: "0.1.0".into(),
            platform: "linux".into(),
            cursor: 0,
            role: Role::Admin,
            agents: vec![],
            access: BTreeMap::new(),
            agent_details: vec![],
            harnesses: vec![],
            projects: vec![],
            project_locations: BTreeMap::new(),
            project_registration: false,
            side_agent_switch: false,
            fork_at: false,
            managed_project_access: false,
            project_access: BTreeMap::new(),
            project_grants: BTreeMap::new(),
            configured_projects: vec![],
            acp_permission_choices: true,
            later: true,
            now: 1_700_000_000,
            terminal_ctrl_copy_paste: false,
        };
        let value = serde_json::to_value(&current).unwrap();
        assert_eq!(value["data"]["later"], true);
        assert_eq!(value["data"]["now"], 1_700_000_000);
        let Reply::Status { later, now, .. } = serde_json::from_value(value).unwrap() else {
            panic!()
        };
        assert!(later);
        assert_eq!(now, 1_700_000_000);
    }

    #[test]
    fn routine_edits_remain_admin_only() {
        let edit = Call::Extension {
            action: crate::ExtensionAction::UpdateRoutine {
                id: "routine".into(),
                name: "daily".into(),
                session: "session".into(),
                prompt: "review".into(),
                seconds: 3600,
            },
        };
        assert!(Role::Admin.permits(&edit));
        assert!(!Role::Operator.permits(&edit));
        assert!(!Role::Reviewer.permits(&edit));
        let import = Call::Extension {
            action: crate::ExtensionAction::ImportLocalSkill {
                skill: crate::Skill {
                    name: "local-brief".into(),
                    version: 1,
                    description: "summary".into(),
                    instructions: "instructions".into(),
                },
                digest: "digest".into(),
            },
        };
        assert!(Role::Admin.permits(&import));
        assert!(!Role::Maintainer.permits(&import));
        assert!(!Role::Reviewer.permits(&import));
    }

    #[test]
    fn dev_tools_status_is_readable_but_mutations_require_admin() {
        use crate::{DevToolAction as Op, SecretString};
        for role in [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
            Role::Admin,
        ] {
            assert!(role.permits(&Call::DevTools { action: Op::Status }));
            assert!(role.permits(&Call::DevTools {
                action: Op::LoginStatus { id: None },
            }));
            assert_eq!(
                role.permits(&Call::DevTools {
                    action: Op::Save {
                        settings: crate::DevToolsSettings::default(),
                    },
                }),
                role == Role::Admin
            );
            assert_eq!(
                role.permits(&Call::DevTools {
                    action: Op::LoginStart
                }),
                role == Role::Admin
            );
            assert_eq!(
                role.permits(&Call::DevTools {
                    action: Op::LoginToken {
                        token: SecretString::new("token"),
                    },
                }),
                role == Role::Admin
            );
            assert_eq!(
                role.permits(&Call::DevTools {
                    action: Op::Logout { account: None }
                }),
                role == Role::Admin
            );
        }
    }
}

#[cfg(test)]
mod purge_permission_tests {
    use super::*;

    #[test]
    fn only_admin_can_purge_sessions_permanently() {
        let purge = Call::Purge {
            session: "s".into(),
        };
        assert!(Role::Admin.permits(&purge));
        for role in [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
        ] {
            assert!(
                !role.permits(&purge),
                "{role:?} must not permanently purge sessions"
            );
        }
        let repo_search = Call::Repo {
            action: crate::RepoAction::Search {
                query: "paseo".into(),
            },
        };
        assert!(Role::Admin.permits(&repo_search));
        assert!(!Role::Maintainer.permits(&repo_search));
        let soft_delete = Call::Delete {
            session: "s".into(),
        };
        assert!(
            Role::Operator.permits(&soft_delete),
            "soft trash delete stays Operator+"
        );
    }
}


#[cfg(test)]
mod project_workspace_access_tests {
    use super::*;
    use crate::WorkspaceAction as Op;

    fn write_call() -> Call {
        Call::ProjectWorkspace {
            project: Some("p1".into()),
            agent: "pi".into(),
            action: Op::Write {
                path: "a.txt".into(),
                content: "x".into(),
                expected: "y".into(),
            },
        }
    }

    #[test]
    fn bot_workspace_browse_requires_admin() {
        let call = Call::Bot {
            action: crate::BotAction::BrowseWorkspace {
                path: "/tmp".into(),
            },
        };
        assert!(Role::Admin.permits(&call));
        for role in [
            Role::Viewer,
            Role::Operator,
            Role::Reviewer,
            Role::Maintainer,
        ] {
            assert!(
                !role.permits(&call),
                "{role:?} must not browse host directories"
            );
        }
    }

    #[test]
    fn project_workspace_direct_writes_require_review_not_just_run() {
        assert!(!Role::Viewer.permits(&write_call()));
        assert!(
            !Role::Operator.permits(&write_call()),
            "Operator can request session writes for approval, but must not apply direct writes"
        );
        // Session-scoped write requests by Operator still require review downstream (allowed to enqueue).
        assert!(Role::Operator.permits(&Call::Workspace {
            session: "s".into(),
            action: Op::Write {
                path: "a.txt".into(),
                content: "x".into(),
                expected: "y".into(),
            },
        }));
        for role in [Role::Reviewer, Role::Maintainer, Role::Admin] {
            assert!(role.permits(&write_call()), "{role:?} can review direct writes");
        }
        let read = Call::ProjectWorkspace {
            project: None,
            agent: "pi".into(),
            action: Op::List { path: ".".into() },
        };
        assert!(Role::Viewer.permits(&read));
        let term = Call::ProjectWorkspace {
            project: None,
            agent: "pi".into(),
            action: Op::OpenTerminal { rows: 24, cols: 80 },
        };
        assert!(!Role::Reviewer.permits(&term));
        assert!(Role::Maintainer.permits(&term));
    }
}
