-- Only live ACP connections that negotiated steering open this flag.
ALTER TABLE tasks ADD COLUMN steerable INTEGER NOT NULL DEFAULT 0 CHECK(steerable IN (0,1));
CREATE TABLE steering (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    task TEXT NOT NULL REFERENCES tasks(id),
    text TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','sending','injected','prompt_required','rejected','unsent','unknown')),
    created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX steering_history ON steering(task,seq);
CREATE UNIQUE INDEX one_steering_rpc ON steering(task) WHERE state='sending';

-- Work that crossed the reservation boundary might have reached the external
-- peer. Never retry it or transform it into a new turn after a crash.
CREATE TRIGGER close_steering AFTER UPDATE OF state ON tasks
WHEN OLD.steerable=1 AND NEW.state NOT IN ('running','cancelling')
BEGIN
    UPDATE tasks SET steerable=0 WHERE id=NEW.id;
    UPDATE steering SET state=CASE state WHEN 'pending' THEN 'unsent' ELSE 'unknown' END
        WHERE task=NEW.id AND state IN ('pending','sending');
END;
PRAGMA user_version=10;
