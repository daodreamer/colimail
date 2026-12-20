-- The user name for IMAP and SMTP. NULL if it is the address.
ALTER TABLE accounts ADD COLUMN login_name TEXT;

CREATE UNIQUE INDEX accounts_by_email ON accounts (email COLLATE NOCASE);
