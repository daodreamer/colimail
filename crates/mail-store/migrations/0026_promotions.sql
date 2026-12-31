-- What the content of a message says about it, and which rules said so. NULL until its text was read.
ALTER TABLE messages ADD COLUMN kind TEXT;
ALTER TABLE messages ADD COLUMN kind_rules INTEGER;
-- Whether the headers say that it was sent to many people. NULL while nobody has asked for them.
ALTER TABLE messages ADD COLUMN is_bulk INTEGER;
-- Where the user wants this message: 1 is among the promotions, 0 in the inbox.
ALTER TABLE messages ADD COLUMN chosen_promotion INTEGER;
-- Of `from_json`, in lower case. NULL if there is not exactly one.
ALTER TABLE messages ADD COLUMN sender_address TEXT;
UPDATE messages SET sender_address = lower(from_json ->> '$[0].email')
WHERE CASE WHEN json_valid(from_json) THEN
    json_array_length(from_json) = 1 AND json_type(from_json, '$[0].email') = 'text' END;
-- An index of all messages would make saving them much slower.
CREATE INDEX messages_promoted_by_sender ON messages (sender_address) WHERE kind = 'promotion';

-- Where the user wants what these addresses send, for all accounts together.
CREATE TABLE sorted_senders (
    address      TEXT PRIMARY KEY, -- in lower case
    is_promotion INTEGER NOT NULL CHECK (is_promotion IN (0, 1))
) STRICT, WITHOUT ROWID;

-- When a new message was saved. 0 if that was before this column existed.
ALTER TABLE arrivals ADD COLUMN saved_at INTEGER NOT NULL DEFAULT 0;

-- Only in inboxes, and the same for all messages of a conversation in one.
ALTER TABLE placements ADD COLUMN is_promotion INTEGER NOT NULL DEFAULT 0;
-- How many of `message_count` and `thread_count` are promotions.
ALTER TABLE folders ADD COLUMN promotion_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE folders ADD COLUMN promotion_thread_count INTEGER NOT NULL DEFAULT 0;

DROP INDEX placements_by_date;
DROP INDEX placements_latest;
DROP INDEX placements_unread;
CREATE INDEX placements_by_date
    ON placements (folder_id, is_promotion, received_at DESC, id DESC);
CREATE INDEX placements_latest
    ON placements (folder_id, is_promotion, received_at DESC, id DESC) WHERE is_latest = 1;
CREATE INDEX placements_unread ON placements (folder_id, is_promotion) WHERE seen = 0;
-- Whether a conversation has any.
CREATE INDEX placements_promoted ON placements (thread_id) WHERE is_promotion = 1;

DROP TRIGGER placements_counted_in;
DROP TRIGGER placements_counted_out;
DROP TRIGGER placements_counted_moved;
DROP TRIGGER placements_latest_in;
DROP TRIGGER placements_latest_changed;
DROP TRIGGER placements_latest_out;

CREATE TRIGGER placements_counted_in AFTER INSERT ON placements BEGIN
    UPDATE folders SET message_count = message_count + 1,
        promotion_count = promotion_count + NEW.is_promotion
    WHERE id = NEW.folder_id;
END;
CREATE TRIGGER placements_counted_out AFTER DELETE ON placements BEGIN
    UPDATE folders SET message_count = message_count - 1,
        promotion_count = promotion_count - OLD.is_promotion
    WHERE id = OLD.folder_id;
END;
CREATE TRIGGER placements_counted_moved AFTER UPDATE OF folder_id ON placements
WHEN OLD.folder_id IS NOT NEW.folder_id BEGIN
    UPDATE folders SET message_count = message_count - 1,
        promotion_count = promotion_count - OLD.is_promotion
    WHERE id = OLD.folder_id;
    UPDATE folders SET message_count = message_count + 1,
        promotion_count = promotion_count + OLD.is_promotion
    WHERE id = NEW.folder_id;
END;

CREATE TRIGGER placements_latest_in AFTER INSERT ON placements WHEN NEW.is_latest = 1 BEGIN
    UPDATE folders SET thread_count = thread_count + 1,
        promotion_thread_count = promotion_thread_count + NEW.is_promotion
    WHERE id = NEW.folder_id;
END;
CREATE TRIGGER placements_shown_changed AFTER UPDATE OF is_latest, is_promotion ON placements
WHEN OLD.is_latest <> NEW.is_latest OR OLD.is_promotion <> NEW.is_promotion BEGIN
    UPDATE folders SET thread_count = thread_count + NEW.is_latest - OLD.is_latest,
        promotion_count = promotion_count + NEW.is_promotion - OLD.is_promotion,
        promotion_thread_count = promotion_thread_count
            + NEW.is_latest * NEW.is_promotion - OLD.is_latest * OLD.is_promotion
    WHERE id = NEW.folder_id;
END;
-- The message before it takes its place.
CREATE TRIGGER placements_latest_out AFTER DELETE ON placements WHEN OLD.is_latest = 1 BEGIN
    UPDATE folders SET thread_count = thread_count - 1,
        promotion_thread_count = promotion_thread_count - OLD.is_promotion
    WHERE id = OLD.folder_id;
    UPDATE placements SET is_latest = 1 WHERE id = (
        SELECT id FROM placements WHERE thread_id = OLD.thread_id AND folder_id = OLD.folder_id
        ORDER BY received_at DESC, id DESC LIMIT 1);
END;
