CREATE TABLE file_changes (
    id TEXT PRIMARY KEY NOT NULL,
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    task TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    root TEXT NOT NULL,
    path TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 4096),
    before BLOB CHECK(before IS NULL OR length(before) <= 1048576),
    after BLOB CHECK(after IS NULL OR length(after) <= 1048576),
    side INTEGER NOT NULL DEFAULT 1 CHECK(side IN (0,1)),
    created INTEGER NOT NULL,
    CHECK(before IS NOT after)
) STRICT;
CREATE INDEX file_changes_session ON file_changes(session,created DESC,id);
CREATE INDEX file_changes_task ON file_changes(task,created DESC) WHERE task IS NOT NULL;
PRAGMA user_version=18;
