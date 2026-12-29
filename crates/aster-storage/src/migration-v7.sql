CREATE TABLE attachment_blobs (
 sha256 TEXT PRIMARY KEY, mime TEXT NOT NULL, data BLOB NOT NULL
) STRICT;
CREATE TABLE task_files (
 task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
 position INTEGER NOT NULL, name TEXT NOT NULL, sha256 TEXT NOT NULL REFERENCES attachment_blobs(sha256),
 PRIMARY KEY(task,position)
) STRICT;
CREATE INDEX file_ref ON task_files(sha256);
CREATE TABLE memories (
 id TEXT PRIMARY KEY, scope TEXT NOT NULL CHECK (scope IN ('session','project','host')),
 owner TEXT NOT NULL, latest INTEGER NOT NULL
) STRICT;
CREATE INDEX notes_owner ON memories(scope,owner);
CREATE TABLE memory_versions (
 id TEXT NOT NULL REFERENCES memories(id), revision INTEGER NOT NULL,
 title TEXT NOT NULL, text TEXT NOT NULL, deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),
 updated INTEGER NOT NULL DEFAULT(unixepoch()), PRIMARY KEY(id,revision)
) STRICT;
CREATE TABLE task_memories (
 task TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
 position INTEGER NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL,
 FOREIGN KEY(id,revision) REFERENCES memory_versions(id,revision),
 PRIMARY KEY(task,position), UNIQUE(task,id)
) STRICT;
PRAGMA user_version=7;
