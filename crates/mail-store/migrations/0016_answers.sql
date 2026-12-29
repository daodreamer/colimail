-- Drafts that answer or forward a message.
ALTER TABLE drafts ADD COLUMN origin_kind TEXT;
-- After sending, this one is marked as answered or forwarded. NULL if it is gone, or was not found
-- again when the draft came from the server.
ALTER TABLE drafts ADD COLUMN origin_message_id INTEGER
    REFERENCES messages (id) ON DELETE SET NULL;
ALTER TABLE drafts ADD COLUMN origin_message_id_header TEXT;
-- The introduction of the quoted message, as plain text. NULL if nothing is quoted.
ALTER TABLE drafts ADD COLUMN quote_intro TEXT;
CREATE INDEX drafts_by_origin ON drafts (origin_message_id) WHERE origin_message_id IS NOT NULL;

-- The quoted messages, cleaned. Separate from the drafts, because they can be large and never
-- change, while drafts are written every second.
CREATE TABLE draft_quotes (
    draft_id INTEGER PRIMARY KEY REFERENCES drafts (id) ON DELETE CASCADE,
    html     TEXT NOT NULL
) STRICT;
