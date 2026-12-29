-- Folders that the user creates, renames or deletes, while the server does not know it yet. The
-- change disappears with its folder. NULL for changes of messages, and for a folder that could not
-- be created.
ALTER TABLE operations ADD COLUMN folder_id INTEGER REFERENCES folders (id) ON DELETE CASCADE;
CREATE INDEX operations_by_folder ON operations (folder_id) WHERE folder_id IS NOT NULL;
