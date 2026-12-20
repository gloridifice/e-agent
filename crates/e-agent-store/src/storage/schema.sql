CREATE TABLE conversations (
    id TEXT PRIMARY KEY NOT NULL,
    workspace TEXT NOT NULL,
    title TEXT NOT NULL,
    active_binding TEXT,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    FOREIGN KEY (id, active_binding) REFERENCES bindings(conversation, id) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX active_conversations ON conversations(id) WHERE deleted = 0;
CREATE TABLE bindings (
    conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    agent_instance TEXT NOT NULL,
    compatibility TEXT NOT NULL,
    resume_ref TEXT,
    source_id TEXT,
    CHECK ((resume_ref IS NULL) = (source_id IS NULL)),
    PRIMARY KEY (conversation, id)
) STRICT;
CREATE TABLE runs (
    conversation TEXT NOT NULL,
    binding TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY (conversation, binding, id),
    FOREIGN KEY (conversation, binding) REFERENCES bindings(conversation, id) ON DELETE CASCADE
) STRICT;
CREATE TABLE artifacts (
    conversation TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    kind INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
    bytes INTEGER NOT NULL CHECK (bytes > 0),
    sha256 BLOB NOT NULL CHECK (length(sha256) = 32),
    PRIMARY KEY (conversation, id)
) STRICT;
CREATE TABLE records (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation TEXT NOT NULL,
    id TEXT NOT NULL,
    binding TEXT NOT NULL,
    run TEXT,
    native_item TEXT,
    body TEXT NOT NULL,
    UNIQUE (conversation, id),
    FOREIGN KEY (conversation, binding) REFERENCES bindings(conversation, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, binding, run) REFERENCES runs(conversation, binding, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX chronological ON records(conversation, seq);
CREATE TABLE record_artifacts (
    conversation TEXT NOT NULL,
    item TEXT NOT NULL,
    position INTEGER NOT NULL,
    artifact TEXT NOT NULL,
    PRIMARY KEY (conversation, item, position),
    FOREIGN KEY (conversation, item) REFERENCES records(conversation, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, artifact) REFERENCES artifacts(conversation, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX records_by_artifact ON record_artifacts(conversation, artifact, item);
CREATE TABLE history_files (
    conversation TEXT NOT NULL,
    revision TEXT NOT NULL,
    file TEXT NOT NULL,
    PRIMARY KEY (conversation, revision, file),
    FOREIGN KEY (conversation, revision) REFERENCES artifacts(conversation, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, file) REFERENCES artifacts(conversation, id) ON DELETE CASCADE
) STRICT;
CREATE TABLE handoffs (
    conversation TEXT NOT NULL,
    id TEXT NOT NULL,
    target TEXT NOT NULL,
    history_index TEXT,
    body TEXT NOT NULL,
    PRIMARY KEY (conversation, id),
    UNIQUE (conversation, target, id),
    FOREIGN KEY (conversation, target) REFERENCES bindings(conversation, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, history_index) REFERENCES artifacts(conversation, id) ON DELETE CASCADE
) STRICT;
CREATE TABLE deliveries (
    conversation TEXT NOT NULL,
    operation TEXT NOT NULL,
    binding TEXT NOT NULL,
    run TEXT,
    handoff TEXT,
    state INTEGER NOT NULL CHECK (state BETWEEN 0 AND 5),
    CHECK ((run IS NULL) <> (handoff IS NULL)),
    PRIMARY KEY (conversation, operation),
    UNIQUE (conversation, binding, run),
    UNIQUE (conversation, binding, handoff),
    FOREIGN KEY (conversation, binding, run) REFERENCES runs(conversation, binding, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, binding, handoff) REFERENCES handoffs(conversation, target, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX pending_deliveries ON deliveries(conversation, operation) WHERE state < 4;
CREATE INDEX context_deliveries ON deliveries(conversation, binding, operation) WHERE handoff IS NOT NULL;
