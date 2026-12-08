# Executive decision 2026-12-08 — TASK-009 / TASK-017 recovery

Recorded verbatim from the Executive Supervisor's instruction to the Tech Lead session (no separate decision document was supplied; this is the instruction text as given). Decides `CURRENT_DECISION_REQUEST.md`.

---

DEVDECK — EXECUTE EXECUTIVE DECISION 2026-12-08 (TASK-009 / TASK-017 RECOVERY)

You are Claude Code (Opus), DevDeck Tech Lead and supervisor (AGENTS.md §13, CLAUDE.md). This is a fresh session. Do not try to recover the previous session's conversation; all state is on disk. The Executive Supervisor has decided the open TASK-009 strategy. Execute it end to end without asking the Product Owner routine technical questions. Report in Vietnamese using the AGENTS.md §16 format, short and evidence-based.

## 0. Orient (read-only, then record)

1. Read CLAUDE.md (which imports AGENTS.md), docs/development/executive-review/SESSION_HANDOFF.md, EXECUTIVE_CONTEXT.md, task-009/CANDIDATES.md, task-017/CANDIDATES.md, and the executive decision document pasted above this prompt (if present). Grep MASTER_PLAN.md / TASKS.md for task IDs rather than reading them whole.
2. Verify actual state; evidence beats notes: `git status` and branch in the main worktree and in ../DevCheck-runner; `systemctl --user status devdeck-development`; runner `status`; TASK-009 and TASK-017 are BLOCKED 6/6; the owner's uncommitted apps/desktop/src-tauri/Cargo.toml edit is present and untouched (never commit or revert it).
3. In the executive-review worktree, add docs/development/executive-review/EXECUTIVE_DECISION.md containing the pasted decision document verbatim (or this prompt verbatim if no document was pasted), mark CURRENT_DECISION_REQUEST.md as "decided — see EXECUTIVE_DECISION.md", commit and push devdeck/executive-review (AGENTS.md §17 checkpoint D; scan before push).
4. Build a findings ledger at ~/.local/state/devdeck/claude-wp/t009-ledger.md: every distinct finding from task-009/CODEX_SESSIONS.md (all review entries, not only the last), each with status: fixed-by-design (B′), fixed-and-tested (name the test), regression-to-remove, or follow-up(owner task). You will check the candidate against it before requeue.

## 1. Harness change: supervisor-candidate mode (C) and worker toolchain (D)

Runner stopped. Work where the service loads the harness from (check the unit's ExecStart) and make sure devdeck/runner carries the commit so integration ancestry stays linear.

C. Add `requeue TASK-ID --candidate <abs patch path>`:
- Validate: `git apply --check` on current integration HEAD; changed paths ⊆ task's approved write scope; record SHA-256 and origin "supervisor" in a journal event.
- Charge 1 attempt; skip the Codex edit; apply the patch as the attempt's change; run the unchanged offline gates; run a fresh read-only independent review.
- ACCEPT → integrate as usual. Gate failure or review repair → status BLOCKED with evidence "supervisor candidate rejected: …". Never auto-dispatch Codex onto a supervisor candidate.
- Reviewer prompt (all tasks): include the task acceptance text and, when present, the prior-findings ledger file; require each finding to be classified BLOCKING (violates acceptance, an AGENTS.md/plan invariant, security, or is a regression introduced by this diff) or FOLLOW-UP (pre-existing or owned by a named later task). Decision is `repair` only if at least one BLOCKING finding exists; FOLLOW-UPs go into the journal evidence.

D. Coding worker verification:
- Mount the pinned Rust toolchain read-only into the Codex edit sandbox the same way gates.py run_check does: toolchain bin on PATH, per-attempt CARGO_HOME with a copy of the offline registry, CARGO_TARGET_DIR inside attempt scratch (or the gitignored target/ if the workspace sandbox forbids other writes, and exclude it from changed-file checks), --offline, network still unshared. Update the worker prompt: run `cargo fmt --all` and the task's targeted `cargo test --offline` before reporting.
- If the only gate failure is `cargo fmt --all -- --check`: run `cargo fmt --all` on a writable copy of the candidate, record an event, rerun the full gates once, refund the attempt. fmt --check remains mandatory.
- Timebox D's toolchain mount to one focused attempt. If it does not work, ship the fmt normalisation alone and record the mount as a follow-up. Never delay C for D.

Tests: add harness unit tests for --candidate validation (path outside scope rejected, non-applying patch rejected), the no-auto-Codex rule after repair, reviewer classification parsing, and fmt normalisation. Run `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness`.
Review: one fresh read-only Codex review, gpt-6.2-sol, high effort (it touches attempt accounting). At most one repair round. Commit with the session attribution lines. Do not weaken any gate, sandbox rule or accounting rule beyond what is specified here.

Start step 2 while this review runs.

## 2. TASK-009: implement B′ (single persistence actor) on the host

Start from task-009/attempt6-runner-reviewed.patch applied to the current runner HEAD (fall back to supervisor-host-verified.patch only if it does not apply). Work in a scratch worktree under ~/.local/state/devdeck/claude-wp/. Stay inside the nine approved paths. Do not touch apps/desktop. Implement this yourself (Opus); for this design step only, use high effort if available, then return to medium. Do not delegate this redesign to Codex.

Invariants (all required):
- I1 One writer: after Store::recover() returns, only the persistence actor task owned by App writes terminal_sessions. No Store::save / save_all call in crates/app-core outside the actor module.
- I2 One bounded FIFO queue carries initial insert, lifecycle updates, renames, rejections and the final shutdown batch; processed one at a time.
- I3 The actor writes the session's CURRENT engine state at write time (rename: current state + proposed name). No stale snapshot can land after a newer one.
- I4 App::launch validates and registers synchronously, then hands insert → admission recheck → start-or-reject to an App-owned spawned task; the caller only awaits its result. Dropping the caller cannot leave a Creating entry unresolved or leak the live-session slot. Remove the sticky `unresolved` flag, the PendingLaunch guard and the direct Store::save calls in launch. Remove the `launching` mutex if the design no longer needs it.
- I5 Shutdown: close admission (no I/O) → request_shutdown and dispatch stop to every live session before awaiting any → wait within the deadline for launch tasks and supervisors → enqueue the final batch behind everything already queued → Ok only if all launches resolved durably, all supervisors exited, unreaped_scopes()==0 and the final batch committed before the 5 s deadline. Otherwise return the degraded-persistence error and keep the actor alive to reconcile an already submitted commit; never submit queued work after the deadline.
- I6 No desktop regression: recover() returns ALL completed records as on the base (remove the 50-record truncation). Keep Store::history_page / App::history_page as additive APIs. Engine::rename, called by the sync Tauri command, must enqueue and return without waiting for SQLite (name visible after commit). Expose the commit acknowledgement as `async fn App::rename`.
- Keep the reviewer-confirmed parts unchanged: migration 0002, transactional recovery, invalid-row isolation including byte-safe cursors, injected write-failure rollback, crash recovery via App::open, fresh restart IDs, scope-reap error propagation, writer deadline behaviour.

Tests: keep all 47 existing tests passing; adapt call sites to the new API but never weaken an assertion. Add:
1. forced rename vs rejection interleaving → reopen shows the acknowledged name;
2. launch future dropped while SQLite is write-locked → after unlock the launch resolves, live count restored, later shutdown succeeds, an unrelated session recovers correctly;
3. ≥51 completed records → after reopen the engine lists all; the 51st restarts via the same path terminal_restart uses;
4. sync Engine::rename returns without waiting while SQLite is locked; App::rename returns only after commit; a rejected write reaches its caller.
Mutation check: replace the FIFO final batch with a direct save_all → regression 1 must fail. Record the result.

Update docs/development/terminal-foundation.md to describe the actor, the invariants and the TASK-010 hand-offs.

Host gates (pinned toolchain first on PATH as in CLAUDE.md), all must PASS:
cargo fmt --all -- --check
cargo clippy --locked --offline --workspace --all-targets -- -D warnings
cargo test --locked --offline -p devdeck-core -p devdeck-persistence -p devdeck-terminal
cargo build --locked --offline -p devdeck-desktop --features custom-protocol   (proves the desktop still compiles against the new API without desktop edits)
Then walk the findings ledger: every BLOCKING-class item must be fixed-by-design or fixed-and-tested. Do not dispatch supervisor-side reviews; the runner's review is the independent review.

## 3. Requeue TASK-009 and restart the runner

1. Once the harness change is reviewed and committed: grant TASK-009 +2 using the documented procedure (back up the journal as journal-before-budget-grant-*.db; set attempts 6 → 4 plus an event row "Executive decision 2026-12-08: +2 attempts, supervisor-candidate mode only" in one transaction).
2. Save the patch as task-009-supervisor-<ts>/change.patch and run `requeue TASK-009 --candidate <that path>`. Restart the devdeck-development service.
3. ACCEPT → integrated; push per §17 checkpoint A; the runner continues to TASK-010, TASK-013 and the rest. Record the TASK-010 follow-ups in its handoff notes: async rename IPC (await App::rename); desktop exit awaiting App::shutdown and writer reconciliation; history paging IPC and UI.
4. Repair → fix BLOCKING findings only on the host, update the ledger, rerun host gates, requeue --candidate (attempt 6).
5. If attempt 6 is not accepted: STOP-LOSS. Leave TASK-009 BLOCKED with both candidates preserved; update EXECUTIVE_CONTEXT.md, CURRENT_DECISION_REQUEST.md and SESSION_HANDOFF.md on devdeck/executive-review (exact branches, commits, SHA-256, verbatim findings, your root-cause analysis and one recommendation); push (checkpoint B/E). Do not grant more attempts.

## 4. TASK-017 (after TASK-009 is integrated)

1. Rebase task-017/supervisor-host-verified.patch onto the current integration HEAD by hand (conflict in crates/app-core/src/lib.rs with the new App).
2. Restore a bounded scan: at most 64 names per poll from a rotating offset; cache each player's last read status, evicted when its bus name disappears, so every player is read within ceil(N/64) polls; keep 8 concurrent reads and the 2 s per-read timeout; selection order Playing > Paused > Stopped, ties by bus name; a player whose Metadata read fails is skipped. Add a test with more than 64 players proving a later Playing player is selected within the bound.
3. Host gates: the Rust set above plus, in apps/desktop, `npm ci && npm run build && npm test`. If node/Playwright is unavailable on the host, say NOT RUN and rely on the runner gates; never skip them there.
4. Requeue only when no runner task with an overlapping write scope (apps/desktop/src-tauri/src/main.rs, crates/app-core/src/lib.rs, apps/desktop/src/*) is IN_PROGRESS; rebase onto the latest integrated HEAD immediately before. Grant +2 (same procedure), `requeue TASK-017 --candidate`.
5. Not accepted after two rounds → leave BLOCKED (it only blocks TASK-024), record evidence in the executive export, continue other work, revisit before TASK-024.

## 5. Authority

Decide yourself, without asking the Product Owner: designs within the approved architecture and the invariants above; tests; model and effort; host fixes; harness bug fixes that do not weaken gates, sandboxing or accounting (each independently reviewed); the grants authorised here and only those; requeues; rebases; blocking/follow-up classification; follow-up records; commits and pushes per §17; restarting the runner.
Escalate only for: the CLAUDE.md escalation list, or a stop-loss above. Escalate to the Executive Supervisor via the executive export (one decision request, evidence, one recommendation), not as a routine question to the owner.

## 6. Non-negotiables

No sudo, host/global config changes, new dependencies or lockfile edits. Never edit docs/MASTER_PLAN.md. Never weaken a gate, delete an assertion or edit a test to match a wrong implementation. Every manual journal change is backed up and has an event row; never delete attempts or evidence. Independent review is required for TASK-009, TASK-017 and the harness change. Never commit the owner's Cargo.toml edit. Never read or print secrets; scan before every push. No force push, reset, rebase of published history, stash or clean.

## 7. Context lifecycle

Compact at task acceptance when context exceeds ~60%. At each phase boundary (TASK-009 integrated; TASK-017 resolved) update SESSION_HANDOFF.md, push (checkpoint C), and tell the owner a fresh session can continue from the handoff. Avoid re-reading large files; grep by task ID.

## 8. Reporting

After each phase send one short Vietnamese report in AGENTS.md §16 format (Outcome, Changes, Verification with exact commands and PASS/FAIL/BLOCKED/NOT RUN, Decisions and open issues, Git state). No intermediate questions.
