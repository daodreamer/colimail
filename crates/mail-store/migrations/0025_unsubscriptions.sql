-- Mailing lists that the user has asked to leave with one click, and whose server has accepted that.
CREATE TABLE unsubscriptions (
    account_id   INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    address      TEXT NOT NULL, -- of the sender, in lower case
    list         TEXT NOT NULL, -- its List-Id in lower case, or empty: a sender can have several
    requested_at INTEGER NOT NULL,
    -- Messages that arrived until then are done. The clock of the server can be ahead.
    covers_until INTEGER NOT NULL,
    PRIMARY KEY (account_id, address, list)
) STRICT, WITHOUT ROWID;
