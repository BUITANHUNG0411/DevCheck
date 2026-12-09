CREATE TABLE headless_tasks (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN (
        'pending', 'queued', 'running', 'failed', 'cancelled', 'interrupted', 'produced', 'applied'
    ))
);
CREATE INDEX headless_tasks_project ON headless_tasks(project_id, id);

CREATE TABLE headless_dependencies (
    task_id INTEGER NOT NULL REFERENCES headless_tasks(id),
    prerequisite_id INTEGER NOT NULL REFERENCES headless_tasks(id),
    PRIMARY KEY (task_id, prerequisite_id),
    CHECK (task_id <> prerequisite_id)
);

ALTER TABLE headless_attempts ADD COLUMN task_id INTEGER REFERENCES headless_tasks(id);
CREATE INDEX headless_attempts_task ON headless_attempts(task_id, id DESC);

CREATE VIEW headless_ready_tasks AS
SELECT task.id
FROM headless_tasks task
WHERE task.state IN ('pending', 'queued', 'failed', 'cancelled', 'interrupted')
AND NOT EXISTS (
    SELECT 1
    FROM headless_dependencies link
    JOIN headless_tasks prerequisite ON prerequisite.id = link.prerequisite_id
    WHERE link.task_id = task.id AND prerequisite.state <> 'applied'
);
