# TASK-009, option P: frozen acceptance list, reference patterns and execution prompt (2026-12-08)

Author: Executive Supervisor (Claude, web). Basis: `devdeck/executive-review` @ `c0f8856` (`CURRENT_DECISION_REQUEST.md`, `task-009/FINDINGS_LEDGER.md` F1–F19, `task-009/BPRIME_REVIEWS.md`) and `devdeck/runner` @ `f726746` (harness after C+D). The owner chose **P**. Nothing here was built or run.

## Tóm tắt (Tiếng Việt)

- Các công cụ đã được kiểm chứng (Zellij, tmux-resurrect/continuum) **chấp nhận mất một khoảng trạng thái nhỏ** và không bao giờ gắn lại process cũ. Reviewer của DevDeck thì mỗi vòng lại đào sâu thêm một tầng race. Vì vậy phải **đóng băng** tiêu chí: 15 mục A1–A15 dưới đây. Finding nào không vi phạm một mục A, không phải regression so với base và không phải lỗi bảo mật thì đưa vào BACKLOG.
- Cả 5 finding của attempt 6 đều nằm trong danh sách (A9, A11, A12, A13, A15). Codex có **đúng 1 attempt** để sửa chúng. Không đạt thì TASK-009 dừng hẳn và đề xuất phương án Q (tách task).
- **Cần sửa harness, nhưng chỉ một chỗ nhỏ (H1):** reviewer phải ghi rõ căn cứ `A<n>`, `REGRESSION` hoặc `SECURITY` cho mỗi finding BLOCKING. Nếu không, runner tự hạ finding đó xuống FOLLOW-UP. H1 chính là phần "luật blocking" của B1 trong prompt cleanup. B1 **chưa** được merge, nên chỉ làm lát cắt này bây giờ; phần còn lại của B1 dùng lại H1, không làm trùng.
- Codex chạy ở **mode S** đúng như prompt "Claude lead / Codex worker": Claude gọi `codex exec` trong sandbox, có toolchain, với HANDOFF chứa đủ 5 finding. Sau đó candidate đi qua runner bằng `--candidate` để chạy gate và review độc lập.

## 1. What proven projects do (reference patterns)

| Source | Pattern | Failure scenarios it handles | What it deliberately does **not** handle |
|---|---|---|---|
| **Zellij session resurrection** ([docs](https://zellij.dev/documentation/session-resurrection)) | Serialises layout, pane commands and cwd periodically (default every 60 s) into a cache folder. A small SQLite index maps names to ids, so a rename does not rewrite the layout. On resurrect, commands are **not** run automatically: each pane shows "Press ENTER to run". | App crash or reboot: the layout comes back; the user consciously restarts commands. Rename is cheap and independent of layout writes. | No process reattachment. Up to one interval of state can be lost. No guarantee that the final state at exit is on disk. |
| **tmux-resurrect / tmux-continuum** ([resurrect mirror](https://sourceforge.net/mirror/tmux-resurrect/), [continuum FAQ](https://github.com/tmux-plugins/tmux-continuum/blob/master/docs/faq.md)) | Saves windows, panes, layout, cwd and a list of supported commands to text files. Continuum autosaves (first save 15 min after start, so a fresh start never immediately overwrites a good save). Restore re-issues only supported commands. | Reboot or tmux crash: structure and cwd are restored. A bad start does not clobber the last good snapshot. | "Some running processes cannot be resurrected fully." No exit-status durability, no shutdown-time guarantee. |
| **Tokio actor pattern** ([Alice Ryhl, Actors with Tokio](https://ryhl.io/blog/actors-with-tokio/)) | One task owns the state. Handles send enum messages over a **bounded** mpsc; replies come back on a oneshot. The actor stops when every sender is dropped. | Ordering (FIFO), no shared mutable state, back-pressure. | Warns against bounded-channel cycles (deadlock) and handles kept alive by the actor itself (shutdown never happens). |
| **Tokio graceful shutdown** ([tokio.rs](https://tokio.rs/tokio/topics/shutdown)) | Three steps: decide to shut down, signal with a `CancellationToken`, wait with a `TaskTracker` (`close()` then `wait()`). | Detached tasks are tracked, so shutdown waits for every spawned task, including ones whose caller went away. | Says nothing about deadlines; bounding the wait is the application's job. |
| **SQLite WAL** ([WAL docs](https://www.sqlite.org/wal.html), [durability note](https://www.agwa.name/blog/post/sqlite_durability)) | One writer at a time; readers do not block the writer. `synchronous=FULL` syncs the WAL on each commit; `NORMAL` can lose the last commits on power loss (not on an application crash). | Application crash: committed transactions survive. Busy writer: `busy_timeout` / `SQLITE_BUSY`. | Power-loss durability is a `synchronous` setting, not something application code can add. |

**Lessons for DevDeck**

1. DevDeck already matches the proven *restore* model: interrupted sessions come back as `Lost` with "Start a fresh shell", never reattached, and restart gets a new ID. Those parts (F1, F2, F5, F12) were accepted by reviewers long ago.
2. The non-convergence is entirely in *shutdown and ownership races*. Proven tools avoid that area by accepting bounded loss. DevDeck's plan does ask for more (persist before spawn, acknowledge after commit, a 5 s deadline, never report success falsely). That is fine, but it must be a **closed** list of situations. Otherwise every review can probe one layer deeper, which is what F16–F19 and then N1–N5 show.
3. Two concrete techniques to reuse: **TaskTracker semantics** for detached launches (the lease is released only after the tracker is closed and empty), which fixes N1; and **deadline-wins tie-breaking** (`biased` select with the deadline arm first) plus `spawn_blocking` for snapshot collection, which fixes N3.

## 2. FROZEN acceptance list for TASK-009 (v1, 2026-12-08)

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

| ID | Situation that must be handled | Existing evidence (supervisor claim; reviewer verifies) | Source |
|---|---|---|---|
| **A1** | Legacy DB with valid and invalid rows upgrades through migration 0002: legacy rows are kept at version 1, fresh rows are written at version 2, migration 0001 is unchanged. | F1 tests | Plan row |
| **A2** | Invalid or unsupported rows are skipped, retained on disk, and do not hide valid rows, including invalid UTF-8 at a page boundary. | F2 tests | Plan row |
| **A3** | An injected write failure rolls back the transaction, reaches the caller, and leaves in-memory state unchanged (rename not applied). | `rejected_metadata_write_reaches_the_rename_caller`, persistence tests | Plan row |
| **A4** | Crash recovery through `App::open`: every non-final row becomes `Lost`, and no old PID or scope is signalled. | F12 test | Plan row, §3 |
| **A5** | Restart creates a new persisted ID. All completed history (≥ 51 records) stays listable and restartable through the engine after reopen. | F5, F12 tests | Plan row, I6 |
| **A6** | Initial state is durable before spawn. If shutdown returns `Ok`, no session that never spawned is recovered as `Lost`. A rejection is written through the single writer. | F11 tests | §3 |
| **A7** | One writer, FIFO order, current state at write time: an acknowledged rename is never overwritten by an older snapshot, including across a shutdown deadline. | F8, F14 tests and mutant | §3, I1–I3 |
| **A8** | Dropping the `App::launch` caller future cannot leave a `Creating` entry, leak a live-session slot, or make later shutdowns fail. | F15 test | I4 |
| **A9** | Shutdown returns within the 5 s deadline. It returns `Ok` only if every launch resolved durably, every supervisor exited, zero scopes are unreaped and the final batch was acknowledged **before** the deadline: the deadline wins a tie with the acknowledgement. No queued work is submitted after the deadline. Potentially blocking snapshot collection does not run on an async executor thread. An already submitted commit is still reconciled. | F3, F10, F17 tests; **N3 open** | §3, I5 |
| **A10** | Shutdown stops every running terminal even while another launch waits on a locked SQLite. | F6, F7 tests | I5 |
| **A11** | The `instance.lock` lease is held until no task of this instance can write SQLite **or spawn a process**, including detached launches whose caller was cancelled and whose `App` was closed or dropped. Admission is closed before the lease is released. | F16 test; **N1 open** | I4, ownership |
| **A12** | Lifecycle persistence uses bounded memory, never blocks the PTY thread, and guarantees service: under sustained queue pressure (for example continuous renames), a deferred exit status is committed within a bounded number of actor iterations, without a final batch. | F18 tests; **N4 open** | §3 "bound lifecycle writes" |
| **A13** | On every post-spawn path (graceful stop, failed SIGHUP, failed forced scope kill, scope activation failure, other post-spawn errors), the direct child is collected, or it is counted as unreaped so shutdown fails. Shutdown `Ok` requires both child collection and scope cleanup. | F13, F19 tests; **N2 open** | §3 process control |
| **A14** | No existing synchronous desktop command waits on SQLite. `Engine::rename` queues and returns; `App::rename` awaits the commit. | F4 test | I6 |
| **A15** | Tests signal or kill only through DevDeck-owned handles (child or scope), never a numeric PID. | **N5 open** | `AGENTS.md` process rules |

**Explicit non-goals (always FOLLOW-UP, never blocking for TASK-009):**

- Async rename IPC, desktop exit awaiting reconciliation, history paging IPC and UI → TASK-010.
- Native restart command and UI journey → TASK-012.
- Power-loss durability beyond the configured SQLite `synchronous` mode.
- Writers other than the lease holder.
- Load beyond the plan caps (32 live sessions, 16 ended outputs).
- Performance tuning, refactors, style, documentation wording.
- New race classes in areas not named in A1–A15, unless they are a `REGRESSION` or `SECURITY`.

**Mapping of the 5 open attempt-6 findings (N1–N5)**

| N | Finding (`BPRIME_REVIEWS.md` events 724–728) | Item | Minimal fix direction |
|---|---|---|---|
| N1 | A detached launch can outlive the lease after `App::close` or drop | A11 | Track launch tasks as in TaskTracker. On close or drop, close admission first. The actor releases the lease only after the tracker is closed and empty and the queue has drained. A launch that resumes after close rejects through the writer, or fails without spawning. Test: cancel the caller, close `App` during the insert, release the lock, assert no PTY was spawned and a second `App::open` sees `Failed` or no live process |
| N2 | Remaining post-spawn error paths drop the child uncollected | A13 | Make one owner of the `Child` handle the guaranteed `kill` + bounded `wait` path. Every `?` after spawn routes through it. Tests: forced scope kill fails; scope activation fails |
| N3 | The final batch is accepted when the ack and the deadline are ready together; collection runs on the executor | A9 | `tokio::select! { biased; _ = sleep_until(deadline) => Err, ack => … }`, or check `Instant::now() < deadline` after receiving the ack. Snapshot collection goes in `spawn_blocking`. Test with a paused clock or a forced tie |
| N4 | Deferred writes can starve and are unbounded | A12 | One deferred slot per session (dedup, current state), bounded by the live plus ended session caps. Alternate service (or serve deferred first) so each deferred entry is served within K iterations. Test: continuous renames, an exit is committed within the bound, reopen without a final batch |
| N5 | A test kills a numeric PID | A15 | Use the owned child or scope handle for cleanup |

## 3. Harness and rules edits (only what is needed)

Checked on `devdeck/runner` @ `f726746`: the C+D change already classifies BLOCKING/FOLLOW-UP and passes a ledger to the reviewer. It does **not** close the list. "An AGENTS.md or approved-plan invariant" is open-ended, so every new race qualifies.

B1 in `harness-cleanup/CLEANUP_AND_AUTONOMY_PROMPT.md` would enforce "blocking only if it cites a criterion or a regression" in code. B1 has **not** landed (handoff: pending), and it is larger (JSON ledger, task table). So land only its blocking-rule slice now:

- **H1 (≈40 lines + tests).** If `docs/development/acceptance/<TASK-ID>.md` exists at the base commit:
  - Include it verbatim in the reviewer prompt.
  - Add a required `basis` field to each finding (`A<n>` | `REGRESSION` | `SECURITY` | `NONE`).
  - In `classify_review`, downgrade a BLOCKING finding to FOLLOW-UP (owner `BACKLOG`) when its basis is `NONE`, names an `A<n>` absent from the file, or is `REGRESSION` without a named base behaviour. Record the downgrade in the journal.
  - Record the acceptance file's SHA-256 in the attempt-start event.
  - Without that file, behaviour is unchanged.
  - When B1 lands later, it must build on H1, not add a second rule.
- **Not needed now:** widening the 1,800-character previous-finding cut in `task_prompt`. In this plan Claude dispatches Codex directly in mode S with a HANDOFF that contains the full findings, and the runner only gates and reviews via `--candidate`. That cut matters only for runner-dispatched Codex edits, and B1 already covers it.
- **Rules:** one line in `.claude/rules/delegation-review.md`, and in the `independent-review` skill: "When `docs/development/acceptance/<TASK>.md` exists, only findings citing an item, a regression with the base behaviour named, or security block; everything else goes to `docs/development/BACKLOG.md`." No `AGENTS.md` change is needed.

---

# EXECUTION PROMPT FOR CLAUDE CODE

Paste this whole file into a **fresh** Claude Code session in the main DevDeck worktree.

```text
DEVDECK — EXECUTE OPTION P FOR TASK-009 (FROZEN ACCEPTANCE, ONE CODEX ATTEMPT)

You are Claude Code (Opus, medium), DevDeck Tech Lead (CLAUDE.md, AGENTS.md §13). Fresh session; state is on disk. The owner chose option P from docs/development/executive-review/CURRENT_DECISION_REQUEST.md. The frozen acceptance list A1–A15, the N1–N5 mapping and harness edit H1 are in the document pasted above this prompt; treat that document as the decision. Do not ask the owner routine technical questions. Report in Vietnamese, AGENTS.md §16 format.

## 0. Orient
- Read CLAUDE.md, SESSION_HANDOFF.md, CURRENT_DECISION_REQUEST.md, task-009/FINDINGS_LEDGER.md and task-009/BPRIME_REVIEWS.md on devdeck/executive-review. Verify: runner service stopped; TASK-009 BLOCKED 6/6; devdeck/runner @ f726746 (or later, explain any difference); owner's uncommitted apps/desktop/src-tauri/Cargo.toml edit untouched.
- Record the pasted document as docs/development/executive-review/EXECUTIVE_DECISION_P.md, mark CURRENT_DECISION_REQUEST.md "decided: P", commit and push devdeck/executive-review (§17 checkpoint D).

## 1. Harness H1 (the blocking-rule slice of cleanup B1; skip only if B1 already landed it)
- Acceptance file docs/development/acceptance/<TASK-ID>.md read at the attempt base; included verbatim in the reviewer prompt; required finding field `basis` (A<n> | REGRESSION | SECURITY | NONE); classify_review downgrades BLOCKING to FOLLOW-UP (owner BACKLOG) when basis is NONE, an unknown A-id, or REGRESSION without the base behaviour named; downgrades and the file's SHA-256 are journal events. No acceptance file → unchanged behaviour.
- Unit tests for each rule; run `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness`. One fresh read-only Codex review (gpt-6.2-sol, high), at most one repair. Commit on devdeck/runner and register per HARNESS-004 practice. Add the one-line rule to .claude/rules/delegation-review.md and the independent-review skill. Do not implement the rest of B1 now; note in the cleanup prompt's B1 that it must reuse H1.

## 2. Freeze the list
- On devdeck/runner add docs/development/acceptance/TASK-009.md: the "FROZEN acceptance list" section verbatim (rules, A1–A15, non-goals). Add docs/development/BACKLOG.md seeded with every FOLLOW-UP already recorded for TASK-009 (BPRIME_REVIEWS events 715–718, 729–731) with owners. Commit both. From now on you may not edit TASK-009.md; changing it needs a new executive decision.
- Write the findings ledger for the runner (<state>/task-009-findings.md): F1–F19 plus N1–N5, each mapped to its A-id, with status. N1–N5 = open.

## 3. One Codex attempt in mode S, then runner gates and review
Mode S = exactly as defined in /codex-delegation CLAUDE_LEAD_CODEX_WORKER_PROMPT.md §1c (if that file is not on disk, use: `codex exec -s workspace-write -c approval_policy="never"`, network off, pinned toolchain on PATH, CARGO_TARGET_DIR and CARGO_NET_OFFLINE set, --json, --output-schema). Never mode Y for this task.
1. Scratch clone (git clone --no-local) at the current runner HEAD; apply task-009/bprime-attempt6-supervisor.patch (sha256 6df18930…). Check with `git apply --check` first.
2. Write HANDOFF.md (AGENTS.md §13 handoff contents): the frozen list A1–A15 and non-goals verbatim; N1–N5 verbatim from BPRIME_REVIEWS.md events 724–728 with the fix directions from the pasted document; the nine approved paths; "Fix N1–N5 only. Keep every existing test; never weaken an assertion. Add one regression per N item that fails without its fix. Run cargo fmt --all, cargo clippy --locked --offline --workspace --all-targets -- -D warnings, and cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal before reporting. Touch nothing else." Model gpt-6.2-sol, medium (complex work per AGENTS.md §13).
3. Run Codex ONCE (background, classify only after exit). A provider, quota or infrastructure failure may be retried per AGENTS.md §13; an implementation failure may not. Claude makes NO code edits to the result. The only permitted touch is `cargo fmt --all`.
4. Verify on the host: the four host gates from EXECUTIVE_DECISION.md (fmt, clippy, the three crate test suites, desktop build). Check that the diff stays within the nine paths. If a gate fails → step 4 STOP-LOSS (do not requeue).
5. Grant exactly +1: back up the journal (journal-before-budget-grant-*.db), set attempts 6 → 5, and add an event row "Executive decision P 2026-12-08: +1 attempt, Codex mode S fix of N1–N5, frozen TASK-009 acceptance v1 <sha256>" in one transaction. Then `requeue TASK-009 --candidate <patch>` and restart devdeck-development. Do not intervene while it runs.

## 4. Outcome (no further attempts in any case)
- ACCEPT → integrated. Push (§17 checkpoint A). Copy the review's FOLLOW-UPs into BACKLOG.md. Let the runner continue (TASK-010, TASK-013, …). Then do TASK-017 per EXECUTIVE_DECISION.md §4 (rebase, bounded rotating scan, +2, --candidate), and write docs/development/acceptance/TASK-017.md as a frozen list before requeueing it.
- REPAIR with at least one BLOCKING finding that has a valid basis, or a gate failure that fmt normalisation does not fix → STOP-LOSS. TASK-009 stays BLOCKED; preserve the candidate. Update EXECUTIVE_CONTEXT.md, CURRENT_DECISION_REQUEST.md (recommend Q: split TASK-009, with the exact A-items each part would own) and SESSION_HANDOFF.md, then push. Owner approval is required for Q because it changes MASTER_PLAN.
- If the reviewer's findings are all downgraded by H1, the runner accepts. Check that every downgrade was correct (not a real A-item failure mislabelled). If one was wrong, report it instead of integrating silently.

## 5. Non-negotiables
No sudo, host or global config changes, new dependencies or lockfile edits. Never edit docs/MASTER_PLAN.md. Never weaken a gate or test. Journal changes always get a backup and an event row. Independent review is mandatory. Never commit the owner's Cargo.toml edit. Never read or print secrets; scan before every push; no force push or history rewrite. Signal only DevDeck-owned processes.

## 6. Context
Compact after the harness commit if context exceeds ~60%. After the TASK-009 outcome, update SESSION_HANDOFF.md, push, and recommend a fresh session for the next phase.
```
