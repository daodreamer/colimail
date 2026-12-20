-- Search results are shown from new to old. If there are many, reading the dates of all of them
-- takes too long, so the search goes through this index until it has enough.
CREATE INDEX messages_by_date ON messages (received_at, id, account_id);

-- Searching for one or two characters combined the messages of thousands of words. `prefix` keeps
-- them combined. It cannot be changed later, and as in 0005 the index can only be filled by
-- fetching the messages again.
DELETE FROM messages;
UPDATE folders SET uidvalidity = NULL, highest_modseq = NULL, synced_uid_high = 0,
    backfill_uid_low = NULL, last_reconciled_at = NULL;
DROP TABLE search_index;
CREATE VIRTUAL TABLE search_index USING fts5 (
    subject, sender, recipients, body, attachments,
    content = '', contentless_delete = 1, tokenize = 'ascii', prefix = '1 2'
);
