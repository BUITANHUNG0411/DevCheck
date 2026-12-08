---
paths:
  - "crates/**/*.rs"
  - "apps/desktop/src-tauri/**/*.rs"
  - "Cargo.toml"
  - "**/Cargo.toml"
  - "apps/desktop/src-tauri/**/*.json"
  - "rust-toolchain.toml"
---

# Rust rules (crates and Tauri host)

- Edition 2024, Rust 1.100.1 (workspace). Errors use `anyhow` with context at I/O and process boundaries; invalid input and process failures must not panic.
- Blocking work (PTY reads/writes, fs, process wait) stays off Tokio executor threads. Don't hold locks across `.await` unless an explicit invariant requires it. Queues/buffers are bounded; define cancellation and shutdown.
- `crates/terminal-engine` owns PTY children, session state and I/O. Bounds as implemented: `LIVE_LIMIT` 32 live sessions, `OUTPUT_LIMIT` 512 KiB retained output, `ENDED_OUTPUT_LIMIT` 16 ended sessions, `CHUNK_SIZE` 64 KiB (`src/lib.rs`); `INPUT_LIMIT` 256 KiB **total bytes queued in `PendingInput`** and `INPUT_FRAME_LIMIT` **64 frames** (count, not bytes) — both are backpressure bounds rejecting with "Terminal input is busy" (`src/pty.rs:16-17,33`), not per-call limits. `docs/MASTER_PLAN.md:43` specifies 64 KiB per input call; no such per-call bound is enforced in `terminal-engine` or at `terminal_input`. Treat that as an open product finding: verify before relying on it, and do not change product code or the approved plan to resolve it.
- Read the constants in source before documenting or changing any limit; never copy numbers from docs.
- `crates/app-core` coordinates workflows. The host currently reaches the terminal engine via `App::engine()` for most commands (known boundary gap, see audit); do not widen it without approval.
- Tauri host (`apps/desktop/src-tauri`): keep commands thin, validate and bound arguments again in Rust, keep `capabilities/main.json` permissions minimal and the `tauri.conf.json` CSP no wider than needed. Capabilities, CSP and IPC surface are security boundaries — changes need approval before implementation. Adding a command means updating `generate_handler!` and `apps/desktop/src/terminal-api.ts` together.
- Process launches: pass executable and argument values **separately** as a programmatic argv list. Never build a command by concatenating untrusted strings into a shell line, and never route it through a shell. Apply process control (signal, kill, wait, resize) only to handles DevDeck owns; never to a PID or scope recovered from persisted state.
- `unsafe` only with a minimal scope and a documented invariant at the call site.
- Inspect manifests before touching dependencies; `Cargo.lock` is committed and CI uses `--locked`. Dependency/lockfile changes need approval.
- Checks: `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, targeted `cargo test --locked -p <crate>`. PTY tests spawn real shells; host-gated scope tests need delegated cgroup v2 / systemd user manager. If `cargo` is missing, report BLOCKED.
