ALTER TABLE conversations ADD COLUMN activity_ms INTEGER NOT NULL DEFAULT 0;
CREATE INDEX recent_conversations ON conversations(activity_ms DESC, id DESC) WHERE deleted = 0;
CREATE TRIGGER conversation_created AFTER INSERT ON conversations BEGIN
    UPDATE conversations SET activity_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = NEW.id;
END;
CREATE TRIGGER conversation_recorded AFTER INSERT ON records BEGIN
    UPDATE conversations SET activity_ms = MAX(activity_ms, CAST(unixepoch('subsec') * 1000 AS INTEGER)) WHERE id = NEW.conversation;
END;
