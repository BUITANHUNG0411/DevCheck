# Current decision request — TASK-009 stop-loss under decision P

**Status:** decided: Q (2026-12-08) — see `EXECUTIVE_DECISION_Q.md`. Opened 2026-12-08 ~22:10 UTC+7. The previous request (P/Q/R) was decided as P (`EXECUTIVE_DECISION_P.md`) and is preserved in this file's Git history.

## What happened under decision P
- Harness H1 landed on `devdeck/runner` (`72b819c`, independently reviewed by Codex read-only at high effort, one repair round, 83 harness tests; registered as HARNESS-004, journal event 733). The frozen list is `docs/development/acceptance/TASK-009.md` (v1, sha256 `6ef8ade6ef0f75e7d966913a1028ae6b761188b54cce5b42f515f8a23297eb2e`, commit `016da73`). The backlog is `docs/development/BACKLOG.md`.
- Codex ran **once** in mode S (gpt-6.2-sol, medium, workspace-write sandbox, network off, pinned toolchain, offline registry) on the attempt-6 candidate with a HANDOFF containing A1–A15, the non-goals and N1–N5 verbatim. It reported all five fixed, each with a new regression test. Claude made no code edits.
- Host gates on the result: `cargo fmt --all -- --check` PASS; `cargo clippy --locked --offline --workspace --all-targets -- -D warnings` PASS; `cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal` PASS (60 tests, up from 55); `cargo build --locked --offline -p devdeck-desktop --features custom-protocol` PASS (with a prebuilt frontend `dist/` copied into the scratch clone).
- Grant: +1 (journal backup `journal-before-budget-grant-20261208T141544Z.db`, attempts 6 → 5, event row). Requeued with `--candidate` (`task-009/decisionP-codex-modeS.patch`, sha256 `e1597df2…`). The runner recorded the acceptance digest at attempt start (event 737), and its gates passed again (60 tests).
- Independent review: **repair**. There were 7 BLOCKING findings, each citing a listed item, so H1 kept all of them blocking. There were 2 FOLLOW-UPs. TASK-009 is **BLOCKED 6/6**. The stop-loss in decision P §4 applies, and no further attempt is requested.

## The 7 blocking findings (verbatim in `task-009/BPRIME_REVIEWS.md`, events 739–745)
| Event | Basis | Kind | Gist |
|---|---|---|---|
| 739 | A8 | test claim | `dropped_launch_resolves_and_later_shutdown_succeeds` reopens before the dropped `App` can release the lease. The reviewer says "should fail on this checkout", but the test **passed** on the host and in the runner (60/60). The supervisor judges this finding **contradicted by gate evidence**, though its basis is formally valid. |
| 740 | A9 | new race | A queued write can pass the deadline check, then wait for a pooled SQLite connection and write after the deadline. |
| 741 | A9 | new race | A failed write logs synchronously to stderr on the actor; a stalled sink can block the executor that polls the deadline. |
| 742 | A9 | test adequacy | The snapshot test would still pass if collection moved back onto the executor. |
| 743 | A11 | test adequacy | The new lease test does not cover an already-admitted supervisor that has not yet spawned. |
| 744 | A4 | test adequacy | The `App::open` crash fixture seeds only `Starting`/`Running` and does not observe process-control calls. |
| 745 | A13 | test adequacy | No test injects a child-collection failure while the scope cleanup succeeds. |

FOLLOW-UPs: event 746 (a deferred retry that hits a SQLite error consumes the deferred slot, so the exit can stay `Running` on disk; the reviewer put it in BACKLOG, although it is close to A12, see below); event 747 (the TASK-010 hand-offs, already BL-001–BL-003).

## Assessment
- The frozen list worked as intended: no finding fell outside A1–A15, and every N1–N5 item got a fix and a test. It did not make review converge. Of 7 blockers, 4 are **test adequacy** ("Handled" in the frozen rules requires a test that fails when the behaviour is removed), 2 are deeper A9 races (pool acquisition, synchronous logging), and 1 is contradicted by passing gates.
- Shutdown/ownership items (A8, A9, A11, A13) keep producing new findings each round (4 → 5 → 7). The persistence/recovery items (A1–A3, A5, A7, A14) have drawn no blocking finding for three rounds. A4 now has one test-adequacy finding.
- Supervisor note on event 746: losing a deferred exit after one SQLite error under pressure arguably fails A12 ("a deferred exit status is committed within a bounded number of actor iterations"). The reviewer labelled it FOLLOW-UP itself (it was not an H1 downgrade). It is recorded here so the split below assigns it explicitly.

## Decision needed (owner approval required: changes `docs/MASTER_PLAN.md`)
- **Q (recommended): split TASK-009.**
  - **TASK-009a — durable records and crash recovery:** A1, A2, A3, A4, A5, A7, A14, plus the persistence half of A6 (initial state durable before spawn; a rejection goes through the single writer). The open work is event 744 (seed every non-final state, observe no process control). Base it on the decision-P candidate, with shutdown kept at its current behaviour and not claimed as complete.
  - **TASK-009b — shutdown, ownership and process control:** A6 (the shutdown-`Ok` half), A8, A9, A10, A11, A12, A13, A15. The open work is events 739–743, 745 and 746. Give it its own frozen list, and decide up front whether bounded-loss semantics (the Zellij/tmux model in `EXECUTIVE_DECISION_P.md` §1) are acceptable for exit-status durability under SQLite failure.
  - Dependencies: TASK-010 and TASK-017 depend on 009a only (they need the `App`/persistence API, not shutdown guarantees). That unblocks the runner.
- **R: keep TASK-009 parked.** TASK-010, TASK-017 and their dependents stay blocked.

Until decided, the supervisor does not requeue TASK-009 or grant attempts. The candidate is preserved: `task-009/decisionP-codex-modeS.patch`, runner attempt `task-009-6-c38188fa`, supervisor directory `task-009-supervisor-20261208T211537`, scratch worktree `~/.local/state/devdeck/claude-wp/t009-p/work` (commit `b7b7133` base + Codex commit).
