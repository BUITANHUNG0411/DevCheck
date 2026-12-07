# DevDeck build baseline

TASK-006 is based on `c1e063b8e3b17acc385f017a366c4098f5195308`.

[rust-toolchain.toml](../../rust-toolchain.toml) pins Rust 1.100.1, including rustfmt and Clippy. All four workspace packages declare that same compiler floor. The foundation audit identified Rust 1.92 as a requirement of the locked Tauri version. Rust 1.92 compatibility for the full locked workspace is still unverified, so the declared floor uses the pinned compiler. The desktop uses Node 22.14.0 from [`.node-version`](../../apps/desktop/.node-version). Both dependency lockfiles are retained.

## Checks on Fedora 45 x86_64

Use the pinned Rust and Node versions. The [CI workflow](../../.github/workflows/ci.yml) includes the Fedora packages for the compiler, linker, GTK 3 and WebKitGTK 4.1 development headers, and Tauri's other native dependencies. From the repository root on an environment with those prerequisites:

```sh
(cd apps/desktop && npm ci && npm run build && npm test)
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked -p devdeck-desktop --features custom-protocol
```

The frontend build creates `apps/desktop/dist`, which the `custom-protocol` desktop build embeds. The Playwright baseline test builds in memory and checks that the generated HTML loads the stylesheet that sizes the xterm container. The test runs with Node alone. CI reports installation, frontend build, Playwright, formatting, lint, Rust tests, and native build as individual steps. TASK-010 covers native WebView launch and IPC. Browser journey and RPM checks are later release gates.

## Local verification

| Command | Observed result |
| --- | --- |
| `cargo fmt --all` and `cargo fmt --all -- --check` | Both exited 0 with the approved Rust 1.100.1 toolchain. |
| `cargo metadata --locked --offline --no-deps --format-version 1` | Exit 0. All four workspace packages report Rust 1.100.1 and edition 2024. |
| `cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings` | Exit 101 before compilation. The local Cargo registry index and cache are unavailable. The first missing package is `anyhow`. |
| `cargo test --locked --offline --jobs 2 -- --test-threads=1` | Exit 101 on the same missing package. The coordinator runs the backend lint and test gates with its offline cache. |
| `cargo clippy --locked --offline --workspace --all-targets -- -D warnings`, `cargo test --locked --offline --workspace` | Both exited 101 on the same missing package. |
| `cargo build --locked --offline -p devdeck-desktop --features custom-protocol` | Exit 101 on the same missing package. Native compilation also needs the Fedora libraries below. |
| `pkg-config --print-errors --exists gtk+-3.0 webkit2gtk-4.1 javascriptcoregtk-4.1 libsoup-3.0` | Exit 1. All four native development packages were absent from the search path. |
| `npm ci --offline`, `npm run build -- --configLoader runner --outDir /tmp/devdeck-dist`, `npm test -- --output /tmp/devdeck-playwright --reporter=json` | Each exited 127 because npm is unavailable. Node and `apps/desktop/node_modules` are also absent from the worker. The coordinator runs the frontend build and Playwright with its approved toolchain and dependencies. |
| Local Python checks of the workflow, manifests, and CSS references | Exit 0. The workflow parses with the expected gates, all packages inherit the pinned Rust floor, the frontend manifest agrees with its lockfile, and the imported CSS sizes the terminal container. |
| `git diff --check` and a trailing-whitespace check of new files | Both exited 0. |

The previous coordinator run reported `Independent check exit 1` without the failing command or diagnostic output. A fresh coordinator run is needed to establish the offline gate result. The GitHub Actions run needs a hosted runner. The Rust 1.92 compatibility check needs that toolchain, a complete Cargo registry cache and the Fedora native prerequisites.
