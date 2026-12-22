-- Messages that the user moved or deleted, while the server still has them where they were. In the
-- new folder, they have a placement with a negative UID until the server has given them one.
CREATE TABLE departures (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id INTEGER NOT NULL REFERENCES operations (id) ON DELETE CASCADE,
    message_id   INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    -- Where the server has it. The UID is NULL while it is unknown: because an earlier move to this
    -- folder is still to be sent, or because the folder was reset.
    folder_id    INTEGER NOT NULL REFERENCES folders (id) ON DELETE CASCADE,
    uid          INTEGER,
    -- The placement that was moved. It keeps its ID in every folder. It may not exist anymore.
    placement_id INTEGER NOT NULL,
    -- The server has a copy in the new folder already, and only has to delete this one.
    is_copied    INTEGER NOT NULL DEFAULT 0 CHECK (is_copied IN (0, 1)),
    UNIQUE (folder_id, uid)
) STRICT;
CREATE INDEX departures_by_operation ON departures (operation_id);
CREATE INDEX departures_by_message ON departures (message_id);
CREATE INDEX departures_by_placement ON departures (placement_id);

CREATE TRIGGER departures_delete AFTER DELETE ON departures BEGIN
    -- It may have been the only trace of the message.
    UPDATE messages SET maybe_orphaned = 1 WHERE id = OLD.message_id;
    DELETE FROM operations WHERE id = OLD.operation_id
        AND NOT EXISTS (SELECT 1 FROM departures WHERE operation_id = OLD.operation_id);
END;
