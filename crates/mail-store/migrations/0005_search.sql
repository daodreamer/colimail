-- Whether the index has the text of the message. This stays when the downloaded message is removed
-- from the cache, and the index cannot be asked because it does not keep what it was given.
ALTER TABLE messages ADD COLUMN body_indexed INTEGER NOT NULL DEFAULT 0
    CHECK (body_indexed IN (0, 1));

-- The words of existing messages can only be found in Rust. No version with this schema was ever
-- released, so the few databases from development simply fetch their messages again.
DELETE FROM messages;
UPDATE folders SET uidvalidity = NULL, highest_modseq = NULL, synced_uid_high = 0,
    backfill_uid_low = NULL, last_reconciled_at = NULL;

-- The default tokenizer splits words again by the rules of an old Unicode version, and drops
-- characters that are newer. This one only splits at the spaces that Rust puts between words.
DROP TABLE search_index;
CREATE VIRTUAL TABLE search_index USING fts5 (
    subject, sender, recipients, body, attachments,
    content = '', contentless_delete = 1, tokenize = 'ascii'
);
