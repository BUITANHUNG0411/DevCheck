CREATE TABLE headless_attempts (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    provider TEXT NOT NULL CHECK (provider IN ('codex', 'antigravity')),
    base TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'running', 'succeeded', 'failed', 'cancelled', 'interrupted',
        'denied', 'invalidStream', 'unavailable', 'timedOut'
    ))
);
CREATE INDEX headless_attempts_project ON headless_attempts(project_id, id DESC);
