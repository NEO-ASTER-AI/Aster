ALTER TABLE sessions ADD COLUMN parent TEXT REFERENCES sessions(id);
ALTER TABLE sessions ADD COLUMN origin TEXT NOT NULL DEFAULT 'user';
ALTER TABLE sessions ADD COLUMN paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN(0,1));
ALTER TABLE sessions ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN(0,1));
ALTER TABLE tasks ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
CREATE INDEX siblings ON sessions(parent);
CREATE INDEX tasks_ready ON tasks(session,state,priority DESC,seq);
CREATE INDEX approvals_open ON approvals(session,state);
CREATE TABLE usage (
    task TEXT PRIMARY KEY REFERENCES tasks(id),
    provider TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, cached INTEGER NOT NULL, output INTEGER NOT NULL,
    cost REAL, created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE read_cursors (
    actor TEXT PRIMARY KEY,
    last_seq INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE native_sessions (
    session TEXT PRIMARY KEY REFERENCES sessions(id),
    adapter TEXT NOT NULL, external_id TEXT NOT NULL, last_task TEXT NOT NULL REFERENCES tasks(id)
) STRICT;
PRAGMA user_version=4;
