-- The user can choose the role of a folder. `role` is what counts, and is put together from these
-- two.
ALTER TABLE folders ADD COLUMN found_role TEXT; -- says the server, or the name
ALTER TABLE folders ADD COLUMN chosen_role TEXT;
UPDATE folders SET found_role = role;
CREATE UNIQUE INDEX folders_by_chosen_role ON folders (account_id, chosen_role)
    WHERE chosen_role IS NOT NULL;
