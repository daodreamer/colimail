-- People to suggest while the user writes to somebody (`addresses.rs`).
CREATE TABLE addresses (
    id            INTEGER PRIMARY KEY,
    account_id    INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    address       TEXT NOT NULL COLLATE NOCASE,
    name          TEXT,
    -- What it was made from: 2 is what the person has written, 1 is what others have.
    name_rank     INTEGER NOT NULL,
    name_at       INTEGER NOT NULL,
    -- What is searched.
    words         TEXT NOT NULL,
    -- How many messages the user has written to them, has got from them, or has got together with them,
    -- and the time of the last one.
    written       INTEGER NOT NULL DEFAULT 0,
    written_at    INTEGER NOT NULL DEFAULT 0,
    received      INTEGER NOT NULL DEFAULT 0,
    received_at   INTEGER NOT NULL DEFAULT 0,
    together      INTEGER NOT NULL DEFAULT 0,
    together_at   INTEGER NOT NULL DEFAULT 0,
    -- The strongest of these: 2 if the user has written to them, 1 if only they have written.
    tie           INTEGER NOT NULL DEFAULT 0,
    -- The user does not want to see it.
    is_hidden     INTEGER NOT NULL DEFAULT 0 CHECK (is_hidden IN (0, 1)),
    UNIQUE (address, account_id)
) STRICT;
CREATE INDEX addresses_by_account ON addresses (account_id);
CREATE INDEX addresses_by_tie ON addresses (tie, words);

-- The messages from before that are still to be counted have a lower ID than this. There is no row
-- when all of them are.
CREATE TABLE address_progress (before_id INTEGER NOT NULL) STRICT;
INSERT INTO address_progress
    SELECT before_id FROM (SELECT max(id) + 1 AS before_id FROM messages) WHERE before_id IS NOT NULL;
