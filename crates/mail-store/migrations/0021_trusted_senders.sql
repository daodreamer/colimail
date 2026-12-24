-- Senders whose pictures the user always wants to see, for all accounts together.
CREATE TABLE trusted_senders (
    address TEXT PRIMARY KEY -- in lower case
) STRICT, WITHOUT ROWID;
