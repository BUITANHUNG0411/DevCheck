# DevDeck 0.1.0 release report

Date of this verdict run: 2026-12-10. Host: Fedora Linux 45 (KDE Plasma Desktop Edition), KDE Plasma Wayland session, used as the recorded Fedora machine (not a separate VM); native WebDriver checks (G10) run on the host display; clean-install checks (G12) run in disposable rootless podman Fedora 45 containers.

## Verdict

**PARTIAL/BLOCKED** — not release ready.

Gates G1–G12 passed and the release artifact and its checksum are verified (A3). Gate G13 (live provider) is BLOCKED, and several requirements do not have complete evidence (A4). See [Missing items](#missing-items).

## Release revision (A1)

| Item | Value |
| --- | --- |
| Revision | `5328f546a8b757af9d2112b4392c2eb802124498` |
| Branch | `devdeck/runner` |
| Working tree at revision | Clean (0 changes) |

## Gate results (A2)

All gates ran at the release revision. G1–G12 are PASS; G13 is BLOCKED; none is waived.

| Gate | Command | Result | Evidence |
| --- | --- | --- | --- |
| G1 | `cargo fmt --all -- --check` | PASS | Formatting clean |
| G2 | `cargo clippy --locked --offline --workspace --all-targets -- -D warnings` | PASS | No clippy warnings |
| G3 | `cargo test --locked --offline --workspace` | PASS | 275 passed, 0 failed |
| G3 | `cargo test -p devdeck-desktop` | PASS | 18 passed |
| G4 | `npm ci` | PASS | Dependency install clean |
| G5 | `npm run build` | PASS | Build succeeded |
| G6 | `npm test` | PASS | Playwright, 50 passed, real browser discovery |
| G7 | `python3 -m unittest discover -s tools/devdeck_harness` | PASS | Harness unit tests |
| G8 | Verifier unit tests | PASS | Verifier unit tests |
| G9 | `tools/devdeck_verify/task-025-deps.py --check` | PASS | 516 crates, 139 npm packages, all licensed (tool output: `TASK-025 DEPS PASS: 516 crates, 139 npm packages listed`) |
| G10 | `tools/devdeck_verify/task-024-native.py all` | PASS | 69 PASS records; 8 live terminals, 2 workers, 20 create/stop cycles with no leftover process or scope; close within 5 s shutdown bound; keyboard/focus/dialog and WCAG 2.2 AA checks (`docs/development/verification/TASK-024-results.md`); 0 leftover processes and scopes afterwards |
| G11 | `npm run tauri build --bundles rpm` via `tools/devdeck_verify/task-027-clean.py build` | PASS | RPM build |
| G12 | `tools/devdeck_verify/task-027-clean.py verify` | PASS | Clean install, upgrade 0.0.9 -> 0.1.0 with seeded data, removal keeping user data, no leftover process or scope, in disposable rootless Fedora 45 containers (`docs/development/verification/TASK-027-results.md`) |
| G13 | Live provider check (Codex; AGY optional) | BLOCKED | No live provider available: the TASK-023 live Codex smoke ended in invalidStream and no Codex credit is available (BL-069); AGY in v1 is an owner decision (BL-070). Evidence: docs/development/provider-evidence/ |

## Artifact and checksum (A3)

| Item | Value |
| --- | --- |
| Artifact | `DevDeck-0.1.0-1.fc45.x86_64.rpm` |
| Package name | `dev-deck` |
| Recorded SHA-256 | `4f562d1c2abdfd8b9d2afb070fc1a7bf5ce53755143dc5a3e714aaf76e212257` |
| Built at | Release revision `5328f546` |
| A3 | PASS — the installed RPM's SHA-256 in G12 equals the recorded checksum |

## Requirement evidence (R0–R9) (A4)

Full per-requirement detail is in `docs/development/TRACEABILITY.md`.

| Req | Requirement | Status |
| --- | --- | --- |
| R0 | Development harness | **PARTIAL** — HARNESS-001..004 commit traceability `UNVERIFIED` (no commit subject carries the ID; evidence is the register and the runner journal outside the repository) |
| R1 | Foundation | **PARTIAL** — Rust 1.92 minimum-version compatibility `UNVERIFIED` (docs/development/build-baseline.md); all other R1 evidence complete |
| R2 | Application shell | Complete evidence |
| R3 | Terminal workspace | **INCOMPLETE** — BL-042 (owned cgroup handle for terminal scopes) required before release, in progress |
| R4 | Projects, Git, environment and builds | **INCOMPLETE** — BL-042 also covers run-profile scopes; BL-035, BL-041, BL-049, BL-058 partly deferred with reasons (BACKLOG) |
| R5 | Focus | Complete evidence (Focus journey in TASK-024 native results; BL-044 DST edge deferred by owner) |
| R6 | Music (now playing) | Complete evidence (one real-player session recorded) |
| R7 | Interactive AI CLIs | **INCOMPLETE** — live Codex and AGY verification is UNVERIFIED |
| R8 | In-app orchestration | Complete evidence (residual clean-tree race BL-067 is an owner-accepted risk) |
| R9 | Release | **INCOMPLETE** — gate G13 BLOCKED; BL-042 in progress; BL-061 licence/homepage placeholders |

## Missing items

1. **R7 — live Codex and AGY verification `UNVERIFIED`.** BL-069: the live Codex smoke ended in `invalidStream`, no Codex credit confirmed. BL-070: AGY in v1 is an owner decision.
2. **BL-042 — process-lifecycle hardening** (owned cgroup handle) is required before release and is in progress (`docs/development/acceptance/BL-042.md`).
3. **BL-061 — RPM licence and homepage placeholders.** `LicenseRef-All-Rights-Reserved` and a `file://` URL are used pending the owner.
4. **BL-066 — Git LFS support** is an owner decision.
5. **R0 — HARNESS commit traceability `UNVERIFIED`.**
6. **R1 — Rust 1.92 compatibility `UNVERIFIED`.**

Owner-accepted risks and open BACKLOG items: `docs/release/RELEASE_NOTES.md`. Traceability: `docs/development/TRACEABILITY.md`.

## Handover / tag plan (prepared, not executed)

Proposed actions are prepared for the owner only. **None have been executed** — no tag, publish, merge to main or release push has been done.

- Once the missing items above are resolved, propose an annotated tag `v0.1.0` on the final release revision.
- Publish the RPM with its `.sha256` file.
- Merge `devdeck/runner` into `main`.

After BL-042 lands, the gates and this report must be re-run at the new revision; the checksum will change.