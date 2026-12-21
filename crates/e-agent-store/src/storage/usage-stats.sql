CREATE TABLE conversation_usage (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation TEXT NOT NULL,
    binding TEXT NOT NULL,
    run TEXT NOT NULL,
    started_ms INTEGER NOT NULL CHECK (started_ms >= 0),
    project TEXT NOT NULL,
    summary TEXT NOT NULL CHECK (length(CAST(summary AS BLOB)) <= 49152),
    calls TEXT NOT NULL CHECK (length(CAST(calls AS BLOB)) <= 131072),
    UNIQUE (conversation, binding, run),
    FOREIGN KEY (conversation, binding, run) REFERENCES runs(conversation, binding, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX conversation_usage_by_session ON conversation_usage(conversation, seq);
CREATE INDEX conversation_usage_by_date ON conversation_usage(started_ms, seq);
