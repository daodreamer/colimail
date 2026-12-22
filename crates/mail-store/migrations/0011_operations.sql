-- The queue of local changes. Nothing has used the table so far.
--
-- What an operation changes is listed by message, because UIDs become invalid when the server resets
-- a folder, and the change must survive that. A message leaves the list once the server has the
-- change, so an operation can end halfway and continue later.
CREATE TABLE operation_targets (
    operation_id INTEGER NOT NULL REFERENCES operations (id) ON DELETE CASCADE,
    message_id   INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    PRIMARY KEY (operation_id, message_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX operation_targets_by_message ON operation_targets (message_id);

-- Also when the messages are deleted.
CREATE TRIGGER operation_targets_delete_last AFTER DELETE ON operation_targets
WHEN NOT EXISTS (SELECT 1 FROM operation_targets WHERE operation_id = OLD.operation_id) BEGIN
    DELETE FROM operations WHERE id = OLD.operation_id;
END;

-- What the server has while `seen` or `flagged` is a local change that it does not have yet, and
-- NULL otherwise. Sync writes here in that case, and a change that fails is undone from here.
ALTER TABLE placements ADD COLUMN server_seen INTEGER CHECK (server_seen IN (0, 1));
ALTER TABLE placements ADD COLUMN server_flagged INTEGER CHECK (server_flagged IN (0, 1));
