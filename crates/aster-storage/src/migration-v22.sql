ALTER TABLE tasks ADD COLUMN agent TEXT;
UPDATE tasks SET agent=(SELECT agent FROM sessions WHERE sessions.id=tasks.session) WHERE agent IS NULL;
PRAGMA user_version=22;
