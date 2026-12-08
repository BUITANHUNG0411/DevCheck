# Current decision request — TASK-009 parked after the executive grant

**Status:** decided: P (2026-12-08) — see `EXECUTIVE_DECISION_P.md`. Opened 2026-12-08 ~21:00 UTC+7. The previous request (strategy B/C/D/E/F) was decided in `EXECUTIVE_DECISION.md` and is preserved in this file's Git history.

## What happened under the decision
- Harness change C+D landed on `devdeck/runner` (`5f1b65c`, repair `cc3bfe9`; registered as HARNESS-004; pushed). The owner stopped the re-review of the repair commit; `cc3bfe9` has its own 70 unit tests but no second independent review.
- TASK-009 B′ (single persistence actor) was submitted twice as a supervisor candidate under the +2 grant. Both host-verified (fmt, clippy, 51 → 55 tests, desktop build) and both mutation-checked.
  - Attempt 5 (`task-009/bprime-attempt5-supervisor.patch`, sha256 `b545c803…`): review = repair, **4 BLOCKING** (ownership lease, deadline after snapshot, full queue drops exit, failed SIGHUP drops child). All 4 fixed and tested in attempt 6.
  - Attempt 6 (`task-009/bprime-attempt6-supervisor.patch`, sha256 `6df18930…`): review = repair, **5 new BLOCKING** findings (journal events after row 722), none a recurrence of an earlier one (see `task-009/BPRIME_REVIEWS.md`):
    1. a detached launch can outlive the instance lease after `App::close`/drop;
    2. remaining post-spawn error paths (forced scope kill failure, scope activation failure) still drop the child uncollected;
    3. the final batch can be accepted when its ack and the deadline timer are ready together; snapshot collection runs synchronously on the executor;
    4. deferred lifecycle writes can starve under sustained pressure and are unbounded;
    5. the new child-cleanup test kills a numeric PID (PID reuse risk).
- TASK-009 is now **BLOCKED 6/6**. Open blocking findings went 4 → 5 between rounds, so the stop-loss rule applies: parked, no further grant requested by the supervisor.

## Assessment
Each round closes its findings with tests and mutants that fail, and the next review then probes one layer deeper in the same area (shutdown/ownership/persistence races). The acceptance target is not converging under review alone. Findings ledger: `task-009/FINDINGS_LEDGER.md` (F1–F19).

## Decision needed (owner or Executive Supervisor)
Pick one:
- **P (recommended): freeze the acceptance list.** Accept B′ attempt 6 against a fixed, numbered acceptance list written before the next round (per the new "Claude tech lead / Codex code" prompt §1a), move findings outside that list to `BACKLOG.md`, and grant one attempt for the 5 current findings via Codex in mode S.
- **Q: split the task.** Land persistence/recovery (F1, F2, F5, F12) as TASK-009a; move shutdown/ownership races to a new task with its own acceptance criteria (requires a `MASTER_PLAN` change, which only the owner can approve).
- **R: keep TASK-009 parked** and continue with independent ready tasks. TASK-017 and TASK-010 depend on TASK-009's `app-core` changes and stay blocked.

Until decided, the supervisor does not requeue TASK-009. TASK-017 cannot proceed independently: its candidate conflicts with TASK-009 in `crates/app-core/src/lib.rs`, and the decision's §4 sequencing requires TASK-009 to be integrated first.
