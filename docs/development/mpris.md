# Now playing (MPRIS)

TASK-017 adds a read-only MPRIS monitor in `crates/app-core/src/media.rs`, exposed to the desktop as the `media_now_playing` command.

- Lists and sorts non-empty `org.mpris.MediaPlayer2.*` names on each poll, then reads `PlaybackStatus` and `Metadata` (`xesam:title`, `xesam:artist`) for at most 64 names, with at most eight active player reads. The offset advances by the number of names read and wraps at the end of the list. With a stable list of N players, every name is read within ⌈N/64⌉ polls. The monitor sends no playback commands.
- Uses bounded timeouts (`BUS_TIMEOUT` 5 s for connecting and listing names, `PLAYER_TIMEOUT` 2 s per player) so an unresponsive player does not block healthy players or hang polling.
- Selects Playing before Paused before Stopped, breaking ties by ascending bus name. Players outside the current window participate using their last successful snapshot while their names remain listed. The monitor drops snapshots for missing names and failed refreshes, and clears the cache and offset when the bus connection fails.
- Bounds metadata processing: each string scans at most 4,096 input characters and emits at most 200 characters; artist arrays inspect at most 64 elements. Control, bidirectional-override/mark (`\u{061C}`, `\u{200E}`, `\u{200F}`, `\u{202A}..=\u{202E}`, `\u{2066}..=\u{2069}`), and zero-width invisible format (`\u{200B}`, `\u{FEFF}`) characters are removed; whitespace is collapsed. Artist values are sanitized and filtered before joining with `", "` (bounded by the 200-character output limit, with a scalar string fallback), and the player label is taken from the bus name suffix.
- Absent or failing session bus: reported as `unavailable`. Reconnects use backoff from 2 s, doubling to a 60 s cap. A poll every 2 s runs while the bus is readable.
- Browser preview reports `unavailable` without calling Tauri.

Not persisted; no metadata is written to SQLite.

## Verification

- `cargo test -p devdeck-core media` covers selection across Playing/Paused/Stopped and bus-name ties, bounded rotating coverage, selection and retention of a Playing source past the first window, eviction after disappearance or a failed refresh, empty metadata preservation, control/bidi/invisible-format sanitization, trimmed and oversized text/artist bounding, player label stripping/sanitization, per-artist filtering and scalar fallback, playback-state parsing, backoff bounds, and the absent-bus path.
- `cargo test -p devdeck-core --test media_bus mpris_monitor_selects_playing_player_in_second_window` covers the transition from a Paused player in the first window to a Playing player in the second on a private bus.
- `cargo test -p devdeck-core --test media_bus`: starts a private `dbus-daemon` on a temporary socket (never the host bus) and serves fake MPRIS players. Covers startup with an absent bus followed by automatic connection, isolation from broken/invalid-status players, failed metadata reads after valid playback status falling back to a healthy source, `Stopped` < `Paused` < `Playing` priority, bus-name tie breaking, mixed metadata variants (`xesam:album`, `mpris:length`, `mpris:trackid`), hostile metadata sanitization, empty-artist filtering, scalar `xesam:artist` and missing metadata fields, live playback-status and metadata updates, disappearing players, stopped bus reporting `unavailable`, reconnect after bus restart, and `App::open` + `App::now_playing()` + `App::shutdown()` integration.
- `cargo run -p devdeck-core --example mpris_probe`: standalone read-only probe against the active session bus. Start a player and begin playback before running it, then change tracks (or playback state) after its first track snapshot. It prints changed snapshots and exits successfully only after observing a distinct later track snapshot; it fails after 120 seconds by default. Pass a number of seconds to set a different timeout. The probe does not control the player.
- Real-player/native acceptance must be recorded on a Fedora desktop runner: capture the probe output showing the initial track and subsequent changed snapshot, and the native desktop build or smoke-test result. Fake-player tests do not substitute for this check.
- `apps/desktop/tests/media.spec.ts`: Playwright browser tests covering loading, active track metadata, empty/`Untitled`/`Unknown artist`/`Unknown player` fallbacks, unavailable bus, IPC error and recovery, polling continuity across navigation, narrow-viewport wrapping, and literal text rendering.

Fake-player note: D-Bus strings cannot contain NUL bytes. A player that sends one drops its own connection, so the fixture omits NUL; control and bidi characters are still exercised and sanitized.

## Fedora real-player check (2026-12-08)

On the Fedora desktop session, Elisa exposed `org.mpris.MediaPlayer2.elisa` on the user bus. It opened two synthetic four-second WAV files named `devdeck-test-1.wav` and `devdeck-test-2.wav`. `busctl --user get-property` reported `Playing` and the first file's `xesam:title`. The read-only `cargo run -p devdeck-core --locked --offline --example mpris_probe -- 90` reported an initial `Ready` snapshot for the first file. After `busctl --user call org.mpris.MediaPlayer2.elisa /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player Next`, it reported a distinct `Ready` snapshot for the second file, printed `Real-player check passed: a subsequent track snapshot changed.`, and exited zero. The player supplied real MPRIS messages; the audio files contained synthetic samples.

`cargo check -p devdeck-desktop --locked --offline --jobs 2` also exited zero on the same Fedora desktop. This is a native build check, not a manual WebView smoke test.
