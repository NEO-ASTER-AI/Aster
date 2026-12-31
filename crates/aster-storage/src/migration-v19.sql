CREATE TABLE project_access (
    project TEXT PRIMARY KEY NOT NULL REFERENCES registered_projects(id) ON DELETE CASCADE,
    read_files INTEGER NOT NULL DEFAULT 0 CHECK(read_files IN (0,1)),
    write_files INTEGER NOT NULL DEFAULT 0 CHECK(write_files IN (0,1)),
    git_read INTEGER NOT NULL DEFAULT 0 CHECK(git_read IN (0,1)),
    git_write INTEGER NOT NULL DEFAULT 0 CHECK(git_write IN (0,1)),
    terminal INTEGER NOT NULL DEFAULT 0 CHECK(terminal IN (0,1)),
    CHECK(write_files=0 OR read_files=1),
    CHECK(git_write=0 OR git_read=1)
) STRICT;
PRAGMA user_version=19;
