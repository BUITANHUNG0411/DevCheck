# TASK-009 frozen acceptance list

Source: `docs/development/executive-review/EXECUTIVE_DECISION_P.md` §2 on `devdeck/executive-review` @ `0db8a91` (Executive decision P, 2026-12-08), copied verbatim below. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

## 2. FROZEN acceptance list for TASK-009 (v1, 2026-12-08)

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

| ID | Situation that must be handled | Existing evidence (supervisor claim; reviewer verifies) | Source |
|---|---|---|---|
| **A1** | Legacy DB with valid and invalid rows upgrades through migration 0002: legacy rows are kept at version 1, fresh rows are written at version 2, migration 0001 is unchanged. | F1 tests | Plan row |
| **A2** | Invalid or unsupported rows are skipped, retained on disk, and do not hide valid rows, including invalid UTF-8 at a page boundary. | F2 tests | Plan row |
| **A3** | An injected write failure rolls back the transaction, reaches the caller, and leaves in-memory state unchanged (rename not applied). | `rejected_metadata_write_reaches_the_rename_caller`, persistence tests | Plan row |
| **A4** | Crash recovery through `App::open`: every non-final row becomes `Lost`, and no old PID or scope is signalled. | F12 test | Plan row, §3 |
| **A5** | Restart creates a new persisted ID. All completed history (≥ 51 records) stays listable and restartable through the engine after reopen. | F5, F12 tests | Plan row, I6 |
| **A6** | Initial state is durable before spawn. If shutdown returns `Ok`, no session that never spawned is recovered as `Lost`. A rejection is written through the single writer. | F11 tests | §3 |
| **A7** | One writer, FIFO order, current state at write time: an acknowledged rename is never overwritten by an older snapshot, including across a shutdown deadline. | F8, F14 tests and mutant | §3, I1–I3 |
| **A8** | Dropping the `App::launch` caller future cannot leave a `Creating` entry, leak a live-session slot, or make later shutdowns fail. | F15 test | I4 |
| **A9** | Shutdown returns within the 5 s deadline. It returns `Ok` only if every launch resolved durably, every supervisor exited, zero scopes are unreaped and the final batch was acknowledged **before** the deadline: the deadline wins a tie with the acknowledgement. No queued work is submitted after the deadline. Potentially blocking snapshot collection does not run on an async executor thread. An already submitted commit is still reconciled. | F3, F10, F17 tests; **N3 open** | §3, I5 |
| **A10** | Shutdown stops every running terminal even while another launch waits on a locked SQLite. | F6, F7 tests | I5 |
| **A11** | The `instance.lock` lease is held until no task of this instance can write SQLite **or spawn a process**, including detached launches whose caller was cancelled and whose `App` was closed or dropped. Admission is closed before the lease is released. | F16 test; **N1 open** | I4, ownership |
| **A12** | Lifecycle persistence uses bounded memory, never blocks the PTY thread, and guarantees service: under sustained queue pressure (for example continuous renames), a deferred exit status is committed within a bounded number of actor iterations, without a final batch. | F18 tests; **N4 open** | §3 "bound lifecycle writes" |
| **A13** | On every post-spawn path (graceful stop, failed SIGHUP, failed forced scope kill, scope activation failure, other post-spawn errors), the direct child is collected, or it is counted as unreaped so shutdown fails. Shutdown `Ok` requires both child collection and scope cleanup. | F13, F19 tests; **N2 open** | §3 process control |
| **A14** | No existing synchronous desktop command waits on SQLite. `Engine::rename` queues and returns; `App::rename` awaits the commit. | F4 test | I6 |
| **A15** | Tests signal or kill only through DevDeck-owned handles (child or scope), never a numeric PID. | **N5 open** | `AGENTS.md` process rules |

**Explicit non-goals (always FOLLOW-UP, never blocking for TASK-009):**

- Async rename IPC, desktop exit awaiting reconciliation, history paging IPC and UI → TASK-010.
- Native restart command and UI journey → TASK-012.
- Power-loss durability beyond the configured SQLite `synchronous` mode.
- Writers other than the lease holder.
- Load beyond the plan caps (32 live sessions, 16 ended outputs).
- Performance tuning, refactors, style, documentation wording.
- New race classes in areas not named in A1–A15, unless they are a `REGRESSION` or `SECURITY`.
