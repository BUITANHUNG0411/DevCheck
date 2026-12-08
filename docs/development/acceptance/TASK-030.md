# TASK-030 frozen acceptance list, v1 (009b: shutdown, ownership, process collection)

Source: `docs/development/executive-review/EXECUTIVE_DECISION_Q.md` §3.2 on `devdeck/executive-review` @ `9d364ec` (owner decision Q, 2026-12-08), copied verbatim below. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1) and gives it to the worker and the reviewer.

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

**Declared fault model.** Findings outside it are FOLLOW-UP (BACKLOG). Proven tools do the same: Zellij and tmux-continuum accept bounded loss.

- Desktop runtime: Tokio multi-thread runtime, as Tauri uses. A `current_thread` runtime is used only where a test states it.
- Log and stderr sinks do not block indefinitely. A stalled sink is out of scope (BL-006).
- SQLite pool and `synchronous` mode as configured. Power-loss durability is out of scope.
- One DevDeck instance per data directory: the lease holder is the only writer.

**Bounded-loss rule.**
- If SQLite stays unwritable, lifecycle states may be lost across a crash (they recover as `Lost`). The conditions: the session shows degraded persistence and shutdown returns `Err`.
- A write that completes after shutdown has returned `Err` is acceptable while this instance still holds the lease. This resolves event 740 by design, as long as A5 holds.

**Test-adequacy rule.** The implementer adds `docs/development/acceptance/TASK-030-mutants.md`: for each item, one named mutant (code change) and the test that kills it. A test-adequacy finding is BLOCKING only if a listed mutant survives or an item has no mutant. Other adequacy ideas go to BACKLOG.

| ID | Situation that must be handled | Was (v1) | Known open gap |
|---|---|---|---|
| A1 | If shutdown returns `Ok`, no session that never spawned recovers as `Lost`. | A6, shutdown half | — |
| A2 | Dropping the `App::launch` caller future cannot leave a `Creating` entry, leak a live slot, or make later shutdowns fail. The test awaits `App::close()` (or waits for lease release) before reopening. | A8 | event 739 |
| A3 | Shutdown returns within 5 s. `Ok` requires that every launch resolved durably, every supervisor exited, zero scopes are unreaped and the final batch was acknowledged before the deadline. The deadline wins a tie. No queued work is **submitted** after the deadline. Snapshot collection runs off the executor, and a test shows shutdown reaching its deadline while the collector is still blocked. Late completion follows the bounded-loss rule. | A9 | event 742 (740 resolved by the rule; 741 is BL-006) |
| A4 | Shutdown stops every running terminal even while another launch waits on a locked SQLite. | A10 | — |
| A5 | The lease is held until no task of this instance can write or spawn, **including an admitted supervisor that has not yet spawned its child**. Admission is closed before the lease is released. | A11 | event 743 |
| A6 | Lifecycle persistence uses bounded memory, never blocks the PTY thread, and serves a deferred exit within a bounded number of actor iterations under sustained pressure. A deferred retry that fails keeps its entry for the next retry while the app runs. | A12 + BL-005 | event 746 / BL-005 |
| A7 | On every post-spawn path the direct child is collected or counted as unreaped. A child-collection failure with successful scope cleanup makes shutdown fail. | A13 | event 745 |
| A8 | Tests signal only DevDeck-owned handles. | A15 | — |
| A9 | An acknowledged rename survives the final batch and a shutdown deadline. | A7, across-deadline clause | — |

Non-goals: v1 non-goals; anything outside the fault model.

## v1 non-goals (verbatim from v1, referenced above)

**Explicit non-goals (always FOLLOW-UP, never blocking for TASK-009):**

- Async rename IPC, desktop exit awaiting reconciliation, history paging IPC and UI → TASK-010.
- Native restart command and UI journey → TASK-012.
- Power-loss durability beyond the configured SQLite `synchronous` mode.
- Writers other than the lease holder.
- Load beyond the plan caps (32 live sessions, 16 ended outputs).
- Performance tuning, refactors, style, documentation wording.
- New race classes in areas not named in A1–A15, unless they are a `REGRESSION` or `SECURITY`.
