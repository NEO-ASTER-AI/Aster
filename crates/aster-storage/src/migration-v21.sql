CREATE TABLE notice_snoozes (
 actor TEXT NOT NULL,
 seq INTEGER NOT NULL REFERENCES events(seq) ON DELETE CASCADE,
 until INTEGER NOT NULL,
 created INTEGER NOT NULL DEFAULT(unixepoch()),
 PRIMARY KEY(actor, seq)
) STRICT;
CREATE INDEX notice_snoozes_due ON notice_snoozes(actor, until);
PRAGMA user_version=21;
