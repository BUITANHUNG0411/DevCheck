# DevDeck foundation audit

DevDeck currently has a local Rust backend that creates and supervises real terminal sessions, stores session metadata in SQLite, and exposes a terminal overview through Tauri and React. The audit assumes one Fedora desktop user running several concurrent shells and accumulating history across restarts. The code supports a limit of 32 non-finished sessions.

## Scope and evidence

Reviewed the project-owned files in the current worktree, including the repository instructions, plan, terminal notes, lockfiles, manifests, source, migration, tests, and desktop configuration. `main` had no commits or index entries. The 31 existing project files were untracked. The review used those files as the source of truth. It used the existing toolchain and dependency caches for checks and did not rely on previously compiled test executables. See [AGENTS.md](../../AGENTS.md), [the plan](../PLAN.md), and [the terminal foundation notes](../development/terminal-foundation.md).

The status on each section describes its current scope. `IMPLEMENTED_AND_VERIFIED` means a named existing check exercised the stated behavior. `IMPLEMENTED_BUT_UNVERIFIED` means the implementation is present and its runtime behavior remains unchecked. `PARTIALLY_IMPLEMENTED` indicates a missing part or a confirmed blocker. `NOT_IMPLEMENTED` indicates no implementation in the inspected source. `NEEDS_ARCHITECTURAL_REVIEW` identifies a design issue that needs an explicit decision. Findings distinguish observed command results, source-derived behavior, and effects that still need runtime validation.

## 1. Repository structure and module boundaries

**Status** `IMPLEMENTED_AND_VERIFIED` for the workspace layout and independent backend build.

- **Current and verified.** The workspace includes the Tauri host and three backend crates. The host depends on `app-core` and `terminal-engine`. Core depends on `persistence` and `terminal-engine`, and persistence uses the terminal crate's `Session` type. The fresh default-member test build compiled all three backend crates without compiling Tauri. Both package managers have lockfiles. [Workspace](../../Cargo.toml#L1) · [Desktop manifest](../../apps/desktop/src-tauri/Cargo.toml#L7) · [Core manifest](../../crates/app-core/Cargo.toml#L7) · [Persistence manifest](../../crates/persistence/Cargo.toml#L7)
- **Incomplete and architectural.** No CI workflows exist. The host accesses `App::engine()` for most terminal commands, so core is the workflow boundary for launch, startup, and shutdown, but not for all terminal actions. Storage and IPC both depend on the same serialized session model. A change to that model can affect database recovery and frontend compatibility together. [Core access and launch](../../crates/app-core/src/lib.rs#L37) · [Host commands](../../apps/desktop/src-tauri/src/main.rs#L12) · [Persistence serialization](../../crates/persistence/src/lib.rs#L38)
- **Security and tests.** The crate split encourages ownership but does not enforce desktop command permissions. No CI check exercises the fresh frontend build, desktop build, or compatibility with the declared Rust minimum.
- **Architecture fit.** The current organization matches the plan and supports independent backend verification. Preserve it while clarifying the IPC and persisted-data contracts as they change.

## 2. Tauri configuration and startup

**Status** `IMPLEMENTED_BUT_UNVERIFIED` for the native host and RPM packaging.

- **Current.** The Tauri 2 host defines a single `main` window, a Vite development URL on port 1420, a production `dist` directory, and an RPM bundle target. Startup initializes stderr tracing, resolves the app-local data directory, synchronously waits on `App::open` in setup, manages its state, and registers eight commands. On an exit request with no explicit code it starts shutdown once, then calls `app.exit(0)` even if shutdown returned an error. [Tauri config](../../apps/desktop/src-tauri/tauri.conf.json#L1) · [Vite config](../../apps/desktop/vite.config.ts#L4) · [Startup and exit](../../apps/desktop/src-tauri/src/main.rs#L69)
- **Verified and incomplete.** The config and icon were inspected. The offline native check stopped before compilation because `adler2 v2.0.1` was absent from the cache. The Fedora host's `pkg-config` search also could not resolve the GTK, WebKitGTK, JavaScriptCoreGTK, and libsoup development metadata queried for this audit. The workspace advertises Rust 1.89, while the cached registry metadata for locked Tauri 2.13.0 declares Rust 1.92. This is a desktop toolchain contract mismatch. Startup, window close, WebView behavior, and RPM packaging remain unverified. [Workspace Rust version](../../Cargo.toml#L6) · [Locked Tauri](../../Cargo.lock#L3903)
- **Security and missing tests.** The configured CSP defaults to same-origin and allows explicit IPC connections, inline styles, and data images. The Tauri JavaScript global is disabled. The audit did not exercise CSP enforcement or the effective custom-command scope in a running WebView. There is no native smoke test for a fresh data directory, a second instance, a failed setup, or closing a window with active work. [App security config](../../apps/desktop/src-tauri/tauri.conf.json#L12) · [Process and IPC security](#11-security-boundaries-and-process-management)
- **Architecture fit.** The native host is a thin adapter in normal operation. The package and shutdown contracts need verification before treating it as a Fedora baseline.

## 3. React frontend and state management

**Status** `PARTIALLY_IMPLEMENTED`.

- **Current.** One `App` owns the session list, active ID, dialog, busy state, and error string through hooks. It polls the full session list after each response with a 700 ms delay and refreshes after mutations. The overview exposes create, select, rename, stop, and restart, with one `TerminalView` keyed by the active session ID. The view uses xterm.js with fit and search add-ons, a resize observer, clipboard actions, and a byte-read loop. It cleans up the observer and terminal on unmount. [Overview state and actions](../../apps/desktop/src/main.tsx#L8) · [Overview rendering](../../apps/desktop/src/main.tsx#L99) · [Terminal view](../../apps/desktop/src/TerminalView.tsx#L20)
- **Verified and incomplete.** TypeScript passed. Vite failed to resolve `./styles.css` from the entry point. Playwright discovered zero tests in zero files. The dedicated Terminal Workspace, split panes, and simultaneous terminal views are absent. Browser previews return an empty session list and disable shell creation. [Missing import](../../apps/desktop/src/main.tsx#L6) · [Browser guard](../../apps/desktop/src/terminal-api.ts#L19) · [Build and test scripts](../../apps/desktop/package.json#L7)
- **Architectural problems.** A poll and a mutation refresh can overlap and each replaces the whole list, so there is no guard against an older response overwriting newer data. A rejected output read ends that mount's read loop with an error and offers no retry in place. Input waits for the first successful non-final read, so there can be a short initial interval in which keystrokes are ignored. These are source-derived behaviors or timing risks. [Polling and refresh](../../apps/desktop/src/main.tsx#L21) · [Read loop and input attachment](../../apps/desktop/src/TerminalView.tsx#L46)
- **Security and missing tests.** Output goes to xterm.js and session metadata renders through React. The explicit clipboard actions rely on WebView policy and user interaction. Missing coverage includes keyboard and focus behavior, clipboard permissions, display and geometry on Fedora, create/switch/rename/stop/restart, stale list responses, reconnect, and multibyte output. [Clipboard and rendering](../../apps/desktop/src/TerminalView.tsx#L60)
- **Architecture fit.** Presentation stays in React and the backend owns session state. Keep the single-view baseline usable before extending it into a workspace.

## 4. Rust application core

**Status** `NEEDS_ARCHITECTURAL_REVIEW` for the lifecycle and durability contract.

- **Current and verified.** `App::open` creates the data directory, holds an advisory `instance.lock`, opens the SQLite store, recovers previous sessions, and starts one ordered update consumer. Launch writes a `Creating` row before starting the supervisor and fails the launch if that write fails. The core test exercised second-open rejection, a real shell exit, explicit shutdown, and reopening with the name and exit code preserved. [Core implementation](../../crates/app-core/src/lib.rs#L14) · [Existing core test](../../crates/app-core/tests/recovery.rs#L4)
- **Architectural problems.** An unbounded channel carries lifecycle and rename snapshots. The consumer logs write failures and drops the failed snapshot, with no retry or visible durability status. A later update or successful shutdown snapshot may repair that row. If the last write fails and the app exits without a successful flush, recovery can see stale metadata. Rename acknowledges its in-memory change before persistence. The lifecycle mutex serializes launch and shutdown while those paths await I/O. [Update consumer and lifecycle mutex](../../crates/app-core/src/lib.rs#L25) · [Engine updates](../../crates/terminal-engine/src/lib.rs#L128) · [Rename](../../crates/terminal-engine/src/lib.rs#L272)
- **Security and missing tests.** The lock applies to cooperating owners of the data directory. Access to the directory and database still depends on OS ownership and permissions. Tests do not cover a failed initial save, a failed or delayed update, concurrent mutation during shutdown, or a backlog. The existing ownership assertion accepts any second-open error and runs inside one test process.
- **Architecture fit.** Persist-before-launch and central coordination fit the plan. Define when a mutation is durable, how a failed write is surfaced, and how updates are bounded before adding more workflows.

## 5. PTY engine and terminal lifecycle

**Status** `NEEDS_ARCHITECTURAL_REVIEW` for input delivery and process cleanup. The tested happy paths are `IMPLEMENTED_AND_VERIFIED`.

- **Current and verified.** The engine owns UUID-keyed sessions and validates state transitions. A supervisor thread per live session opens a real PTY at 80×24, sets nonblocking I/O, and spawns the configured executable with separate arguments. The engine caps live sessions at 32, the command queue at 64 entries per session, terminal input and read chunks at 64 KiB, and buffered output at 512 KiB per session. Reads use byte offsets and wait up to 500 ms for updates. Existing tests verified two isolated PTYs and their geometry, a natural exit code, ordinary stop, rejection of input after stop, selected state transitions, and output eviction offsets. [Limits and state](../../crates/terminal-engine/src/lib.rs#L13) · [Engine commands and snapshots](../../crates/terminal-engine/src/lib.rs#L211) · [Supervisor](../../crates/terminal-engine/src/pty.rs#L23) · [PTY tests](../../crates/terminal-engine/tests/pty.rs#L5)
- **Input reliability.** The supervisor acknowledges input when it assigns the bytes to its single pending write slot. A second input reaching the worker while a partial write is pending is rejected as busy. `TerminalView` sends successive chunks after an acknowledgement and ends that input batch on a rejection. A short write or `WouldBlock` can therefore leave a paste incomplete. `EIO` also clears previously acknowledged input. This failure path is visible in source and was not exercised by the existing tests. [Supervisor input handling](../../crates/terminal-engine/src/pty.rs#L68) · [Frontend input queue](../../apps/desktop/src/TerminalView.tsx#L51)
- **Resource limits and incomplete paths.** Completed sessions remain in the map with their last buffer until the application exits. The per-session limit does not bound total retained history or output over a long run. The engine loads all recovered rows and sorts and serializes the full list on each request. The lifecycle model contains `Detached` and agent metadata, but no implemented detach/reattach action or agent launch workflow was found. [Session model](../../crates/terminal-engine/src/lib.rs#L17) · [History initialization](../../crates/terminal-engine/src/lib.rs#L180) · [List and snapshot](../../crates/terminal-engine/src/lib.rs#L256)
- **Security and missing tests.** Stop begins with a hangup to the PID of the locally owned, unreaped child and later escalates through the child handle. The displayed process group is captured for metadata. The code does not establish ownership of a whole process tree. Missing cases include failed spawn, partial-write backpressure, a foreground job and its descendants, supervisor failure, application drop with active children, queue saturation, and the live limit. For cleanup risks, see [security boundaries](#11-security-boundaries-and-process-management). [Signals and finish](../../crates/terminal-engine/src/pty.rs#L92)
- **Architecture fit.** The reusable PTY engine and byte-offset output fit both planned terminal views. Stabilize its ownership, backpressure, and history limits before adding another consumer.

## 6. SQLite schema, migrations, and persistence

**Status** `IMPLEMENTED_AND_VERIFIED` for new databases and the existing metadata round trip.

- **Current and verified.** SQLx opens SQLite in WAL mode, enables foreign keys, sets a five-second busy timeout and a two-connection pool, and applies the embedded migration. The migration creates strict `terminal_sessions` and `application_settings` tables. Session ID, state, and creation time are duplicated in columns and JSON, with history and state indexes. Upserts use a bound serialized `Session`, and batch saves use a transaction. The tests opened fresh temporary databases, exercised the migration, and read stored metadata back. The code has no settings read/write API and no terminal transcript storage. [Store](../../crates/persistence/src/lib.rs#L12) · [Migration](../../crates/persistence/migrations/0001_terminal_sessions.sql#L1) · [Persistence test](../../crates/persistence/tests/recovery.rs#L4)
- **Architectural problems and incomplete work.** The stored JSON has no explicit payload version or per-row recovery path. One incompatible or incomplete JSON row can prevent all sessions from loading and abort desktop startup. The SQL equality checks do not enforce JSON key presence when the expression evaluates to SQL `NULL`. Normal application writes still serialize a full `Session`. The operational effect on malformed or older data is source-derived. [Schema checks](../../crates/persistence/migrations/0001_terminal_sessions.sql#L1) · [Deserialize and upsert](../../crates/persistence/src/lib.rs#L38) · [SQLite CHECK semantics](https://www.sqlite.org/lang_createtable.html#check_constraints)
- **Security and missing tests.** The stored metadata includes executable, working directory, arguments, state, exit information, and error text. Credential handling for future provider arguments and any retention policy remain open. Tests do not cover skewed or unsupported JSON, write contention, rollback, migration from an earlier application schema when one is introduced, or redaction of sensitive metadata.
- **Architecture fit.** Local SQLx persistence and versioned migrations fit the plan. Decide how to retain compatible metadata and keep it usable when a row fails to decode before expanding persistence.

## 7. Session recovery

**Status** `IMPLEMENTED_AND_VERIFIED` for metadata recovery. `NOT_IMPLEMENTED` for reattaching to an old PTY.

- **Current and verified.** Under the data-directory lock, `Store::recover` reads all rows in history order and changes every non-finished state to `Lost` in one transaction. It preserves old PID and process-group fields as metadata and stores a reason. The engine rebuilds history with empty buffers and no live command channel. The recovery test created a synthetic `Running` row, reopened and observed `Lost`, then verified idempotence and preservation of the old PID. The core test separately verified a naturally exited session stayed `Exited` after reopening. [Recovery transaction](../../crates/persistence/src/lib.rs#L38) · [Engine history insertion](../../crates/terminal-engine/src/lib.rs#L186) · [Recovery test](../../crates/persistence/tests/recovery.rs#L4) · [Core test](../../crates/app-core/tests/recovery.rs#L22)
- **Incomplete and architectural.** Desktop restart checks for a finished session, then launches the stored configuration with a new session ID. Restart through IPC, crash recovery after a real interrupted run, and handling an invalid historical directory or executable remain unverified. The recovery code does not inspect or clean up a process that survives outside the new application's ownership. [Restart handler](../../apps/desktop/src-tauri/src/main.rs#L28)
- **Security and missing tests.** Recovery never uses the stored PID to signal a process. The UI displays the PID and group for historical sessions without labelling them historical. Add coverage for interrupted states, stale identifiers, failed restart, and crash boundaries around initial save, spawn, and exit persistence. [Recovery logic](../../crates/persistence/src/lib.rs#L46) · [Status display](../../apps/desktop/src/main.tsx#L136)
- **Architecture fit.** Metadata-only recovery and fresh restart are consistent with the plan. Document the distinction between recovering a record and regaining control of a process.

## 8. Frontend and backend IPC

**Status** `IMPLEMENTED_BUT_UNVERIFIED` in the desktop WebView.

- **Current and verified.** Source comparison matches the eight invocation names and their arguments between TypeScript and Rust. The list and mutations use JSON, and input is serialized as a JSON array of byte values. Reads produce an eight-byte little-endian offset, a one-byte completion flag, and raw output. The TypeScript wrapper decodes the same layout. TypeScript compiled, but the native carrier was not exercised. [TypeScript wrapper](../../apps/desktop/src/terminal-api.ts#L1) · [Command handlers](../../apps/desktop/src-tauri/src/main.rs#L12)
- **Architectural problems.** The `Session` DTO and terminal state/finished definitions are maintained on both sides. The response parser assumes the nine-byte header is present. The full-list command exposes internal launch details and scales with history length. `terminal_input` deserializes the byte vector before applying the engine limit, so that limit bounds the supervisor request but not the initial IPC allocation. [DTO and decoder](../../apps/desktop/src/terminal-api.ts#L3) · [Host input and read](../../apps/desktop/src-tauri/src/main.rs#L47) · [Engine input limit](../../crates/terminal-engine/src/lib.rs#L282)
- **Security and missing tests.** Session IDs select entries in one shared engine, with no per-caller session authorization. That matches the current single trusted local renderer assumption. Coverage is missing for real IPC byte framing, error propagation, invalid request and response shapes, input limits, and authorization if additional WebViews are added. [Capability configuration](../../apps/desktop/src-tauri/capabilities/main.json#L1) · [Process and IPC security](#11-security-boundaries-and-process-management)
- **Architecture fit.** A narrow, typed frontend wrapper and binary reads are useful seams. Capture the current framing and trust contract in a check before sharing it with another view or provider.

## 9. Error handling and logging

**Status** `PARTIALLY_IMPLEMENTED`.

- **Current and verified.** Source inspection found context on many filesystem and PTY errors, stringified IPC errors, per-session errors, React alerts, and stderr tracing with an environment filter. Lifecycle transitions log IDs and states at debug level. The inspected application code does not log raw PTY input or output. Existing tests exercise one post-stop rejection and the recovery state, with no desktop error or logging assertions. [Tauri startup and error mapping](../../apps/desktop/src-tauri/src/main.rs#L6) · [State logging](../../crates/terminal-engine/src/lib.rs#L128) · [UI errors](../../apps/desktop/src/main.tsx#L121)
- **Incomplete and architectural.** Background database failures reach logs without a user-facing state. A supervisor failure logs the target state without the session ID or error cause in that event. The session retains error text if the transition succeeds. Startup failures go to stderr and exit with status 1. An ordinary exit triggered by the host returns status 0 even if the shutdown future reports an error. Filesystem and process error strings can contain private local paths. [Persistence logging](../../crates/app-core/src/lib.rs#L25) · [Supervisor failure path](../../crates/terminal-engine/src/pty.rs#L10) · [Host exit](../../apps/desktop/src-tauri/src/main.rs#L88)
- **Security and missing tests.** Before exposing logs or exporting session metadata, define which fields can include paths, command arguments, and provider errors. Tests are missing for error propagation, structured diagnostics, and sensitive-field handling.
- **Architecture fit.** Keep the existing lightweight tracing. Define actionable user state for failed writes and terminal failures where the current logging alone leaves the outcome unclear.

## 10. Tests and actual coverage

**Status** `PARTIALLY_IMPLEMENTED`.

| Existing test | Observed coverage |
| --- | --- |
| `terminal_state_transitions_require_successful_start` | Selected transition rules for creation, failure, stop, and lost state. It does not exhaust the transition matrix. |
| `history_indicates_when_older_bytes_were_evicted` | Snapshot reports the retained byte offset and returns a 64 KiB chunk after synthetic buffer eviction. |
| `two_real_ptys_have_independent_input_and_geometry` | Two real shells return distinct geometry, one exit code is checked, and the other session reaches `Exited`. |
| `closing_a_managed_shell_records_termination` | Ordinary stop reaches `Terminated`, and later input returns an error. |
| `interrupted_rows_are_marked_lost_after_reopening` | A synthetic running row becomes `Lost` on recovery and remains `Lost` when recovered again. |
| `persists_a_real_exit_and_prevents_dual_ownership` | Second open returns an error while the first holds the directory. A shell exits, shutdown succeeds, and reopening preserves its state, name, and exit code. |

All six passed. No test was ignored and no Rust doctests were found. This is a behavior inventory, with no measured line or branch coverage. [Engine unit tests](../../crates/terminal-engine/src/lib.rs#L353) · [PTY integration tests](../../crates/terminal-engine/tests/pty.rs#L5) · [Persistence integration test](../../crates/persistence/tests/recovery.rs#L4) · [Core integration test](../../crates/app-core/tests/recovery.rs#L4)

The strongest coverage is for backend happy paths. The core test shuts down after the shell has already exited, so it does not verify cleanup of active children. No application-owned frontend tests, native IPC tests, security boundary tests, or CI workflow were found. The coverage gap fits an early foundation. Add the targeted cases above as the baseline is stabilized, using temporary data and local test shells.

## 11. Security boundaries and process management

**Status** `NEEDS_ARCHITECTURAL_REVIEW`.

- **Current and verified.** DevDeck intentionally runs a local interactive shell with the desktop user's authority. Create chooses an absolute file from `SHELL` or falls back to `/bin/bash`. The engine canonicalizes the working directory, requires an absolute executable path, and passes arguments separately. Normal stop and rejection of operations after stop were exercised by the Rust tests. No remote service or privileged helper was found in this implementation. [Shell selection](../../apps/desktop/src-tauri/src/main.rs#L17) · [Launch validation](../../crates/terminal-engine/src/lib.rs#L211) · [PTY creation](../../crates/terminal-engine/src/pty.rs#L23)
- **Renderer authority.** `main.json` contains an empty permission list and `build.rs` uses the default Tauri build. Tauri documents that application commands registered with `invoke_handler` are available by default to app windows and WebViews unless explicitly scoped through the app manifest. An empty plugin permission list does not establish a custom-command allowlist. With only the trusted local window present, this is a boundary to formalize before adding another surface. No unauthorized caller or bypass was demonstrated. [Capability](../../apps/desktop/src-tauri/capabilities/main.json#L1) · [Build script](../../apps/desktop/src-tauri/build.rs#L1) · [Tauri capability documentation](https://v2.tauri.app/security/capabilities/)
- **Child environment.** The pinned `portable-pty` builder inherits environment values and the supervisor overrides the terminal type variables. Interactive shells commonly need the user's environment. Define a separate environment and approval policy before adding provider launches that can inherit credential-bearing variables or receive sensitive arguments. No sensitive value was inspected or logged in this audit. [Supervisor launch](../../crates/terminal-engine/src/pty.rs#L33) · [Pinned builder source](https://docs.rs/crate/portable-pty/0.9.0/source/src/cmdbuilder.rs)
- **Cleanup ownership.** After a child is spawned, supervisor errors can unwind without an explicit kill and reap. On Unix the underlying child is `std::process::Child`, whose drop does not wait. Closing the PTY can affect the child, but the implementation does not guarantee a reap on those paths. The worker also retains an `Arc<Entry>` containing its own command sender, so dropping the engine alone does not cause the worker to see channel disconnection. `App::drop` only aborts the persistence consumer. Desktop shutdown's three-second wait starts after sequential stop acknowledgements, with no outer deadline that covers those calls, and Tauri exits even after a shutdown error. Descendant and foreground-job behavior depends on shell and OS behavior. Surviving jobs, unjoined workers, and unreaped children are source-supported failure risks. No process leak was reproduced. [Worker creation and command storage](../../crates/terminal-engine/src/lib.rs#L234) · [Supervisor error and stop paths](../../crates/terminal-engine/src/pty.rs#L10) · [Core shutdown and drop](../../crates/app-core/src/lib.rs#L53) · [Unix child implementation](https://docs.rs/crate/portable-pty/0.9.0/source/src/unix.rs) · [Rust child drop semantics](https://doc.rust-lang.org/std/process/struct.Child.html)
- **Missing tests and architecture fit.** Explicit child ownership, least-privilege capabilities, and local data are aligned with the intended product. Test closedown and reaping under controlled failure, foreground job behavior, the permitted IPC caller set, inherited environment policy for future providers, and private data-directory behavior. Prioritize a bounded, testable shutdown contract before offering agent-managed processes.

## Roadmap implementation status

| Capability | Status and evidence |
| --- | --- |
| Multiple live PTYs and one integrated terminal view | `PARTIALLY_IMPLEMENTED`. The backend multi-session paths passed tests. The overview source exists, with one selected widget and a blocked frontend build. |
| Dedicated Terminal Workspace, split panes, live reattachment | `NOT_IMPLEMENTED`. The overview has one keyed widget. There is no split navigation or reattachment command. |
| Focus timer and study statistics | `NOT_IMPLEMENTED`. The overview counts terminal sessions and history. |
| Codex and Antigravity CLI management and orchestration | `NOT_IMPLEMENTED`. The session DTOs have agent fields, with no provider workflow or orchestration service. |
| Project, Git, environment, build, and desktop music management | `NOT_IMPLEMENTED`. The terminal working directory and display metadata are the current relevant interfaces. |

## Commands and actual results

Builds and tests ran on Fedora 45 inside Bubblewrap with an isolated network and PID namespace, a cleared and allowlisted environment, read-only source and toolchains, and bounded temporary writable storage. CPU, virtual memory, process, file-size, and wall-clock limits were applied. Cargo used the existing registry cache copied into the sandbox and freshly compiled into a temporary target directory. Frontend checks used installed dependencies, Node 22.14.0, and npm 10.9.2. Frontend scratch paths were outside the source tree.

| Command | Result |
| --- | --- |
| `git status --porcelain=v1 --untracked-files=all --ignored=matching` and `git ls-files --stage` | 31 existing untracked project files, an empty index, ignored `target/` and `apps/desktop/node_modules/`. |
| `cargo test --locked --offline --jobs 2 -- --test-threads=1` | Exit 0 with Cargo and Rust 1.100.1. Six passed, zero failed, zero ignored. Tauri was excluded by workspace default members. |
| `./node_modules/.bin/tsc --noEmit` | Exit 0. TypeScript 5.9.3. |
| `npm run build -- --configLoader runner --outDir /tmp/devdeck-dist` | Exit 1. TypeScript completed and Vite 7.3.8 failed with `Could not resolve "./styles.css" from "src/main.tsx"`. The loader flag avoided writing into the mounted `node_modules`. |
| `npm test -- --list --output /tmp/devdeck-playwright` | Exit 1. Playwright 1.65.2 reported `No tests found` and `Total: 0 tests in 0 files`. No browser tests ran. |
| `cargo check --locked --offline -p devdeck-desktop --jobs 2` | Exit 101 before desktop compilation. The first missing cached crate reported was `adler2 v2.0.1`. No fetch was allowed. |
| `pkg-config --print-errors --exists gtk+-3.0 webkit2gtk-4.1 javascriptcoregtk-4.1 libsoup-3.0` | Exit 1. None of the four packages resolved in the host's search path. |
| `git diff --check` and `git diff --cached --check` | Exit 0. The index is empty and ordinary Git diff does not include untracked files in this checkout. |
| `git diff --no-index --check -- /dev/null docs/audit/FOUNDATION_AUDIT.md` | Exit 1 for the file addition, with zero whitespace diagnostics. An independent scan also checked for trailing whitespace and a final newline. |

The first npm build and Playwright discovery attempts both exited 1 because Node's WebAssembly virtual-memory reservation exceeded the sandbox limit. Those checks were rerun with `NODE_OPTIONS='--disable-wasm-trap-handler --max-old-space-size=512'`, under the same virtual-memory limit. The Vite and Playwright results above are from that retry. The native app was not launched, and packaging, runtime policy, process failure paths, and actual browser behavior remain unverified.

The final worktree comparison matched all 9,576 pre-existing files and symlinks, including ignored files. The audit report is the only addition. No dependency installation or system changes were made.

## Overall architecture assessment

The backend foundation is viable and its component boundaries fit the plan. The tested PTY and SQLite paths support a small local terminal product. The desktop application is not a verified baseline because the frontend bundle fails and native startup and IPC have not run in this environment. Input delivery, cleanup, and durability have design gaps that will matter more when sessions run build jobs or coding agents.

## Existing functionality worth preserving

- Keep the independent Cargo backend build, real PTY integration tests, and Tauri/React separation.
- Keep stable session IDs, explicit transitions, offset-based reads, bounded per-session buffers, and the frontend's byte-oriented renderer.
- Keep the per-data-directory ownership lock, initial save before launch, temporary-database tests, and metadata-only `Lost` recovery. Restart should continue to start a fresh session with a fresh ID.

## Critical issues to address

1. **Desktop reproducibility.** The frontend cannot bundle with the missing stylesheet. The locked desktop Rust floor exceeds the workspace declaration and the actual Fedora desktop build and launch are unverified.
2. **Process cleanup.** Establish who owns a terminal process and any descendants, what shutdown can guarantee, and how the worker is joined and the child reaped on every applicable path.
3. **Input and metadata reliability.** Define when a write acknowledgement means delivery and when a lifecycle change is durable. Current code can acknowledge pending input or in-memory changes that later fail to reach the PTY or database.

## Recommended next milestone

**Make the existing Fedora terminal foundation reproducible and reliable.** Acceptance should include a clean frontend build, a native launch and exit on a declared Fedora/toolchain combination, a real WebView IPC path that creates and uses two isolated sessions, and regression coverage for large input, active-session shutdown, and durable recovery. Use the existing overview and crate layout during this milestone.

## Prioritized technical tasks

| Priority | Task | Acceptance evidence |
| --- | --- | --- |
| P0 | Resolve the missing stylesheet and reconcile the Rust version statement with the desktop lockfile. Record the Fedora prerequisites and a clean build procedure. | Frontend production build and native desktop build succeed on the stated environment. |
| P1 | Define the owned-child and descendant policy. Give shutdown an end-to-end deadline, handle post-spawn errors, and prove workers are stopped and direct children are reaped. | Integration tests cover active shutdown, supervisor failure and a foreground job under the agreed policy. |
| P1 | Make PTY acknowledgement and backpressure consistent across xterm.js, IPC, and the supervisor. | A test forces deferred or partial writes and verifies delivered byte order and visible failure behavior. |
| P1 | Define durable mutation semantics and failure handling for lifecycle and rename writes. Bound the pending updates and decide how incompatible stored rows are handled. | Tests inject write and recovery failures and verify the UI-facing outcome and state after reopening. |
| P1 | Add a Fedora desktop smoke test and checks for the binary read frame, input, resize, stop, restart, ownership, and clean exit. | Real WebView end-to-end checks run along with the six backend cases in the agreed verification workflow. |
| P2 | Bound long-lived history and retained output, and reduce full-history polling as needed. | A test with many finished sessions demonstrates bounded retention and preserves recent history and its ordering. |
| P2 | Make custom IPC permissions explicit before adding new WebViews. Define an environment and metadata policy before adding CLI providers. | A documented caller and launch policy with focused tests for authorized access and safe data handling. |
