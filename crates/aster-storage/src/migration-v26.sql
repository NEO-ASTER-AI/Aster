CREATE TABLE host_dev_tools (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT NOT NULL
) STRICT;
CREATE TABLE project_workspace_choices (
    project TEXT PRIMARY KEY,
    mode TEXT NOT NULL CHECK(mode IN ('local','worktree'))
) STRICT;
PRAGMA user_version=26;
