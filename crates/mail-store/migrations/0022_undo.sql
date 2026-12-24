-- Messages at Gmail whose labels are being restored: their placements say which ones they are to
-- have, and `departures` of the same operation where the server has them besides (`labels.rs`). The
-- kind of these operations is `labels`.
CREATE TABLE label_goals (
    message_id   INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    operation_id INTEGER NOT NULL REFERENCES operations (id) ON DELETE CASCADE,
    -- 1 while there is no answer to what was sent, 2 while all folders are being compared.
    doubt        INTEGER NOT NULL DEFAULT 0 CHECK (doubt IN (0, 1, 2)),
    checks       INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX label_goals_by_operation ON label_goals (operation_id);

CREATE TRIGGER label_goals_delete_last AFTER DELETE ON label_goals
WHEN NOT EXISTS (SELECT 1 FROM label_goals WHERE operation_id = OLD.operation_id) BEGIN
    DELETE FROM operations WHERE id = OLD.operation_id;
END;

-- An operation of that kind ends when it has no messages left, also if the server has none of them
-- where they should not be.
DROP TRIGGER departures_delete;
CREATE TRIGGER departures_delete AFTER DELETE ON departures BEGIN
    -- It may have been the only trace of the message.
    UPDATE messages SET maybe_orphaned = 1 WHERE id = OLD.message_id;
    DELETE FROM operations WHERE id = OLD.operation_id AND kind <> 'labels'
        AND NOT EXISTS (SELECT 1 FROM departures WHERE operation_id = OLD.operation_id);
END;
