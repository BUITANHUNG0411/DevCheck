# TASK-009 — candidate manifest

None of these candidates is accepted. They are exported for review only. All are diffs against the runner branch `devdeck/runner`; every one touches the same nine approved paths:

`crates/app-core/src/lib.rs`, `crates/app-core/tests/recovery.rs`, `crates/persistence/migrations/0002_session_record_version.sql` (new), `crates/persistence/src/lib.rs`, `crates/persistence/tests/recovery.rs`, `crates/terminal-engine/src/lib.rs`, `crates/terminal-engine/src/pty.rs`, `crates/terminal-engine/tests/scope.rs`, `docs/development/terminal-foundation.md`.

| File | Origin | Base commit | Candidate commit | Patch SHA-256 | Gate result | Independent review |
|---|---|---|---|---|---|---|
| `decisionP-codex-modeS.patch` | Decision P: Codex mode S (gpt-6.2-sol, medium; one run) fixing N1–N5 on top of `bprime-attempt6-supervisor.patch`; no Claude code edits. Runner attempt `task-009-6-c38188fa` (supervisor-candidate mode). | `543ccc0` (built); runner integration HEAD `016da73` at the attempt | — (patch) | `e1597df225a4deb5a5c75d0bca7fe02e1f4732683748bf5eefc2e117386cf49b` | **PASS** on the host (fmt, clippy, 60 tests in the three crates, desktop build) and **PASS** in the runner (`cargo fmt/clippy/test passed (60 tests)`). | **Rejected (repair)** under frozen acceptance v1: 7 BLOCKING with a valid basis (A4, A8, A9 ×3, A11, A13), 2 FOLLOW-UP. Journal events 738–748 in `BPRIME_REVIEWS.md`. **Latest candidate; not accepted.** |
| `attempt6-runner-reviewed.patch` | Runner attempt `task-009-6-091e63cd` (final charged attempt). Codex attempt 6 on top of the supervisor patch below. | `9a3700e21bb66eec9e5c6cb4e9f8429952e004f1` | `15e002eec42ee3a6dd499e2c8ac1ec1025fbc8f7` | `ab2edaea2746b5fdc7a573e9c9714338dd7f45eed95faa75be13408144dc7f28` | **PASS** in the runner's offline sandbox: `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, `cargo test --locked --offline --jobs 2 -- --test-threads=1` (47 tests). | **Rejected (repair)**: 2 × P1 + 1 × P2. Full text: `CODEX_SESSIONS.md`, entry `2026-12-08T11:53:20Z`. **Latest viable candidate.** |
| `supervisor-host-verified.patch` | Supervisor (Claude Opus) repair `task-009-supervisor-20261208T184609`, built on the reviewed attempt `task-009-5-302c1e05`. | `5c3c3f9` (runner HEAD when built; applies cleanly to current `ad8e876`) | — (uncommitted patch) | `e72f026ee3142ad4c3f749feed82e069c84dd599f591fcb9c9260fcc366053a7` | **PASS** on the host with the pinned toolchain: `cargo fmt --all -- --check`, `cargo clippy --locked --offline --workspace --all-targets -- -D warnings`, `cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal` (47 passed, 0 failed). Mutation check: with the two new shutdown guards removed, both new regression tests fail. | Not reviewed as-is. The runner's Codex attempts modified it before review (see the next two rows). |
| `attempt5-runner-failed-test.patch` | Runner attempt `task-009-5-a17f1e90`. Codex moved the pending-launch wait before the final snapshot and broke one new test. | `1067a4b5cf85a9b91801937fa5ac1679994010ce` | `53f720b30d71d02e7d454593278bc2ca14db4e7f` | `676bf87954b02f598c7d77901e857202628c2e47d9e1f1a486c12eff36504a3c` | **FAIL** (exit 101): `tests::shutdown_fails_when_a_pending_launch_cannot_save_its_rejection`. | Not reviewed (rejected by the gate). |

## Difference between the supervisor patch and the reviewed candidate

Only `crates/app-core/src/lib.rs` differs. Attempt 6 moves the "wait for pending launches" block, and the `unresolved` check, **before** the final snapshot save instead of after it. The supervisor patch waits after the final save. Both orders have trade-offs. The reviewer's P1 findings apply to both.

## Earlier candidates (rejected, not exported)

Attempts 1–4 (`task-009-1…4`) and the first supervisor patch (`task-009-supervisor-20261208T174416`) are preserved locally under `~/.local/state/devdeck/development/`. Their outcomes are in `JOURNAL_TIMELINE.md` and `CODEX_SESSIONS.md`.

## Regression tests added by the supervisor rounds (present in both latest candidates)

In `crates/app-core/src/lib.rs` unit tests:
- `shutdown_waits_for_a_pending_launch_to_record_its_rejection`: shutdown must not return while a launch's initial SQLite write is pending; the rejected row reopens as `Failed`, not `Lost`.
- `shutdown_fails_when_a_pending_launch_outlives_the_deadline`
- `shutdown_fails_when_a_pending_launch_cannot_save_its_rejection`: a trigger injects a failure on the `Failed` update.
- `shutdown_fails_when_a_terminal_scope_cannot_be_stopped`: a fake `systemctl` fails `stop`.
- Existing: `shutdown_stops_running_terminal_while_another_launch_waits_on_sqlite` (S1), plus the rename and writer-deadline tests.

In `crates/app-core/tests/recovery.rs`:
- `crash_recovery_through_open_marks_interrupted_sessions_lost_and_issues_fresh_ids`: seeds `Starting` and `Running` rows, reopens through `App::open`, expects `Lost`, then restarts the recovered record the way the desktop `terminal_restart` does (same name and launch, new ID), and checks it survives a second reopen.

## Unresolved findings (latest review, verbatim summary)

1. **P1 — Shutdown can overwrite an acknowledged rename.** The rejection path saves a full snapshot directly through `Store::save`, outside the lifecycle writer. A rename acknowledged by the writer can be overwritten if the direct save commits last. Required: one ordering authority for both writes, plus a regression test that forces the interleaving.
2. **P1 — Cancelling a pending launch can permanently block the final shutdown save.** If the `App::launch` future is dropped during the initial write, the entry stays `Creating` (and counts toward the live limit), and the sticky `unresolved` flag makes every later shutdown fail before final snapshots are saved. Required: resolve the registration and its possible durable row even if the caller goes away; test cancellation with SQLite locked, then shutdown and recovery of an unrelated session.
3. **P2 — Older valid history is inaccessible through the existing desktop path.** Recovery loads only 50 completed records into the engine; the desktop lists and restarts from the engine, and nothing in the desktop calls `history_page`. Required by the reviewer: keep older records listable and restartable (51st record) while the IPC work in TASK-010 is pending.
