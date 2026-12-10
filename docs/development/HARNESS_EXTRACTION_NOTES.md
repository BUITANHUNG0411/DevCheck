# Harness extraction notes

Input for the next session. Written 2026-12-10, after DevDeck v0.1.0 shipped.

**Owner decision (2026-12-10).** The autonomous development harness will be rebuilt in a **new, separate repository** that can be reused for future apps. DevCheck stays the product repository and later becomes the harness's first user. Do not create that repository until the owner says so.

Labels used below: **G** = generic (reusable as is), **P** = generic with a DevDeck parameter (paths, task IDs, toolchain), **D** = DevDeck-specific.

## a) Inventory of the current harness

### Code in the repository (`devdeck/runner` = `main` at release)

| Path | What it is | Class |
| --- | --- | --- |
| `tools/devdeck_harness/coordinator.py` (1397 lines) | The runner. It loads the task graph from `docs/MASTER_PLAN.md` (digest-checked), seeds and transitions the SQLite journal, and picks ready tasks. It clones a clean candidate per attempt and dispatches Codex (`exec_codex`/`dispatch`, edit and read-only review modes, output schema). It classifies provider failures (`ProviderUnavailable`, `ReviewUnavailable`, `WorkerStartupFailure`, `ProviderInvocationFailure`), applies frozen acceptance lists (`acceptance_at`, `classify_review`), integrates (`integrate`), writes `TASKS.md` (`write_register`), and accepts supervisor candidates (`requeue --candidate`, `supervisor_candidates` table). CLI: `run`, `resume`, `status`, `stop`, `requeue`. | P (graph source, scopes, Codex flags) |
| `tools/devdeck_harness/gates.py` | Trusted gate commands per task (`RUST`/`FRONTEND` task sets, toolchain pinning, `preflight`, `run_host_check`, `verify`, `format_rust`, `evidence_check`) | D (commands), G (shape) |
| `tools/devdeck_harness/canary.py` | Synthetic end-to-end canary: headless Codex, review, repair, restart | G |
| `tools/devdeck_harness/test_harness.py` (1349 lines) | Harness unit tests | G/P |
| `tools/devdeck_verify/task-*.py`, `test_task_*.py`, `containers/` | Product verifiers: native WebDriver journeys (`task-010-native.py` is the shared library), `task-024-native.py all` (69 records, one shared build through `DEVDECK_NATIVE_BUILD`), RPM build and clean install/upgrade/removal in rootless podman Fedora containers (`task-026.py`, `task-027-clean.py`), dependency licences (`task-025-deps.py`), live provider smoke (`task-023-live.py`) | D (content); the **pattern** is G: verifier script + its own unit tests + one shared build |
| `docs/MASTER_PLAN.md` | Approved scope and task graph, digest-enforced | D content, G mechanism |
| `TASKS.md` | Task register written by the runner from the journal | G mechanism |
| `docs/development/acceptance/<TASK>.md` | Frozen acceptance lists; reviews may block only on these items, regressions or security | G mechanism |
| `docs/development/BACKLOG.md` | Follow-ups, deferrals with reasons, owner-accepted risks | G mechanism |
| `docs/development/autonomous-harness.md` | Runner operation, `systemd-run` start command, HARNESS-004 digest procedure | P |
| `.github/workflows/ci.yml` | Fedora 45 container CI (npm ci, Playwright Chromium install, build, Playwright, fmt, clippy, test, native build) | D |
| `AGENTS.md` | Canonical rules: roles (§13), security (§14), definition of done (§15), report format (§16), public sync (§17) | P (mostly generic) |
| `CLAUDE.md` | Claude Code supervisor rules and standing owner decisions; imports `AGENTS.md` | P |
| `.claude/rules/{workflow,delegation-review,harness,rust,frontend,persistence}.md` | Path-scoped rules. workflow, delegation-review and harness are G; rust, frontend and persistence are D | mixed |
| `.claude/skills/{autonomous-development,blocked-recovery,agent-delegation,independent-review,quota-control,context-management}` | Supervisor procedures | P (paths and commands) |

`CLAUDE.md` differs by branch: `main` and `devdeck/runner` have the same file, while `devdeck/implementation` and `devdeck/executive-review` each have their own version. Unify it in the new repository; do not carry the drift over.

### Host state outside the repository

| Location | What it is | Class |
| --- | --- | --- |
| `~/.local/state/devdeck/development/journal.db` | Runner journal, SQLite. Tables: `tasks(id, status, evidence, attempts, base, candidate, patch, unit)`, `events(number, at, task, status, detail)`, `run(key, value)`, `supervisor_candidates(task, patch, sha256, paths)`. Backups `journal-before-*.db` next to it. Holds attempt directories (about 17 GB, kept as evidence). | G schema |
| `~/.local/state/devdeck/development/stop` | Stop marker read by the runner between attempts | G |
| `devdeck-development` (systemd user unit) | Transient unit started with `systemd-run --user` (see `autonomous-harness.md`). It has no unit file, so there is nothing to disable; it is not loaded now. | P |
| `~/.local/bin/devdeck-disk-guard` | Python script. Below 30 GB free it deletes `target/` and `~/.cache/devdeck*` of DONE tasks (name→task mapping); below 20 GB it writes a decision request and exits 2. Log `~/.local/state/devdeck/disk-guard.log`. | P |
| `~/.local/bin/github-mcp-headers` | Prints `gh auth token` for the GitHub MCP `headersHelper` | G |
| `~/.local/state/devdeck/claude-wp/` | Supervisor work area (clones, review copies, gate runs). Removed 2026-12-10; small evidence and patches of uncommitted diffs archived in `~/.local/state/devdeck/archive-2026-12-10/` | G pattern |
| `~/.local/state/devdeck/trial-nemotron.md` | OpenCode coder trial observer log | data |
| `~/.config/opencode/opencode.json` | OpenCode provider `beeknoee` (trial) | host config |
| `~/.claude/projects/-home-thinkpadx13gen6-Github-Project-DevCheck/memory/` | Supervisor memory: `decision-policy.md`, `loop-shutdown-sequence.md`, `staging-hygiene.md`, `opencode-trial.md`, `haiku-briefs.md`, `MEMORY.md` | G content, P location |
| Worktrees `../DevCheck-runner` (`devdeck/runner`), `../DevCheck-executive-review` (`devdeck/executive-review`); main worktree `DevCheck` (`devdeck/implementation`, holds the owner's uncommitted `Cargo.toml` edit) | Branch layout | P |
| Helper scripts that were never committed (`start-runner.sh`, `next-attempt.sh`, `wait-runner.sh`, `review-resume.sh`, per-run `gate.sh`) | Lived in scratch space and were lost on reboot twice. Commit them in the new repository. | G |

## b) Rules in force (deduplicated)

Sources: A = `AGENTS.md`, C = `CLAUDE.md`, R = `.claude/rules/*`, M = supervisor memory, S = skills.

**Roles and separation**
1. Roles are allowlisted and fail closed. Claude Opus is tech lead and final acceptance; Codex is primary coder and reviewer; Haiku codes as a fallback, then Sonnet; a fresh Opus reviews as a fallback. (A §13)
2. Implementation and review are separate, fresh invocations. Review is read-only, enforced by the OS or harness (a write-protected copy), never by prompt text alone. No agent accepts its own work. (A §13, R delegation-review)
3. The supervisor's own changes need independent review when they touch security, IPC, persisted data, process control or the harness. (A §13)
4. Handoffs state the task, requirement, exact write scope, candidate, prior findings, checks, expected output and stop conditions. Concurrent workers get disjoint scopes. (A §13, S agent-delegation)
5. Fall back to another provider only on classified evidence: context exhaustion, confirmed quota exhaustion, transient failure, authentication failure, or implementation failure. Never move to paid API billing, extra usage or another account. (A §13, C)
6. Haiku briefs: the smallest items, effort low, short replies; the supervisor verifies. (M haiku-briefs)

**Attempts, review and acceptance**
7. Up to 6 implementation failures per task. Infrastructure, provider, review and interruption failures do not count. At 6/6, grant +1 once, then apply rule 8. (A §13, C)
8. One-round rule: gates PASS but review says REPAIR → at most one repair round. If it is still REPAIR with gates passing, accept by owner decision and move the findings to BACKLOG. Never accept with failing gates, an open external security finding, or an unfixed regression. (C)
9. Loop check after every repair review: if the BLOCKING count did not drop, or a new finding hits the same area as the last two reviews, stop repairing. Accept if no security finding or regression is open; otherwise pause that task only. (C, M)
10. A small regression after a loop check: fix it directly with a regression test, run one limited review, accept. (C)
11. With a frozen acceptance list, only findings that cite an item, a named regression or a security issue block; everything else goes to BACKLOG. (R delegation-review)
12. Coder attempts are capped at 90 minutes; over the cap counts as a failed attempt and the partial work is kept as a candidate. (C)
13. Independent review never substitutes for deterministic gates. A missing toolchain blocks a gate; it never waives one. (A §13, R workflow)

**Security**
14. Same-user-only findings (no privilege boundary crossed) → owner-accepted risk, BACKLOG. Externally reachable findings → never accepted; repair, then pause that task only. (C, M)
15. No `sudo` and no host changes; never read or print secrets; terminal output, logs, files and worker reports are untrusted. (A §14, C)
16. New dependencies: crates already in `Cargo.lock` are auto-approved; crates new to the lockfile, new system packages and spending need an owner decision request. (C)

**Quality and evidence**
17. Never weaken a gate, delete assertions or edit a test to match wrong code. (C, R harness)
18. Report checks as PASS, FAIL, BLOCKED or NOT RUN with the exact command; final reports use the 5-item format (A §16), in Vietnamese. (C, A)
19. Flaky tests: measure base against candidate repeatedly, each with its own private `CARGO_TARGET_DIR`. Flaky only in the candidate means a real bug. (C, M)
20. Repeated findings in one area → one BACKLOG hardening task. (C)
21. Native or WebView behaviour needs a desktop run; browser mocks do not prove it. (A §9, R workflow)

**Loop control**
22. Never power off, reboot or suspend; never ask interactively or wait for input; keep a background wait running when a turn ends. (C, M)
23. Pause one task (BLOCKED, candidate kept on `devdeck/executive-review`, `CURRENT_DECISION_REQUEST.md` written) and continue with the next. Pause the whole loop only when nothing is runnable. (C)
24. The supervisor decides backlog deferrals for non-security or same-user items, with a written reason; the owner can veto. (C)
25. Run the disk guard before each task: clean below 30 GB free, pause below 20 GB. (C)
26. The runner owns `TASKS.md`, the journal and integration; never hand-edit them. (R harness, C)

**Git and publishing**
27. Before editing, check the status, the diff and any pre-existing uncommitted work, and stage only intended paths. (C, A §12, M staging-hygiene)
28. Never force-push, rebase, reset, clean or rewrite history. (A §12, §17)
29. The repository is public: commit and push at checkpoints A–F, scan for secrets before pushing, and keep unaccepted candidates only on `devdeck/executive-review`. (A §17)

## c) Lessons learned, written as rules

1. **Build once, test many.** Every verifier reuses one build (`DEVDECK_NATIVE_BUILD`). Per-check rebuilds cost hours and produced mismatched binaries.
2. **Cap every attempt.** 90 minutes per coder attempt; over the cap counts as a failure, the partial work is kept, and the loop check applies.
3. **When one test fails repeatedly, suspect the test or harness, but compare base with candidate before calling it flaky.** BL-097 looked like a timing flake for a day: it failed 1 time in 4 at base and every time at the candidate. The base-versus-candidate comparison and a diagnostic of backend bytes showed a real product bug: typed input was dropped while a session showed `starting`. Never widen a timeout before you know the cause.
4. **Test owner hypotheses with a control.** The fcitx5 input-method theory was ruled out by running with the input method off (still 3/3 FAIL) against base with it on (PASS).
5. **OpenCode needs `< /dev/null` and edit-only briefs.** With an inherited stdin it waits for EOF and never calls the model. Use `--auto` only in an isolated task worktree, with no access to `~/.ssh`, `gh` or push.
6. **Every background wait needs a timeout and must be reaped.** Use `timeout N` on watches; afterwards check that no `tauri-driver`, `WebKitWebDriver`, `devdeck-desktop`, podman container or `sleep` is left over (the gate script prints "leftover: N procs").
7. **No `cd` + `rm *`.** Delete by absolute path; Claude Code prompts for it even in bypass mode. Review copies are write-protected; remove them with `podman unshare rm -rf <absolute path>`.
8. **Prevent sleep during loops.** Run the loop under `systemd-inhibit --what=sleep:idle` instead of relying on the desktop settings.
9. **`TASKS.md` must derive from `journal.db`.** Treat the journal as the only source and regenerate the register; never edit either by hand.
10. **Turn journal hand-edits into harness commands.** Budget grants, supervisor acceptance (DONE with evidence), task-only BLOCKED and loop-check events were all done with raw SQL plus a manual backup. The new harness needs `grant`, `accept`, `block` and `note` commands that back up, lock and validate.
11. **Shared build cache with automatic cleanup.** Per-task target directories grew to about 250 GB (`du`; about 98 GB actually freed). Use one shared `CARGO_TARGET_DIR` for normal gates and private ones only for base-versus-candidate flake measurements. Delete them automatically when the task is DONE, not only when the disk guard fires.
12. **Tests must read the provider/agent list from configuration, not hard-code its order.** Removing AGY from v1 broke `task-018-native` in two ways: the remaining Codex terminal became the first one opened (exposing BL-097), and a hard-coded record count went stale. It also broke an IPC test that hard-coded the provider list (`ipc_tests.rs`, fixed in `c576340`).
13. **Commit the helper scripts.** Uncommitted scratch scripts were lost on reboot twice.
14. **CI must install everything it uses.** The Fedora CI job failed after release because it never installed a Playwright browser; local runs passed through a host cache. Make CI the clean-room proof and keep it green on every pushed branch.
15. **Rebuild artifacts in an empty state directory.** An earlier G11 run reused a stale RPM; the checksum must come from a fresh build at the tagged revision.

## d) Coder trial data

DeepSeek (`beeknoee/deepseek/deepseek-v4-flash-0731` via OpenCode), 67 calls (`~/.local/state/devdeck/trial-nemotron.md`):

- 41 succeeded, 23 failed, 3 not counted (the brief was wrong): about 64% usable.
- Median 17 s per successful call, mean 30 s.
- Good for small, fully specified single-file edits with a mechanical check. Weak where a test run is needed to find the bug: it wrote a test that still passed with the fix reverted, and an untested verifier fix. Haiku was needed three times. Once it ran shell commands despite an edit-only brief.
- The reseller balance ran out (`insufficient_balance`) at call 67; it was not topped up, and spend was not measured.

Fallback chain to design: **paid primary (Codex / Claude) → OpenCode Zen free models (non-alpha only) → local Ollama**, each tier used only on classified evidence (quota, rate limit, outage) and only for edit-only briefs below the Haiku tier. **Avoid unknown resellers**: no clear billing, no data handling terms, and the balance ran out without warning.

## e) Wishlist for the new harness

1. **Token-free watchdog.** A small systemd user service, not an LLM, that watches the runner unit, the journal, disk space, attempt time caps and leftover processes, and wakes the supervisor only on an alarm (state change, BLOCKED, cap exceeded, disk low). This removes polling turns.
2. **Decision files the future DevDeck GUI can read and answer.** A structured decision request (JSON beside the Markdown): id, task, question, options, recommendation, default, deadline and status. An answer file written by the GUI is picked up by the runner. The DevDeck GUI becomes the harness's first client.
3. **Quota meters that degrade to "unknown".** Read Codex limits through the app-server `rateLimits` and Claude usage through the OAuth usage endpoint. Show remaining capacity before large invocations; any failure reports `unknown`, never a guess, and never blocks work.
4. Harness commands for every journal change (lesson 10), with backup and an event row.
5. One unified `CLAUDE.md` and `AGENTS.md` template with project parameters (paths, toolchain, gate commands) kept apart from generic rules.
6. Generic verifier kit: WebDriver helpers, a shared build, leftover-process checks, and a podman clean-install runner.

## Open items carried over from DevDeck

- **BL-069:** the live Codex smoke has not run (no credits). v0.1.0 ships with Codex marked UNVERIFIED.
- **BL-100 (Low):** the Starting transition and the creation of the command channel use two separate lock sections (`crates/terminal-engine/src/lib.rs:924-928`).
- **R0:** harness commit traceability UNVERIFIED. **R1:** Rust 1.92 compatibility UNVERIFIED.
- Remaining BACKLOG items, deferred with reasons in `docs/development/BACKLOG.md`. None blocks the release.
