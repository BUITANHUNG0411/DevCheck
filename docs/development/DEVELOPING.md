# Developing DevDeck

This guide covers the toolchain, the build and test commands, the native verification scripts and the repository layout. Every command below is copied from `.github/workflows/ci.yml`, `CLAUDE.md`, `apps/desktop/package.json`, `tools/devdeck_verify/` or `docs/development/verification/README.md`. Where a command could not be confirmed on this host it is marked `UNVERIFIED`.

Product scope and acceptance criteria live in [MASTER_PLAN.md](../MASTER_PLAN.md). Architecture rules live in [AGENTS.md](../../AGENTS.md). Open follow-ups live in [BACKLOG.md](BACKLOG.md).

## Toolchain

| Component | Pin or requirement | Source |
| --- | --- | --- |
| Operating system | Fedora 45 x86_64 (CI container `fedora:45`) | `.github/workflows/ci.yml` |
| Rust | `1.100.1` with `clippy` and `rustfmt` | `rust-toolchain.toml` |
| Node.js | `22.14.0` in `apps/desktop/.node-version`; `engines` requires `>=22.12.0` | `apps/desktop/.node-version`, `apps/desktop/package.json` |
| npm | Installed with Node; CI uses `npm ci` with `apps/desktop/package-lock.json` | `.github/workflows/ci.yml` |

Put the pinned Rust toolchain first on `PATH`. The rustup shim in `~/.cargo/bin` breaks toolchain detection. The command from `CLAUDE.md`:

```sh
export PATH="$HOME/.rustup/toolchains/$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)-x86_64-unknown-linux-gnu/bin:$PATH"
```

### Fedora build prerequisites

Copied from the `Install Fedora build prerequisites` step in `.github/workflows/ci.yml`:

```sh
dnf -y install git /usr/bin/curl gcc gcc-c++ make file pkgconf-pkg-config \
  gtk3-devel webkit2gtk4.1-devel libappindicator-gtk3-devel \
  librsvg2-devel openssl-devel libxdo-devel
```

Installing system packages needs `sudo`. Run it yourself on a machine where you have authorization. The development workflow does not run `sudo`.

## Build and test

Run from the repository root unless a line says otherwise. The sequence matches the CI job in `.github/workflows/ci.yml`.

```sh
# Frontend, in apps/desktop
cd apps/desktop
npm ci
npm run build        # tsc --noEmit && vite build (from apps/desktop/package.json)
npm test             # playwright test (from apps/desktop/package.json)
cd ../..

# Rust, repository root
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked -p devdeck-desktop --features custom-protocol
```

`cargo build --locked -p devdeck-desktop --features custom-protocol` (from `ci.yml`) bundles the frontend assets built into `apps/desktop/dist` by `npm run build`. The feature is declared in `apps/desktop/src-tauri/Cargo.toml`.

Notes:

- The workspace `default-members` in the root `Cargo.toml` exclude the Tauri host. A plain `cargo test` therefore does not test `devdeck-desktop`. Use `--workspace`, as CI does, or name the package.
- Package-scoped tests from `CLAUDE.md`: `cargo test --locked -p devdeck-terminal`, `cargo test --locked -p devdeck-persistence`, `cargo test --locked -p devdeck-core`. The package names are `devdeck-terminal` (`crates/terminal-engine`), `devdeck-persistence` (`crates/persistence`), `devdeck-core` (`crates/app-core`) and `devdeck-desktop` (`apps/desktop/src-tauri`), as declared in each `Cargo.toml`.
- Playwright has no `playwright.config` file in `apps/desktop`. `npm test` runs `playwright test` with Playwright's default discovery of `apps/desktop/tests/*.spec.ts`. CI runs it unchanged. Browser tests use mocked IPC and do not prove native behaviour.
- Playwright needs a Chromium browser. Install it with the Playwright tooling only with authorization. `UNVERIFIED` whether CI installs it, because the CI workflow has no browser-install step.

### Offline verifier unit tests

From `docs/development/verification/README.md`, run from the repository root:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s tools/devdeck_verify -p 'test_task_*.py'
```

### Harness unit tests

From `docs/development/autonomous-harness.md`, run from the repository root:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness
```

The harness canary (`python3 -m tools.devdeck_harness.canary`) calls a real authorized Codex session. Do not run it without authorization. See [RUNBOOK.md](RUNBOOK.md).

## Native verification (Fedora desktop only)

Browser tests and mocked IPC do not prove the WebView, PTY, systemd scope or D-Bus behaviour. The native scripts in `tools/devdeck_verify/` drive the production app on a Fedora desktop. Each script fails closed when a prerequisite is missing. Its result is BLOCKED, not PASS.

Common host requirements, from `docs/development/verification/README.md` and the feature notes:

- An X11 or XWayland `DISPLAY` with an EWMH window manager, and `xprop`.
- `tauri-driver` and `WebKitWebDriver`.
- An active systemd user manager (`systemctl --user`).
- The pinned Rust toolchain and Node/npm on `PATH`, with the frontend dependencies installed.

| Script | What it verifies | Source of the requirement |
| --- | --- | --- |
| `tools/devdeck_verify/task-010-native.sh` and `tools/devdeck_verify/task-010-native.py` | Native WebView calls, binary framing, shutdown with active work | `docs/development/terminal-foundation.md` (TASK-010) |
| `tools/devdeck_verify/task-012-native.py` | Terminal Workspace restart from History | `docs/development/terminal-workspace.md` |
| `tools/devdeck_verify/task-013-native.py` | Project discovery, PTY working directory, scope cleanup | `docs/development/projects.md` |
| `tools/devdeck_verify/task-014-native.py` | Git status view, unborn branch, newline filename | `docs/development/projects.md` |
| `tools/devdeck_verify/task-015-native.py` | Run profile output, literal arguments, cancellation | `docs/development/run-profiles.md` |
| `tools/devdeck_verify/task-018-native.py` | AI CLI launch with disposable fixtures | `docs/development/interactive-ai-clis.md` |
| `tools/devdeck_verify/task-020-native.py` | Headless runner through the WebView with a synthetic Codex | `docs/development/headless-runner.md` |
| `tools/devdeck_verify/task-021-native.py` | Scheduled task controls with a synthetic provider | `docs/development/headless-runner.md` |
| `tools/devdeck_verify/task-024-native.py` | Whole-application journeys, load, shutdown, accessibility, trust, recovery | `docs/development/verification/README.md` |
| `tools/devdeck_verify/task-023-live.py` | Live Codex smoke (real provider, consumes provider quota) | `docs/development/provider-evidence/README.md` |

`task-024-native.py all` runs the whole-application set and writes `docs/development/verification/TASK-024-results.md`. Only `all` writes that file. Sub-commands (`journeys`, `load`, `shutdown`, `a11y`, `trust`, `recovery`) are for debugging. Run it as shown in `docs/development/verification/README.md`:

```sh
cd <repo root>
PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-024-native.py all
```

The script exits 0 only when every record is PASS.

The task-specific native scripts are listed in the table above. Run each one from the repository root with `python3` (Python scripts) or `bash` (`tools/devdeck_verify/task-010-native.sh`). The exact invocation style of each script is `UNVERIFIED` beyond the lines quoted in the feature notes, so read the script's header before running it.

`tools/devdeck_verify/task-023-live.py` calls the real Codex service. It needs provider credentials and spends provider quota. It is supervisor-run only.

### Packaging gate (RPM)

`tools/devdeck_verify/task-026.py` builds the RPM and checks metadata, launcher, icon, file list and dependencies without installing or launching DevDeck. It runs:

```sh
npm ci --offline
npm run tauri -- build --bundles rpm -- --locked
```

inside a scratch checkout, with Cargo offline. On success the RPM and `<rpm>.sha256` are written to `$CARGO_TARGET_DIR/release/bundle/rpm/` (or `target/release/bundle/rpm/`). Check them with `sha256sum --check <filename>.rpm.sha256` from that directory. The RPM tools (`rpm`, `rpm2cpio`, `cpio`, `readelf`, `sha256sum`, `desktop-file-validate`) are required. Source: [rpm-candidate.md](rpm-candidate.md).

### Offline gates versus host gates

| Gate | Runs without a display or desktop | Command |
| --- | --- | --- |
| Frontend build and Playwright | Yes, Node and Chromium only | `npm run build`, `npm test` in `apps/desktop` |
| Rust format, Clippy, tests | Yes, with the Fedora native packages | the Rust commands above |
| Offline verifier tests | Yes | `python3 -B -m unittest discover -s tools/devdeck_verify -p 'test_task_*.py'` |
| Native verifiers | No | the scripts above, on a Fedora desktop |

## Repository layout

Verified against the working tree.

| Path | Responsibility |
| --- | --- |
| `apps/desktop/src/` | React views (`apps/desktop/src/main.tsx`, `apps/desktop/src/shell.tsx`, `apps/desktop/src/Projects.tsx`, `apps/desktop/src/Focus.tsx`, `apps/desktop/src/TerminalView.tsx`, `apps/desktop/src/HeadlessRuns.tsx`, `apps/desktop/src/RunProfiles.tsx`), typed IPC wrapper (`apps/desktop/src/terminal-api.ts`), styles (`apps/desktop/src/styles.css`) |
| `apps/desktop/src-tauri/` | Tauri host (`apps/desktop/src-tauri/src/main.rs`, `apps/desktop/src-tauri/src/ipc_tests.rs`, `apps/desktop/src-tauri/src/log_sink.rs`), capabilities (`apps/desktop/src-tauri/capabilities/main.json`), permissions, `apps/desktop/src-tauri/tauri.conf.json`, RPM metadata (`apps/desktop/src-tauri/rpm/about.txt`) |
| `apps/desktop/tests/` | Playwright specs (`apps/desktop/tests/shell.spec.ts`, `apps/desktop/tests/media.spec.ts`, `apps/desktop/tests/terminal-api.spec.ts`, `apps/desktop/tests/task-025-ui.spec.ts`, `apps/desktop/tests/task-025-headless.spec.ts`, `apps/desktop/tests/build.spec.ts`) and `apps/desktop/tests/task-010-native.ts` |
| `crates/app-core/` | Backend workflow and lifecycle: projects, Git inspection, run profiles, focus, media, AI CLI discovery, headless runner (`crates/app-core/src/headless/`) and integration tests in `crates/app-core/tests/` |
| `crates/terminal-engine/` | PTY ownership, I/O and session lifecycle, process scopes |
| `crates/persistence/` | SQLx SQLite store, migrations in `crates/persistence/migrations/` (`0001` to `0010`), recovery and persistence tests in `crates/persistence/tests/` |
| `tools/devdeck_verify/` | Native and offline verifiers for each task |
| `tools/devdeck_harness/` | Autonomous development runner (not shipped in the product): `tools/devdeck_harness/coordinator.py`, `tools/devdeck_harness/gates.py`, `tools/devdeck_harness/canary.py`, `tools/devdeck_harness/test_harness.py` |
| `docs/` | Plan, development notes, acceptance lists, release notes, user guide |
| `.github/workflows/ci.yml` | The CI job described above |

The crate dependency direction is in `AGENTS.md` §7. Inspect the manifests before adding a dependency edge.

## Conventions

- Format before committing: `cargo fmt --all`. CI checks it with `cargo fmt --all -- --check`.
- Clippy warnings are errors (`-D warnings`).
- Do not weaken a gate or an assertion to make a check pass. See `AGENTS.md` §11.
- New schema changes go in a new numbered file in `crates/persistence/migrations/`. Do not edit an applied migration. See `AGENTS.md` §10.
- Raw terminal output, prompts and credentials stay out of SQLite. See `AGENTS.md` §10.
