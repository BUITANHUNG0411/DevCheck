# TASK-024 native verification (host-only)

`tools/devdeck_verify/task-024-native.py` runs the integrated desktop checks for
TASK-024 on the Fedora host. It is supervisor-run and is not part of the offline
gate. The offline gate covers only `tools/devdeck_verify/test_task_024.py` and the
other `test_task_0*.py` files, which need no display, desktop or provider.

## Requirements on the host

- `DISPLAY` set to a reachable X11 display (the script fails closed without it).
- `tauri-driver`, `WebKitWebDriver`, `xprop`, `cargo`, `node`, `npm`, and a reachable
  systemd user manager (`systemctl --user`).
- The Rust toolchain from `rust-toolchain.toml` on `PATH`. Build and test run with
  `--offline --locked`.

A missing prerequisite records BLOCKED for the item and does not waive it.

## Run

```sh
cd <repo root>
PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-024-native.py all
```

Single sub-commands: `journeys`, `load`, `shutdown`, `a11y`, `trust`, `recovery`.
The shared build is created per run (see below). Offline unit tests:
`PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s tools/devdeck_verify -p 'test_task_*.py'`.
Only `all` writes `docs/development/verification/TASK-024-results.md`. The supervisor
runs `all`; a single sub-command is for debugging and writes no results file.

A child verifier that exceeds its timeout gets SIGTERM and a 30 s grace period to run its own
cleanup, then SIGKILL (`stop_child_group` in `task-024-native.py`).

Exit status is 0 only when every record is PASS. Any FAIL, BLOCKED or NOT RUN record
exits 1, so a partial run never reads as a pass.

## Shared desktop build (round 3)

Every native session and every child verifier (`task-010` and the others it calls)
used to build `devdeck-desktop` from scratch. The build is now done once per run:

- `task-024-native.py` creates a directory `task024-shared-*` under the Cargo
  target directory, sets `DEVDECK_NATIVE_BUILD` to it, and runs `npm run build` once.
  The directory is removed when the run ends, even after a failure.
- `build_native()` in `task-010-native.py` reads that variable. The first caller
  builds the Vite assets into `<shared>/dist` and the binary into `<shared>/cargo`,
  then writes `<shared>/main-title`. Later callers find the executable binary and
  the marker and return them without building.
- Every caller passes the same Tauri overlay (`frontendDist`, the extra `other`
  window) and the same probe module, so one binary serves all of them.
- Without the variable, `build_native()` builds into the directory it is given, as before.
- `task-010-native.py` still runs its own `npm run build` when it is started as a
  child. That line is outside this change; it adds seconds, not a Rust rebuild.

The `shutdown` sub-command proves the reuse. Its log records one `cargo build` of
`devdeck-desktop`, and the three native sessions it starts reuse that binary.

## What each sub-command proves

| Sub-command | Items | Method |
| --- | --- | --- |
| `journeys` | A1 (R2 to R8) | Empty states on a fresh profile; shell pages and theme switch; Focus start/pause/resume/finish/discard; now-playing state; directory-unavailable error state; terminal workspace (two panes, keyboard pane selection, split resize, search, pane close keeps session, the Paste into terminal control, and reduced motion stopping the xterm cursor blink); AI CLI discovery of a synthetic codex; a headless run through the UI (prepare, approve, review, apply, nothing committed); a non-executable codex (incompatible state) in its own session. Also runs the existing verifiers `task-010`, `task-012`, `task-013`, `task-014`, `task-015`, `task-018`, `task-020`, `task-021`. |
| `load` | A2 | Eight live terminals; two concurrent synthetic workers with a third queued; 20 create/stop cycles; then no leftover managed process or devdeck scope. |
| `shutdown` | A3 | Runs `task-010-native.py` (live terminal and pending SQLite write under five seconds). Then closes with two live workers and two terminals, measures the close, checks no worker process survives, reopens and checks run states and the registered project. |
| `a11y` | A4 | Keyboard only: skip link, tab order, visible focus on each stop, Enter activation, dialog trap and focus return, live regions. Then WCAG 1.4.3, 1.4.11 and 4.1.2 computed per theme (Dark, Light, System) on Overview and Settings. |
| `trust` | A5 | `cargo test -p devdeck-desktop` (IPC main-window and validation tests), a native non-main-window denial, and a scan of DevDeck's own locations for synthetic markers (terminal marker, credential marker, prompt marker). |
| `recovery` | A6 | Starts a terminal (with a file counter), a Focus timer, a synthetic standalone worker and a synthetic scheduled task run, SIGKILLs the app, restarts it, and checks: terminal not running, probe and worker not repeated, worker interrupted with no process left, scheduled attempt interrupted once and not replayed, Focus timer interrupted. |

Synthetic workers run through a fake `codex` placed first on the app's PATH with
`OPENAI_API_KEY` set to a synthetic marker. The app's PATH holds only the synthetic
bin directory, a symlink to `tauri-driver`, and the system directories, because
`~/.local/bin` contains a real codex link. The real codex and agy are never invoked.

## Interpretations (recorded for supervisor decision)

- **A6 terminals:** a killed PTY session restarts as `lost`. That counts as "not
  running"; live PTY reattachment is a release exclusion. Focus timers and headless
  runs must read `interrupted`.
- **A3 workers:** closing the app cancels live runs (`cancelled`). `cancelled` and
  `interrupted` both count as not running after reopen.
- **A5 scan scope:** DevDeck's data, state, config, cache, `app.log` and
  `webdriver.log` are scanned. The child shell's private HOME (`home/`, which holds
  its bash history) is excluded by design. DevDeck does not write it.
- **Reduced motion:** the Settings panel and the terminal cursor blink are the only
  shipped motion handling; `apps/desktop/src` has no CSS animation.
- **WCAG:** 1.4.3 and 1.4.11 are computed from computed styles. Opaque ancestor
  backgrounds are used; alpha backgrounds are not blended. 1.4.11 focus checks use
  programmatic focus on controls. 4.1.2 checks that an accessible name is present,
  not the role or value.

## Round 4 repairs (driven, not BLOCKED)

- **R2 loading states** (`loading_states`): a MutationObserver records each loading
  message (`Loading … …`) per view for Overview, Terminal, Projects, Focus and
  Settings. The view must then render content with no loading text left. Every
  distinct state is listed in the check evidence.
- **R2 reduced motion** (`reduced_motion`): the WebView's `prefers-reduced-motion`
  answer is forced to `reduce` for one check and restored. Settings must then show
  `Reduced motion is on.`. A second check confirms that the restored answer is shown.
  The real OS setting is not changed.
- **R3 copy and paste** (`workspace_journey`): a paste event with text/plain is
  dispatched into xterm's helper textarea. The PTY echo and the shell output are read
  back through the terminal stream. Copy selects the screen with synthetic mouse
  events and captures the `navigator.clipboard.writeText` call from the copy control.
- **R6 now playing** (`now_playing_state`): one shipped state inside the card, or a
  non-empty track title. The heading text alone does not pass.
- **A5 transcripts**: the fake worker's agent message is scanned in addition to the
  credential and prompt markers. The real-credential BLOCKED row is removed; the
  synthetic markers stand for credentials, and no real key is used.
- **Child verifiers** (`run_child`): each child runs in its own process group. A
  timeout kills the group and records FAIL; the run continues.

## Defects

Every FAIL is a defect (A7). The results file lists each one with its reproduction
steps and a release-blocking classification. Release-blocking defects are handed to
TASK-025. BLOCKED and NOT RUN items are listed separately and keep their gate closed.
