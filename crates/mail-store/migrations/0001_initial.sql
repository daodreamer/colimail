-- Times are Unix seconds in UTC. Enumerations are stored as text and checked in Rust, because
-- changing a CHECK constraint later means rebuilding the table.
--
-- AUTOINCREMENT keeps IDs unique forever: the interface and the keyring refer to rows by ID, and
-- an old ID must never point to a different row.

CREATE TABLE accounts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    email        TEXT NOT NULL,
    display_name TEXT,
    provider     TEXT NOT NULL,
    auth_kind    TEXT NOT NULL,
    imap_host    TEXT NOT NULL,
    imap_port    INTEGER NOT NULL,
    imap_tls     TEXT NOT NULL,
    smtp_host    TEXT NOT NULL,
    smtp_port    INTEGER NOT NULL,
    smtp_tls     TEXT NOT NULL,
    state        TEXT NOT NULL,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE folders (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id         INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    remote_name        TEXT NOT NULL, -- as sent by the server, in modified UTF-7
    display_name       TEXT NOT NULL,
    role               TEXT,
    delimiter          TEXT,
    selectable         INTEGER NOT NULL DEFAULT 1 CHECK (selectable IN (0, 1)),
    uidvalidity        INTEGER, -- NULL until the first sync
    highest_modseq     INTEGER,
    -- Every UID up to this one has been processed. 0 means start from the beginning, not that
    -- there is nothing to fetch.
    synced_uid_high    INTEGER NOT NULL DEFAULT 0,
    backfill_uid_low   INTEGER, -- NULL until the backfill starts
    last_reconciled_at INTEGER,
    UNIQUE (account_id, remote_name)
) STRICT;

-- The content of a message, independent of the folders it is in.
CREATE TABLE messages (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id        INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    gm_msgid          INTEGER,
    message_id_header TEXT,
    in_reply_to       TEXT,
    references_json   TEXT,
    thread_id         INTEGER,
    subject           TEXT,
    from_json         TEXT,
    to_json           TEXT,
    cc_json           TEXT,
    received_at       INTEGER NOT NULL, -- INTERNALDATE
    size              INTEGER NOT NULL,
    preview           TEXT,
    has_attachments   INTEGER CHECK (has_attachments IN (0, 1)), -- NULL while unknown
    body_state        TEXT NOT NULL DEFAULT 'missing',
    blob_key          TEXT
) STRICT;

CREATE UNIQUE INDEX messages_by_gm_msgid
    ON messages (account_id, gm_msgid) WHERE gm_msgid IS NOT NULL;
CREATE INDEX messages_by_message_id
    ON messages (account_id, message_id_header) WHERE message_id_header IS NOT NULL;
CREATE INDEX messages_by_thread
    ON messages (account_id, thread_id) WHERE thread_id IS NOT NULL;

-- Where a message is, and its state there.
CREATE TABLE placements (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    folder_id   INTEGER NOT NULL REFERENCES folders (id) ON DELETE CASCADE,
    message_id  INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    uid         INTEGER NOT NULL,
    received_at INTEGER NOT NULL, -- copied from the message so that one index serves the list
    seen        INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
    flagged     INTEGER NOT NULL DEFAULT 0 CHECK (flagged IN (0, 1)),
    answered    INTEGER NOT NULL DEFAULT 0 CHECK (answered IN (0, 1)),
    draft       INTEGER NOT NULL DEFAULT 0 CHECK (draft IN (0, 1)),
    UNIQUE (folder_id, uid)
) STRICT;

CREATE INDEX placements_by_date ON placements (folder_id, received_at DESC, id DESC);
CREATE INDEX placements_by_message ON placements (message_id);

CREATE TABLE attachments (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    part_path  TEXT NOT NULL,
    filename   TEXT,
    mime_type  TEXT NOT NULL,
    size       INTEGER,
    content_id TEXT,
    blob_key   TEXT,
    UNIQUE (message_id, part_path)
) STRICT;

-- Local changes that still have to reach the server, in ID order per account.
CREATE TABLE operations (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    kind            TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    state           TEXT NOT NULL,
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER,
    last_error      TEXT,
    created_at      INTEGER NOT NULL
) STRICT;

CREATE INDEX operations_by_account ON operations (account_id, id);

CREATE TABLE drafts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    subject         TEXT,
    to_json         TEXT,
    cc_json         TEXT,
    bcc_json        TEXT,
    body_html       TEXT,
    in_reply_to     TEXT,
    references_json TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
) STRICT;

CREATE INDEX drafts_by_account ON drafts (account_id, updated_at DESC);

CREATE TABLE outbox (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id        INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    message_id_header TEXT NOT NULL,
    blob_key          TEXT NOT NULL,
    state             TEXT NOT NULL,
    attempts          INTEGER NOT NULL DEFAULT 0,
    last_error        TEXT,
    created_at        INTEGER NOT NULL
) STRICT;

CREATE INDEX outbox_by_account ON outbox (account_id, id);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- The rowid is messages.id. Text is already split into words and bigrams in Rust. The index does
-- not keep a copy of it, so an update has to supply every column.
CREATE VIRTUAL TABLE search_index USING fts5 (
    subject, sender, recipients, body, attachments,
    content = '', contentless_delete = 1
);

CREATE TRIGGER messages_delete_search AFTER DELETE ON messages BEGIN
    DELETE FROM search_index WHERE rowid = old.id;
END;
