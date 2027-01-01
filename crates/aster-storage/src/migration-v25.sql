ALTER TABLE task_turn_options RENAME TO task_turn_options_v16;
CREATE TABLE task_turn_options (
    task TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    model TEXT CHECK(model IS NULL OR (length(model) BETWEEN 1 AND 256)),
    reasoning_effort TEXT CHECK(reasoning_effort IS NULL OR (length(reasoning_effort) BETWEEN 1 AND 64)),
    permission_mode TEXT CHECK(permission_mode IS NULL OR permission_mode IN ('default','accept-edits','auto','plan','full-access')),
    CHECK(model IS NOT NULL OR reasoning_effort IS NOT NULL OR permission_mode IS NOT NULL)
) STRICT;
INSERT INTO task_turn_options(task,model,reasoning_effort,permission_mode)
    SELECT task,model,reasoning_effort,NULL FROM task_turn_options_v16;
DROP TABLE task_turn_options_v16;
PRAGMA user_version=25;
