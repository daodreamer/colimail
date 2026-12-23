-- Messages that have just arrived in an inbox, to notify the user. A row stays after that, so that
-- nothing is announced twice.
CREATE TABLE arrivals (
    message_id   INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    is_announced INTEGER NOT NULL DEFAULT 0 CHECK (is_announced IN (0, 1))
) STRICT;
CREATE INDEX arrivals_pending ON arrivals (message_id) WHERE is_announced = 0;

-- When the latest message arrived that was ever seen in a folder. Messages that come later but are
-- older were moved there. NULL if there was none yet.
ALTER TABLE folders ADD COLUMN arrived_until INTEGER;
UPDATE folders SET arrived_until = (
    SELECT max(received_at) FROM placements
    WHERE folder_id = folders.id AND received_at <= unixepoch()
) WHERE role = 'inbox';
