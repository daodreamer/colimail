-- The list asks for the number of messages with every page, and counting them is slow in large
-- folders, so triggers keep it.
ALTER TABLE folders ADD COLUMN message_count INTEGER NOT NULL DEFAULT 0;

UPDATE folders SET message_count = (SELECT count(*) FROM placements WHERE folder_id = folders.id);

CREATE TRIGGER placements_counted_in AFTER INSERT ON placements BEGIN
    UPDATE folders SET message_count = message_count + 1 WHERE id = NEW.folder_id;
END;

CREATE TRIGGER placements_counted_out AFTER DELETE ON placements BEGIN
    UPDATE folders SET message_count = message_count - 1 WHERE id = OLD.folder_id;
END;

CREATE TRIGGER placements_counted_moved AFTER UPDATE OF folder_id ON placements
WHEN OLD.folder_id IS NOT NEW.folder_id BEGIN
    UPDATE folders SET message_count = message_count - 1 WHERE id = OLD.folder_id;
    UPDATE folders SET message_count = message_count + 1 WHERE id = NEW.folder_id;
END;
