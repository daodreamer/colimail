-- Folders that the user creates, renames or deletes, while the server does not know it yet. The
-- change belongs to the folder and disappears with it, for example if somebody else deletes it.
-- NULL for changes of messages, and for a folder that could not be created and is gone again.
ALTER TABLE operations ADD COLUMN folder_id INTEGER REFERENCES folders (id) ON DELETE CASCADE;
CREATE INDEX operations_by_folder ON operations (folder_id) WHERE folder_id IS NOT NULL;
