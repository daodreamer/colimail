-- Conversations. `messages.thread_id` is the ID of the message that started one, which may be
-- gone. Placements have a copy, so that one index finds the messages of a thread in a folder.
ALTER TABLE placements ADD COLUMN thread_id INTEGER NOT NULL DEFAULT 0;
-- Whether this is the newest message of its thread in the folder. A list of conversations shows
-- these, and finds any position as quickly as a list of messages.
ALTER TABLE placements ADD COLUMN is_latest INTEGER NOT NULL DEFAULT 0
    CHECK (is_latest IN (0, 1));
ALTER TABLE folders ADD COLUMN thread_count INTEGER NOT NULL DEFAULT 0;

-- Every Message-ID that a message of a thread has or refers to. Messages that share one belong
-- together, in whatever order they arrive.
CREATE TABLE thread_links (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    header     TEXT NOT NULL,
    thread_id  INTEGER NOT NULL,
    PRIMARY KEY (account_id, header)
) STRICT, WITHOUT ROWID;
CREATE INDEX thread_links_by_thread ON thread_links (thread_id);

-- As in 0005, the easiest way to sort what is there into threads is to fetch it again.
DELETE FROM messages;
UPDATE folders SET uidvalidity = NULL, highest_modseq = NULL, synced_uid_high = 0,
    backfill_uid_low = NULL, last_reconciled_at = NULL;

CREATE INDEX placements_by_thread
    ON placements (thread_id, folder_id, received_at DESC, id DESC);
CREATE INDEX placements_latest
    ON placements (folder_id, received_at DESC, id DESC) WHERE is_latest = 1;

CREATE TRIGGER placements_latest_in AFTER INSERT ON placements WHEN NEW.is_latest = 1 BEGIN
    UPDATE folders SET thread_count = thread_count + 1 WHERE id = NEW.folder_id;
END;
CREATE TRIGGER placements_latest_changed AFTER UPDATE OF is_latest ON placements
WHEN OLD.is_latest <> NEW.is_latest BEGIN
    UPDATE folders SET thread_count = thread_count + NEW.is_latest - OLD.is_latest
        WHERE id = NEW.folder_id;
END;
-- The message before it takes its place.
CREATE TRIGGER placements_latest_out AFTER DELETE ON placements WHEN OLD.is_latest = 1 BEGIN
    UPDATE folders SET thread_count = thread_count - 1 WHERE id = OLD.folder_id;
    UPDATE placements SET is_latest = 1 WHERE id = (
        SELECT id FROM placements WHERE thread_id = OLD.thread_id AND folder_id = OLD.folder_id
        ORDER BY received_at DESC, id DESC LIMIT 1);
END;
CREATE TRIGGER messages_delete_thread AFTER DELETE ON messages
WHEN NOT EXISTS (SELECT 1 FROM messages
    WHERE account_id = OLD.account_id AND thread_id = OLD.thread_id) BEGIN
    DELETE FROM thread_links WHERE thread_id = OLD.thread_id;
END;
