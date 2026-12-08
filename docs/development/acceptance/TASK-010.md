# TASK-010 frozen acceptance list, v2 (desktop host and IPC)

Source: `docs/MASTER_PLAN.md` TASK-010 ("Own desktop host and IPC. Verify actual Fedora WebView calls, binary framing, capability enforcement, and native shutdown with active work."), §3 "Desktop and IPC", §5 native gate, and backlog items BL-001–BL-003 (owner TASK-010). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1). v2 supersedes v1 (sha256 `fa5348ee1c70f9e7913b29146839d0a7a658fb15c3f58199d0ed71ce87f25021`): A5 and A6 are limited to the native host and the typed API, because the runner's TASK-010 write scope excludes the React views; their UI halves moved to TASK-012 (A8, A9).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

Verification split (applies to every item):

- The gate runs `tools/devdeck_verify/task-010.py`. It runs only checks that work offline in the runner (source contracts, `cargo test --offline --locked -p devdeck-desktop`, frontend tests) and **exits 0 when they pass**. It must not require a desktop binary, `tauri-driver`, `WebKitWebDriver`, a display or a user systemd bus, and it must not fail merely because the live scenario was not run.
- The live native scenario is a separate, runnable script, `tools/devdeck_verify/task-010-native.sh` (or a WebDriver spec it invokes), that builds the desktop binary, drives it through `tauri-driver` and `WebKitWebDriver`, and exits non-zero on any failure or missing tool. The gate does not run it. The supervisor runs it on the Fedora host and records the result as evidence (PASS, FAIL, or NOT RUN with the reason).

| ID | Situation that must be handled | Source |
|---|---|---|
| A1 | The UI's IPC calls work through the real Tauri host in the Fedora WebView: list sessions, launch, input, output stream, rename, history page and stop (covered by the native scenario). | plan: actual Fedora WebView calls |
| A2 | Binary terminal frames: the Rust encoder and the TypeScript decoder agree on the layout (offset u64 LE, finished flag, bytes); truncated or malformed frames are rejected with an error, never a crash or a silent mis-read; tests on both sides. | plan: binary framing; §3 validate the binary frame |
| A3 | Capability enforcement: application commands are reachable only from the trusted `main` window; the `main` capability grants no plugin permissions; a test or the native scenario shows a call outside the capability is rejected. | plan: capability enforcement; §3 scope IPC to the trusted WebView |
| A4 | Native shutdown with active work: closing the window with live terminals awaits `App::shutdown` within its 5 s bound and leaves no managed process behind (native scenario), and an in-flight write is reconciled through the native exit path (BL-002). | plan: native shutdown with active work; BL-002 |
| A5 | Rename IPC is async and awaits `App::rename`; a commit failure is returned to the caller, and the typed API in `terminal-api.ts` rejects with it (test on both sides). The dialog behaviour is TASK-012 A8. | BL-001 (host half) |
| A6 | History is paged through IPC: a native command over `App::history_page` (50 per page, cursor after the last record) and a typed `terminal-api.ts` function, with tests. The History view's use of it is TASK-012 A9. | BL-003 (host half); §3 page history in groups of 50 |
| A7 | The verification split above holds: `task-010.py` passes offline when its checks pass, and `task-010-native.sh` exists, fails closed on a missing tool, and covers A1, A3 and A4. | §5 native gate; owner policy |

Non-goals: RPM packaging (TASK-026), terminal workspace layout (TASK-012), recorded-VM load checks (TASK-024).
