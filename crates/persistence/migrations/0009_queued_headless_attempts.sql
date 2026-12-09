CREATE TABLE headless_attempts_with_queue (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    provider TEXT NOT NULL CHECK (provider IN ('codex', 'antigravity')),
    base TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'queued', 'running', 'succeeded', 'failed', 'cancelled', 'interrupted',
        'denied', 'invalidStream', 'unavailable', 'timedOut'
    )),
    task_id INTEGER REFERENCES headless_tasks(id),
    CHECK (state <> 'queued' OR task_id IS NULL)
);

INSERT INTO headless_attempts_with_queue (id, project_id, provider, base, state, task_id)
SELECT id, project_id, provider, base, state, task_id FROM headless_attempts;

DROP TABLE headless_attempts;
ALTER TABLE headless_attempts_with_queue RENAME TO headless_attempts;
CREATE INDEX headless_attempts_project ON headless_attempts(project_id, id DESC);
CREATE INDEX headless_attempts_task ON headless_attempts(task_id, id DESC);
