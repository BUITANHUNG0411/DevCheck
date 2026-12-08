# Current decision request — TASK-030 budget (+1, supervisor candidate)

**Status:** decided: A (2026-12-08). Executed: rebased onto the TASK-017 integration, lease test made deterministic (PID check; the child's marker timing was flaky ~1/11 on the host), +1 grant, one review round: gates PASS (96 tests), review repair with 2 BLOCKING (852, 853, A5) → accepted by owner decision, BACKLOG BL-018–BL-020; integrated `0c311ec` on `devdeck/runner`. Opened 2026-12-08 ~23:00 UTC+7. The previous request (decided as Q) is preserved in this file's Git history.

## What happened
- TASK-030 ran 6 charged attempts under frozen acceptance `docs/development/acceptance/TASK-030.md` (sha256 `3f72fca2…`). Review BLOCKING counts strictly decreased each round: **9 → 7 → 4 → 2** (events 774–782, 787–793, 809–812, 820–821). The stop-loss (no strict decrease across two consecutive reviews) never triggered; the task stopped only because the budget ran out (**BLOCKED 6/6**).
- Attempts 1–2: runner Codex (`gpt-6-luna`). Attempts 3–4 ended incomplete after 2–7 min without review (events 800, 803); the edit prompt only shows 1800 characters of evidence, so the supervisor rewrote the task evidence as a compact ordered list (BL-009 first; journal backups `journal-before-evidence-priority-*.db`). Attempts 5–6: supervisor candidates from Codex mode S (`gpt-6.2-sol`, medium), host-verified, queued with `requeue --candidate`.
- BL-009 (regression: exit code lost when scope cleanup fails) is **fixed** with the cleanup error now durable alongside the exit status (test `scope_cleanup_error_survives_actor_drain_without_a_final_batch`); review 4 raised nothing on it.
- Review 4 left 2 BLOCKING, both test-only: 820 (A2: the named test must await `App::close()` before reopening) and 821 (A8: the guard must catch `/usr/bin/kill` and `libc::kill (`).

## Prepared candidate (not accepted, not queued)
`task-030/supervisor-pending-grant.patch`, sha256 `5211a6513be08c4997aeab96a4cccead81fdb53cacbafa3605059b3a6df03430` = attempt-6 candidate + supervisor test-only repair of 820 and 821 (+ the A9 row citation from FOLLOW-UP 822). Both mutant spellings were checked to fail the new guard. Host gates PASS: `cargo fmt --all -- --check`, `cargo clippy --locked --offline --workspace --all-targets -- -D warnings`, `cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal` (75 tests). The same patch also sits at `<state>/task-030-supervisor-20261208T155026Z-pending-grant/change.patch`.

## Decision needed
- **Option A (recommended):** +1 attempt (6 → 5, journal backup + event), `requeue TASK-030 --candidate` with the prepared patch, one review round. If review repairs again: record the findings in BACKLOG and either accept by owner decision (one-round rule, as TASK-009/TASK-017) or leave BLOCKED — state which.
- **Option B:** leave TASK-030 BLOCKED. It blocks only TASK-024; the runner keeps going on TASK-010 and the rest.

Meanwhile the runner continues autonomously with TASK-010, TASK-013 and their dependents.
