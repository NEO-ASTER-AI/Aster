ALTER TABLE sessions ADD COLUMN pinned_seq INTEGER NOT NULL DEFAULT 0 CHECK(pinned_seq>=0);
ALTER TABLE comments ADD COLUMN notice_seq INTEGER REFERENCES events(seq) ON DELETE SET NULL;
CREATE UNIQUE INDEX comment_notice ON comments(notice_seq) WHERE notice_seq IS NOT NULL;
CREATE TABLE notice_overrides (
 actor TEXT NOT NULL, seq INTEGER NOT NULL REFERENCES events(seq) ON DELETE CASCADE,
 seen INTEGER NOT NULL CHECK(seen IN (0,1)), PRIMARY KEY(actor, seq)
) STRICT;
CREATE INDEX usage_by_time ON usage(created);
CREATE INDEX inbox_events ON events(seq DESC) WHERE kind IN
 ('PermissionRequested','TaskCompleted','TaskFailed','TaskInterrupted','FileWriteFailed',
 'FileWriteCompleted','WorkflowCompleted','WorkflowQuestion','WorkflowFailed','ArtifactCommented');
PRAGMA user_version=8;
