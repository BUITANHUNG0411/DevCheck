# DevDeck — executive context (checkpoint 2026-12-08)

Prepared by the supervisor (Claude Opus, medium effort) for an independent Executive Supervisor. It is based on the repository at this branch's base commit, the runner journal and the local attempt evidence. Facts are labelled **verified** (checked at export time), **inferred** or **unknown**. Nothing here is an accepted implementation. The candidates under `task-009/` and `task-017/` are for review only.

## A. Product

**Vision (verified, `docs/PLAN.md`, `docs/MASTER_PLAN.md`).** DevDeck is a local-first developer command center for Fedora Linux. Target release: **DevDeck 0.1.0 for Fedora 45 x86_64, verified on KDE Plasma Wayland**, shipped as a local RPM with checksum and an evidence report.

**Target users (inferred from the requirements).** Individual developers on a Fedora desktop who want terminals, project/Git state, focus tracking, now-playing music and AI coding CLIs in one local app, with no cloud dependency.

**Approved requirements (verified, `docs/MASTER_PLAN.md` §1).**

| ID | Requirement |
|---|---|
| R0 | Autonomous development harness (runner) |
| R1 | Foundation: locked builds, native launch, private local data, bounded shutdown |
| R2 | Application shell: Overview, Terminal, Projects, Focus, Agents, Settings; themes; keyboard and accessibility states |
| R3 | Terminal Workspace: isolated PTY sessions, two panes, search, copy, paste, resize, restart |
| R4 | Projects, read-only Git, environment and run profiles |
| R5 | Focus timer and statistics |
| R6 | Music via MPRIS (read-only) |
| R7 | Interactive AI CLIs (Codex, AGY) in project PTYs |
| R8 | In-app orchestration: two workers, isolated snapshots, diff review, explicit apply |
| R9 | Release: RPM, checksum, docs, evidence |

Release exclusions include live PTY reattachment, cloud sync, remote agents, media controls and automatic Git mutations.

**Progress (verified, runner journal).** 33 register rows: **14 DONE, 2 BLOCKED, 17 TODO**.

- DONE: TASK-001…005 (planning and baseline), HARNESS-001…004 (runner), TASK-006 (toolchain/CSS/CI baseline), TASK-007 (process scopes, reaping, cancel), TASK-008 (PTY I/O), TASK-011 (application shell UI), TASK-019 (AGY canary, Codex-only fallback recorded).
- BLOCKED: **TASK-009** (session migration, durability, recovery) and **TASK-017** (MPRIS).
- TODO (all transitively depend on TASK-009): TASK-010, 012–016, 018, 020–029.

**Remaining roadmap (verified, `MASTER_PLAN.md` §4).** 009 → 010 (desktop host and IPC) → 012 (Terminal Workspace), 013–016 (projects, Git, profiles, focus), 018 (AI CLI launch), 020–022 (shipped headless runner, scheduler, diff apply) → 023 (live provider smoke) → 024–025 (journeys, hardening) → 026–027 (RPM, install/upgrade) → 028–029 (docs, release verdict).

## B. Technical architecture (verified, `AGENTS.md` §4–7, manifests)

| Layer | Path | Responsibility |
|---|---|---|
| Desktop frontend | `apps/desktop/src/` | React 19 + TypeScript views, xterm.js terminal, typed IPC wrapper (`terminal-api.ts`) |
| Tauri host | `apps/desktop/src-tauri/` | Tauri 2 commands (`terminal_list`, `terminal_restart`, …), capabilities, lifecycle → `App` |
| app-core | `crates/app-core/` (`devdeck-core`) | `App`: data-directory ownership lock, `Store` + `Engine` wiring, lifecycle writer task, launch admission, bounded shutdown (5 s); `media` module (TASK-017 candidate) |
| terminal-engine | `crates/terminal-engine/` | Session registry and states (`Creating → Starting → Running → Exited/Terminated/Failed/Lost`), one supervisor thread per PTY, transient systemd user scopes (`systemd-run --user --scope`), bounded output, lifecycle update channel |
| persistence | `crates/persistence/` | SQLx SQLite (WAL), migrations (`0001` existing, `0002_session_record_version` in the TASK-009 candidate), save, save_all, recover (non-final rows → `Lost`), history paging of 50 |
| Harness | `tools/devdeck_harness/` | Python stdlib runner (not shipped) |

Dependency direction: desktop → app-core → {terminal-engine, persistence}; persistence depends on terminal-engine types. No cycles.

**Session lifecycle and persistence invariants (verified in code and plan §3).** Initial state is persisted **before** spawning. State changes are queued to one lifecycle writer and acknowledged after commit (renames wait for the commit). Interrupted sessions recover as `Lost`, and old PIDs and scopes are never signalled. Restart creates a new session ID. Shutdown has a 5-second overall deadline and must not report success while persistence or process cleanup is incomplete. Raw terminal output and credentials never go into SQLite.

**MPRIS (TASK-017 candidate).** zbus 6 client. It polls `org.mpris.MediaPlayer2.*` names every 2 s with at most 8 concurrent reads and a 2 s timeout per read, chooses Playing > Paused > Stopped with ties broken by bus name, sanitizes text, retries with backoff and reports `Unavailable` when the bus is absent. It is read-only and sends no player commands.

## C. Agent architecture (verified, `AGENTS.md` §13, `CLAUDE.md`, `docs/development/autonomous-harness.md`)

| Agent | Role |
|---|---|
| Claude Code, Opus medium | Tech Lead and supervisor: planning, recovery, integration, final acceptance. Makes small deterministic fixes directly. |
| Codex CLI | Implementation worker (`edit`: `gpt-6-luna` medium, or `gpt-6.2-sol` for complex work) and independent reviewer (`review`: `gpt-6.2-sol` medium, read-only clone) |
| Claude Haiku | Fallback coder, only when Codex quota exhaustion is confirmed |
| Fresh Claude Opus | Fallback reviewer |

- **Runner** (`tools/devdeck_harness/coordinator.py`) runs as the transient user service `devdeck-development`. It selects ready tasks, dispatches Codex edits in a bwrap/systemd sandbox limited to the task's approved paths, runs offline gates (fmt, clippy, tests, Vite, Playwright) in a separate sandbox, runs a fresh read-only Codex review, then fast-forwards integration on `devdeck/runner` and writes checkpoint commits. Codex only (commit `802c42c`).
- **Skills** (`.claude/skills/`): autonomous-development, blocked-recovery, agent-delegation, independent-review, quota-control, context-management.
- **Security boundaries.** No sudo or host changes. Workers write only approved paths; reviews are read-only, enforced by the sandbox. No secrets in prompts or logs. Tauri capabilities stay scoped.
- **Quality gates.** fmt, clippy `-D warnings`, tests and the frontend build and tests; plus independent review. A missing tool blocks a gate and never waives it.
- **Attempt accounting.** `ATTEMPTS = 6` implementation failures per task (`coordinator.py:23`, `AGENTS.md` §13). The master plan text says "at most three"; the code and `AGENTS.md` use 6. Infrastructure and provider failures are refunded; review repairs and worker "blocked" replies are charged. `requeue` refuses a task at the limit. The owner has granted extra attempts by lowering `attempts` in the journal (backed up, with an event row).
- **Recovery policy.** Classify provider failures (context, quota, transient, auth, implementation). Repeated identical failures or the no-progress deadline force a materially different strategy. Escalate when the budget is exceeded.

## D. Current development state (verified at export)

| Item | Value |
|---|---|
| Snapshot base (this branch) | `ad8e876` on `devdeck/runner` (runner integration branch; `devdeck/implementation` `802c42c` is its ancestor, 13 commits behind) |
| Main worktree | `devdeck/implementation` @ `802c42c`. **Owner's uncommitted change:** `apps/desktop/src-tauri/Cargo.toml` rewrites `tauri-build = "2"` and `tauri = "2"` as `{ version = "2", features = [] }`. Not included in this snapshot. |
| Runner service | `devdeck-development`: **inactive/failed** (last run ended with no ready task, exit status 2 = BLOCKED). No dispatch pending. |
| Task counts | 14 DONE / 2 BLOCKED / 17 TODO |
| TASK-009 | BLOCKED, attempts 6/6 (after **two** owner grants of +2) |
| TASK-017 | BLOCKED, attempts 6/6 (after one owner grant of +2) |
| Quota | **Unknown.** No reliable Codex or Claude quota reading was taken; no quota failures appeared this session. |
| GitHub remote | `origin` = `github.com/BUITANHUNG0411/DevCheck`, **public by owner policy** (`AGENTS.md` §17, adopted 2026-12-08 in commit `5f0309a` on `devdeck/implementation`, cherry-picked here). Synchronized with full history (no force, CI workflow intact): `main`, `devdeck/implementation`, `devdeck/runner`, `devdeck/executive-review`. GitHub tooling per `AGENTS.md` §17: Git for pushes, `gh` (authenticated, `workflow` scope) as Git's credential helper, and the official remote GitHub MCP server in Claude Code's local scope. `devdeck/executive-review-snapshot` was an interim workflow-free copy made before the token had the `workflow` scope; it is **obsolete**, so use `devdeck/executive-review`. |

**Dependency graph of open work (verified, `MASTER_PLAN.md` §4).**

```
TASK-009 ─┬─> TASK-010 ─┬─> TASK-012 ─> TASK-015
          │             ├─> TASK-018 ─────────────┐
          │             ├─> TASK-020 ─> 021 ─> 022 ┴─> TASK-023 ─┐
          │             └─> TASK-026 ─────────────────────────────┼─> 027 ─> 028 ─> 029
          └─> TASK-013 ─┬─> TASK-014                               │
                        ├─> TASK-015, TASK-016                     │
                        └─> TASK-018, TASK-020                     │
TASK-017 (needs only TASK-011, DONE) ────────> TASK-024 ─> 025 ───┘
```

All 17 TODO tasks depend on TASK-009 directly or transitively. TASK-017 blocks only TASK-024.

## E. TASK-009 deep dive

**Acceptance (verified, plan row).** "Own session migration, durability and recovery. Verify legacy and fresh databases, injected write failure, invalid rows, crash recovery, and fresh restart IDs." Approved write scope: the nine paths in `task-009/CANDIDATES.md`.

**What the candidates already satisfy (reviewer-confirmed in the last three reviews).** Migration 0002 (legacy rows kept at version 1, fresh rows at version 2, constraints restored); transactional recovery and invalid-row isolation; injected write-failure rollback; crash recovery through `App::open` and fresh restart IDs; acknowledged renames; a bounded lifecycle writer; the shutdown deadline.

**Failure history (verified; details in `task-009/JOURNAL_TIMELINE.md` and `CODEX_SESSIONS.md`).** 10 charged runner attempts; 3 runner reviews and 4 supervisor-dispatched reviews.

| Round | Outcome |
|---|---|
| Attempts 1–4 (04:31–04:40Z) | The same independent check failed 4 times (exit 1, rustfmt-style diff in the injected write-failure test) → repeated-failure BLOCKED |
| Supervisor loop (10:01–10:41Z, outside the runner) | 4 implement/review rounds → patch `…174416` |
| Attempt 5 = supervisor patch | Gates PASS (42 tests). Review: shutdown reports success while a launch write is pending (row later `Lost`); crash recovery and fresh IDs not exercised through `App::open` |
| Attempt 6 (Codex) | fmt FAIL, then compile FAIL, and the hand-fixed version regressed S1. Rejected |
| Grant 1, attempt 5 = supervisor patch (pending-launch admission counter) | Gates PASS (45 tests). Review: (a) a failed rejection save still lets shutdown succeed; (b) `reap_scope` swallows systemctl failures |
| Grant 1, attempt 6 (Codex) | Reported "blocked" without editing. Charged |
| Grant 2, attempt 5 (Codex on supervisor patch `…184609`) | Moved the wait before the snapshot; one new test FAILED |
| Grant 2, attempt 6 (Codex) | Gates PASS (47 tests). Review: 2 × P1 + 1 × P2 (below) |

**Root causes of non-convergence (supervisor analysis: inferred, evidence-backed).**

1. **Two write authorities.** Lifecycle updates go through the writer task, but the shutdown and rejection paths also write directly with `Store::save` / `save_all`. Each local fix creates a new ordering race: late rejection vs. writer close, rejection vs. rename. The reviewer's P1 #1 names this directly.
2. **Launch is not cancellation-safe.** The initial durable write runs in the caller's future. Every fix that tracks it with guards or flags exposes a new cancellation edge (P1 #2).
3. **Review scope expands at task boundaries.** P2 (history beyond 50 records not reachable from the desktop) belongs to desktop IPC (TASK-010 owns `history_page` exposure), yet it is raised against TASK-009 because TASK-009's paging change narrows what the engine lists. The approved write scope has no desktop path.
4. **Tooling waste.** The Codex edit sandbox has no cargo or rustfmt, so worker code fails only on formatting or compilation (TASK-009 attempts 1–4 and 6 in round 1; TASK-017 attempt 6). After a review asks for repair, the runner re-dispatches Codex immediately, even when the supervisor already has a host-verified patch; Codex then rewrites it (grant 2, attempt 5) or no-ops (grant 1, attempt 6). Both are charged.
5. **Budget vs. loop cost.** Each review round costs one charged attempt plus a review. With new real findings every round, 6 attempts cannot converge.

**Current findings to resolve:** see `task-009/CANDIDATES.md` § "Unresolved findings".

**Strategies considered.**

| Strategy | Effect |
|---|---|
| A. Keep granting attempts (status quo) | Demonstrated not to converge. Each round burns 2 attempts and finds new edges |
| B. **Single ordering authority redesign** (supervisor recommendation) | Shutdown: close admission → wait for pending launches (within the deadline) → **then** close the writer. Rejections and all late states go through the writer only, with no direct `Store::save` from launch. The initial insert plus the resolution run in a spawned task owned by `App`, so caller cancellation cannot orphan a `Creating` row; drop the sticky flag in favour of reconciling at shutdown. This removes P1 #1 and #2 by construction instead of by guards |
| C. **Supervisor-candidate mode** in the runner | A requeue flag that sends a host-verified supervisor patch straight to gates and review, without a Codex edit. Still charged, and gates and review stay mandatory. Stops Codex from rewriting verified patches and from charged no-ops |
| D. Give the edit sandbox rustfmt and cargo (or run a non-charged `cargo fmt` before gates) | Removes formatting-only failures. A harness change, needs review |
| E. **Scope decision for P2** | Either (i) the owner defers P2 to TASK-010 (record the decision; the plan's digest-protected text is unchanged), or (ii) widen TASK-009's write scope to a minimal desktop change (keep `terminal_list` showing older history via `history_page`). (ii) touches IPC and needs plan authority |
| F. Split TASK-009 | E.g. 009a migration and recovery (reviewer-confirmed already) and 009b shutdown durability. Requires plan or register change authority |

**Supervisor technical recommendation.** B + C, and E(i). Implement B on the host and verify with the existing tests plus regressions for the rename interleaving and cancelled-launch cases. Add C (small runner change, independently reviewed). Defer P2 to TASK-010 by owner decision. Then grant 2 attempts. D is cheap and worth doing alongside C.

## F. TASK-017 deep dive

See `task-017/CANDIDATES.md`. In short: review findings across rounds were bounded parsing, `unsafe` environment writes in tests, title cloning and two selection defects. The latest viable candidate (`supervisor-host-verified.patch`) passes host Rust gates (42 tests) and is unreviewed. A known gap: it removed the 64-name scan bound, whereas the reviewer asked for reads to stay bounded. It conflicts with TASK-009 in `crates/app-core/src/lib.rs`; whichever integrates second must be rebased and re-verified on the host before requeueing.

## G. Executive decisions requested

1. **Recovery strategy for TASK-009**: choose among B, C, D, E and F (see `CURRENT_DECISION_REQUEST.md`).
2. **Context**: this supervisor session is long. Recommendation: start a **fresh** supervisor context for the next phase from `SESSION_HANDOFF.md` plus this folder rather than compacting, since all state is on disk (journal, patches, these documents).
3. **Task decomposition**: whether to split TASK-009 (F) or move P2 to TASK-010 (E).
4. **Reducing review loops**: give the reviewer the accepted-findings list and an explicit instruction to classify new findings as *blocking against the acceptance criteria* vs. *follow-up* (already policy in `.claude/rules/delegation-review.md`; the runner's review prompt does not enforce it). Run host gates before each requeue. Group several fixes per review round.
5. **Maximum autonomy**: C + D remove the two mechanical failure modes that currently need the supervisor. With TASK-009 unblocked, 17 tasks become schedulable.
6. **Token economy**: avoid supervisor-side review loops (4 extra review sessions in round 1). Keep one runner review per verified candidate. Use Codex medium effort for edits and reserve high effort for security or concurrency reviews.

## H. Decision P outcome (2026-12-08 ~22:10 UTC+7)

- Harness H1 (frozen acceptance basis rule): `devdeck/runner` `72b819c`, registered (journal event 733, coordinator SHA-256 `72569516…`). Rule line added to `.claude/rules/delegation-review.md` and the `independent-review` skill on `devdeck/implementation` (`550ef9f`) and `devdeck/runner`. The larger cleanup item B1 must build on H1 rather than add a second blocking rule. The cleanup prompt file was not on disk, so this note stands in for it.
- Frozen list: `docs/development/acceptance/TASK-009.md` v1 (`016da73`, sha256 `6ef8ade6…`); `docs/development/BACKLOG.md` (BL-001–BL-004).
- Codex mode S: one run, implemented N1–N5 with five regression tests. Host and runner gates PASS (60 tests). +1 grant used.
- Independent review: repair, 7 BLOCKING with valid bases (A4, A8, A9 ×3, A11, A13). Stop-loss reached: TASK-009 BLOCKED 6/6. Recommendation Q (split) is in `CURRENT_DECISION_REQUEST.md`.

## I. Decision Q outcome (2026-12-08 ~22:50 UTC+7)

- Split applied: TASK-009 = durable records and crash recovery; new TASK-030 = shutdown, ownership, process collection (blocks TASK-024). Plan digest `40e6fef7…`; harness gives TASK-030 TASK-009's scope and Rust gates and passes frozen acceptance files to workers.
- TASK-009 accepted by owner decision after one round (gates PASS, review repair with 3 BLOCKING → BACKLOG BL-007–BL-009, owner TASK-030). Integrated on `devdeck/runner` `f6ae746`.
- Runner unblocked; TASK-030 in progress under its frozen list v1.
