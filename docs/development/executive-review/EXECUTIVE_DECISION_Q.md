# TASK-009 split (option Q): plan edits, frozen lists and execution prompt (2026-12-08)

Author: Executive Supervisor (Claude, web). Basis: `devdeck/executive-review` @ `a228890` (`CURRENT_DECISION_REQUEST.md`, `task-009/BPRIME_REVIEWS.md` events 739–748, `task-009/decisionP-codex-modeS.patch` sha256 `e1597df2…`), `devdeck/runner` @ `7fce620` (`docs/MASTER_PLAN.md`, `TASKS.md`, `tools/devdeck_harness/coordinator.py`, `docs/development/BACKLOG.md`). The owner chose **Q**. Nothing here was built or run.

## Tóm tắt (Tiếng Việt)

- **Không đặt tên "TASK-009a/009b".** Harness chỉ nhận ID dạng `TASK-\d{3}` (`coordinator.py:21`), còn `SCOPES` đánh chỉ mục theo số. Vì vậy:
  - **009a = TASK-009, thu hẹp lại**: giữ ID, phụ thuộc và lịch sử journal.
  - **009b = TASK-030 mới**: phụ thuộc vào TASK-009.
  - Harness chỉ phải thêm 1 dòng `SCOPES[30]` và 1 dòng đưa file acceptance vào prompt của worker.
- **TASK-010 và TASK-013** vốn đã phụ thuộc TASK-009, nên tự động chỉ phụ thuộc 009a. **TASK-017** vốn chỉ phụ thuộc TASK-011: nó bị chặn vì xung đột code trong `lib.rs`, không phải vì phụ thuộc. **TASK-024** thêm phụ thuộc vào TASK-030, để bản release không thể bỏ qua phần shutdown.
- **009a còn đúng 1 finding mở là event 744**, chỉ là sửa test. 6 trong 7 finding blocking của P thuộc phần shutdown, đúng như dự đoán.
- **009b có thêm một "mô hình lỗi" khai báo trước**: runtime multi-thread, sink log không bị chặn, và chấp nhận mất có giới hạn khi SQLite hỏng, giống Zellij/tmux. Nhờ vậy 740 và 741 không còn là finding blocking. Kiểm tra độ đủ của test dựa trên một bảng mutant do người implement nộp. **BL-005 giao cho TASK-030** (mục A6).

## 1. Why the split falls where it does (evidence from P)

| Event | Basis (v1) | Area | Goes to |
|---|---|---|---|
| 739 | A8 | Cancelled launch / lease in test | TASK-030 |
| 740 | A9 | Pool acquisition after the deadline | TASK-030 (resolved by the bounded-loss rule plus the lease, see 030-A3) |
| 741 | A9 | Synchronous stderr logging stalls the executor | Outside the 030 fault model → BACKLOG BL-006 |
| 742 | A9 | Snapshot-collection test adequacy | TASK-030 |
| 743 | A11 | Lease test: admitted supervisor not yet spawned | TASK-030 |
| 744 | A4 | Crash fixture seeds only 2 states and does not observe process control | **TASK-009 (009a)** |
| 745 | A13 | Child-collection failure with successful scope cleanup | TASK-030 |
| 746 / BL-005 | (A12) | A failed deferred retry loses the deferred slot | TASK-030 |

A1–A3, A5, A7 and A14 drew no blocking finding in three review rounds. The persistence half is solid. The shutdown half has drawn 4 → 5 → 7 findings.

## 2. Exact plan and register edits

ID choice: keep `TASK-009` as 009a and add `TASK-030` as 009b. Renaming to `TASK-009a` would need changes to the ID regex, `SCOPES`, `task_scope`, the journal and the history. A new ID needs none of that, matches "Existing IDs stay stable", and keeps all TASK-009 evidence attached to 009a.

### 2.1 `docs/MASTER_PLAN.md` (§4 table): two edits and one new row

Replace the TASK-009 row with:

```
| **TASK-009** | 007, 008 | Own session migration, durable records and crash recovery. Verify legacy and fresh databases, injected write failure, invalid rows, crash recovery, and fresh restart IDs. Shutdown ordering, instance ownership and process-collection guarantees belong to TASK-030. |
```

Insert directly after it:

```
| **TASK-030** | 009 | Own shutdown durability, instance ownership and process collection. Verify the five-second deadline with pending launches and locked SQLite, cancelled launches, ownership-lease release, bounded lifecycle writes under pressure, and child collection on every post-spawn failure path. |
```

Replace the TASK-024 row's dependency cell `012, 014, 015, 016, 017, 023` with `012, 014, 015, 016, 017, 023, 030`, and leave its text unchanged.

Nothing else in the plan changes. The TASK-010 (`006, 009`), TASK-013 (`009, 011`) and TASK-017 (`011`) rows stay as they are: their dependency on 009 now means 009a.

### 2.2 `TASKS.md`

- Insert after the TASK-009 row:
  `| TASK-030 | Shutdown and ownership | TASK-009 | TODO | Codex | Approved acceptance in docs/MASTER_PLAN.md |`
- In the TASK-024 row, set Depends to `TASK-012, TASK-014, TASK-015, TASK-016, TASK-017, TASK-023, TASK-030`.
- Replace the digest in `Approved plan path and SHA-256: \`docs/MASTER_PLAN.md\`, \`<new sha256>\`.` with the SHA-256 of the edited plan file (compute with `sha256sum`, never by hand).
- Directly under that line add: `- Plan amendment 2026-12-08 (owner decision Q, docs/development/executive-review/EXECUTIVE_DECISION_Q.md): TASK-009 narrowed to durable records and crash recovery; TASK-030 added for shutdown, ownership and process collection; TASK-024 depends on TASK-030. Previous digest 84d0f3bb648f162926c63f95881fdc4c5d6c40746344d600f6738a819ef4d06c.`

`load_graph` checks that every register row's dependencies equal the plan's, and that the register equals the plan rows plus TASK-001…004. Both edits are needed together.

### 2.3 Harness (two lines plus tests; coordinator revision changes)

1. `coordinator.py`, after the `SCOPES = dict(zip(range(6, 30), …))` block: `SCOPES[30] = SCOPES[9]  # TASK-030 split from TASK-009 (plan amendment Q)`. Without it `task_scope("TASK-030")` raises `KeyError`.
2. `task_prompt`: when the frozen acceptance file exists at the base (reuse the H1 loader), append it verbatim to the worker prompt (bounded by `ACCEPTANCE_LIMIT`). The worker today sees only the plan row and an 1,800-character previous finding, so a runner-dispatched TASK-030 would never see its frozen list.
3. Tests:
   - `load_graph` accepts the amended plan and register.
   - `task_scope("TASK-030") == task_scope("TASK-009")`.
   - The worker prompt contains the acceptance text when the file exists, and is unchanged when it does not.

### 2.4 Re-registration (journal; backup and event rows)

`config_run` refuses to run when `run.plan` or `run.coordinator` differ from what was registered. Do what was done for HARNESS-004 at event 733:

1. Back up the journal to `journal-before-plan-amendment-Q-<ts>.db`.
2. In one transaction, update `run.plan` to the new digest and `run.coordinator` to the new revision.
3. Add an event row for each (task `HARNESS-004`): "Plan amendment Q registered: plan <old> → <new>; coordinator <old> → <new>; owner decision 2026-12-08".

`seed()` inserts TASK-030 as TODO on the next run (`INSERT OR IGNORE`).

## 3. Frozen acceptance lists

Both files use the H1 format (rows `| A<n> |`). The rules section of v1 (BLOCKING only with basis `A<n>`, `REGRESSION` with the base behaviour named, or `SECURITY`; all else goes to BACKLOG; "handled" = implemented plus a test that fails when the behaviour is removed) applies unchanged. The A-numbers restart in each file; the "was" column keeps traceability to v1.

### 3.1 `docs/development/acceptance/TASK-009.md`, v2 (009a: durable records and crash recovery)

Scope note: the candidate also contains the B′ shutdown, lease and process-control code. Here that code is only required to keep its existing tests passing. Its guarantees are **owned by TASK-030** and are not acceptance items of TASK-009. A finding about shutdown, ownership, cancellation or process collection is FOLLOW-UP (owner TASK-030). The only exception is `REGRESSION` that names a test passing on the base commit, or a reproducible scenario that worked on the base and fails with the diff.

| ID | Situation that must be handled | Was (v1) | Evidence |
|---|---|---|---|
| A1 | Legacy DB with valid and invalid rows upgrades through migration 0002: legacy rows are kept at version 1, fresh rows are written at version 2, migration 0001 is unchanged. | A1 | F1 tests |
| A2 | Invalid or unsupported rows are skipped, retained on disk, and do not hide valid rows, including invalid UTF-8 at a page boundary. | A2 | F2 tests |
| A3 | An injected write failure rolls back the transaction, reaches the caller, and leaves in-memory state unchanged. | A3 | existing tests |
| A4 | Crash recovery through `App::open`: rows in **every** non-final `SessionState` (all variants for which `finished()` is false), including rows with recorded PID or scope metadata, become `Lost`. A controlled scope-manager fixture records **zero** process-control calls during open and recovery. | A4 | **open: event 744** |
| A5 | Restart creates a new persisted ID. All completed history (≥ 51 records) stays listable and restartable through the engine after reopen. | A5 | F5, F12 tests |
| A6 | Initial state is durable before spawn, and a rejected launch is written through the single writer (it never reopens as a spawned session). | A6, persistence half | F11 tests |
| A7 | One writer, FIFO order, current state at write time: during normal operation an acknowledged rename is never overwritten by an older snapshot. | A7, without the across-deadline clause | F14 test and mutant |
| A8 | No existing synchronous desktop command waits on SQLite. `Engine::rename` queues and returns; `App::rename` awaits the commit. | A14 | F4 test |

Non-goals: everything in v1's non-goals, plus all TASK-030 items.

### 3.2 `docs/development/acceptance/TASK-030.md`, v1 (009b: shutdown, ownership, process collection)

**Declared fault model.** Findings outside it are FOLLOW-UP (BACKLOG). Proven tools do the same: Zellij and tmux-continuum accept bounded loss.

- Desktop runtime: Tokio multi-thread runtime, as Tauri uses. A `current_thread` runtime is used only where a test states it.
- Log and stderr sinks do not block indefinitely. A stalled sink is out of scope (BL-006).
- SQLite pool and `synchronous` mode as configured. Power-loss durability is out of scope.
- One DevDeck instance per data directory: the lease holder is the only writer.

**Bounded-loss rule.**
- If SQLite stays unwritable, lifecycle states may be lost across a crash (they recover as `Lost`). The conditions: the session shows degraded persistence and shutdown returns `Err`.
- A write that completes after shutdown has returned `Err` is acceptable while this instance still holds the lease. This resolves event 740 by design, as long as A5 holds.

**Test-adequacy rule.** The implementer adds `docs/development/acceptance/TASK-030-mutants.md`: for each item, one named mutant (code change) and the test that kills it. A test-adequacy finding is BLOCKING only if a listed mutant survives or an item has no mutant. Other adequacy ideas go to BACKLOG.

| ID | Situation that must be handled | Was (v1) | Known open gap |
|---|---|---|---|
| A1 | If shutdown returns `Ok`, no session that never spawned recovers as `Lost`. | A6, shutdown half | — |
| A2 | Dropping the `App::launch` caller future cannot leave a `Creating` entry, leak a live slot, or make later shutdowns fail. The test awaits `App::close()` (or waits for lease release) before reopening. | A8 | event 739 |
| A3 | Shutdown returns within 5 s. `Ok` requires that every launch resolved durably, every supervisor exited, zero scopes are unreaped and the final batch was acknowledged before the deadline. The deadline wins a tie. No queued work is **submitted** after the deadline. Snapshot collection runs off the executor, and a test shows shutdown reaching its deadline while the collector is still blocked. Late completion follows the bounded-loss rule. | A9 | event 742 (740 resolved by the rule; 741 is BL-006) |
| A4 | Shutdown stops every running terminal even while another launch waits on a locked SQLite. | A10 | — |
| A5 | The lease is held until no task of this instance can write or spawn, **including an admitted supervisor that has not yet spawned its child**. Admission is closed before the lease is released. | A11 | event 743 |
| A6 | Lifecycle persistence uses bounded memory, never blocks the PTY thread, and serves a deferred exit within a bounded number of actor iterations under sustained pressure. A deferred retry that fails keeps its entry for the next retry while the app runs. | A12 + BL-005 | event 746 / BL-005 |
| A7 | On every post-spawn path the direct child is collected or counted as unreaped. A child-collection failure with successful scope cleanup makes shutdown fail. | A13 | event 745 |
| A8 | Tests signal only DevDeck-owned handles. | A15 | — |
| A9 | An acknowledged rename survives the final batch and a shutdown deadline. | A7, across-deadline clause | — |

Non-goals: v1 non-goals; anything outside the fault model.

### 3.3 BACKLOG updates

- BL-005: set Owner to `TASK-030` (A6).
- Add BL-006 | `TASK-025` | TASK-009 decision-P review, event 741 | Failed-write logging can block an executor if the stderr sink stalls. Outside the TASK-030 fault model. Revisit in stabilisation (for example a non-blocking tracing writer, if the dependency is approved).
- Add a note to event 740 in `BPRIME_REVIEWS.md` and a line in BACKLOG: "resolved by the TASK-030 bounded-loss rule plus A5; no separate entry."

### 3.4 Draft frozen list for TASK-017 (write it before requeueing 017)

| ID | Situation | Plan source |
|---|---|---|
| A1 | Several MPRIS players: selection is Playing > Paused > Stopped, ties broken by bus name; a player whose `Metadata` read fails is skipped. | multiple sources |
| A2 | Reads are bounded: at most 64 names per poll from a rotating offset, 8 concurrent reads, 2 s per read; with more than 64 players every player is read within ⌈N/64⌉ polls (test with more than 64). | multiple sources, review |
| A3 | The bus disappears and returns: reconnect with backoff, status `Unavailable` meanwhile. | reconnect |
| A4 | No session bus: `Unavailable`, no panic, no `unsafe` environment writes in tests. | absent bus |
| A5 | Title, artist and album are sanitised and bounded before cloning or display; arrays are bounded. | sanitized metadata |
| A6 | Read-only: no player method is called. | release exclusions |
| A7 | Real-player check: `examples/mpris_probe` against a real player on the host (evidence recorded, or NOT RUN with the reason). | real player |

## 4. Bounded attempts

- **TASK-009 (009a):** grant +2 (6 → 4), only via `--candidate`. Round 1 = the P candidate plus the event-744 test fix. If repair, round 2 fixes only BLOCKING findings with a valid v2 basis. If still not accepted: stop and escalate to the Executive Supervisor.
- **TASK-030:** runner-dispatched Codex (with the toolchain, and with the frozen list via §2.3). Standard budget, plus a supervisor stop-loss: if the BLOCKING count does not strictly decrease across two consecutive reviews, `stop` and escalate. TASK-030 blocks only TASK-024, so the runner continues other work meanwhile.
- **TASK-017:** as in `EXECUTIVE_DECISION.md` §4 (+2, `--candidate`), with the frozen list from §3.4.

---

# EXECUTION PROMPT FOR CLAUDE CODE

Paste this whole file into a **fresh** Claude Code session in the main DevDeck worktree.

```text
DEVDECK — EXECUTE OPTION Q: SPLIT TASK-009 (009a = TASK-009, 009b = TASK-030), LAND 009a, UNBLOCK THE RUNNER

You are Claude Code (Opus, medium), DevDeck Tech Lead (CLAUDE.md, AGENTS.md §13). Fresh session; all state is on disk. The owner approved option Q (it changes docs/MASTER_PLAN.md; this document is that approval's specification). Treat the document pasted above this prompt as the decision. Do not ask routine questions. Report in Vietnamese, AGENTS.md §16 format, one report per phase.

## 0. Orient
- Read CLAUDE.md, SESSION_HANDOFF.md, CURRENT_DECISION_REQUEST.md, task-009/BPRIME_REVIEWS.md (events 739–748) and CANDIDATES.md on devdeck/executive-review. Verify: devdeck/runner @ 7fce620 (explain any difference); service not running a task; TASK-009 BLOCKED 6/6; TASK-017 BLOCKED; owner's uncommitted apps/desktop/src-tauri/Cargo.toml edit untouched.
- Note: the runner service is a transient systemd-run unit. Do NOT run `systemctl --user reset-failed` on it; restart with the documented systemd-run command only.
- Record the pasted document as docs/development/executive-review/EXECUTIVE_DECISION_Q.md, mark CURRENT_DECISION_REQUEST.md "decided: Q", commit and push devdeck/executive-review (§17 checkpoint D).

## 1. Plan amendment + harness (one commit on devdeck/runner, runner stopped)
1. Apply §2.1 to docs/MASTER_PLAN.md exactly (TASK-009 row text; new TASK-030 row after it; TASK-024 deps + 030). No other plan edits.
2. Apply §2.2 to TASKS.md (TASK-030 row; TASK-024 deps; new digest computed with `sha256sum docs/MASTER_PLAN.md`; amendment line with the previous digest).
3. Apply §2.3: `SCOPES[30] = SCOPES[9]`; the worker prompt includes the frozen acceptance file when one exists at the base; tests for load_graph on the amended files, task_scope("TASK-030"), and the worker-prompt inclusion. Run `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness` → must PASS.
4. Write docs/development/acceptance/TASK-009.md v2 (§3.1, verbatim, including the scope note) and docs/development/acceptance/TASK-030.md v1 (§3.2, verbatim, fault model, bounded-loss and test-adequacy rules). Apply the §3.3 BACKLOG edits.
5. One fresh read-only Codex review of this commit (gpt-6.2-sol, medium; the harness diff is small). At most one repair round. Commit with the attribution lines.
6. Re-register (§2.4): back up the journal (journal-before-plan-amendment-Q-<ts>.db); in one transaction update run.plan and run.coordinator and add the event rows. Run `status` and confirm TASK-030 appears as TODO with deps TASK-009, and TASK-024 lists TASK-030.
7. Push devdeck/runner (scan first).

## 2. Land 009a (TASK-009 under acceptance v2)
1. Scratch clone (git clone --no-local) at the runner HEAD from step 1. Apply task-009/decisionP-codex-modeS.patch (sha256 e1597df2…; `git apply --check` first).
2. Fix event 744 only (v2 A4), via ONE Codex mode-S run (as in CLAUDE_LEAD_CODEX_WORKER_PROMPT §1c / EXECUTIVE_DECISION_P §3: workspace-write, approval never, network off, pinned toolchain, offline). HANDOFF: acceptance v2 verbatim; event 744 verbatim; "In crates/app-core/tests/recovery.rs (and only if strictly needed a test fixture inside the nine approved paths), seed one row per non-final SessionState variant, including rows with recorded pid/scope metadata, reopen via App::open with a controlled ScopeManager fixture (scripts that append every invocation to a file), assert every row is Lost and the fixture recorded zero calls. Do not change non-test code. Run cargo fmt --all, clippy and the three crate test suites before reporting." Claude makes no code edits except `cargo fmt --all`. If the test exposes a real recovery defect, Codex may fix it within the nine paths and must report it explicitly.
3. Host gates: cargo fmt --all -- --check; cargo clippy --locked --offline --workspace --all-targets -- -D warnings; cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal; cargo build --locked --offline -p devdeck-desktop --features custom-protocol (copy a prebuilt frontend dist/ into the scratch clone if needed, as before; the candidate changes no frontend file). All must PASS, or stop and report.
4. Grant +2 for TASK-009 (backup journal-before-budget-grant-<ts>.db; attempts 6 → 4; event "Executive decision Q 2026-12-08: TASK-009 narrowed to 009a, acceptance v2 <sha256>, +2 via --candidate"). `requeue TASK-009 --candidate <patch>`. Restart the service with the documented systemd-run command.
5. ACCEPT → integrated. Push (checkpoint A). Copy FOLLOW-UPs into BACKLOG.md (shutdown-area ones → owner TASK-030).
   REPAIR with a valid v2 basis → one more Codex mode-S run on BLOCKING findings only, host gates, `requeue --candidate` (attempt 6). Still not accepted → stop, preserve, escalate to the Executive Supervisor through the executive export (checkpoint B/E). Findings citing shutdown/ownership without a named base test or base scenario must have been downgraded by H1; if one was not, report it, do not work on it.

## 3. After 009a: runner continues; TASK-030 and TASK-017
- The runner now selects ready tasks itself (TASK-010, TASK-013, TASK-030, …). Do not re-implement runner work.
- TASK-030 runs through the runner (Codex with toolchain; the worker and reviewer both get acceptance/TASK-030.md). Watch its reviews: if the BLOCKING count does not strictly decrease across two consecutive reviews, `stop` the runner, leave TASK-030 BLOCKED with evidence, restart the runner on other work if possible, and escalate. TASK-030 blocks only TASK-024.
- TASK-017: write docs/development/acceptance/TASK-017.md from §3.4 (commit on devdeck/runner). Rebase task-017/supervisor-host-verified.patch onto the integrated HEAD, implement the bounded rotating scan (A2) via one Codex mode-S run, run host Rust gates plus `npm ci && npm run build && npm test` in apps/desktop (NOT RUN with the reason if node/Playwright are unavailable on the host). Requeue only when no runner task touching apps/desktop/src-tauri/src/main.rs, crates/app-core/src/lib.rs or apps/desktop/src/* is IN_PROGRESS; rebase onto the latest HEAD right before. Grant +2 (same procedure), `requeue TASK-017 --candidate`. Not accepted after two rounds → leave BLOCKED (blocks only TASK-024), record, continue.

## 4. Non-negotiables
No sudo, host/global config changes, new dependencies or lockfile edits. The only MASTER_PLAN edits are those in §2.1, and the digest is re-registered as specified. Never weaken a gate or test. Every manual journal change has a backup and an event row. Independent review is mandatory for TASK-009, TASK-017, TASK-030 and the harness change. Never commit the owner's Cargo.toml edit. Never read or print secrets; scan before every push; no force push or history rewrite. Signal only DevDeck-owned processes.

## 5. Context
Update SESSION_HANDOFF.md and push after 009a is integrated (checkpoint C), then recommend a fresh session for the TASK-030/TASK-017 phase.
```
