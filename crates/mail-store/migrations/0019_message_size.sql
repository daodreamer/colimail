-- How many bytes a message can have, as the outgoing server has said. NULL if it is not known.
ALTER TABLE accounts ADD COLUMN max_message_size INTEGER;
