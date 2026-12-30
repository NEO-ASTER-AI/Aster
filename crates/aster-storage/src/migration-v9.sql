-- A host-wide event has no associated session. Preserve dependent references
-- across the table rebuild, including individual read flags and past comments.
CREATE TEMP TABLE v8_cursor AS SELECT seq FROM sqlite_sequence WHERE name='events';
CREATE TEMP TABLE v8_notices AS SELECT * FROM notice_overrides;
CREATE TEMP TABLE v8_comments AS SELECT id,notice_seq FROM comments WHERE notice_seq IS NOT NULL;
CREATE TABLE events_v9 (
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 session TEXT REFERENCES sessions(id), task TEXT REFERENCES tasks(id),
 kind TEXT NOT NULL, text TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch()),
 CHECK(session IS NOT NULL OR (kind='AgentControlChanged' AND task IS NULL))
) STRICT;
INSERT INTO events_v9 SELECT seq,session,task,kind,text,created FROM events;
DROP TABLE events;
ALTER TABLE events_v9 RENAME TO events;
UPDATE sqlite_sequence SET seq=max(seq,coalesce((SELECT seq FROM v8_cursor),0)) WHERE name='events';
DROP TABLE v8_cursor;
CREATE INDEX event_cursor ON events(session,seq);
CREATE INDEX inbox_events ON events(seq DESC) WHERE kind IN
 ('PermissionRequested','TaskCompleted','TaskFailed','TaskInterrupted','FileWriteFailed',
 'FileWriteCompleted','WorkflowCompleted','WorkflowQuestion','WorkflowFailed','ArtifactCommented');
INSERT INTO notice_overrides(actor,seq,seen) SELECT actor,seq,seen FROM v8_notices;
UPDATE comments SET notice_seq=old.notice_seq FROM v8_comments AS old WHERE old.id=comments.id;
DROP TABLE v8_notices;
DROP TABLE v8_comments;

CREATE TABLE agent_controls (
 agent TEXT PRIMARY KEY,
 enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
 concurrency INTEGER CHECK(concurrency BETWEEN 1 AND 64),
 revision INTEGER NOT NULL CHECK(revision>0)
) STRICT;
CREATE INDEX approval_task_pending ON approvals(task) WHERE state='pending';
CREATE INDEX sessions_by_agent ON sessions(agent, deleted, archived);
PRAGMA user_version=9;
