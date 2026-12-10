# DevDeck 0.1.0 release report

Date of this verdict run: 2026-12-10. Host: Fedora Linux 45 (KDE Plasma Desktop Edition), KDE Plasma Wayland session, used as the recorded Fedora machine (not a separate VM); native WebDriver checks (G10) run on the host display; clean-install checks (G12) run in disposable rootless podman Fedora 45 containers.

## Verdict

**RELEASED as v0.1.0 with known limitations** (owner decisions 2026-12-10).

Gates G1–G12 pass in one run at the final code revision `2e6f118`. The RPM and its checksum are verified (A3). Gate G13 (live provider) is accepted by the owner as a known limitation: Codex ships marked UNVERIFIED (BL-069) and AGY is not in v1 (BL-070). R0 and R1 keep `UNVERIFIED` items (see [Missing items](#missing-items)).

The owner authorized tag, publish and merge to `main` on 2026-12-10 after the BL-097 fix and a passing full gate.

## Release revision (A1)

| Item | Value |
| --- | --- |
| Code revision | `2e6f118` (`fix(desktop): accept terminal input while a session is starting (BL-097)`) |
| Branch | `devdeck/runner` |
| Working tree at revision | Clean; a clean clone of the branch was used for every gate |
| Later commits | Documentation only (this report, TRACEABILITY, BACKLOG). They change no code, so the gate results above apply to the shipped code |

## Gate results (A2)

Run once on a fresh clone of `2e6f118`. G1–G12 pass in that single run. G13 is accepted by the owner as a known limitation; no other gate is waived.

| Gate | Command | Result | Evidence |
| --- | --- | --- | --- |
| G1 | `cargo fmt --all -- --check` | PASS | Formatting clean |
| G2 | `cargo clippy --locked --offline --workspace --all-targets -- -D warnings` | PASS | No clippy warnings |
| G3 | `cargo test --locked --offline --workspace` | PASS | 298 passed, 0 failed |
| G3 | `cargo test -p devdeck-desktop` | PASS | 18 passed |
| G4 | `npm ci --offline` | PASS | Dependency install clean |
| G5 | `npm run build` | PASS | Build succeeded |
| G6 | `npm test` | PASS | Playwright, 56 passed |
| G7 | `python3 -m unittest discover -s tools/devdeck_harness` | PASS | `OK` |
| G8 | Verifier unit tests (`test_task_*.py`) | PASS | 101 tests |
| G9 | `tools/devdeck_verify/task-025-deps.py --check` | PASS | 516 crates, 139 npm packages, all licensed |
| G10 | `tools/devdeck_verify/task-024-native.py all` | PASS | 69 PASS records in one run, 0 leftover processes or scopes. The earlier R7 `task-018` flake (BL-097) was a product bug, fixed at `2e6f118` |
| G11 | `task-027-clean.py build` (fresh state directory) | PASS | RPM built at `2e6f118` through the TASK-026 pipeline in an empty state directory |
| G12 | `task-027-clean.py verify` (fresh state directory) | PASS | A1–A6 PASS in rootless Fedora 45 containers: clean install, upgrade 0.0.9 → 0.1.0 with seeded data (schema 9 → 10), removal keeps user data, no process or scope left after quit (including a SIGHUP-immune child) |
| G13 | Live provider check (Codex; AGY optional) | ACCEPTED LIMITATION (owner) | No Codex credit for a live smoke: Codex ships UNVERIFIED (BL-069). AGY is not in v1 (BL-070). Evidence: `docs/development/provider-evidence/` |

Note on G10 — BL-097. The R7 check failed in 2 of 5 full runs before the fix, and in 15 of 15 isolated runs at `c576340`. Cause: the terminal view dropped keystrokes while the session still showed `starting` (until the 700 ms list poll), so a CLI that prompts at once lost its first answer. Removing the AGY launch (`c576340`) made the Codex terminal the first one opened, which made the failure deterministic. The input method (fcitx5) was tested and ruled out: still 3/3 FAIL with it disabled for the test process. Fixed at `2e6f118` (input accepted from `starting`), Playwright regression test, fresh Opus review ACCEPT; native 3/3 isolated and 69/69 full.

## Artifact and checksum (A3)

| Item | Value |
| --- | --- |
| Artifact | `DevDeck-0.1.0-1.fc45.x86_64.rpm` |
| Package name | `dev-deck` |
| SHA-256 (built at `2e6f118`, verified in G12 A5) | `474cb798409181345bdf8dfaf959548137573fc9b62a4c803e4e8db45d59f185` |
| A3 | PASS — the installed RPM's SHA-256 in G12 equals the recorded build checksum |

Earlier checksums (`4f562d1c…` at `5328f546`, `112b7256…` at `d9e1b40`) are superseded.

## Requirement evidence (R0–R9) (A4)

Full per-requirement detail is in `docs/development/TRACEABILITY.md`.

| Req | Requirement | Status |
| --- | --- | --- |
| R0 | Development harness | **PARTIAL** — HARNESS-001..004 commit traceability `UNVERIFIED` (no commit subject carries the ID; evidence is the register and the runner journal outside the repository) |
| R1 | Foundation | **PARTIAL** — Rust 1.92 minimum-version compatibility `UNVERIFIED` (docs/development/build-baseline.md); all other R1 evidence complete |
| R2 | Application shell | Complete evidence |
| R3 | Terminal workspace | Complete evidence — BL-042 (owned cgroup handle) closed at `50f6b4f`; follow-ups in BL-092 |
| R4 | Projects, Git, environment and builds | Complete evidence for the release scope — BL-042 closed (run-profile scopes included); BL-035, BL-041, BL-049, BL-058 partly deferred with reasons (BACKLOG) |
| R5 | Focus | Complete evidence (Focus journey in TASK-024 native results; BL-044 DST edge deferred by owner) |
| R6 | Music (now playing) | Complete evidence (one real-player session recorded) |
| R7 | Interactive AI CLIs | **INCOMPLETE** — live Codex UNVERIFIED (owner: ships marked UNVERIFIED); AGY not in v1; BL-097 fixed |
| R8 | In-app orchestration | Complete evidence (residual clean-tree race BL-067 is an owner-accepted risk) |
| R9 | Release | Complete for v0.1.0 — G13 accepted limitation; BL-061 closed (MIT, public homepage); tag, publish and merge authorized by the owner |

## Missing items

1. **R7 — live Codex `UNVERIFIED`** (BL-069), shipped marked UNVERIFIED by owner decision. AGY is not in v1 (BL-070).
2. **R0 — HARNESS commit traceability `UNVERIFIED`.**
3. **R1 — Rust 1.92 compatibility `UNVERIFIED`.**

Closed for this release: BL-042, BL-061 (MIT), BL-066 (no LFS in v1, known limitation), BL-097.

Owner-accepted risks and open BACKLOG items: `docs/release/RELEASE_NOTES.md`. Traceability: `docs/development/TRACEABILITY.md`.

## Release actions (owner-authorized 2026-12-10)

- Annotated tag `v0.1.0` on the commit that adds this report; its code is identical to the gated revision `2e6f118` (documentation-only difference; the RPM packages no repository docs).
- GitHub release `v0.1.0` with `DevDeck-0.1.0-1.fc45.x86_64.rpm` and its `.sha256` file.
- `devdeck/runner` merged into `main`.
