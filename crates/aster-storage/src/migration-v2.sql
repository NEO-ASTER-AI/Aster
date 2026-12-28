CREATE TABLE approvals (
 id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id),
 kind TEXT NOT NULL, details TEXT NOT NULL, task TEXT REFERENCES tasks(id),
 state TEXT NOT NULL CHECK(state IN ('pending','approved','rejected','completed','failed','interrupted')),
 decision INTEGER, created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX approval_session ON approvals(session,created DESC);
CREATE TABLE devices (
 id TEXT PRIMARY KEY, name TEXT NOT NULL,
 fingerprint TEXT UNIQUE NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','active','revoked','expired')),
 code_hash TEXT, attempts INTEGER NOT NULL DEFAULT 0,
 expires INTEGER NOT NULL, created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX device_fingerprint ON devices(fingerprint,state);
PRAGMA user_version=2;
