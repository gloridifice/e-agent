-- Older hosts read only exact grants. A legacy replacement must revoke any unseen grants.
CREATE TABLE IF NOT EXISTS bot_dynamic_routes (
    position INTEGER PRIMARY KEY CHECK (position >= 0),
    choice TEXT NOT NULL
) STRICT;
CREATE TRIGGER IF NOT EXISTS replace_bot_routes AFTER UPDATE ON bot_routes
BEGIN
    DELETE FROM bot_dynamic_routes;
END;
CREATE TRIGGER IF NOT EXISTS clear_bot_routes AFTER DELETE ON bot_routes
BEGIN
    DELETE FROM bot_dynamic_routes;
END;
