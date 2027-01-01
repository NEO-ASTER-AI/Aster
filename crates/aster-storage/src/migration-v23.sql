CREATE TABLE mcp_servers (
 name TEXT PRIMARY KEY,
 spec TEXT NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
PRAGMA user_version=23;
