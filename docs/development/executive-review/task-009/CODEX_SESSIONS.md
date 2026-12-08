# TASK-009 — full Codex session outcomes (2026-12-07/08)
Extracted from local Codex session logs: only each session's final structured message (decision + summary). Home paths are shown as `~`; tokens matching secret patterns would be redacted. Timestamps are UTC. "implementation" = edit worker; "review" = read-only independent reviewer.

## 2026-12-08T04:31:22.083Z — implementation — `task-009-1-83ea0977`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T11-31-20-01a253eb-9f81-7491-92aa-ecae6ff2e4e2.jsonl`

**Outcome** — TASK-009 implemented: session record migration, transactional writes, crash recovery, invalid-row isolation, and fresh restart IDs are covered.

**Changes** — Added migration 0002 for session metadata versions; recovery now accepts versions 1 and 2, marks interrupted valid sessions `Lost`, and skips malformed, inconsistent, or unsupported rows while retaining them in SQLite. Added regression tests for legacy and fresh databases, injected batch write failure and rollback, invalid rows, crash recovery, and distinct IDs for new sessions. Updated [terminal-foundation.md](~/.local/state/devdeck/development/ta[redacted]/work/docs/development/terminal-foundation.md).

**Verification** — `git diff --check` passed. SQLite applied migrations 0001 and 0002 in memory and showed the new `metadata_version` column with default 1. `cargo test -p devdeck-persistence -p devdeck-core --locked` could not run because `cargo` is unavailable; Rust tests, formatting, and Clippy remain unexecuted for the isolated gates.

**Decisions and open issues** — None.

**Git state** — Detached at `9020cb8a23573c4c2ce4de2161b650fde27ee4f5`; changes are unstaged and uncommitted.

## 2026-12-08T04:36:37.326Z — implementation — `task-009-2-d53da765`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T11-36-35-01a253f0-6f84-78f1-8044-f00b77abfb1d.jsonl`

Implemented TASK-009 at b25ffb75d66950d02f94d58b51e378da533df783. Added migration 0002 for session metadata versions, transactional recovery that marks supported active sessions Lost and skips invalid or unsupported rows without deleting them, and regression coverage for legacy and fresh databases, injected write failure rollback, invalid rows, crash recovery, and distinct restart IDs. Updated terminal foundation notes. Corrected the legacy test to seed SQLx’s migration ledger with migration 0001 metadata. Verification: `git diff --check` passed. `cargo fmt --all -- --check` and `cargo test --locked -p devdeck-persistence` were attempted but could not run because `cargo` is unavailable; independent offline gates should run them. No commit created; existing checkout changes were preserved.

## 2026-12-08T04:37:47.361Z — implementation — `task-009-3-9eb97ad6`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T11-37-45-01a253f1-80c6-7c53-9114-50ecef7c33b7.jsonl`

TASK-009 changes are present in the allowed scope: session metadata version migration, recovery that marks supported interrupted sessions Lost while preserving invalid rows, and regression coverage for legacy/fresh databases, failed batch writes, invalid rows, recovery, and new session IDs. `git diff --check` passed. Cargo tests and formatting were not run because `cargo`, `rustc`, and `rustfmt` are unavailable in the editor; handoff to the coordinator for offline gates. No commit created.

## 2026-12-08T04:39:02.142Z — implementation — `task-009-4-17c7c0a0`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T11-39-00-01a253f2-a37e-7e22-9320-da0893ea727a.jsonl`

TASK-009 implementation is present in `crates/persistence/`: migration 0002 adds a version for legacy session records; new writes use version 2; recovery validates rows, skips malformed or unsupported records, and marks interrupted sessions Lost transactionally. Regression coverage addresses legacy and fresh databases, injected batch-write failure, invalid rows, crash recovery, and distinct IDs after restart. `docs/development/terminal-foundation.md` records the behavior. `git diff --check` passed. `cargo test -p devdeck-persistence --test recovery --locked` could not run because Cargo is unavailable in this editor; the independent offline gates should run it. Existing uncommitted changes were preserved; nothing was staged or committed.

## 2026-12-08T10:01:10.417Z — supervisor-dispatched implementation — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **implemented**; session file: `rollout-2026-12-08T17-01-08-01a25519-904c-7a12-ab8c-c1b563facdfb.jsonl`

1. **Outcome** — Read and followed AGENTS.md. Implemented F0–F4 on top of the attempt-4 candidate. Full PTY verification remains pending in an environment with access to the systemd user bus.

2. **Changes** — `crates/app-core/` and `crates/terminal-engine/` now acknowledge renames after SQLite commits, return write failures to callers, and report degraded persistence when the 128-update queue fills or a lifecycle write fails. `crates/persistence/` recovers all valid unfinished sessions and pages completed history in groups of 50. Added regression coverage for rename acknowledgement, queue saturation, recovery UPDATE rollback, and pagination. Formatted the existing recovery tests and documented the upgrade-only migration policy in `docs/development/terminal-foundation.md`.

3. **Verification** — `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, and `git diff --check` passed. `cargo check --locked --offline --jobs 2 --manifest-path /tmp/devdeck-t009-native.5pAYL2/Cargo.toml -p devdeck-desktop` passed on a temporary copy. Focused runs passed 21 tests, including all five added regressions. `cargo test --locked --offline --jobs 2 -- --test-threads=1` exited 101 at `persists_a_real_exit_and_prevents_dual_ownership`. The pre-repair code reproduced the same failure, and `systemd-run --user --scope /usr/bin/true` returned `Operation not permitted` when connecting to the user bus. The remaining real-PTY cases and native desktop smoke test are unverified.

4. **Decisions and open issues** — The synchronous rename command waits for the persistence worker, so a busy database can delay the response. Older history pages are available through the Rust API. Desktop navigation for those pages is outside the approved write scope.

5. **Git state** — Detached HEAD at `802c42c`. Six modified files and the existing untracked migration 0002 are within scope. Nothing was staged or committed.

## 2026-12-08T10:09:49.130Z — supervisor-dispatched review — `t009-r5`
- Model: `gpt-6.2-sol` (high); decision: **repair**; session file: `rollout-2026-12-08T17-09-47-01a25521-7c4e-7a20-a586-0e744c1bc488.jsonl`

**Outcome** — TASK-009 requires repair. Invalid rows can block startup, persistence can exceed the shutdown deadline, and the desktop loses access to older history.

**Changes** — None. Independent read-only review.

**Verification** — `git --no-optional-locks diff --check HEAD` passed. `git --no-optional-locks diff --exit-code HEAD -- crates/persistence/migrations/0001_terminal_sessions.sql` confirmed migration 0001 is unchanged. In-memory SQLite checks using `python3 -B` reproduced migration failures on malformed JSON and inconsistent legacy metadata, and confirmed that the schema accepts a `TEXT` ID containing invalid UTF-8. The supervisor’s formatting, Clippy, 35-test, and desktop check results were supplied as host evidence. Cargo checks were not rerun because they write build artifacts.

**Decisions and open issues**

- **High — Migration 0002 can block access to every session.** SQLite rechecks the existing table when adding the column. A legacy database containing both valid and invalid rows fails in `Store::open` before recovery can skip the invalid rows. The existing invalid-row test inserts its fixture after migration. Use a versioning migration that preserves legacy rows and can run with incompatible rows present, then test the upgrade with a mixed fixture. [0002_session_record_version.sql:2](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/persistence/migrations/0002_session_record_version.sql:2)
- **High — An invalid row can abort recovery at the page boundary.** `page` decodes the last row’s ID as a Rust `String` before it filters invalid rows. SQLite accepts invalid UTF-8 in a `TEXT` ID, and SQLx rejects it during string decoding. If that row ends a fetched batch, the entire page fails, including valid rows in the same batch. Advance the cursor with a byte-safe key that preserves ordering and add a malformed-ID boundary regression. [persistence/src/lib.rs:119](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/persistence/src/lib.rs:119)
- **High — The lifecycle drain can exceed the five-second shutdown deadline.** The three-second timeout covers only session settling. Shutdown then waits for every queued write in sequence, followed by a final transaction. Each queued write can independently spend five seconds waiting for SQLite’s write lock, so even two blocked updates exceed the overall deadline. Apply one deadline to shutdown, preserve commit acknowledgements, and explicitly fail pending acknowledgements if the writer runs out of time. [app-core/src/lib.rs:82](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:82) · [persistence/src/lib.rs:21](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/persistence/src/lib.rs:21)
- **Medium — Renaming can freeze the desktop while SQLite is busy.** The synchronous Tauri command now reaches a blocking `recv()` and waits for the queued write on the WebView’s main thread. Use an async acknowledgement and an async IPC handler so the desktop remains responsive while the rename awaits commit. The host change requires coordination with TASK-010 or an explicit scope expansion. [terminal-engine/src/lib.rs:468](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/terminal-engine/src/lib.rs:468) · [src-tauri/src/main.rs:50](~/.local/state/devdeck/claude-wp/t009-r5/work/apps/desktop/src-tauri/src/main.rs:50)
- **Medium — Older sessions disappear from desktop history after reopening.** Startup retains only 50 previously completed sessions in the engine. The desktop still lists the engine’s entries, and no IPC command calls `App::history_page`. Older records remain on disk but users lose the existing ability to select and restart them. Wire pagination through IPC and the History view before reducing what the existing caller can access. That integration needs coordination with the desktop task owners. [app-core/src/lib.rs:34](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:34) · [src-tauri/src/main.rs:16](~/.local/state/devdeck/claude-wp/t009-r5/work/apps/desktop/src-tauri/src/main.rs:16)

**Git state** — Detached HEAD at `802c42c`. Reviewed six modified files and the untracked migration, all within the approved candidate scope. No commit created.

## 2026-12-08T10:13:01.005Z — supervisor-dispatched implementation — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **implemented**; session file: `rollout-2026-12-08T17-12-59-01a25524-69e3-7db1-a35b-3447be7bf64f.jsonl`

**Outcome** — Fixed all four TASK-009 findings. The regression checks passed. Real-PTY acceptance remains unverified in this sandbox.

**Changes** — `crates/persistence/` preserves incompatible legacy rows at version 1 and pages past malformed UTF-8 IDs in SQLite sort order. `crates/app-core/` shares one five-second deadline across session settling, queued writes, and the final snapshot. Expiry explicitly fails pending acknowledgements. `crates/terminal-engine/` bounds the rename acknowledgement wait to two seconds and reports degraded persistence on timeout. Added regression coverage and updated `docs/development/terminal-foundation.md`.

**Verification** — `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, and `git diff --check` passed. `cargo test --locked --offline --jobs 2 -- --test-threads=1` stopped at the existing real-PTY recovery test with `Terminal exited before processing the command`. The `cargo test --locked --offline --jobs 2 --no-fail-fast -- --test-threads=1` run recorded 24 passes, including every correction regression, and 14 failures across four real-PTY targets. `systemctl --user show-environment` returned `Operation not permitted`.

**Decisions and open issues** — An accepted rename may still commit after its caller times out. The lock regression uses the repository’s Python SQLite runtime. Real-PTY and desktop smoke verification need a Fedora session with access to the systemd user bus.

**Git state** — Detached at `802c42c`. The candidate and corrections remain in the assigned worktree, including untracked migration 0002. Nothing was staged or committed.

## 2026-12-08T10:21:37.401Z — supervisor-dispatched review — `t009-r5`
- Model: `gpt-6.2-sol` (high); decision: **repair**; session file: `rollout-2026-12-08T17-21-35-01a2552c-4b01-7ad1-8caa-621dacd796b2.jsonl`

**Outcome** — TASK-009 needs repair. H1 and H2 passed independent SQLite probes. The rename caller has the two-second timeout and degraded status required by M1, but the desktop command now blocks while waiting. H3 still has two shutdown defects.

- **High — A blocked launch can prevent shutdown from stopping every running terminal.** `launch` holds `launching` across the initial SQLite write. Shutdown spends its three-second settling window waiting for that same lock before sending any stop requests, while SQLite can wait five seconds for a writer. If the settling window expires, shutdown skips the entire stop loop and the desktop exits after shutdown returns. Existing managed jobs can survive. Close spawn admission independently of the database write, then dispatch stop requests to all live sessions before awaiting any one acknowledgement. Add a regression with a running terminal and a blocked second launch. [App::launch](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:63) · [App::shutdown_before](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:93) · [Desktop exit](~/.local/state/devdeck/claude-wp/t009-r5/work/apps/desktop/src-tauri/src/main.rs:129)
- **Medium — Shutdown can wait past its five-second deadline.** After the deadline expires, `close` awaits the writer again without a timeout. The writer logs each cancelled update synchronously before sending its error acknowledgement, so blocked stderr can delay both shutdown and acknowledgement. Final snapshot collection also clones and sorts all resident sessions before checking the deadline. Make deadline expiry fail pending acknowledgements without waiting for the writer or logging, and move snapshot collection inside the deadline-controlled work. [Writer close](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:205) · [Acknowledgement](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/terminal-engine/src/lib.rs:156) · [Final snapshot](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:126)
- **Medium — Rename stalls the Fedora desktop event loop during SQLite contention.** The synchronous Tauri command now calls `recv_timeout` inline. A queued rename can hold the GTK thread for two seconds, delaying window events and other terminal IPC. Await the bounded commit acknowledgement from an asynchronous Tauri command and verify that the window stays responsive while SQLite is locked. [Desktop rename command](~/.local/state/devdeck/claude-wp/t009-r5/work/apps/desktop/src-tauri/src/main.rs:50) · [Blocking wait](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/terminal-engine/src/lib.rs:474)

**Changes** — None. Read-only review.

**Verification** — `cargo fmt --all -- --check` and `GIT_OPTIONAL_LOCKS=0 git diff HEAD --check` passed. Migration 0001 matched HEAD byte for byte. In-memory SQLite probes verified preservation of incompatible legacy rows, restoration of constraint enforcement, and paging past a malformed UTF‑8 ID. The supervisor reported passing Clippy, 38 tests, and the desktop check. I did not rerun those build and test commands in the read-only checkout.

**Decisions and open issues** — The rename repair requires a Tauri adapter change outside TASK-009’s approved write paths.

**Git state** — Detached HEAD `802c42c`. The reviewed candidate contains six modified tracked files and the untracked migration 0002. No commit was created.

## 2026-12-08T10:25:01.222Z — supervisor-dispatched implementation — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **blocked**; session file: `rollout-2026-12-08T17-24-59-01a2552f-675f-72b3-83d6-8e6968d61c0d.jsonl`

**Outcome** — Implemented S1, S2, and F0. The regression reproduced a terminal staying `Running` at the shutdown deadline. With the fix, the running terminal reached `Terminated` within the deadline and the blocked launch failed without spawning. Full verification requires access to a working systemd user bus.

**Changes** — `crates/app-core/src/lib.rs` closes spawn admission independently of SQLite, returns at the persistence deadline, and collects final snapshots under that deadline. `crates/terminal-engine/src/lib.rs` and `crates/terminal-engine/src/pty.rs` signal every supervisor before waiting for any to finish and fail cancelled persistence acknowledgements without per-update logging. Updated `docs/development/terminal-foundation.md`.

**Verification** — `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, and `git diff --check` passed. `cargo test --locked --offline --jobs 2 -- --test-threads=1` exited 101 at `persists_a_real_exit_and_prevents_dual_ownership` with `Terminal exited before processing the command`. `cargo test --locked --offline --jobs 2 --no-fail-fast -- --test-threads=1` ran all suites. It reported 25 passed and 14 failed. All eight persistence recovery tests and both shutdown regressions passed. The native integration failures were in the app recovery, terminal I/O, PTY, and scope suites. `systemctl --user show-environment` returned `Operation not permitted`.

**Decisions and open issues** — The new regression uses a real PTY with a test scope manager. The native integration checks still require an environment with access to the systemd user bus.

**Git state** — Detached HEAD at `802c42c`. The existing candidate and untracked migration `0002` are preserved. Corrections are confined to the allowed paths. Nothing was staged or committed.

## 2026-12-08T10:31:44.818Z — supervisor-dispatched review — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **repair**; session file: `rollout-2026-12-08T17-31-43-01a25535-8ffa-7990-9775-482b87a323db.jsonl`

**1. Outcome** — TASK-009 needs two S2 repairs before acceptance. S1 passes source review. The initial SQLite write runs outside the launch gate, admission closes independently of SQLite, and shutdown signals all supervisors before waiting.

**2. Changes** — None. This was a read-only review.

**3. Verification** — `git --no-optional-locks diff --check HEAD` passed. Source review confirmed coverage for legacy and fresh databases, injected write failures, invalid rows, crash recovery, fresh IDs, and 50-record history pages. Supplied host evidence reports `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, `cargo test --locked --offline --jobs 2 -- --test-threads=1` (39 tests), and `cargo check -p devdeck-desktop` passed. Cargo checks were not rerun in this read-only review.

**4. Decisions and open issues**

- **Shutdown can exceed its deadline while checking for active supervisors.** The timed settling future synchronously acquires the session map and entry mutexes. A terminal transition holds an entry mutex while warning about a full persistence queue. With stderr backpressured, that warning can hold the mutex indefinitely. Tokio cannot poll the timeout while the shutdown future is blocked acquiring it. Track supervisor completion without acquiring those mutexes on the shutdown task, and move logging outside the entry lock. [Shutdown wait](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:96) · [Supervisor scan](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/terminal-engine/src/lib.rs:537) · [Warning under lock](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/terminal-engine/src/lib.rs:221)
- **Deadline cancellation can lose acknowledgement of a committed rename.** The cancellation branch takes priority over the in-flight write result. SQLx 0.8.6 can execute `COMMIT` before the writer observes the result. Dropping the future at that point cannot undo the commit, yet the writer returns a cancellation error and leaves the old name in memory. Shutdown also removes the writer on timeout, so a second shutdown can overwrite the committed name with a stale snapshot. Keep an already-submitted commit observable through completion while letting shutdown return at its deadline, and prevent any final snapshot write until the commit outcome has been reconciled. [Writer cancellation](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:184) · [Writer removal and final save](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:104) · [SQLx commit handling](~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/sqlx-sqlite-0.8.6/src/connection/worker.rs:254)

**5. Git state** — Detached HEAD at `802c42c`, with seven modified tracked files and the untracked migration `0002_session_record_version.sql`. No files or Git state were modified.

## 2026-12-08T10:35:03.371Z — supervisor-dispatched implementation — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **implemented**; session file: `rollout-2026-12-08T17-35-02-01a25538-981e-77a3-be40-c08db3e1e371.jsonl`

**Outcome** — R1 and R2 are implemented in the TASK-009 candidate. The shutdown and durability regressions passed. Independent review and systemd-backed verification remain pending.

**Changes** — `crates/terminal-engine/src/lib.rs` tracks live supervisors with an atomic counter and a completion notification. Shutdown can wait without taking session locks, and lifecycle warnings run outside the entry lock. `crates/app-core/src/lib.rs` keeps the writer alive after a shutdown timeout so the current write can report its actual result. Only queued updates are cancelled, and a later shutdown waits for the writer before saving final snapshots. Regression coverage and `docs/development/terminal-foundation.md` were updated.

**Verification** — `cargo fmt --all -- --check` and `git diff --check` passed. The requested `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings` and `cargo test --locked --offline --jobs 2 -- --test-threads=1` both exited 101 because Cargo could not open `.cargo-build-lock` on the read-only target filesystem. With `--target-dir /tmp/devdeck-task009-r5-target`, Clippy passed. The test rerun also used `--no-fail-fast` and reported 27 passed, including the new regressions and all eight persistence recovery tests, and 14 failed in systemd-dependent integration tests. `systemctl --user show-environment` reported `Operation not permitted`.

**Decisions and open issues** — The queue-cancellation test now puts both renames behind a separate write and retains its final-batch deadline assertions. The 14 integration tests need a rerun with an accessible systemd user bus.

**Git state** — Detached HEAD at `802c42c`. The correction changed four in-scope files and preserved the existing candidate, including untracked migration `0002`. Nothing was staged or committed.

## 2026-12-08T10:41:35.878Z — supervisor-dispatched review — `t009-r5`
- Model: `gpt-6.2-sol` (medium); decision: **repair**; session file: `rollout-2026-12-08T17-41-34-01a2553e-9575-7263-becb-238590f905d3.jsonl`

1. **Outcome** — TASK-009 requires repair. R1 meets the targeted criteria. The shutdown wait uses an atomic counter and notification without taking session locks, the thread-spawn failure path releases its counter reservation, and transition logging runs after the entry lock is released. Two R2 defects block acceptance.

2. **Changes** — None. The review was read-only.

3. **Verification** — Traced supervisor registration and cleanup, SQLite commit acknowledgement, deadline cancellation, repeated shutdown, and desktop exit. `git diff --no-ext-diff HEAD --check` exited 0. The supplied host evidence reports passes for `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, `cargo test --locked --offline --jobs 2 -- --test-threads=1` (41 tests), and `cargo check -p devdeck-desktop`. Cargo checks were not rerun during the read-only review. The reviewed tests cover legacy and fresh databases, injected failures, incompatible rows, recovery, fresh IDs, and 50-record paging.

4. **Decisions and open issues**

   - **Blocking — Teardown can discard the in-flight write.** After the deadline, `shutdown` retains the writer, but `App::drop` aborts it. The desktop exit handler also calls `app.exit(0)` immediately after `shutdown` returns an error. If SQLite is still busy, teardown can lose the lifecycle update. If SQLite has committed and the writer has yet to process the result, teardown can lose the acknowledgement. The regression test keeps the app alive and therefore misses both paths. Keep the writer and its database ownership alive through reconciliation, and have desktop exit await that completion separately from the deadline-bounded `shutdown` call. [App drop](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:138) · [Desktop exit](~/.local/state/devdeck/claude-wp/t009-r5/work/apps/desktop/src-tauri/src/main.rs:129) · [Regression test](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:334)
   - **Blocking — The writer can start queued work after the deadline.** The writer learns about expiry only when the shutdown task is polled and sends the cancel signal. If the active SQLite write completes after the deadline and the writer runs first, it can dequeue and submit the next update. That update can commit even though it was still queued when time expired. Give the writer the absolute drain deadline and check it before submitting each queued update. Continue reconciling writes that have already been submitted. [Writer loop](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:156) · [Deadline handling](~/.local/state/devdeck/claude-wp/t009-r5/work/crates/app-core/src/lib.rs:192)

5. **Git state** — Detached HEAD at `802c42c`. Reviewed eight modified tracked files and the untracked `crates/persistence/migrations/0002_session_record_version.sql`. No commit created.

## 2026-12-08T10:47:08.654Z — implementation — `task-009-5-03c42509`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T17-47-06-01a25543-a56d-7bf3-bdf4-b11fa4ae3c56.jsonl`

TASK-009 candidate is present in the allowed paths: versioned session migration, transactional persistence and recovery, invalid-row handling, lifecycle durability, shutdown recovery, and regression tests for legacy/fresh databases, injected write failure, malformed rows, crash recovery, and fresh restart IDs. I preserved the existing diff. `git diff --check` passed. Rust formatting, tests, and Clippy were not run because `cargo` is unavailable in this environment; these checks remain for the coordinator’s offline gates. No commit or staging was performed.

## 2026-12-08T10:49:11.493Z — review — `task-009-5-03c42509`
- Model: `gpt-6.2-sol` (medium); decision: **repair**; session file: `rollout-2026-12-08T17-49-09-01a25545-87e7-7e82-baa2-2b985d7f5e1f.jsonl`

1. **Outcome** — TASK-009 needs repair. The tests cover fresh and legacy migrations, invalid rows, and SQLite rollback on injected write failures. The candidate still has a shutdown durability race, and crash recovery and fresh restart IDs lack coverage through the application path.

2. **Changes** — Reviewed all nine listed paths and the connected Tauri commands. No files changed during review.

3. **Verification** — `git diff --check f64c260c902a4483cb80494f5b48bdf442ea265f HEAD` passed. `git diff --name-only f64c260c902a4483cb80494f5b48bdf442ea265f HEAD` returned exactly the nine listed paths. The coordinator reported passing fmt, Clippy, and 42 tests. Independent Cargo and desktop checks were unavailable because `cargo --version` returned command not found in this checkout.

4. **Decisions and open issues**

   - **Shutdown can report success while a launch write is pending.** The launch takes the `launching` mutex after its initial save. Shutdown can close the writer and skip the still-`Creating` entry in its final snapshot, then return success. If the initial save subsequently commits, rejection updates only memory because the writer is closed. Reopening then shows `Lost` for a launch that never spawned. Track pending launch writes through durable resolution within the shutdown deadline. Extend the existing SQLite-lock test to cover shutdown with only a pending launch and assert the row state after reopening. `crates/app-core/src/lib.rs:66,92,250`.
   - **Older sessions disappear from the desktop after reopening.** Recovery loads only 50 previously completed sessions into the engine. The existing list and restart commands consult that engine exclusively, and the Rust paging API has no desktop caller. Preserve access through the existing commands or obtain approval for a desktop pagination change. Verify with at least 51 completed sessions. `crates/persistence/src/lib.rs:44`, `apps/desktop/src-tauri/src/main.rs:16,39`.
   - **Rename now blocks the desktop event loop during SQLite contention.** The synchronous Tauri command calls `recv_timeout` and can stall the UI for two seconds. The new tests call rename from blocking workers, so they bypass the regression. Keep the commit acknowledgement and move the wait off the desktop event loop. `apps/desktop/src-tauri/src/main.rs:49`, `crates/terminal-engine/src/lib.rs:502`.
   - **Crash and restart coverage bypasses the application flow.** The tests seed a synthetic interrupted row and compare its ID with an entry from `Engine::register`. Add a regression that interrupts a launched session without graceful shutdown, reopens through `App`, and restarts from the recovered record. Verify the old record is `Lost`, the replacement has a distinct persisted ID, and the old PTY output is unavailable. `crates/persistence/tests/recovery.rs:5,210`, `apps/desktop/src-tauri/src/main.rs:39`.

5. **Git state** — Clean detached HEAD at `be247ddafc3c9d6238c44d6f0bbf44f24770d669`, verified with `git status --porcelain=v1 --untracked-files=all`. No review commit.

## 2026-12-08T10:50:18.258Z — implementation — `task-009-6-5d65702f`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T17-50-16-01a25546-8ce5-78d3-ac40-3f6b0bcdb2a4.jsonl`

TASK-009 repair is complete in the existing candidate. Launch admission now covers the initial durable write through spawn, and shutdown waits for admitted launches before closing the lifecycle writer. If the deadline expires first, shutdown returns while retaining the writer so a committed launch write can still be resolved. Regression coverage now checks the rejected launch’s persisted state after reopening and exercises crash recovery plus fresh ID allocation through App::open. Existing candidate coverage includes legacy and fresh migrations, invalid rows, and injected write failures. `git diff --check` passed. `cargo test --locked -p devdeck-core -p devdeck-persistence` and `cargo fmt --all -- --check` were attempted but could not run because cargo is unavailable; rustfmt is also unavailable. Changes remain unstaged at revision 5d5643f331eba5bf30dccdbf54dcf80f4579adb9; no commit was created.

## 2026-12-08T11:01:06.863Z — implementation — `task-009-5-302c1e05`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T18-01-05-01a25550-72cb-7353-ae50-97fb0ef04461.jsonl`

1. Outcome — TASK-009 implemented; migration, durability, recovery, and regression coverage are present.
2. Changes — Added migration 0002 with legacy version-1 rows and version-2 writes; transactional recovery marks supported interrupted sessions Lost while retaining invalid or unsupported rows; lifecycle writes report persistence failures and acknowledged renames; shutdown settles sessions and persists final snapshots. Added database and app recovery tests and updated terminal recovery notes. Files: crates/app-core/src/lib.rs and tests/recovery.rs; crates/persistence/src/lib.rs, migrations/0002_session_record_version.sql, and tests/recovery.rs; crates/terminal-engine/src/lib.rs, src/pty.rs, and tests/scope.rs; docs/development/terminal-foundation.md.
3. Verification — `git diff --check` passed. `cargo fmt --all -- --check` was attempted but could not run because `cargo` is unavailable in this editor. Cargo Clippy and tests were not run here; the independent offline gates should run them before review. Acceptance cases have regression coverage, but those tests remain unexecuted in this environment.
4. Decisions and open issues — `~/.codex/RTK.md` was missing. No implementation blocker identified. `apps/desktop/src/terminal-api.ts` needed no change.
5. Git state — Detached at requested revision `5fec33b8abf307142e4a16bc6f57038b0b03217`; changes remain unstaged and uncommitted. `git diff --check` found no whitespace errors. The migration is a new untracked file.

## 2026-12-08T11:03:42.320Z — review — `task-009-5-302c1e05`
- Model: `gpt-6.2-sol` (medium); decision: **repair**; session file: `rollout-2026-12-08T18-03-40-01a25552-d271-7e11-8de3-33a4765f9d48.jsonl`

1. Outcome — TASK-009 needs repair. Shutdown can report success while a pending launch remains durably recorded as Creating. Shutdown can also report success after losing ownership of a child whose scope could not be stopped.

2. Changes reviewed — All nine changed paths are in the approved scope. Migration 0001 is unchanged. No files were edited during review.

3. Verification — `git diff --check 5fec33b8abf307142e4a16bc6f57038b0b03217d HEAD` passed. An in-memory Python SQLite check applied the actual migration SQL to a fresh schema and a legacy schema containing an invalid row. The legacy row was retained at version 1 and constraint enforcement was restored. The coordinator reported passing fmt, Clippy, and 45 tests. The independent `cargo fmt --all -- --check` attempt exited 127 because Cargo was unavailable, so Clippy and tests were not rerun here. The recovery integration test seeds interrupted rows and launches a separate fresh shell. It does not exercise restarting a recovered record through the same path used by the desktop.

4. Findings and required repair — High, crates/app-core/src/lib.rs:39, :101–105 and :145–168. Shutdown excludes Creating rows from its final batch and then waits only for the pending count to reach zero. A delayed initial write can commit after the snapshot, the subsequent Failed update can be rejected by SQLite, and the guard still decrements the count. Shutdown can return Ok, then the next open reports Lost for a shell that never spawned. Cancellation after registration also releases the count without resolving the Creating entry. Track and reconcile the durable outcome before reporting success. Add a regression that holds the initial write until after the final snapshot, then injects failure on the rejection write, plus coverage for cancellation.

High, crates/terminal-engine/src/pty.rs:281–282 and :96–106, with crates/app-core/src/lib.rs:123–127. A shutdown SIGHUP failure exits supervision before the live child is waited on. The outer cleanup ignores both systemctl results, and shutdown treats supervisor exit as successful cleanup. Keep the owned child handle through cleanup, attempt direct-child termination and reaping if scope signaling fails, and propagate an unresolved cleanup failure to shutdown. Verify this with a scope-manager failure injected after the child starts.

5. Git state — Clean worktree at detached HEAD `b00dae4`. No review commit.

## 2026-12-08T11:04:52.353Z — review — `task-009-6-a4625225`
- Model: `gpt-6-luna` (medium); decision: **repair**; session file: `rollout-2026-12-08T18-04-50-01a25553-e3c1-74a1-8b90-acad68f748a8.jsonl`

Reviewed the TASK-009 candidate at revision 78cc3a8e2783f38a9e7c28b80cacc8415247419f and confirmed both reported shutdown hazards remain. A delayed launch can still resolve after shutdown snapshots, and failed scope cleanup is swallowed so shutdown can mistake a lost child for successful cleanup. I did not edit files; the existing candidate diff is preserved. The required repair needs implementation and regression coverage before handoff.

## 2026-12-08T11:48:15.438Z — implementation — `task-009-5-a17f1e90`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T18-48-13-01a2557b-9b2c-7fd2-bd93-226b81b7bc17.jsonl`

1. **Outcome** — TASK-009 implementation and regression coverage are present for session migration, durability, recovery, shutdown races, and failed scope cleanup.
2. **Changes** — In the existing candidate, added versioned session metadata migration, transactional recovery and history paging, lifecycle write acknowledgements, and crash recovery coverage. I repaired shutdown ordering in `crates/app-core/src/lib.rs` so admitted launches settle before final snapshots. Scope cleanup errors now reach shutdown through unreaped-scope tracking. Updated terminal recovery notes.
3. **Verification** — `git diff --check` passed. Attempted `cargo fmt --all -- --check`; it could not run because `cargo` is unavailable. Cargo tests and Clippy were not run for the same reason; independent offline gates must run them. Regression cases are included for legacy and fresh databases, injected write failures, invalid rows, crash recovery, fresh IDs, delayed launches, and failed scope cleanup; they remain unexecuted here.
4. **Decisions and open issues** — None. The referenced `~/.codex/RTK.md` was absent. No scope expansion.
5. **Git state** — Detached at `1067a4b5cf85a9b91801937fa5ac1679994010ce`. Existing uncommitted candidate changes and new migration remain unstaged; no commit created.

## 2026-12-08T11:51:23.100Z — implementation — `task-009-6-091e63cd`
- Model: `gpt-6-luna` (medium); decision: **implemented**; session file: `rollout-2026-12-08T18-51-21-01a2557e-77b2-7123-931b-9696799ecde9.jsonl`

Implemented TASK-009 within the allowed scope, preserving the existing candidate and fixing shutdown to report an unresolved launch write before retrying the final snapshot. The candidate covers migration, durability, invalid-row handling, crash recovery, and fresh session IDs, with regression tests. `git diff --check` passed. Cargo formatting, Clippy, and tests were not run because `cargo` and `rustc` are unavailable in this editor; the coordinator’s independent offline gates remain necessary.

## 2026-12-08T11:53:20.629Z — review — `task-009-6-091e63cd`
- Model: `gpt-6.2-sol` (medium); decision: **repair**; session file: `rollout-2026-12-08T18-53-18-01a25580-4330-75d3-87dc-0c52127c645a.jsonl`

**1. Outcome** — TASK-009 needs repair. The candidate includes coverage for legacy and fresh databases, invalid rows, injected write failures, recovery on reopen, and fresh restart IDs. The review found three gaps in durability and access to recovered history.

**2. Changes** — Reviewed all nine approved paths and traced their desktop callers.

- **P1 — Shutdown can overwrite an acknowledged rename.** In `crates/app-core/src/lib.rs:119–126`, rejecting a pending launch queues a `Failed` snapshot and separately saves a full snapshot through `Store::save`. Once the entry is `Failed`, `Engine::rename` accepts it (`crates/terminal-engine/src/lib.rs:504–524`). The lifecycle writer can commit and acknowledge the rename while the separate rejection save still holds the old name. If that save finishes last, reopening restores the old name. Give both writes one ordering authority and add a regression test that forces this interleaving.
- **P1 — Cancelling a pending launch can permanently prevent the final shutdown save.** Cancelling `App::launch` during the initial SQLite write leaves the entry in `Creating`, where it still counts against the live-session limit. `PendingLaunch::drop` sets a sticky `unresolved` flag, so every later shutdown reaches the error at `crates/app-core/src/lib.rs:174–177` before it can save any final snapshots. Resolve the registration and its possible durable row even if the caller goes away. Test cancellation with SQLite locked, then verify shutdown and recovery of an unrelated session.
- **P2 — Older valid history becomes inaccessible through the existing desktop path.** Recovery keeps only 50 previously completed records in the engine (`crates/persistence/src/lib.rs:43–48`). The desktop lists engine entries and resolves restart IDs from the same engine (`apps/desktop/src-tauri/src/main.rs:15–18, 38–46`). Nothing in the desktop calls `history_page`. Preserve access to older records while the IPC work is pending, and verify that the 51st completed record remains listable and restartable after reopening.

**3. Verification** — `git diff --check 9a3700e21bb66eec9e5c6cb4e9f8429952e004f1 HEAD` passed. A `python3 -B` in-memory SQLite check applied the actual migration SQL and confirmed that a malformed legacy row survives, legacy records receive version 1, and the fresh schema rejects version 0. The coordinator reported passes for `cargo fmt --all -- --check`, `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings`, and `cargo test --locked --offline --jobs 2 -- --test-threads=1` (47 tests). Cargo was unavailable in the read-only review environment, so I did not rerun those gates or the native desktop flow.

**4. Decisions and open issues** — TASK-010 owns desktop IPC. The history repair should preserve the existing desktop behavior within TASK-009’s approved scope. The external review skill files were unavailable. The repository’s independent-review guidance was available.

**5. Git state** — Clean detached HEAD at `15e002eec42ee3a6dd499e2c8ac1ec1025fbc8f7`. The candidate diff contains only the nine approved paths. Review made no edits or commits.

