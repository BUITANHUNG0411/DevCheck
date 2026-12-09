# Terminal foundation implementation plan

The DevDeck master specification defines Fedora Linux, local persistence, a real PTY, and a shared engine for both terminal views.

1. Establish the Cargo workspace, React desktop app, Tauri command boundary, SQLx migrations, tracing, and CI. Verify the backend independently of WebKitGTK.
2. Implement a PTY session service that owns child handles, validates transitions, and exposes bounded byte reads with an offset. Verify isolation, terminal geometry, control input, and exit status with real shells.
3. Persist initial metadata before launching a process. Persist ordered lifecycle changes and recover interrupted rows as Lost while holding a per-data-directory lock. Verify recovery against a temporary database.
4. Connect xterm.js to the shared service. Verify creation, switching, splitting, resizing, search, restart, and switching between the two views.
5. Build and launch on Fedora and run the frontend and backend checks in CI.

Process ownership comes from the child handle created by DevDeck. Terminal output stays in memory. Session restart starts a fresh process with a new session ID so readers can never confuse old and new output.

Session metadata keeps a database record version separate from the JSON payload. Migration 0002 marks existing rows as version 1; new writes use version 2. Recovery supports both, marks supported non-finished records `Lost`, and skips malformed, inconsistent, or unsupported records without deleting them or blocking valid history. Recovery updates happen in one transaction, and a failed batch write rolls back as a unit. Terminal output remains in memory and is not restored after restart.

Migration 0002 is forward-safe and preserves existing data. Database upgrades are one-way. An older binary's default SQLx migrator rejects a database that records migration 2 with `VersionMissing`, so executable downgrade is unsupported.

Startup loads every newly recovered `Lost` record and all valid previously completed records into the engine, so the desktop can list and restart any of them. `Store::history_page` and `App::history_page` additionally read pages of up to 50 valid completed records directly from SQLite, ordered by creation time and ID. Incompatible rows remain in the database and do not count toward the page size.

### Persistence actor

After recovery, one persistence actor task owned by `App` is the only writer of terminal metadata. Its invariants:

- **One writer.** No other code in `app-core` calls `Store::save` or `Store::save_all`.
- **One FIFO.** The engine's single bounded queue (128 requests) carries the initial insert of each launch, lifecycle changes, renames, a launch's rejection and the final shutdown batch. The actor processes them one at a time and always awaits a submitted write, because its `COMMIT` may succeed even if the future were dropped.
- **Current state.** The actor reads each session's state when it takes the request, not when the request was queued. A rename writes the current state with the proposed name, and the new name becomes visible in the engine only after the commit. A stale snapshot cannot land after a newer one.
- **Cancellation-safe launch.** `App::launch` validates and registers synchronously, then an `App`-owned task performs the insert, rechecks admission, and starts the process or records the rejection. Dropping the caller's future cannot leave a `Creating` entry unresolved or keep its live-session slot.
- **Deadline at submission.** The actor collects snapshots on a blocking worker. It checks the drain deadline when it takes a request and again after snapshot collection, immediately before submitting the transaction.
- **Bounded lifecycle retries.** When the FIFO is full, the session is marked degraded and gets one deferred slot. A session holds its terminal admission slot until the actor takes its deferred write, including after it finishes. This bounds deferred writes to 32 sessions. The actor services those writes in order ahead of the FIFO and reads each session's current state. PTY threads never wait for queue capacity or SQLite. A successful retry clears the degraded marker.
- **Ownership lease.** Closing or dropping the `App` closes launch admission first. The actor holds `instance.lock` while admitted launches resolve and any starting supervisors pass the spawn path, then closes the queue and drains it. `App::close` explicitly unlocks after both the terminal and focus writers finish, even if a concurrent fork still has the file descriptor open.
- **Rename.** The synchronous `Engine::rename` queues the write and returns without waiting for SQLite. The desktop command awaits `App::rename`. `App::rename` waits up to two seconds for the commit and reports a failed or timed-out write to its caller; a timeout marks persistence degraded, and the accepted rename may still commit later.

Process supervision continues during queue saturation and write failures.

### Shutdown

Graceful shutdown closes launch admission without I/O, signals every terminal supervisor to stop before awaiting any of them, then waits within one five-second deadline for pending launch tasks and supervisor cleanup. The shell, agent and run profile wait retains its three-second limit. AI cleanup can use the remaining process budget, with the final 500 ms reserved for persistence. Shutdown queues the final batch behind every request already queued; the batch writes the current state of every resolved session. Shutdown returns `Ok` only if every launch resolved durably, every supervisor exited, every direct child was collected and its scope was stopped, and the final batch was acknowledged before the deadline. A supervisor or scope error is returned after the final batch commits. If the persistence deadline expires, shutdown returns a degraded-persistence error even if the acknowledgement is also ready. The actor stays alive to finish a write it already submitted, but submits no queued request after the first shutdown's deadline; a later shutdown's own final batch is submitted only before that shutdown's deadline. Unfinished records remain available for recovery on restart.

### Desktop IPC and Fedora verification (TASK-010)

The main window has an application permission for the workspace commands. The capability grants no plugin permissions. Native exit awaits the five-second `App::shutdown` phase, then calls `App::close` to reconcile a submitted write and release the workspace lease. A transaction still in flight when shutdown reaches its deadline can delay process exit until SQLite resolves it. A shutdown or reconciliation error produces a nonzero exit status.

Run `python3 tools/devdeck_verify/task-010.py` for the standalone offline gate. It checks the source contracts and runs the desktop Rust tests against the local Cargo registry. The coordinator's standard gate separately runs `npm run build` and `npm test` in `apps/desktop` using the installed dependencies and Playwright browser.

Run `tools/devdeck_verify/task-010-native.sh` on Fedora with an active systemd user manager, an X11 or XWayland display with an EWMH window manager, `xprop`, `tauri-driver`, and `WebKitWebDriver`. The verifier builds the app in a temporary Cargo target with a Vite entry that imports the production terminal API and a Tauri window configuration that adds an `other` window under the app's capabilities. WebDriver drives the typed client in the WebView and checks that the workspace command is denied in `other`. The scenario uses temporary home and XDG data, config, cache, and state directories.

The verifier measures a normal window-manager close and runs a second close with a SQLite write held past the shutdown deadline. It checks contention from another SQLite connection and observes the SQLite worker's wait state and the host's shutdown diagnostic, then checks the committed rename and terminal state at exit. WebDriver session deletion is reserved for cleanup because it can terminate the process directly.

The native host and typed API support history paging and report durable rename failures. The React dialog and History view changes belong to TASK-012.

## Process scope ownership (TASK-007)

- Each session runs as the PTY job of `systemd-run --user --scope --unit=devdeck-<session-id>`, so the scope keeps the controlling terminal and every descendant lands in one unit.
- The supervisor checks the systemd user manager before launch and refuses to start (session `Failed`, no process) when it is unavailable.
- After launch the supervisor waits until systemd reports the scope active before publishing `Running`. A launch whose scope never activates is killed and recorded as `Failed`.
- Regular stop sends SIGHUP to the scope. After the 800 ms grace period, and in the forced path, the supervisor sends SIGKILL to the scope and kills the direct child.
- After any post-spawn supervisor failure, the supervisor retains the direct child handle, attempts to kill and collect the child within a bounded wait, and stops the scope. Failure to collect the child or confirm scope cleanup counts against successful shutdown. A scope that is not loaded holds no processes and is treated as already empty.
- `Engine::join(id)` waits for the owned supervisor thread, including scope cleanup.
- Tests: `crates/terminal-engine/tests/scope.rs` covers unavailable-manager refusal, regular stop, forced stop with a `sleep 300` descendant, and a foreground job.

## Terminal I/O (TASK-008)

- Input is accepted in order into a per-session queue of at most 256 KiB (`INPUT_LIMIT`) and 64 frames (`INPUT_FRAME_LIMIT`). Each frame is at most 64 KiB. The supervisor writes queued bytes to the PTY master as it becomes writable, so overlapping calls are deferred rather than rejected. A call that would exceed the queue fails with "Terminal input is busy".
- The frontend (`TerminalView`) serializes input in 8 KiB frames and resize calls in order, clamps geometry to `1..=1000`, and retries transient read failures while the session has not finished. Multi-byte UTF-8 sequences split across input or read frames are preserved byte-for-byte.
- Output history keeps the newest 512 KiB per live session and up to 16 ended sessions. A single append larger than the limit keeps only its tail and advances the offset by the discarded bytes; readers see the offset jump and the existing "Earlier output is no longer available" notice.
- Resize applies to the PTY master for the running session and is observed by the child on its next geometry query.
- Tests: `crates/terminal-engine/tests/io.rs` covers deferred ordered writes, concurrent 64 KiB deferred writes, UTF-8 sequences split across inputs and across 64 KiB read chunks, a 200 KiB paste, a deterministic mid-session resize with invalid-geometry rejection, real-PTY 512 KiB eviction, and oversized-frame rejection. `crates/terminal-engine/src/pty.rs` covers partial-write deferral, partial/undelivered close reporting, byte limits, and frame-count limits. `crates/terminal-engine/src/lib.rs` covers oversized single-append eviction, ended-session eviction, and read wakeup/offset bounds. `crates/terminal-engine/tests/pty.rs` covers two independent PTYs.
