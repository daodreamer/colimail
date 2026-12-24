-- What the user writes below their messages. The text is HTML from the editor.
CREATE TABLE signatures (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    html       TEXT NOT NULL,
    in_new     INTEGER NOT NULL CHECK (in_new IN (0, 1)),
    -- In answers and forwarded messages.
    in_answers INTEGER NOT NULL CHECK (in_answers IN (0, 1))
) STRICT;
