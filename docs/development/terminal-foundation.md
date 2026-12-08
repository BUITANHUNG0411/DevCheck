# Terminal foundation implementation plan

The DevDeck master specification defines Fedora Linux, local persistence, a real PTY, and a shared engine for both terminal views.

1. Establish the Cargo workspace, React desktop app, Tauri command boundary, SQLx migrations, tracing, and CI. Verify the backend independently of WebKitGTK.
2. Implement a PTY session service that owns child handles, validates transitions, and exposes bounded byte reads with an offset. Verify isolation, terminal geometry, control input, and exit status with real shells.
3. Persist initial metadata before launching a process. Persist ordered lifecycle changes and recover interrupted rows as Lost while holding a per-data-directory lock. Verify recovery against a temporary database.
4. Connect xterm.js to the shared service. Verify creation, switching, splitting, resizing, search, restart, and switching between the two views.
5. Build and launch on Fedora and run the frontend and backend checks in CI.

Process ownership comes from the child handle created by DevDeck. Terminal output stays in memory. Session restart starts a fresh process with a new session ID so readers can never confuse old and new output.

## Process scope ownership (TASK-007)

- Each session runs as the PTY job of `systemd-run --user --scope --unit=devdeck-<session-id>`, so the scope keeps the controlling terminal and every descendant lands in one unit.
- The supervisor checks the systemd user manager before launch and refuses to start (session `Failed`, no process) when it is unavailable.
- After launch the supervisor waits until systemd reports the scope active before publishing `Running`. A launch whose scope never activates is killed and recorded as `Failed`.
- Regular stop sends SIGHUP to the scope. After the 800 ms grace period, and in the forced path, the supervisor sends SIGKILL to the scope and kills the direct child.
- Before a finished state is published, the scope is killed and stopped, so no descendant survives the session. A scope that is not loaded holds no processes and is treated as already empty.
- `Engine::join(id)` waits for the owned supervisor thread, including scope cleanup.
- Tests: `crates/terminal-engine/tests/scope.rs` covers unavailable-manager refusal, regular stop, forced stop with a `sleep 300` descendant, and a foreground job.

## Terminal I/O (TASK-008)

- Input is accepted in order into a per-session queue of at most 256 KiB (`INPUT_LIMIT`) and 64 frames (`INPUT_FRAME_LIMIT`). Each frame is at most 64 KiB. The supervisor writes queued bytes to the PTY master as it becomes writable, so overlapping calls are deferred rather than rejected. A call that would exceed the queue fails with "Terminal input is busy".
- The frontend (`TerminalView`) serializes input in 8 KiB frames and resize calls in order, clamps geometry to `1..=1000`, and retries transient read failures while the session has not finished. Multi-byte UTF-8 sequences split across input or read frames are preserved byte-for-byte.
- Output history keeps the newest 512 KiB per live session and up to 16 ended sessions. A single append larger than the limit keeps only its tail and advances the offset by the discarded bytes; readers see the offset jump and the existing "Earlier output is no longer available" notice.
- Resize applies to the PTY master for the running session and is observed by the child on its next geometry query.
- Tests: `crates/terminal-engine/tests/io.rs` covers deferred ordered writes, concurrent 64 KiB deferred writes, UTF-8 sequences split across inputs and across 64 KiB read chunks, a 200 KiB paste, a deterministic mid-session resize with invalid-geometry rejection, real-PTY 512 KiB eviction, and oversized-frame rejection. `crates/terminal-engine/src/pty.rs` covers partial-write deferral, partial/undelivered close reporting, byte limits, and frame-count limits. `crates/terminal-engine/src/lib.rs` covers oversized single-append eviction, ended-session eviction, and read wakeup/offset bounds. `crates/terminal-engine/tests/pty.rs` covers two independent PTYs.
