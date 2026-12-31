ALTER TABLE skills
ADD COLUMN source TEXT NOT NULL DEFAULT 'server' CHECK(source IN ('server', 'local'));
PRAGMA user_version=20;
