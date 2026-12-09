CREATE TABLE run_profiles (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    executable TEXT NOT NULL,
    arguments TEXT NOT NULL,
    directory TEXT NOT NULL,
    PRIMARY KEY (project_id, name)
) STRICT;
