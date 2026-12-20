CREATE TABLE app_tasks (
    id TEXT PRIMARY KEY NOT NULL,
    conversation TEXT NOT NULL,
    parent_binding TEXT NOT NULL,
    parent_epoch INTEGER NOT NULL CHECK (parent_epoch > 0),
    parent_run TEXT,
    target_agent TEXT NOT NULL CHECK (length(CAST(target_agent AS BLOB)) BETWEEN 1 AND 256),
    depth INTEGER NOT NULL CHECK (depth = 1),
    child_state TEXT NOT NULL CHECK (child_state IN (
        'Queued', 'Running', 'Cancelling', 'Completed', 'Failed', 'Cancelled', 'Uncertain'
    )),
    delivery_state TEXT NOT NULL CHECK (delivery_state IN ('Pending', 'Delivered', 'Consumed', 'Unreconciled')),
    prompt_summary TEXT NOT NULL CHECK (length(CAST(prompt_summary AS BLOB)) BETWEEN 1 AND 16384),
    result_summary TEXT CHECK (length(CAST(result_summary AS BLOB)) <= 16384),
    error_reason TEXT CHECK (length(CAST(error_reason AS BLOB)) <= 2048),
    created_unix_ms INTEGER NOT NULL,
    updated_unix_ms INTEGER NOT NULL,
    dismissed_unix_ms INTEGER,
    CHECK (child_state NOT IN ('Queued', 'Running', 'Cancelling') OR delivery_state = 'Pending'),
    CHECK (child_state <> 'Uncertain' OR delivery_state = 'Unreconciled'),
    CHECK (dismissed_unix_ms IS NULL OR delivery_state = 'Unreconciled'),
    FOREIGN KEY (conversation, parent_binding) REFERENCES bindings(conversation, id) ON DELETE CASCADE,
    FOREIGN KEY (conversation, parent_binding, parent_run) REFERENCES runs(conversation, binding, id) ON DELETE CASCADE
) STRICT;
CREATE INDEX app_tasks_by_conversation ON app_tasks(conversation, id);
CREATE INDEX app_tasks_active ON app_tasks(child_state) WHERE child_state IN ('Queued', 'Running', 'Cancelling');
CREATE INDEX app_tasks_blocking ON app_tasks(conversation) WHERE dismissed_unix_ms IS NULL AND delivery_state <> 'Consumed';
