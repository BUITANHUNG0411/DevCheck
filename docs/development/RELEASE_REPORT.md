# DevDeck 0.1.0 release report

Date of this verdict run: 2026-12-10. Host: Fedora Linux 45 (KDE Plasma Desktop Edition), KDE Plasma Wayland session, used as the recorded Fedora machine (not a separate VM); native WebDriver checks (G10) run on the host display; clean-install checks (G12) run in disposable rootless podman Fedora 45 containers.

## Verdict

**PARTIAL/BLOCKED** — not release ready.

Gates G1–G12 pass at the final revision. The RPM and its checksum are verified (A3). Gate G13 (live provider) is BLOCKED, and several requirements still lack complete evidence (A4). See [Missing items](#missing-items).

TASK-029 is **prepared, not executed**: no tag, no publish, no merge to `main`. The owner decides those steps (see the morning summary on `devdeck/executive-review`).

## Release revision (A1)

| Item | Value |
| --- | --- |
| Code revision | `d9e1b40` (`fix: final hardening — BL-077 patch header checks, BL-059 plugin ELF check`) |
| Branch | `devdeck/runner` |
| Working tree at revision | Clean; a clean clone of the branch was used for every gate |
| Later commits | Documentation only (this report, TRACEABILITY, BACKLOG). They change no code, so the gate results above apply to the shipped code |

## Gate results (A2)

Run once on a fresh clone of `d9e1b40`. G1–G9 and G11–G12 pass directly. G10 passed on its second full run, after its first run had one failing check (see note). G13 is BLOCKED; none is waived.

| Gate | Command | Result | Evidence |
| --- | --- | --- | --- |
| G1 | `cargo fmt --all -- --check` | PASS | Formatting clean |
| G2 | `cargo clippy --locked --offline --workspace --all-targets -- -D warnings` | PASS | No clippy warnings |
| G3 | `cargo test --locked --offline --workspace` | PASS | 297 passed, 0 failed |
| G3 | `cargo test -p devdeck-desktop` | PASS | 18 passed |
| G4 | `npm ci --offline` | PASS | Dependency install clean |
| G5 | `npm run build` | PASS | Build succeeded |
| G6 | `npm test` | PASS | Playwright, 55 passed |
| G7 | `python3 -m unittest discover -s tools/devdeck_harness` | PASS | `OK` |
| G8 | Verifier unit tests (`test_task_*.py`) | PASS | 101 tests |
| G9 | `tools/devdeck_verify/task-025-deps.py --check` | PASS | 516 crates, 139 npm packages, all licensed |
| G10 | `tools/devdeck_verify/task-024-native.py all` | PASS on rerun | Second full run: 69 PASS records, 0 leftover processes or scopes. **First run:** one FAIL, R7 `task-018-native.py` ("Terminal did not render 'ANSWER=<deny-native> ENV=<synthetic-native-environment>'"). Two isolated reruns of `task-018-native.py` passed, and the full rerun passed. Classified as a flaky timing failure, not fixed; logged as BL-097 |
| G11 | `task-027-clean.py build` (fresh state directory) | PASS | RPM built at `d9e1b40` through the TASK-026 pipeline. An earlier G11 run had reused an RPM from an older build, so it was discarded and the build was repeated in an empty state directory |
| G12 | `task-027-clean.py verify` (fresh state directory) | PASS | A1–A6 PASS in rootless Fedora 45 containers: clean install, upgrade 0.0.9 → 0.1.0 with seeded data (schema 9 → 10), removal keeps user data, no process or scope left after quit (including a SIGHUP-immune child) |
| G13 | Live provider check (Codex; AGY optional) | BLOCKED | No live provider available: the TASK-023 live Codex smoke ended in invalidStream and no Codex credit is available (BL-069); AGY in v1 is an owner decision (BL-070). Evidence: `docs/development/provider-evidence/` |

Note on G10 — the flake. The failing check drives a real terminal and waits for rendered text. The three other runs of that check passed, so the cause is most likely a timing margin in the check, not in the product. It is not waived: BL-097 tracks it, and the next native run must pass again.

## Artifact and checksum (A3)

| Item | Value |
| --- | --- |
| Artifact | `DevDeck-0.1.0-1.fc45.x86_64.rpm` |
| Package name | `dev-deck` |
| SHA-256 (built at `d9e1b40`, verified in G12 A5) | `112b72569a1d16ee4ef8ca5841cdd30e3dad078f362aaec3bfc54eef3c6a0a9b` |
| A3 | PASS — the installed RPM's SHA-256 in G12 equals the recorded build checksum |

The earlier checksum `4f562d1c…` belonged to the pre-BL-042 build at `5328f546` and is superseded.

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
| R7 | Interactive AI CLIs | **INCOMPLETE** — live Codex and AGY verification is UNVERIFIED; G10 R7 check flaky (BL-097) |
| R8 | In-app orchestration | Complete evidence (residual clean-tree race BL-067 is an owner-accepted risk) |
| R9 | Release | **INCOMPLETE** — gate G13 BLOCKED; BL-061 licence/homepage placeholders; TASK-029 prepared, owner decisions pending |

## Missing items

1. **R7 — live Codex and AGY verification `UNVERIFIED`.** BL-069: the live Codex smoke ended in `invalidStream`, no Codex credit confirmed. BL-070: AGY in v1 is an owner decision.
2. **BL-061 — RPM licence and homepage placeholders.** `LicenseRef-All-Rights-Reserved` and a `file://` URL are used pending the owner.
3. **BL-066 — Git LFS support** is an owner decision.
4. **BL-097 — flaky R7 native check** (see G10). Must pass on the next native run.
5. **R0 — HARNESS commit traceability `UNVERIFIED`.**
6. **R1 — Rust 1.92 compatibility `UNVERIFIED`.**

BL-042 is closed and no longer blocks release.

Owner-accepted risks and open BACKLOG items: `docs/release/RELEASE_NOTES.md`. Traceability: `docs/development/TRACEABILITY.md`.

## Handover / tag plan (prepared, not executed)

Proposed actions are prepared for the owner only. **None have been executed** — no tag, publish, merge to main or release push has been done.

- Owner decides BL-061 (licence, homepage), BL-066 (LFS), BL-069/BL-070 (live Codex, AGY in v1). Then re-run the release gates at the revision that is finally tagged, because the checksum changes with the revision.
- Propose an annotated tag `v0.1.0` on that revision.
- Publish the RPM with its `.sha256` file.
- Merge `devdeck/runner` into `main`.
