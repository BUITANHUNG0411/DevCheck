# DevDeck — session handoff

Point-in-time note (2026-12-08 ~19:40 local, UTC+7); verify with `status`, `git status` and `systemctl --user status devdeck-development` before acting. Evidence beats this note.

## Layout
- Main worktree `DevCheck` on `devdeck/implementation` @ `b59807f`: holds the owner's uncommitted `apps/desktop/src-tauri/Cargo.toml` edit. Never commit or revert it.
- Runner worktree `../DevCheck-runner` on `devdeck/runner` @ `ad8e876`. Service `devdeck-development` is **stopped** (ended BLOCKED, no ready task). Do not restart until the strategy decision is made.
- Executive export worktree `../DevCheck-executive-review` on branch `devdeck/executive-review` (base `ad8e876`); export in `docs/development/executive-review/`. The repo is public by policy (`AGENTS.md` §17); branches are pushed to `origin`.
- Journal and attempts: `~/.local/state/devdeck/development/`. Supervisor scratch: `~/.local/state/devdeck/claude-wp/`.
- The runner applies the newest applicable `task-XXX-*/change.patch` to a new attempt; supervisor patches go in `task-XXX-supervisor-<ts>/`.
- Budget grant procedure: back up the journal (`journal-before-budget-grant-*.db`), set `attempts` 6 → 4 plus an event row in one transaction, `requeue`, restart the service.

## Update 2026-12-10 ~14:35 (supervises everything below) — CI disabled, session ended
- Owner: CI fix attempts stopped; no more pushes to DevCheck this session. The GitHub Actions workflow **"Build and test" is DISABLED** (`gh workflow disable`, state `disabled_manually`) so it stops sending failure emails. No run was in progress.
- **Re-enable it** (`gh workflow enable "Build and test" --repo BUITANHUNG0411/DevCheck`) only after the host-only test split: move tests that need a systemd user session / real PTY scope (e.g. `crates/app-core/tests/data_handling.rs:52`) out of the CI job, and track the CI-only flaky `headless_export_waits_for_a_slow_successful_exit_beyond_the_stop_timeout`. Both changes need owner approval (they change what CI checks).
- This entry is committed locally on `devdeck/executive-review` and **not pushed** (owner: no pushes). Push it at the next session's first checkpoint.

## Update 2026-12-10 ~14:30 (supervises everything below) — session closed
- Wrap-up: `~/.local/state/devdeck/claude-wp`, `host-gates`, `native-container`, `cargo-probe`, `t009-repro`, task caches in `~/.cache/devdeck-*` (kept `devdeck-npm` for offline `npm ci`) removed; ~98 GB freed. Evidence (logs, reviews, diffs, patches of uncommitted work clones, release RPM) archived in `~/.local/state/devdeck/archive-2026-12-10/` (29 MB). Journal and attempts in `~/.local/state/devdeck/development/` kept. Runner unit is transient and not loaded; stop marker kept.
- CI still red on `devdeck/runner` after four workflow fixes (`f94b8c3`, `023a0ac`, `12e2d4b`, `e6d521c`): remaining failures are a CI-only flaky headless export test and `data_handling.rs:52` (terminal exits before input in the container; passes on the host). Stopped there; `main` not moved to the CI commits; release tag unchanged.
- Next session: build the harness in a new repository from `docs/development/HARNESS_EXTRACTION_NOTES.md` (only when the owner says so). DevCheck stays the product.

## Update 2026-12-10 ~13:40 (supervises everything below) — v0.1.0 RELEASED; all tasks DONE
- BL-097 was a product bug, not a timing flake: `TerminalView` dropped keystrokes while a session showed `starting` (until the 700 ms poll). Deterministic after `c576340` removed the AGY launch. Owner's fcitx5 input-method hypothesis tested and ruled out (3/3 FAIL with IM off). Fix `2e6f118` + Playwright regression test (mutation-checked); Opus review ACCEPT; follow-up BL-100 (Low).
- Gates G1-G12 PASS in one run at `2e6f118` (native 69/69). Tag `v0.1.0` -> `a309233` (docs-only over `2e6f118`); `main` fast-forwarded to `a309233`; GitHub release https://github.com/BUITANHUNG0411/DevCheck/releases/tag/v0.1.0 with RPM sha256 `474cb798409181345bdf8dfaf959548137573fc9b62a4c803e4e8db45d59f185` (download re-verified). Journal TASK-029 DONE.
- Next: open BACKLOG items only (none release-blocking). Codex live smoke (BL-069) when credits return.

## Update 2026-12-10 05:50 (supervises everything below) — backlog run in progress
- Integrated on `devdeck/runner` since 04:30: BL-042 owned cgroup handle (`50f6b4f`; closes BL-038/039/040/050), BL-090 cancel prepare on shutdown (`db31bf9`), BL-037 Git preflight deadline (`295d360`; BL-033 closed as already fixed), verifier hardening BL-060/072/076/089/091 (`a320231`), BL-087 Codex stream classification (`567d5a9`). Each: frozen acceptance in `docs/development/acceptance/`, fresh Opus review ACCEPT, full gates incl. native task-024 (69) PASS.
- Finding: the TASK-027 clean-install verifier had been ending DevDeck by deleting the WebDriver session (app killed, no scope cleanup), so earlier A4 evidence only proved PTY hangup; fixed in `a320231` (closes the window like a user), container A1-A6 PASS.
- In progress: UI correctness WP (BL-088 U1/U2 done, BL-081 U3 test with Haiku, BL-080 U4 next) in `~/.local/state/devdeck/claude-wp/ui/work`. Then: refresh TASK-029 release report at the final revision (gates once), MORNING_SUMMARY.
- Deferred with reasons: BL-092/093/094 (follow-ups). Skipped for owner: BL-061/066/069/070.

## Update 2026-12-10 04:30 (supervises everything below) — autonomous run: TASK-027/028 DONE, TASK-029 READY-FOR-OWNER, BL-042 in progress
- DONE on `devdeck/runner`: TASK-027 (`50b9199`, clean install/upgrade/removal in rootless Fedora 45 containers), TASK-028 (`5328f54`, docs + traceability). TASK-029 report `docs/development/RELEASE_REPORT.md` (`90998be`): PARTIAL/BLOCKED at `5328f54`, G1-G12 PASS, G13 live provider BLOCKED, RPM sha256 `4f562d1c…`; journal BLOCKED = READY-FOR-OWNER (no tag/publish/merge).
- BL-042 (owned cgroup handle; acceptance `docs/development/acceptance/BL-042.md`, `1c86fad`): uncommitted candidate in `~/.local/state/devdeck/claude-wp/bl042/work` (new `crates/terminal-engine/src/cgroup.rs`, pty.rs/lib.rs wiring, native test in tests/scope.rs). A1-A4 + A10 done with mutation checks; A5 (BL-040) with Haiku. Next: full gates, Opus review, native verifiers, integrate, then re-run TASK-029 gates at the new revision.
- Coder trial (owner, temporary): OpenCode `beeknoee/deepseek/deepseek-v4-flash-0731`, edit-only briefs, always `< /dev/null` (inherited stdin hangs opencode); observer log `~/.local/state/devdeck/trial-nemotron.md`. Fallback Haiku after 3 failures/rate limit.
- After BL-042: remaining BACKLOG by priority (security, regressions, rest); skip BL-061/066/069/070 (owner). End: MORNING_SUMMARY.md here.

## Update 2026-12-10 (supervises everything below) — TASK-025 accepted; TASK-027 next (overnight mode)
- TASK-025 **DONE** (`devdeck/runner` up to `a632171`): 11 work packages (Haiku + fresh Opus reviews; repair rounds on wp1 and wp8), supervisor BL-006 log sink, A2 release notes (`docs/release/RELEASE_NOTES.md`), A3 dependency list (`docs/release/DEPENDENCIES.md`), A4/A5 tests. Final gates PASS; native `task-024-native.py all` PASS; no leftovers. Deferrals with reasons in BACKLOG (owner may veto).
- Overnight mode (owner 2026-12-10): supervisor decides non-security/same-user deferrals; owner-only decisions → decision request + that task BLOCKED; TASK-027 BLOCKED with a plan if no disposable Fedora env without sudo; TASK-029 prepare only (no tag/publish/merge); morning summary when nothing is runnable.
- Owner decisions still open: BL-042 (owned cgroup handle, required before release), BL-061, BL-066, BL-069, BL-070.

## Update 2026-12-10 (supervises everything below) — TASK-024 accepted; TASK-025 next (Haiku)
- TASK-024 **DONE** (`a0ad49e`, backlog `9112c41`): Haiku attempt 2 stopped at the 90-minute cap (owner); every native verifier now reuses one `devdeck-desktop` build via `DEVDECK_NATIVE_BUILD`. Opus review REPAIR (1 blocking) → one repair round → ACCEPT. Host `task-024-native.py all`: 66 PASS, 0 FAIL, 0 BLOCKED. A7: no product defects. Follow-ups BL-073..BL-076; BL-057 scheduled-worker variant → TASK-025.
- Next: TASK-025 (stabilization; BACKLOG rows owned by TASK-025), then TASK-027, TASK-028, TASK-029 (blockers BL-069, BL-070).

## Update 2026-12-09 (supervises everything below) — TASK-023 accepted; TASK-024 in progress (Haiku)
- TASK-023 **DONE** (`62bc0c3`, backlog `5d6fdac`): live smoke on the host — Codex UNVERIFIED (quota, confirmed), AGY UNVERIFIED (headless disabled by design). Release blockers BL-069 (rerun Codex smoke when credits return) and BL-070 (owner: does AGY ship in v1?).
- TASK-024 (cross-layer verification, A1–A7): Haiku writes `tools/devdeck_verify/task-024-native.py` (journeys, load, shutdown, a11y, trust, recovery); the supervisor runs it on the host and hands release-blocking defects to TASK-025.

## Update 2026-12-09 (supervises everything below) — TASK-022 accepted; TASK-023 in progress (Haiku)
- TASK-022 **DONE** (`58aaa62`, backlog `08587cd`): Haiku coder (3 rounds), Opus read-only reviews (REPAIR A6 → ACCEPT), supervisor fix (rollback hooks off). New dep edge app-core → sha2 (already locked).
- TASK-023 (live provider smoke): Haiku writes `tools/devdeck_verify/task-023-live.py` + ignored live test; the supervisor runs it on the host. Expected now: Codex UNVERIFIED (workspace credits depleted), AGY headless UNVERIFIED (disabled by design, `headless.rs` installed_provider). A3 keeps those release gates blocked; rerun the Codex smoke when credits return, before TASK-029.

## Update 2026-12-09 (supervises everything below) — Codex out of credits; Haiku/Opus fallback
- Codex workspace credits depleted again (event 1158). Owner rule (CLAUDE.md, AGENTS.md §13): Haiku codes outside the runner with full task context, fresh Opus reviews read-only on a write-protected copy, Sonnet after two loop-check failures with Haiku, back to Codex when credits return. The runner is stopped; restart it only with Codex credits.
- TASK-026 **DONE** (`b485cad`, backlog `4987786`): supervisor repair + Opus fallback ACCEPT.
- TASK-022 in progress with Haiku in `~/.local/state/devdeck/claude-wp/t022/work` (handoff `../HANDOFF.md`). The journal still shows TASK-022 BLOCKED (provider), attempts 0; the supervisor integrates and marks DONE after gates and Opus review.

## Update 2026-12-09 (supervises everything below) — TASK-021 accepted, TASK-026 in repair
- TASK-021 **DONE** (`ce5b293`, backlog `0f8dcc9`): loop check paused it on regression 1128; owner chose A; supervisor fix + limited review. New standing rules in CLAUDE.md: loop check, supervisor fix of small single-area regressions (both branches).
- TASK-026 (RPM): attempt 4 gates PASS, review REPAIR (A5 checksum publication test) → one repair round (attempt 5/6). RPM builds on the host; Tauri adds `/usr/lib/DevDeck/gstreamer-1.0/libgsttauriasset.so`, allowed explicitly in the verifier.
- Next: TASK-022 (now unblocked), 023, 024, 025, 027-029.

## Update 2026-12-09 ~19:30 (supervises everything below) — loop running; TASK-020 accepted
- Codex credits restored (decision A); loop resumed. TASK-020 **DONE by owner decision** (`73becf9`, backlog `06380ba`). Owner approved its deps serde_json/uuid/tempfile + python3 runtime (TASK-026 must declare python3). New standing rule in CLAUDE.md: crates already in Cargo.lock are auto-approved.
- Worker sandbox note: Codex `workspace-write` has no network, so loopback-socket tests fail there; verify on the host, refund the attempt, and queue the host-verified patch with `requeue --candidate`.
- Acceptance lists frozen for TASK-024..029 (`38d1eda`). Next: TASK-021, then 022, 023, 026 ...

## Update 2026-12-09 ~17:00 (supervises everything below) — loop PAUSED: Codex out of credits
- **Tóm tắt (VI):** Đã xong TASK-016 và TASK-018. Codex hết credit nên runner không review hay chạy task được. TASK-018 được review bằng Opus dự phòng (ACCEPT) và tích hợp `6b35681`. Vòng lặp đã dừng, không tắt máy; xem `CURRENT_DECISION_REQUEST.md`.
- TASK-016 DONE (`f52880a`); TASK-018 DONE (`6b35681`, backlog `fc8eb8f`; review artifact `task-018/opus-fallback-review.md`). Remaining: TASK-020..029; next in plan order TASK-020, TASK-026 also ready.
- CLAUDE.md now has "Supervisor standing rules" (owner decision policy, one-round rule, no shutdown) on both `devdeck/implementation` and `devdeck/runner`.
- Helper `review-resume.sh` (scratchpad): resumes the runner and re-arms `stop` only after a new journal event; use it for REVIEW_WAIT tasks (the plain next-attempt pattern stops the runner before review starts).
- Acceptance lists still to write before first attempts: TASK-024..029.

## Update 2026-12-09 (supervises everything below) — TASK-015 accepted (decision A)
- TASK-015: **DONE by owner decision A** (`e20e785`, backlog `a320d84`): 1000 owner-accepted risk BL-038; BL-042 = required process-lifecycle hardening task before release (owned cgroup handle). Native task-015/013/010 PASS on host.
- TASK-016: **DONE by owner decision** (`f52880a`, backlog `e5e300a`; one-round rule; findings BL-043..BL-047). Next: TASK-018, then TASK-020 ...
- Loop rules: never power off/suspend; PAUSE → decision request, stop runner, push, wait. A task-only pause blocks just that task; the loop continues.

## Update 2026-12-09 ~12:40 (supervises everything below) — loop resumed after decision A
- TASK-014: **DONE by owner decision A** (`c93aaed`, backlog `1b4dfa8`; residual concurrent-config race BL-034 owned by the owner). Next: TASK-015, TASK-016, TASK-018, TASK-020 ...
- Scratchpad helper scripts were lost on the reboot; recreated (`start-runner.sh`, `next-attempt.sh`, `wait-runner.sh`). After a reboot, recreate them from this pattern before resuming.

## Update 2026-12-09 ~02:40 (supervises everything below) — PAUSED (đã giải quyết: quyết định A)
- **Tóm tắt (VI):** Đêm nay đã hoàn thành TASK-010, TASK-012 và TASK-013 (cả ba DONE theo quyết định của owner, đã tích hợp và push). TASK-014 dừng ở PAUSE: gate PASS nhưng còn 1 finding SECURITY (946) cần owner chọn đánh đổi, xem `CURRENT_DECISION_REQUEST.md`. Runner đã dừng (stop marker).
- TASK-014: BLOCKED 2/6. Candidate (chưa chấp nhận) ở `task-014/candidate-attempt-2.UNACCEPTED.patch`. Lượt 1 tự thêm `libc`/`linux-raw-sys` và sửa `Cargo.lock`; lượt 2 đã bỏ (không còn thay đổi dependency).
- Thứ tự tiếp theo sau quyết định: TASK-014 (nếu A/B), rồi TASK-015, TASK-016, TASK-018, TASK-020 ... Acceptance đã đóng băng cho 010, 012–016, 018, 020–023; phải viết cho 024–029 trước lượt đầu của chúng.
- **Quy tắc vòng lặp của owner (2026-12-09; quy trình tắt máy đã bị thu hồi):** không bao giờ chạy lệnh tắt, khởi động lại hay cho máy ngủ; không hỏi trực tiếp hay chờ owner trả lời; luôn giữ một lệnh chờ chạy nền; gặp PAUSE thì ghi CURRENT_DECISION_REQUEST, dừng runner sạch (stop marker → chờ lượt đang chạy → `systemctl --user stop devdeck-development`), commit + quét secret + push hai nhánh, rồi chờ. PAUSE riêng một task (ví dụ TASK-015 vẫn chập chờn sau lượt 3) chỉ chặn task đó; vòng lặp tiếp tục với task sẵn sàng kế tiếp.
- Để resume: tạo một Claude Code session mới từ file này. Xoá `<state>/stop` rồi chạy runner bằng lệnh `systemd-run` có trong tài liệu (`docs/development/autonomous-harness.md`), sau đó lặp lại mẫu next-attempt (chạy runner, đặt lại `stop` sau khi một lượt bắt đầu, chờ unit dừng).
- Lỗi native trên host: dùng DOM click trong WebDriver (Xft.dpi 124 làm click theo toạ độ trúng nhầm). Cần DISPLAY=:0, tauri-driver và WebKitWebDriver.

## Update 2026-12-09 ~00:50 (supervises everything below) — autonomous loop
- Standing owner policy (2026-12-08): runner loop, one-round rule, +1 self-grant at 6/6, host-only native verification, pause only on the listed conditions. Runner driven one attempt at a time with the `stop` marker (`/tmp/.../next-attempt.sh` pattern: start with the documented `systemd-run` command, re-arm `stop` after the attempt starts).
- Harness: default edit model `gpt-6.2-sol` (`50b8770`, owner request; coordinator digest `d4197b75…` registered, HARNESS-004 event).
- Acceptance lists frozen for TASK-010 (v2, host scope), 012 (A8/A9 = UI halves of BL-001/BL-003), 013, 014, 015, 016, 018 (`cfb412b`, `2a7a910`).
- TASK-010: **DONE by owner decision** (`9879be7`, backlog `aacd260`). Native WebView scenario `tools/devdeck_verify/task-010-native.sh` PASS on the host (needs DISPLAY, tauri-driver, WebKitWebDriver, user bus). Infra refunds: attempts 1-3 (native env), 1 (verifier npm). Security finding 888 fixed and re-reviewed FIXED.
- TASK-012: **DONE by owner decision** (`7b2c56c`, backlog `c386f40`). Native verifier `task-012-native.py` PASS on host; it clicks through the DOM because the host's Xft.dpi 124 skews WebDriver coordinate clicks. Acceptance lists for TASK-020..023 frozen (`1467913`).
- TASK-013: **DONE by owner decision** (`4d3b4ca`, backlog `c9c42c2`). Attempt 1 added an unapproved direct `rustix` dependency + Cargo.lock edit: rejected in the repair evidence, attempt 2 used std/libc. Native `task-013-native.py` PASS on host.
- Next: TASK-014, then TASK-015, TASK-016, TASK-018, TASK-020 ... (TASK-012, TASK-013 DONE).
- Superseded:  TASK-014, TASK-015, TASK-016, TASK-018, TASK-020 ... Before each, check `docs/development/acceptance/<TASK>.md` exists (write it for 020+).
- Known: the runner's worker sandbox has no npm (frontend tests run only in the gate); Codex mode S scratch needs `target/tmp`, `target/cargo-home/registry` and `apps/desktop/node_modules` pre-created.

## Update 2026-12-08 ~23:30 (supervises everything below)
- TASK-030: **DONE by owner decision** (option A). Candidate rebased onto the TASK-017 integration plus a deterministic lease test (sha256 `5c187d2c…`); +1 grant; gates PASS runner and host (96 tests); review repair 852–853 (A5: lease vs runtime cancellation, lease vs cancelled `App::open`) → BL-018, BL-019; follow-ups BL-016, BL-017, BL-020 (all owner TASK-025). Integrated `0c311ec`; backlog `315c5e2`, `9355c9d` (BL-005, BL-007–BL-009 closed). BLOCKING per review: 9, 7, 4, 2, 2.
- Runner restarted autonomously on TASK-010 and the rest. Watch item: TASK-010 attempt 2 failed its task verifier (`tools/devdeck_verify/task-010.py`: "Live Fedora WebView IPC and shutdown checks unavailable; missing: target/build/debug/devdeck-desktop"). If it repeats, use `blocked-recovery`: the verifier needs a built desktop binary and a live WebView session that the gate does not produce.

## Update 2026-12-08 ~23:00 (supervises everything below)
- TASK-030: **BLOCKED 6/6** (budget, not stop-loss): BLOCKING 9 → 7 → 4 → 2. BL-009 fixed. Prepared test-only repair of the last 2 findings in `task-030/supervisor-pending-grant.patch` (host gates PASS, 75 tests). Owner decision open: `CURRENT_DECISION_REQUEST.md`. Reviewer ledger: `<state>/task-030-findings.md`.
- TASK-017: **DONE by owner decision** (one-round rule). Frozen list `acceptance/TASK-017.md` (`3982f1c`, sha256 `6bdc3cd9…`); candidate = rebased salvage + bounded rotating scan (Codex mode S), gates PASS runner and host (82 Rust tests, Vite, 9 Playwright); review repair 831–836 → BACKLOG BL-010–BL-015 (owner TASK-025). Integrated `e7e7f5e`, backlog `f03d491` on `devdeck/runner`. A7 real player: probe read a real Firefox MPRIS player (Playing) on the host; the "track changed" step was not observed within 15 s.
- Journal edits this phase (each with a `journal-before-*.db` backup and an event row): TASK-030 evidence rewrites (twice), TASK-030 park → requeue `--candidate` (twice), TASK-017 +1 grant and owner acceptance, TASK-010/TASK-013 sequencing hold (released by `requeue`).
- Runner: restarted on TASK-010 and the rest without a stop marker. Start it with the documented `systemd-run` command (the transient unit is collected after exit; `systemctl --user start` fails).
- Known runner limits observed (not changed): the edit prompt carries only 1800 characters of prior evidence; the edit model is hard-coded to `gpt-6-luna`.

## Update 2026-12-08 ~22:50 (supervises everything below)
- Decision Q executed (`EXECUTIVE_DECISION_Q.md`). `devdeck/runner` @ `918cb84` or later: plan amendment + harness `8754f9a` (plan digest `40e6fef7…`, coordinator `07a8ab7f…`, registered with backup `journal-before-plan-amendment-Q-*.db`); TASK-009 integrated `f6ae746`; BACKLOG BL-007–BL-009 `918cb84`.
- TASK-009 (narrowed, acceptance v2 `8af2ad31…`): one round only (owner instruction). Candidate = decision-P patch + event-744 test (Codex mode S), sha256 `42e8d7c7…`, gates PASS (host and runner, 61 tests). Review = repair with 3 BLOCKING (756 A7, 757 A6, 758 REGRESSION exit code lost when scope cleanup fails). **Owner decision: accepted**, findings recorded as BL-007–BL-009 (owner TASK-030; BL-009 is a regression and has priority). Journal: +1 grant (backup + event 751), DONE event 770 (backup `journal-before-owner-acceptance-*.db`).
- Runner restarted (the transient unit stays loaded after it exits: use `systemctl --user start devdeck-development`; never `reset-failed`). It picked TASK-030 (event 771, acceptance `3f72fca2…`).
- **Supervise TASK-030:** stop-loss if the BLOCKING count does not strictly decrease across two consecutive reviews → `stop`, leave BLOCKED, escalate. TASK-030 must also close BL-007–BL-009 and BL-005.
- Next: TASK-017 per `EXECUTIVE_DECISION_Q.md` §3 (write `acceptance/TASK-017.md` from §3.4, rebase, bounded scan via Codex mode S, +2, `--candidate`). Recommend a fresh session for the TASK-030/TASK-017 phase.

## Update 2026-12-08 ~22:10 (supervises everything below)
- Decision P executed (`EXECUTIVE_DECISION_P.md`). `devdeck/runner` @ `3f6deab` or later: H1 `72b819c` (registered, event 733; backup `journal-before-h1-upgrade-20261208T140626Z.db`), frozen list and backlog `016da73`, then runner checkpoints. `devdeck/implementation` @ `550ef9f` (rule line).
- TASK-009: Codex mode S candidate `task-009/decisionP-codex-modeS.patch` (sha256 `e1597df2…`), host and runner gates PASS (60 tests), review = repair with 7 valid-basis BLOCKING findings. **BLOCKED 6/6, stop-loss.** +1 grant used (backup `journal-before-budget-grant-20261208T141544Z.db`, event row). Scratch: `claude-wp/t009-p/work`.
- Runner service `devdeck-development` is a transient `systemd-run` unit (see `docs/development/autonomous-harness.md`). It has exited (no ready task). Do **not** run `systemctl --user reset-failed` expecting a restart; relaunch with the documented `systemd-run` command.
- Runner ledger for reviewers: `<state>/task-009-findings.md` (F1–F19 and N1–N5 mapped to A-items; update it if TASK-009 is split).
- Pending: owner decision Q/R in `CURRENT_DECISION_REQUEST.md` (Q changes `MASTER_PLAN`). Cleanup B1 must reuse H1. TASK-017 waits on TASK-009 (or on 009a under Q).

## Update 2026-12-08 ~21:00 (supervises everything below)
- `devdeck/runner` @ `f726746` (pushed): harness C+D (`5f1b65c`, `cc3bfe9`), coordinator digest registered (HARNESS-004 event; journal backups `journal-before-*-20261208T201537.db`). Service `devdeck-development` is **stopped** (ended BLOCKED).
- TASK-009: executive +2 grant used (backup + event row). B′ attempts 5 and 6 both rejected by review; **BLOCKED 6/6, parked**. Candidates, ledger and review export in `task-009/` (`bprime-attempt{5,6}-supervisor.patch`, `FINDINGS_LEDGER.md`, `BPRIME_REVIEWS.md`). B′ scratch worktree: `claude-wp/t009-b/work` (all gates PASS on attempt 6).
- TASK-017: not started under the decision (§4 requires TASK-009 integrated first).
- Pending: decision in `CURRENT_DECISION_REQUEST.md`; Part A cleanup and B1–B3 from the second prompt; the "Claude tech lead / Codex code" prompt (start in a fresh session after the decision).

## State (earlier, ~19:40)
- TASK-009 BLOCKED 6/6 after two owner grants. Latest reviewed candidate `task-009-6-091e63cd` (gates PASS, 47 tests; review = repair: rename/rejection race, cancelled launch blocks shutdown, history >50 not reachable from desktop). Host-verified patch `task-009-supervisor-20261208T184609` (worktree `claude-wp/t009-r7/work`).
- TASK-017 BLOCKED 6/6 after one grant. Host-verified salvage `task-017-supervisor-20261208T184609` (attempt 6 + rustfmt; 42 tests; unreviewed; removed the 64-name scan bound, which the review asked to keep bounded). Worktree `claude-wp/t017-r8/work`. Conflicts with TASK-009 in `crates/app-core/src/lib.rs`.
- Open decision: `docs/development/executive-review/CURRENT_DECISION_REQUEST.md` (strategy B/C/D/E/F). The owner deferred it to the Executive Supervisor.

## GitHub sync
- All branches pushed with full history (no force): `main`, `devdeck/implementation`, `devdeck/runner`, `devdeck/executive-review`. `devdeck/executive-review-snapshot` is an obsolete interim copy.
- `gh` is in `~/.local/bin`, logged in through the keyring with the `workflow` scope, and is Git's credential helper. GitHub MCP (remote) is in Claude Code's local scope; the token comes from `~/.local/bin/github-mcp-headers` (`gh auth token`).

## Next
Wait for the executive decision (Claude Web reads the pushed `devdeck/executive-review`). Do not dispatch implementation before it. Sync at checkpoints per `AGENTS.md` §17.
