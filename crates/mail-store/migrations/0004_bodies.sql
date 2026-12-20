-- The size and last use of downloaded messages, to keep the cache below a limit.
ALTER TABLE messages ADD COLUMN blob_size INTEGER;
ALTER TABLE messages ADD COLUMN blob_used_at INTEGER;

CREATE INDEX messages_by_blob_use ON messages (blob_used_at, blob_size)
    WHERE blob_key IS NOT NULL;

-- Files that nothing refers to anymore. Rows disappear in many ways, for example with their
-- account, and files cannot be deleted in a transaction. They are deleted later, and only then the
-- row here.
CREATE TABLE dead_blobs (
    blob_key TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;

CREATE TRIGGER messages_delete_blob AFTER DELETE ON messages WHEN old.blob_key IS NOT NULL BEGIN
    INSERT OR IGNORE INTO dead_blobs VALUES (old.blob_key);
END;

CREATE TRIGGER messages_replace_blob AFTER UPDATE OF blob_key ON messages
WHEN old.blob_key IS NOT NULL AND old.blob_key IS NOT new.blob_key BEGIN
    INSERT OR IGNORE INTO dead_blobs VALUES (old.blob_key);
END;

CREATE TRIGGER outbox_delete_blob AFTER DELETE ON outbox BEGIN
    INSERT OR IGNORE INTO dead_blobs VALUES (old.blob_key);
END;

-- Attachments are read from the file of their message, so they have none of their own.
ALTER TABLE attachments DROP COLUMN blob_key;

-- Pictures that the text shows, as opposed to files that the sender attached.
ALTER TABLE attachments ADD COLUMN is_inline INTEGER NOT NULL DEFAULT 0 CHECK (is_inline IN (0, 1));
