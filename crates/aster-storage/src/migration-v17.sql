CREATE TABLE registered_projects (
 id TEXT PRIMARY KEY REFERENCES project_roots(id) ON DELETE RESTRICT,
 title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 128),
 agents TEXT NOT NULL CHECK(json_valid(agents) AND json_type(agents)='array')
) STRICT;
PRAGMA user_version=17;
