-- Messages on their way to the outgoing server. Nothing has used the table so far.
--
-- The draft stays until the message was sent, but can neither be changed nor uploaded meanwhile. If
-- it is deleted, nothing is left to send.
ALTER TABLE outbox ADD COLUMN draft_id INTEGER REFERENCES drafts (id) ON DELETE CASCADE;
CREATE UNIQUE INDEX outbox_by_draft ON outbox (draft_id) WHERE draft_id IS NOT NULL;
ALTER TABLE outbox ADD COLUMN subject TEXT NOT NULL DEFAULT '';
-- What the server is told, as opposed to the headers: also those in Bcc.
ALTER TABLE outbox ADD COLUMN sender TEXT NOT NULL DEFAULT '';
ALTER TABLE outbox ADD COLUMN recipients_json TEXT NOT NULL DEFAULT '[]';
-- The part of them that the message does not mention.
ALTER TABLE outbox ADD COLUMN bcc_json TEXT NOT NULL DEFAULT '[]';
-- Since when it is in this state.
ALTER TABLE outbox ADD COLUMN changed_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE outbox ADD COLUMN next_attempt_at INTEGER;
-- How the server has explained an error, and the recipients that it does not accept.
ALTER TABLE outbox ADD COLUMN error_text TEXT;
ALTER TABLE outbox ADD COLUMN rejected_json TEXT;
-- How often the folder for sent messages was searched for it, and when to do that again.
ALTER TABLE outbox ADD COLUMN checks INTEGER NOT NULL DEFAULT 0;
ALTER TABLE outbox ADD COLUMN next_check_at INTEGER;

-- Messages on the server that are the one in the outbox. They are recognized when sync finds them.
CREATE TABLE outbox_sightings (
    outbox_id  INTEGER NOT NULL REFERENCES outbox (id) ON DELETE CASCADE,
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    PRIMARY KEY (outbox_id, message_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX outbox_sightings_by_message ON outbox_sightings (message_id);
CREATE INDEX outbox_by_message_id ON outbox (account_id, message_id_header);

-- Messages that were answered or forwarded, while the server does not know it yet.
CREATE TABLE origin_marks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    message_id      INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER
) STRICT;
CREATE INDEX origin_marks_by_account ON origin_marks (account_id, id);
CREATE INDEX origin_marks_by_message ON origin_marks (message_id);
