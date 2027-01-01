//! Checkpoint operations share the workspace write lock with ACL updates,
//! individual file writes and worktree removal.
use super::*;
use aster_protocol::FileChangeDirection;
use files::batch::Plan;

impl Execution {
    async fn turn_plan(
        &self,
        workspace: &Session,
        task: String,
        direction: FileChangeDirection,
        managed: bool,
        approval: Option<String>,
    ) -> Result<Plan> {
        let project_access = if managed {
            let project = workspace.project.clone().context("project required")?;
            Some((self.db.project_access_override(project).await?, None))
        } else {
            None
        };
        let policy = self.effective_policy(&workspace.agent, project_access)?;
        ensure!(
            policy.read_files && policy.write_files,
            "file access disabled"
        );
        let root = self.workspace_root(workspace).await?;
        let session = workspace.id.clone();
        let review = approval.is_none();
        let snapshot = self
            .db
            .turn_snapshot(session.clone(), task.clone(), approval)
            .await?;
        tokio::task::spawn_blocking(move || {
            Plan::prepare(root, session, task, direction, snapshot, review)
        })
        .await?
    }

    pub(super) async fn turn_files(
        &self,
        workspace: Session,
        task: String,
        direction: FileChangeDirection,
        managed: bool,
        expected: Option<(String, bool)>,
    ) -> Result<Reply> {
        let preview = self
            .turn_plan(&workspace, task.clone(), direction, managed, None)
            .await?
            .preview;
        let Some((fingerprint, conversation)) = expected else {
            return Ok(Reply::TurnFiles(preview));
        };
        ensure!(
            preview.fingerprint.as_ref() == Some(&fingerprint),
            "checkpoint changed; preview again"
        );
        if conversation {
            let Reply::Rewound(state) = self
                .db
                .call(aster_protocol::Call::Rewound {
                    session: workspace.id.clone(),
                })
                .await?
            else {
                anyhow::bail!("missing conversation history")
            };
            let boundary = match direction {
                FileChangeDirection::Undo => state.latest,
                FileChangeDirection::Redo => state.redo.map(|t| t.id),
            };
            ensure!(
                boundary.as_deref() == Some(task.as_str()),
                "conversation changed; refresh history"
            );
        }
        let execution = self.clone();
        self.request(
            workspace.id.clone(),
            if conversation {
                "turn_checkpoint"
            } else {
                "turn_restore"
            },
            serde_json::to_string(&preview)?,
            move |approval| async move {
                // Keep no open file handles or raw snapshot buffers while waiting
                // for review. Rebuild and verify the complete plan under the lock.
                let current = execution.db.workspace(workspace.id.clone()).await?;
                ensure!(
                    current.agent == workspace.agent
                        && current.project == workspace.project
                        && current.worktree == workspace.worktree,
                    "workspace changed"
                );
                let plan = execution
                    .turn_plan(
                        &current,
                        task.clone(),
                        direction,
                        managed,
                        Some(approval.clone()),
                    )
                    .await?;
                ensure!(
                    plan.preview.fingerprint.as_ref() == Some(&fingerprint),
                    "checkpoint changed during review"
                );
                let revision = plan.revision;
                let staged = tokio::task::spawn_blocking(move || plan.stage()).await??;
                let applied = execution
                    .db
                    .restore_turn(current.id, task, approval, revision, direction, move || {
                        staged.apply()
                    })
                    .await?;
                applied.finish();
                Ok(())
            },
        )
        .await
    }
}
