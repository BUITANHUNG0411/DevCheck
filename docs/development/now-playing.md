# Now playing UI and IPC notes

TASK-017 exposes read-only MPRIS playback state from `crates/app-core/src/media.rs` to the Overview dashboard. See [the MPRIS integration notes](mpris.md) for backend selection, sanitization, reconnect backoff, and verification details.

- **Tauri command**: `media_now_playing` in `apps/desktop/src-tauri/src/main.rs` returns the latest `devdeck_core::media::NowPlaying` snapshot without blocking on D-Bus I/O.
- **Frontend IPC**: `mediaApi.nowPlaying()` in `apps/desktop/src/terminal-api.ts` invokes `media_now_playing` in Tauri and returns `{ kind: 'unavailable' }` in browser previews.
- **Dashboard card**: `useNowPlaying` and `NowPlayingBody` in `apps/desktop/src/shell.tsx` poll every 2 s, clean up the timer on unmount, render distinct loading, unavailable, empty (`No active player`), error, and track states, and fall back to `Untitled`, `Unknown artist`, and `Unknown player` for empty sanitized fields.
- **Tests**: covered by `apps/desktop/tests/media.spec.ts`, `crates/app-core/src/media.rs` (13 unit tests), `crates/app-core/tests/media_bus.rs`, and `crates/app-core/examples/mpris_probe.rs`.
