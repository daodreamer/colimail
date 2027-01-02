-- Texts that the user puts into messages, for all accounts. They are HTML from the editor. Numbers
-- are not used again, because a window can still have one that was deleted.
CREATE TABLE templates (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL CHECK (trim(name) <> ''),
    html       TEXT NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
