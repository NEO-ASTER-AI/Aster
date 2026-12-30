-- Answers never enter the main database. Only the prompt and user action
-- survive the active process, so an old task can never consume a later reply.
CREATE TABLE task_questions (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    task TEXT NOT NULL REFERENCES tasks(id),
    form TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state in ('pending','accepted','declined','cancelled','interrupted')),
    created INTEGER NOT NULL DEFAULT(unixepoch())
) STRICT;
CREATE INDEX question_history ON task_questions(task,seq);
CREATE UNIQUE INDEX pending_question ON task_questions(task) WHERE state='pending';
CREATE TRIGGER close_questions AFTER UPDATE OF state ON tasks
WHEN NEW.state!='running'
BEGIN
    UPDATE task_questions SET state='interrupted' WHERE task=NEW.id AND state='pending';
END;
PRAGMA user_version=11;
