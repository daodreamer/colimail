-- The interface shows how many messages of each folder are unread.
CREATE INDEX placements_unread ON placements (folder_id) WHERE seen = 0;
