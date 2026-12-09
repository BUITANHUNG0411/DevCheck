CREATE TABLE focus_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER REFERENCES projects(id),
    started_utc_ms INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'completed', 'interrupted'))
) STRICT;

CREATE UNIQUE INDEX focus_one_active ON focus_sessions(status) WHERE status = 'active';

CREATE TABLE focus_segments (
    session_id INTEGER NOT NULL REFERENCES focus_sessions(id) ON DELETE CASCADE,
    segment INTEGER NOT NULL,
    started_utc_ms INTEGER NOT NULL,
    elapsed_ms INTEGER NOT NULL CHECK (elapsed_ms > 0),
    PRIMARY KEY (session_id, segment)
) STRICT;
