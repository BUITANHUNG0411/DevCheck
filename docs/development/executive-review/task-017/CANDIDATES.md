# TASK-017 — candidate manifest

None of these candidates is accepted. They are exported for review only. All three candidates touch the same 15 approved paths, including `Cargo.lock`, `crates/app-core/Cargo.toml` (adds `zbus = "6"`), `crates/app-core/src/lib.rs`, `crates/app-core/src/media.rs`, `crates/app-core/tests/media_bus.rs`, `crates/app-core/examples/mpris_probe.rs`, the desktop host and UI (`apps/desktop/src-tauri/src/main.rs`, `apps/desktop/src/*.tsx`, `terminal-api.ts`, two Playwright specs) and three docs.

| File | Origin | Base commit | Candidate commit | Patch SHA-256 | Gate result | Independent review |
|---|---|---|---|---|---|---|
| `attempt5-runner-reviewed.patch` | Runner attempt `task-017-5-142c147a`, which equals supervisor patch `task-017-supervisor-20261208T183849` (explicit bus address `Monitor::start_at`, `failed_connections` counter, `App::open_with_media`, no process-environment writes, borrowed `xesam:title`). | `5575ec43e86548efbffdf9a5b3b7c7c3438f0c37` | `3f48ab33dc690891fdfff8427913811aba3aba3a` | `f8852c59c92dbe6ac330a6bb8bfb55739b0c9849e9d8aa6641baa80565d6ae56` | **PASS** in the runner sandbox: cargo fmt, clippy and tests (41 tests); Vite build and Playwright (9 tests). | **Rejected (repair)**: 2 selection defects. Full text: `CODEX_SESSIONS.md`, entry `2026-12-08T11:41:44Z`. |
| `attempt6-runner-failed-fmt.patch` | Runner attempt `task-017-6-f3ddcd54` (final charged attempt). Codex addressed both review findings. | `e3f28ae6252c7b544f81122cbdeff9b76cc5be21` | `30c1e87d2dee9014c09798b7ac8a5234bcfa80dc` | `c1a72b4f55939430139de01b6726c1b2faca088258d8a44ac75ba09795c1b0bc` | **FAIL**: `cargo fmt --all -- --check` only (`media.rs:281`, `media.rs:433`, `media_bus.rs:299`). Formatting only; Codex had no rustfmt. | Not reviewed (rejected by the gate). |
| `supervisor-host-verified.patch` | Supervisor salvage `task-017-supervisor-20261208T184609`: attempt 6 plus `cargo fmt --all`, with no other edits. | `bbcb34b` (applies cleanly to current `ad8e876`) | — (uncommitted patch) | `999c5de7fd66bf30eee7ff8b51862f50e83233331a2df598272e2bb6abe9debb` | **PASS** on the host: `cargo fmt --all -- --check`, `cargo clippy --locked --offline --workspace --all-targets -- -D warnings`, `cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal` (42 passed, 0 failed, including the private `dbus-daemon` bus test). Frontend: **NOT RUN** on the host; the frontend files are identical to attempt 5, which passed Vite and Playwright. | **Not reviewed.** **Latest viable candidate.** |

## Root cause history (summary)

- Attempts 1–4 (2026-12-08 04:05–04:53Z): review repairs on bounded artist parsing, sanitization and bus coverage. See `CODEX_SESSIONS.md`.
- Attempt 5 (first round): artist array converted in full. Supervisor patch replaced it with a borrowed iterator bounded to 64.
- Attempt 6 (first round): review found the absent-bus fixtures used `unsafe` process-wide `set_var` under a multithreaded runtime (High), and `xesam:title` was cloned before its type and size checks (Medium).
- Granted attempt 5: supervisor fix for both. Review found two **selection** defects:
  1. A player that loses its D-Bus name after `PlaybackStatus` succeeds gets an empty metadata map and can win the poll, showing `Untitled`.
  2. The fixed alphabetical cutoff of 64 names permanently excludes later players.
- Granted attempt 6: Codex fixed both (`read_player` skips the player when the `Metadata` read fails; the 64-name cutoff was **removed entirely**). It failed only on rustfmt.

## Known gap in the latest viable candidate

The reviewer's remediation for finding 2 was: "keep reads bounded while ensuring later sources can participate in selection". The salvage removes the bound instead. Reads remain limited to 8 concurrent with a 2-second timeout per player, but the number of names scanned per poll is now unbounded. Expect the next review to question this. A bounded alternative is rotating the scan window across polls, or an overall per-poll deadline.

## Integration conflict with TASK-009

Each supervisor patch applies cleanly to runner HEAD `ad8e876` on its own. Applied after the TASK-009 patch, the TASK-017 patch **fails** in `crates/app-core/src/lib.rs`: TASK-017 adds the `media` field, `now_playing()` and `open_with_media()`, while TASK-009 rewrites `App`, `open` and shutdown. Whichever task integrates second must be rebased by hand and its host gates rerun before requeueing.

## Dependency impact

TASK-017 depends only on TASK-011 (DONE). Only TASK-024 depends on it. It does not block the TASK-009 chain.
