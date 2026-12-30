-- One bounded display snapshot per turn. Legacy events are normalized before
-- this migration commits. Existing cursors, tasks and notice links are stable.
CREATE TABLE task_progress (
    task TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    snapshot TEXT NOT NULL
) STRICT;
DROP INDEX IF EXISTS inbox_events;
CREATE INDEX inbox_events ON events(seq DESC) WHERE kind IN
 ('PermissionRequested','AgentQuestion','TaskCompleted','TaskFailed','TaskInterrupted','FileWriteFailed',
 'FileWriteCompleted','WorkflowCompleted','WorkflowQuestion','WorkflowFailed','ArtifactCommented');
PRAGMA user_version=12;
