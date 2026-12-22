-- Finds the next message to download ahead of time, from new to old. It shrinks as they arrive.
CREATE INDEX messages_missing ON messages (account_id, received_at DESC, id DESC)
    WHERE body_state = 'missing';
