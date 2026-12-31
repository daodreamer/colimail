-- What the user has done with messages that were sent to many people. Whoever only sends what is
-- deleted without a look is learned from this.
CREATE TABLE dealings (
    message_id INTEGER PRIMARY KEY, -- no reference, because this stays when the message is gone
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- Whether the user has really looked at it, and whether they have only seen it for a moment.
    was_read    INTEGER NOT NULL DEFAULT 0,
    was_glanced INTEGER NOT NULL DEFAULT 0,
    -- When it left the inbox, if nobody has put it anywhere but in the trash, and whether it was
    -- marked as read then.
    left_at   INTEGER,
    left_seen INTEGER NOT NULL DEFAULT 0,
    -- What that says about the sender, and since when: 1 is a look, 0 is deleted without one. NULL
    -- if it says nothing.
    address TEXT, -- in lower case
    is_look INTEGER,
    at      INTEGER,
    -- Deleted before anything was recorded, so `at` is only when it was received.
    is_older INTEGER NOT NULL DEFAULT 0,
    CHECK ((address IS NULL) = (is_look IS NULL) AND (address IS NULL) = (at IS NULL))
) STRICT;
CREATE INDEX dealings_by_sender ON dealings (address, at) WHERE address IS NOT NULL;
CREATE INDEX dealings_open ON dealings (account_id) WHERE address IS NULL;

-- Whose messages the user deletes without a look, which follows from `dealings`.
CREATE TABLE learned_senders (
    address TEXT PRIMARY KEY -- in lower case
) STRICT, WITHOUT ROWID;
-- For whom that has to be found out again.
CREATE TABLE senders_to_learn (
    address TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;
