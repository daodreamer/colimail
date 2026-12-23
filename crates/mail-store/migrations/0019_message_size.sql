-- How many bytes a message can have, as the outgoing server has said. NULL until then, and if it does
-- not say.
ALTER TABLE accounts ADD COLUMN max_message_size INTEGER;
