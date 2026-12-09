ALTER TABLE headless_tasks ADD COLUMN queue_sequence INTEGER;

-- Older queued rows have no admission order. Use a deterministic fallback.
UPDATE headless_tasks SET queue_sequence = id WHERE state = 'queued';
CREATE UNIQUE INDEX headless_queue_order ON headless_tasks(queue_sequence)
WHERE queue_sequence IS NOT NULL;
