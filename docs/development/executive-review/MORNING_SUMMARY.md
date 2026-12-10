# Morning summary — 2026-12-10

Code revision: `d9e1b40` on `devdeck/runner`. Release report: `6a049b3` (docs only, same branch).
Release verdict: **PARTIAL/BLOCKED — not release ready** (gate G13 blocked; see decisions).

## 1. DONE (accepted, integrated, pushed)

| Item | Commit | Notes |
| --- | --- | --- |
| BL-042 owned cgroup handles for terminal scopes | `50f6b4f` | Also closes BL-038, 039, 040, 050. Follow-up BL-092 |
| BL-090 cancel an in-flight headless prepare on shutdown | `db31bf9` | Follow-up BL-093 |
| BL-037 Git preflight deadline (BL-033 closed as already fixed) | `295d360` | |
| Verifier hardening (BL-060, 072, 076, 089, 091) | `a320231` | Found that the clean-install verifier closed DevDeck by killing the WebDriver session, so earlier A4 evidence only proved PTY hangup. Fixed; container A1–A6 PASS. Remainders BL-094 |
| BL-087 Codex stream outcome classification | `567d5a9` | |
| UI correctness: BL-088, BL-081, BL-080 | `2679d99` | Opus ACCEPT. Playwright 55 ×3 PASS |
| Final hardening: BL-077 (patch header checks), BL-059 (RPM plugin ELF check) | `d9e1b40` | Opus ACCEPT. Follow-ups BL-096 |
| TASK-029 release report, prepared | `6a049b3` | Not executed (see §3) |

Every accepted package had an independent Opus review (ACCEPT) and the full gate set PASS.

## 2. Final release gate at `d9e1b40` (run once on a clean clone)

| Gate | Result |
| --- | --- |
| G1 fmt, G2 clippy `-D warnings` | PASS |
| G3 workspace tests (297), desktop tests (18) | PASS |
| G4 npm ci, G5 build, G6 Playwright (55) | PASS |
| G7 harness, G8 verifier unit (101), G9 dependency licences (516 crates, 139 npm) | PASS |
| G10 native `task-024 all` (69) | **PASS on second full run.** First run had one flaky R7 check (`task-018`). Isolated reruns PASS; logged as BL-097 |
| G11 RPM build, G12 clean install / upgrade / removal (A1–A6) | PASS, from a fresh build at `d9e1b40` |
| G13 live provider (Codex / AGY) | **BLOCKED** (no Codex credit; AGY is an owner decision) |

RPM SHA-256 at `d9e1b40`: `112b72569a1d16ee4ef8ca5841cdd30e3dad078f362aaec3bfc54eef3c6a0a9b`.

Note: an earlier G11 run reused an RPM from an older build. I found it, discarded it, and rebuilt in an empty state directory. Only the rebuilt RPM is reported.

## 3. BLOCKED / not done

- **G13 / BL-069 — live Codex unverified.** The live smoke ended in `invalidStream` and no Codex credit is available. Release blocker until done or the owner accepts "unverified".
- **BL-070 — AGY unverified.** Headless AGY is disabled by design; the interactive PTY smoke is not automated.
- **BL-097 — flaky native check** (R7 `task-018`, once in four runs). Must pass on the next native run.
- **TASK-029 tag and publish** — prepared only, nothing executed (no tag, no publish, no merge to `main`).
- **Not done, left open in BACKLOG** (not release-blocking, deferred with reasons): BL-062, 067, 071, 075, 078, 079, 082–086, 092–096. BL-047 needs a Fedora WebView session that this environment does not have.
- **R0 and R1 `UNVERIFIED`:** harness commit traceability, and Rust 1.92 compatibility.

## 4. Decisions waiting for you (with recommendation)

| # | Decision | Recommendation |
| --- | --- | --- |
| BL-061 | RPM licence and homepage are placeholders (`LicenseRef-All-Rights-Reserved`, `file://` URL) | Set the homepage to the public repository URL now. For the licence: choose an open-source licence (MIT or Apache-2.0) if the repository is meant to be public and reusable; keep "All rights reserved" only if you want no reuse rights. I have not chosen one for you. |
| BL-066 | Git LFS-tracked paths can never be applied (any `filter` attribute is refused) | Do not support LFS in v1. Document it as a known limitation in the release notes. This is the safer option and needs no new code. |
| BL-069 | Codex live smoke not verified | Ship v0.1.0 only with Codex labelled **unverified / experimental** in the release notes, unless you can fund or wait for a live smoke. Do not claim Codex support yet. |
| BL-070 | AGY in v1 | Leave AGY out of v1. It is disabled headless and its interactive smoke is not automated, so the release would claim something unverified. |
| TAG / PUBLISH | Tag `v0.1.0`, publish RPM and `.sha256`, merge `devdeck/runner` into `main` | **Not yet.** Order: (1) decide BL-061, 066, 069, 070; (2) re-run the gates at the final revision, because the checksum changes with any code change; (3) then an annotated tag on that revision; (4) publish RPM + checksum; (5) merge to `main` after your review. |

## 5. Coder trial verdict (DeepSeek via opencode vs Haiku)

Data from the observer log `~/.local/state/devdeck/trial-nemotron.md`, 67 coder calls.

- **Speed:** median 17 s per successful call; mean 30 s. Fast, when it works.
- **Success rate:** 41 succeeded, 23 failed, 3 not counted (my own brief was wrong). About 64% usable.
- **Quality vs Haiku:** on precise, small briefs DeepSeek applied edits cleanly. Its compile errors were small (borrow, move, trait) and one repair round fixed them. Its blind spot is behaviour that needs a test run: it wrote a vacuous UI test that still passed with the fix reverted, and a verifier fix that its own tests did not cover. Haiku was needed for those, three times. Haiku also handled the final-hardening and UI test work.
- **Cost:** paid per token. The account ran out of balance (`insufficient_balance`) at call 67. I did not top it up. Spend in USD was not measured.
- **Other problems:** on the last call it ran shell commands despite an edit-only brief.
- **Verdict:** usable as a cheap coder for small, fully specified single-file edits with a mechanical check. Not reliable for work that needs running tests to find the bug, and it needs a funded balance. **Recommended default: Haiku** for coding with tests, DeepSeek only for small edits. No top-up until you decide.

## 6. What I need from you

1. Decisions in §4 (BL-061, BL-066, BL-069, BL-070), or "go with the recommendations".
2. Whether to tag and publish v0.1.0 after those, or wait.
3. Whether to fund the beeknoee balance for DeepSeek. My recommendation: no for now.

Nothing was pushed to `main`, tagged, or published. Pushes this session went to `devdeck/runner` and `devdeck/executive-review` only.
