CREATE TABLE sessions (
 id TEXT PRIMARY KEY, title TEXT NOT NULL, agent TEXT NOT NULL,
 archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0,1))
) STRICT;
CREATE TABLE tasks (
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 id TEXT UNIQUE NOT NULL, session TEXT NOT NULL REFERENCES sessions(id),
 prompt TEXT NOT NULL, output TEXT NOT NULL DEFAULT '',
 state TEXT NOT NULL CHECK(state IN ('queued','running','cancelling','completed','failed','interrupted','cancelled')),
 error TEXT, approval TEXT, decision INTEGER
) STRICT;
CREATE INDEX task_session ON tasks(session,seq);
CREATE INDEX task_queue ON tasks(state,seq);
CREATE UNIQUE INDEX active_session ON tasks(session) WHERE state IN ('running','cancelling');
CREATE TABLE events (
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 session TEXT NOT NULL REFERENCES sessions(id), task TEXT REFERENCES tasks(id),
 kind TEXT NOT NULL, text TEXT NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX event_cursor ON events(session,seq);
PRAGMA user_version=1;
