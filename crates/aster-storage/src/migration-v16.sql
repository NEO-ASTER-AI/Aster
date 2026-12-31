CREATE TABLE task_turn_options (
    task TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    model TEXT CHECK(model IS NULL OR (length(model) BETWEEN 1 AND 256)),
    reasoning_effort TEXT CHECK(reasoning_effort IS NULL OR (length(reasoning_effort) BETWEEN 1 AND 64)),
    CHECK(model IS NOT NULL OR reasoning_effort IS NOT NULL)
) STRICT;
PRAGMA user_version=16;
