CREATE TABLE remote_packages (
    name TEXT PRIMARY KEY,
    version INTEGER NOT NULL,
    manifest TEXT NOT NULL CHECK(json_valid(manifest)),
    digest TEXT NOT NULL,
    origin_url TEXT NOT NULL,
    fetched INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE project_configs (
    project TEXT PRIMARY KEY,
    body TEXT NOT NULL CHECK(json_valid(body)),
    updated INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE model_requests (
    id TEXT PRIMARY KEY,
    session TEXT NOT NULL,
    task TEXT,
    granularity TEXT NOT NULL CHECK(granularity IN ('http','turn')),
    provider TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'completed',
    http_status INTEGER,
    duration_ms INTEGER,
    input INTEGER,
    cached INTEGER,
    output INTEGER,
    reasoning INTEGER,
    system_prompt TEXT,
    messages_json TEXT,
    tools_json TEXT,
    error TEXT,
    created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX model_requests_session ON model_requests(session, created DESC);
CREATE TABLE bots (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    alias TEXT NOT NULL UNIQUE,
    role_md TEXT NOT NULL,
    avatar TEXT NOT NULL DEFAULT '',
    agent TEXT NOT NULL,
    model TEXT,
    workspace TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','paused')),
    settings TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(settings)),
    created INTEGER NOT NULL DEFAULT(unixepoch()),
    updated INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE TABLE bot_sessions (
    bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    kind TEXT NOT NULL DEFAULT 'chat',
    created INTEGER NOT NULL DEFAULT(unixepoch()),
    PRIMARY KEY(bot, session)
) STRICT;
CREATE TABLE bot_memories (
    id TEXT PRIMARY KEY,
    bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    body TEXT NOT NULL,
    previous TEXT,
    revision INTEGER NOT NULL DEFAULT 1,
    updated INTEGER NOT NULL DEFAULT(unixepoch()),
    UNIQUE(bot, key)
) STRICT;
CREATE TABLE bot_runs (
    id TEXT PRIMARY KEY,
    bot TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
    session TEXT NOT NULL,
    task TEXT NOT NULL,
    source TEXT NOT NULL,
    prompt TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX bot_runs_bot ON bot_runs(bot, created DESC);
CREATE TABLE bot_webhooks (
    bot TEXT PRIMARY KEY REFERENCES bots(id) ON DELETE CASCADE,
    hash TEXT NOT NULL UNIQUE,
    last_hook INTEGER
) STRICT;
ALTER TABLE routines ADD COLUMN schedule TEXT;
ALTER TABLE routines ADD COLUMN bot TEXT;
ALTER TABLE workflows ADD COLUMN approval_required INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflows ADD COLUMN approved_revision INTEGER;
ALTER TABLE workflows ADD COLUMN approved_hash TEXT;
ALTER TABLE workflows ADD COLUMN approved_by TEXT;
ALTER TABLE workflows ADD COLUMN approved_at INTEGER;
PRAGMA user_version=24;
