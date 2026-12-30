CREATE TABLE IF NOT EXISTS skipped_steers (
    conversation TEXT NOT NULL,
    operation TEXT NOT NULL,
    PRIMARY KEY (conversation, operation),
    FOREIGN KEY (conversation, operation) REFERENCES deliveries(conversation, operation) ON DELETE CASCADE
) STRICT;
DROP VIEW IF EXISTS unresolved_deliveries;
CREATE VIEW unresolved_deliveries AS SELECT d.* FROM deliveries d
    WHERE d.state < 4
      AND NOT EXISTS (SELECT 1 FROM retired_bindings r
                      WHERE r.conversation = d.conversation AND r.binding = d.binding)
      AND NOT EXISTS (SELECT 1 FROM skipped_steers s
                      WHERE s.conversation = d.conversation AND s.operation = d.operation);
