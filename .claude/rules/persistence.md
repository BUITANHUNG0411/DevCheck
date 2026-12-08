---
paths:
  - "crates/persistence/**"
  - "crates/app-core/**"
---

# Persistence and recovery rules

- SQLx SQLite with WAL. Use bound parameters and transactions for writes that must commit together.
- Migrations live in `crates/persistence/migrations/` (currently `0001_terminal_sessions.sql`, a `STRICT` table with `json_valid(metadata)` and CHECK constraints tying `id`/`state`/`created_at` to the JSON). Never edit an applied migration; add a new versioned file. Changing the stored session record or the serialized `Session` type affects both recovery and the frontend IPC contract — treat as a contract change and ask first.
- Verify schema changes against a fresh database and an upgrade from the previous schema; exercise restart/recovery for lifecycle changes (`crates/persistence/tests/recovery.rs`, `crates/app-core/tests/recovery.rs`). Use temporary databases.
- Never persist raw terminal output, credentials or environment values. Recording/retention/export is a separate owner decision.
- Surface persistence failures; do not swallow errors to keep a flow green. Define ownership when an operation can partially fail or be retried (spawn vs. metadata commit ordering).
