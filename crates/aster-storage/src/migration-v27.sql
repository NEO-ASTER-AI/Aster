ALTER TABLE bot_sessions ADD COLUMN own_workspace INTEGER NOT NULL DEFAULT 0 CHECK(own_workspace IN(0,1));
PRAGMA user_version=27;
