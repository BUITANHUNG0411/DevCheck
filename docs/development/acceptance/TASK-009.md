# TASK-009 frozen acceptance list, v2 (009a: durable records and crash recovery)

Source: `docs/development/executive-review/EXECUTIVE_DECISION_Q.md` §3.1 on `devdeck/executive-review` @ `9d364ec` (owner decision Q, 2026-12-08), copied verbatim below. Supersedes v1 (sha256 `6ef8ade6ef0f75e7d966913a1028ae6b761188b54cce5b42f515f8a23297eb2e`). Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

Scope note: the candidate also contains the B′ shutdown, lease and process-control code. Here that code is only required to keep its existing tests passing. Its guarantees are **owned by TASK-030** and are not acceptance items of TASK-009. A finding about shutdown, ownership, cancellation or process collection is FOLLOW-UP (owner TASK-030). The only exception is `REGRESSION` that names a test passing on the base commit, or a reproducible scenario that worked on the base and fails with the diff.

| ID | Situation that must be handled | Was (v1) | Evidence |
|---|---|---|---|
| A1 | Legacy DB with valid and invalid rows upgrades through migration 0002: legacy rows are kept at version 1, fresh rows are written at version 2, migration 0001 is unchanged. | A1 | F1 tests |
| A2 | Invalid or unsupported rows are skipped, retained on disk, and do not hide valid rows, including invalid UTF-8 at a page boundary. | A2 | F2 tests |
| A3 | An injected write failure rolls back the transaction, reaches the caller, and leaves in-memory state unchanged. | A3 | existing tests |
| A4 | Crash recovery through `App::open`: rows in **every** non-final `SessionState` (all variants for which `finished()` is false), including rows with recorded PID or scope metadata, become `Lost`. A controlled scope-manager fixture records **zero** process-control calls during open and recovery. | A4 | **open: event 744** |
| A5 | Restart creates a new persisted ID. All completed history (≥ 51 records) stays listable and restartable through the engine after reopen. | A5 | F5, F12 tests |
| A6 | Initial state is durable before spawn, and a rejected launch is written through the single writer (it never reopens as a spawned session). | A6, persistence half | F11 tests |
| A7 | One writer, FIFO order, current state at write time: during normal operation an acknowledged rename is never overwritten by an older snapshot. | A7, without the across-deadline clause | F14 test and mutant |
| A8 | No existing synchronous desktop command waits on SQLite. `Engine::rename` queues and returns; `App::rename` awaits the commit. | A14 | F4 test |

Non-goals: everything in v1's non-goals, plus all TASK-030 items.

## v1 non-goals (verbatim from v1, referenced above)

**Explicit non-goals (always FOLLOW-UP, never blocking for TASK-009):**

- Async rename IPC, desktop exit awaiting reconciliation, history paging IPC and UI → TASK-010.
- Native restart command and UI journey → TASK-012.
- Power-loss durability beyond the configured SQLite `synchronous` mode.
- Writers other than the lease holder.
- Load beyond the plan caps (32 live sessions, 16 ended outputs).
- Performance tuning, refactors, style, documentation wording.
- New race classes in areas not named in A1–A15, unless they are a `REGRESSION` or `SECURITY`.
