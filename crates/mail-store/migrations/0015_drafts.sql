-- Messages that the user is writing. Nothing has used the table so far.
--
-- Every draft with content has a row in `messages`, so that it is in the list of its folder like any
-- other message. Its placement has a negative UID until the server has the draft.
ALTER TABLE drafts ADD COLUMN message_id INTEGER REFERENCES messages (id) ON DELETE SET NULL;
ALTER TABLE drafts ADD COLUMN message_id_header TEXT NOT NULL DEFAULT '';
-- Counts what was saved here. 0 means that nothing was, and the draft is not shown.
ALTER TABLE drafts ADD COLUMN version INTEGER NOT NULL DEFAULT 0;
-- The version that the server has.
ALTER TABLE drafts ADD COLUMN uploaded_version INTEGER NOT NULL DEFAULT 0;
-- Since when the server does not have the latest version.
ALTER TABLE drafts ADD COLUMN changed_at INTEGER NOT NULL DEFAULT 0;
-- A window shows it. Cleared at the start of the application.
ALTER TABLE drafts ADD COLUMN is_open INTEGER NOT NULL DEFAULT 0 CHECK (is_open IN (0, 1));
-- Everything was deleted from it.
ALTER TABLE drafts ADD COLUMN is_empty INTEGER NOT NULL DEFAULT 0 CHECK (is_empty IN (0, 1));
-- The text is still as it was in a message from the server, and not from the editor.
ALTER TABLE drafts ADD COLUMN is_raw INTEGER NOT NULL DEFAULT 0 CHECK (is_raw IN (0, 1));
-- Somebody else has changed or deleted it on the server while it was open or changed here.
ALTER TABLE drafts ADD COLUMN is_detached INTEGER NOT NULL DEFAULT 0
    CHECK (is_detached IN (0, 1));
-- How uploading goes.
ALTER TABLE drafts ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE drafts ADD COLUMN next_attempt_at INTEGER;
ALTER TABLE drafts ADD COLUMN last_error TEXT;
CREATE UNIQUE INDEX drafts_by_message ON drafts (message_id) WHERE message_id IS NOT NULL;

-- Pictures in the text, whose ID is their Content-ID, and attachments. The files never change.
CREATE TABLE draft_files (
    id        TEXT PRIMARY KEY,
    draft_id  INTEGER NOT NULL REFERENCES drafts (id) ON DELETE CASCADE,
    kind      TEXT NOT NULL,
    blob_key  TEXT NOT NULL,
    filename  TEXT,
    mime_type TEXT NOT NULL,
    size      INTEGER NOT NULL
) STRICT;
CREATE INDEX draft_files_by_draft ON draft_files (draft_id);
CREATE TRIGGER draft_files_delete_blob AFTER DELETE ON draft_files BEGIN
    INSERT OR IGNORE INTO dead_blobs VALUES (old.blob_key);
END;

-- Every version of a draft that the server has or may have, until it is certain that it does not.
-- The latest one is what the placement of the draft shows. The others are not shown, and deleted
-- once a later one is on the server.
CREATE TABLE draft_copies (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    -- NULL if the user has discarded the draft. If the draft disappears with its account, a copy in
    -- another account is forgotten, so that sync shows it again.
    draft_id        INTEGER REFERENCES drafts (id) ON DELETE CASCADE,
    account_id      INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    folder_id       INTEGER NOT NULL REFERENCES folders (id) ON DELETE CASCADE,
    -- In a header of the message. NULL if another program wrote it.
    revision        TEXT,
    version         INTEGER NOT NULL,
    -- NULL until sync has found it.
    uid             INTEGER,
    gm_msgid        INTEGER,
    -- What the server has announced as the UID. Some servers may drop the header.
    expected_uid    INTEGER,
    -- The server has confirmed that it has it.
    appended_at     INTEGER,
    -- It was looked for in vain, but can still turn up.
    is_lost         INTEGER NOT NULL DEFAULT 0 CHECK (is_lost IN (0, 1)),
    -- The trash has it already, and it only has to be deleted here.
    is_copied       INTEGER NOT NULL DEFAULT 0 CHECK (is_copied IN (0, 1)),
    attempts        INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER,
    created_at      INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX draft_copies_by_uid ON draft_copies (folder_id, uid) WHERE uid IS NOT NULL;
CREATE UNIQUE INDEX draft_copies_by_revision ON draft_copies (revision)
    WHERE revision IS NOT NULL;
CREATE INDEX draft_copies_by_draft ON draft_copies (draft_id);
CREATE INDEX draft_copies_by_account ON draft_copies (account_id);
