CREATE TABLE workflows (
    id TEXT PRIMARY KEY, revision INTEGER NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body)),
    updated INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE workflow_runs (
    id TEXT PRIMARY KEY, flow TEXT NOT NULL,
    session TEXT NOT NULL REFERENCES sessions(id),
    name TEXT NOT NULL, spec TEXT NOT NULL CHECK(json_valid(spec)),
    input TEXT NOT NULL, output TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('ready','running','approval','question','cancelled','failed','completed')),
    node TEXT, paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1)),
    task TEXT REFERENCES tasks(id), approval TEXT REFERENCES approvals(id),
    question TEXT, error TEXT, updated INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX workflow_pending ON workflow_runs(paused,state,updated);
CREATE INDEX workflow_history ON workflow_runs(session,updated DESC);
CREATE TABLE workflow_steps (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    run TEXT NOT NULL REFERENCES workflow_runs(id),
    node TEXT NOT NULL,state TEXT NOT NULL,reference TEXT,created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX workflow_step_history ON workflow_steps(run,seq);
CREATE TABLE artifacts (
    id TEXT PRIMARY KEY,session TEXT NOT NULL REFERENCES sessions(id),head INTEGER NOT NULL
) STRICT;
CREATE INDEX artifact_session ON artifacts(session);
CREATE TABLE artifact_versions (
    artifact TEXT NOT NULL REFERENCES artifacts(id),version INTEGER NOT NULL,
    title TEXT NOT NULL,format TEXT NOT NULL,content TEXT NOT NULL,
    size INTEGER NOT NULL,created INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(artifact,version)
) STRICT;
CREATE TABLE comments (
    id TEXT PRIMARY KEY, artifact TEXT NOT NULL,version INTEGER NOT NULL,
    author TEXT NOT NULL,anchor TEXT NOT NULL,body TEXT NOT NULL,resolved INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL DEFAULT(unixepoch()),
    FOREIGN KEY(artifact,version) REFERENCES artifact_versions(artifact,version)
) STRICT;
CREATE INDEX artifact_comments ON comments(artifact,version,created);
CREATE TABLE shares (
    id TEXT PRIMARY KEY, artifact TEXT NOT NULL,version INTEGER NOT NULL,
    key_hash TEXT UNIQUE NOT NULL,password_hash BLOB,expires INTEGER NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(artifact,version) REFERENCES artifact_versions(artifact,version)
) STRICT;
CREATE INDEX artifact_shares ON shares(artifact);
PRAGMA user_version=5;
