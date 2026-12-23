-- An earlier attempt to send the message may have arrived, although a later one has certainly
-- failed or still waits. Never cleared, because nothing but finding the message settles that.
ALTER TABLE outbox ADD COLUMN may_have_arrived INTEGER NOT NULL DEFAULT 0
    CHECK (may_have_arrived IN (0, 1));
UPDATE outbox SET may_have_arrived = 1 WHERE state = 'unknown';
