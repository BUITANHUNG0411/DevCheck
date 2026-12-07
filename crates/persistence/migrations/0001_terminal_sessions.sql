CREATE TABLE terminal_sessions (
    id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'creating', 'starting', 'running', 'exited', 'failed',
        'terminating', 'terminated', 'detached', 'lost'
    )),
    created_at INTEGER NOT NULL,
    metadata TEXT NOT NULL CHECK (json_valid(metadata)),
    CHECK(id = json_extract(metadata, '$.id')),
    CHECK(state = json_extract(metadata, '$.state')),
    CHECK(created_at = json_extract(metadata, '$.createdAt'))
) STRICT;

CREATE INDEX terminal_sessions_history ON terminal_sessions(created_at DESC, id DESC);
CREATE INDEX terminal_sessions_state ON terminal_sessions(state);

CREATE TABLE application_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL CHECK (json_valid(value))
) STRICT;
