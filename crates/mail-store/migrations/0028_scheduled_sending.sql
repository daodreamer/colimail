-- When the user wants a message to be sent, in Unix seconds. NULL means as soon as possible.
ALTER TABLE outbox ADD COLUMN send_at INTEGER;
-- The message was written long before it is sent, so its date has to be set then.
ALTER TABLE outbox ADD COLUMN needs_date INTEGER NOT NULL DEFAULT 0 CHECK (needs_date IN (0, 1));

CREATE TRIGGER outbox_replace_blob AFTER UPDATE OF blob_key ON outbox
WHEN old.blob_key IS NOT new.blob_key BEGIN
    INSERT OR IGNORE INTO dead_blobs VALUES (old.blob_key);
END;
