CREATE TABLE app_returns (
    task TEXT PRIMARY KEY NOT NULL REFERENCES app_tasks(id) ON DELETE CASCADE,
    conversation TEXT NOT NULL,
    portable INTEGER NOT NULL CHECK (portable IN (0,1)),
    suppressed INTEGER NOT NULL DEFAULT 0 CHECK (suppressed IN (0,1)),
    label TEXT, backend TEXT, model TEXT, branch TEXT,
    ready INTEGER UNIQUE,
    finished_ms INTEGER,
    destination TEXT, epoch INTEGER,
    attempt TEXT, mode TEXT CHECK (mode IN ('Idle','Steer','Input')),
    CHECK (portable=0 OR (label IS NOT NULL AND backend IS NOT NULL)),
    CHECK ((ready IS NULL) = (finished_ms IS NULL)),
    CHECK ((attempt IS NULL) = (mode IS NULL)),
    CHECK (attempt IS NULL OR (destination IS NOT NULL AND epoch IS NOT NULL AND ready IS NOT NULL))
) STRICT;
CREATE INDEX app_returns_ready ON app_returns(conversation, ready) WHERE ready IS NOT NULL;
CREATE INDEX app_returns_attempt ON app_returns(attempt) WHERE attempt IS NOT NULL;
