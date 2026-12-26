CREATE TABLE workspace_bots (
    conversation TEXT PRIMARY KEY REFERENCES conversations(id) ON DELETE RESTRICT,
    project TEXT NOT NULL UNIQUE,
    root TEXT NOT NULL,
    name TEXT NOT NULL,
    appearance TEXT NOT NULL,
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1))
) STRICT;
CREATE TABLE bot_facts (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL REFERENCES workspace_bots(conversation),
    body TEXT NOT NULL CHECK (length(CAST(body AS BLOB)) BETWEEN 1 AND 1024),
    pinned INTEGER NOT NULL CHECK (pinned IN (0, 1))
) STRICT;
CREATE INDEX bot_facts_by_owner ON bot_facts(owner, pinned DESC, seq DESC);
CREATE TABLE bot_routes (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    choices TEXT NOT NULL
) STRICT;
-- A reservation precedes creation of its independent target conversation.
CREATE TABLE bot_tasks (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL REFERENCES workspace_bots(conversation),
    target TEXT NOT NULL CHECK (target <> owner),
    title TEXT NOT NULL CHECK (length(CAST(title AS BLOB)) BETWEEN 1 AND 256),
    cwd TEXT NOT NULL,
    route TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running','completed','failed','stopped','uncertain','delivered')),
    summary TEXT NOT NULL CHECK (length(CAST(summary AS BLOB)) <= 4096)
) STRICT;
CREATE UNIQUE INDEX bot_running_target ON bot_tasks(target) WHERE state = 'running';
CREATE INDEX bot_target_history ON bot_tasks(target, seq DESC);
CREATE INDEX bot_recent_tasks ON bot_tasks((state = 'running') DESC, seq DESC);
CREATE INDEX bot_owner_tasks ON bot_tasks(owner, (state = 'running') DESC, seq DESC);
