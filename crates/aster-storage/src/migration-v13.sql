CREATE TABLE project_roots (
 id TEXT PRIMARY KEY,
 root TEXT NOT NULL
) STRICT;
ALTER TABLE sessions ADD COLUMN project TEXT REFERENCES project_roots(id);
CREATE INDEX sessions_project ON sessions(project);
PRAGMA user_version=13;
