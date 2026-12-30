ALTER TABLE sessions ADD COLUMN checkout TEXT CHECK(checkout IS NULL OR json_valid(checkout));
CREATE INDEX sessions_checkout ON sessions(json_extract(checkout,'$.path'))
 WHERE checkout IS NOT NULL AND archived=0 AND deleted=0;
PRAGMA user_version=14;
