CREATE TABLE skills (
    name TEXT PRIMARY KEY,version INTEGER NOT NULL,manifest TEXT NOT NULL CHECK(json_valid(manifest))
) STRICT;
CREATE TABLE routines (
    id TEXT PRIMARY KEY,name TEXT NOT NULL,session TEXT NOT NULL REFERENCES sessions(id),
    prompt TEXT NOT NULL,seconds INTEGER NOT NULL,enabled INTEGER NOT NULL DEFAULT 1,
    next INTEGER,last_task TEXT REFERENCES tasks(id),hook_hash TEXT UNIQUE,last_hook INTEGER
) STRICT;
CREATE INDEX routines_due ON routines(enabled,next);
CREATE TABLE routine_runs (
    routine TEXT NOT NULL, request_id TEXT NOT NULL, task TEXT NOT NULL UNIQUE REFERENCES tasks(id),
    source TEXT NOT NULL,created INTEGER NOT NULL DEFAULT(unixepoch()),PRIMARY KEY(routine,request_id)
) STRICT;
CREATE TABLE tool_results (
    approval TEXT PRIMARY KEY REFERENCES approvals(id),body TEXT NOT NULL CHECK(json_valid(body))
) STRICT;
PRAGMA user_version=6;
