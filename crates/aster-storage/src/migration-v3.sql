ALTER TABLE devices ADD COLUMN role TEXT NOT NULL DEFAULT 'operator'
    CHECK(role IN ('viewer','operator','reviewer','maintainer'));
ALTER TABLE devices ADD COLUMN kind TEXT NOT NULL DEFAULT 'certificate'
    CHECK(kind IN ('certificate','token'));
CREATE TABLE invitations (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL CHECK(role IN ('viewer','operator','reviewer','maintainer')),
    code_hash TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    expires INTEGER NOT NULL
) STRICT;
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
PRAGMA user_version=3;
