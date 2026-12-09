# DevDeck

DevDeck is a local-first developer command center for Fedora Linux. It brings terminals, registered projects, read-only Git status, run profiles, a focus timer, now-playing information, interactive AI CLIs and reviewed headless runs into one desktop app built with Tauri 2, Rust, React and TypeScript. Your data stays on your machine, and DevDeck never commits or pushes to Git.

Status: release candidate `0.1.0` for Fedora 45 x86_64. The release verdict is not issued yet. See [TRACEABILITY.md](docs/development/TRACEABILITY.md) for the requirement-to-evidence matrix and its gaps.

## Quick start

For users, the packaged app is installed from a local RPM. The install, first launch and removal steps are in the [user guide](docs/user/GUIDE.md).

For developers, from the repository root on Fedora 45 with the prerequisites from [DEVELOPING.md](docs/development/DEVELOPING.md):

```sh
cd apps/desktop && npm ci && npm run build && npm test && cd ../..
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked -p devdeck-desktop --features custom-protocol
```

These are the commands from `.github/workflows/ci.yml`.

## Documentation

- [User guide](docs/user/GUIDE.md): install, first launch, every feature, data location and removal.
- [Developing DevDeck](docs/development/DEVELOPING.md): toolchain, build, test, native verification and repository layout.
- [Harness runbook](docs/development/RUNBOOK.md): operating the autonomous development runner, incident recovery and provider failure handling.
- [Requirement traceability](docs/development/TRACEABILITY.md): R0 to R9 mapped to tasks, tests and evidence, with gaps.
- [Release notes](docs/release/RELEASE_NOTES.md): known limitations, owner-accepted risks and open backlog items.
- [Master plan](docs/MASTER_PLAN.md): approved release scope, requirements and task graph.
- [Product plan](docs/PLAN.md) and [development notes](docs/development/).
- [AGENTS.md](AGENTS.md): repository rules for contributors and AI agents.

## Repository layout

| Path | Responsibility |
| --- | --- |
| `apps/desktop/src/` | React views and typed IPC wrapper |
| `apps/desktop/src-tauri/` | Tauri host, commands and capabilities |
| `crates/app-core/` | Backend workflow and lifecycle coordination |
| `crates/terminal-engine/` | PTY ownership, I/O and session lifecycle |
| `crates/persistence/` | SQLite queries, migrations and recovery |
| `tools/devdeck_verify/` | Native and offline verifiers |
| `tools/devdeck_harness/` | Development runner (not part of the product) |
| `docs/` | Plan, development notes, release notes and user guide |

## License

The repository has no distribution licence yet. The local RPM uses the placeholder `LicenseRef-All-Rights-Reserved`. The owner has not decided the licence (BL-061).
