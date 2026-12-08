-- Preserve incompatible legacy rows for recovery. SQLite rechecks existing
-- constraints when adding a column with a CHECK.
PRAGMA ignore_check_constraints = ON;
ALTER TABLE terminal_sessions
ADD COLUMN metadata_version INTEGER NOT NULL DEFAULT 1 CHECK (metadata_version > 0);
PRAGMA ignore_check_constraints = OFF;
