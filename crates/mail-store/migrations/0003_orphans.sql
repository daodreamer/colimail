-- Set when a message loses a placement, so that finding messages without any does not mean looking
-- at all of them. It can be set although the message is still in a folder.
ALTER TABLE messages ADD COLUMN maybe_orphaned INTEGER NOT NULL DEFAULT 0
    CHECK (maybe_orphaned IN (0, 1));

UPDATE messages SET maybe_orphaned = 1
    WHERE NOT EXISTS (SELECT 1 FROM placements WHERE message_id = messages.id);

CREATE INDEX messages_maybe_orphaned ON messages (account_id) WHERE maybe_orphaned = 1;

-- Also runs for placements that disappear together with their folder.
CREATE TRIGGER placements_delete_orphan AFTER DELETE ON placements BEGIN
    UPDATE messages SET maybe_orphaned = 1 WHERE id = old.message_id;
END;
