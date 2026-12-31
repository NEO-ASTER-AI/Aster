ALTER TABLE tasks ADD COLUMN rewound INTEGER NOT NULL DEFAULT 0
    CHECK(rewound IN (0,1,2));
ALTER TABLE tasks ADD COLUMN rewind_order INTEGER NOT NULL DEFAULT 0
    CHECK(rewind_order >= 0);
CREATE INDEX tasks_rewind ON tasks(session,rewound,rewind_order);
PRAGMA user_version=15;
