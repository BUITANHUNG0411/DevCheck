# Current decision request — TASK-009 recovery strategy

**Status:** decided — see EXECUTIVE_DECISION.md (Executive Supervisor, 2026-12-08: B′ single persistence actor, runner changes C and D, desktop history kept working in TASK-009 per I6, +2 attempts in supervisor-candidate mode only).

_Original status:_ open. The owner deferred this decision to the Executive Supervisor on 2026-12-08.

## References

- Snapshot branch `devdeck/executive-review` (pushed): base `devdeck/runner` @ `ad8e876`, plus the export commit `7397be3` and the policy commits `92b5fd5` (public sync) and `fff0eed` (GitHub tooling). The latest commit on the branch carries these references.
- Runner integration branch `devdeck/runner` @ `ad8e876`; supervisor development branch `devdeck/implementation` @ `b59807f`. Both are pushed.
- TASK-009 candidates: `task-009/attempt6-runner-reviewed.patch` (reviewed candidate `15e002e` on base `9a3700e`) and `task-009/supervisor-host-verified.patch`.
- TASK-017 candidates: `task-017/supervisor-host-verified.patch` and `task-017/attempt5-runner-reviewed.patch` (candidate `3f48ab3` on base `5575ec4`).

## Question as shown to the owner

> TASK-009 used both new attempts in 6 minutes and is BLOCKED at 6/6. Codex did not keep my host-verified patch: attempt 5 rewrote part of it and broke one of the new tests. Attempt 6 fixed that, and review then found 3 new gaps. (1) Saving a launch's rejection can overwrite a rename that was acknowledged at the same moment. (2) If the caller abandons a launch during the SQLite write, every later shutdown fails. (3) A gap in access to recovered history; the text is truncated, but it likely refers to the IPC/`history_page` work already deferred to TASK-010. Each round is 1 implement + 1 review, and the attempt budget runs out faster than the findings converge. Granting more attempts without a different strategy looks wasteful. Which strategy?

Options shown:

1. **Supervisor-candidate mode (recommended).** Small runner change: a requeue flag that sends a host-verified supervisor patch straight to the gates and independent review, without a Codex edit. It still uses 1 attempt, and fmt/clippy/tests/review stay mandatory. The runner change gets independent review and its own commit. Then fix findings 1 and 2, defer 3 to TASK-010, and grant 2 attempts.
2. **Defer + grant.** No runner change. Fix findings 1 and 2, defer finding 3 to TASK-010, and grant 2 more attempts. Codex may still rewrite the patch.
3. **Stop for now.** Leave both tasks blocked and keep all patches.

The question's text for finding 3 was based on a truncated journal entry. The **full** finding is now known (`task-009/CODEX_SESSIONS.md`, review at `2026-12-08T11:53:20Z`): recovery keeps only 50 completed records in the engine; the desktop lists and restarts from the engine and never calls `history_page`, so the 51st and older records are not listable or restartable. The reviewer wants this kept working while TASK-010's IPC work is pending. TASK-009's approved write scope contains no desktop path.

## Evidence

- Latest viable candidate: `task-009/attempt6-runner-reviewed.patch`: runner gates PASS (fmt, clippy, 47 tests); review **repair**.
- Host-verified supervisor patch: `task-009/supervisor-host-verified.patch` (47 tests PASS on host, mutation-checked).
- Full findings: `task-009/CANDIDATES.md` § "Unresolved findings"; verbatim in `task-009/CODEX_SESSIONS.md`.
- Attempt accounting: 10 charged runner attempts (6 initial + 2 + 2 granted), 3 runner reviews and 4 supervisor-dispatched reviews. Timeline: `task-009/JOURNAL_TIMELINE.md`.
- Impact: all 17 TODO tasks depend on TASK-009.

## Options for the Executive Supervisor (expanded)

| Option | Benefit | Risk or cost |
|---|---|---|
| **B. Single-ordering-authority redesign** of shutdown and launch persistence: writer stays open until pending launches resolve; every state change, including rejection, goes through the writer; the initial insert and its resolution run in an `App`-owned spawned task (cancellation-safe) | Removes P1 #1 (rename race) and P1 #2 (cancellation) by construction. Fewer special cases than the guard approach | Moderate change to `App` shutdown ordering; S1 (shutdown while another launch waits on SQLite) and the deadline tests must still pass. About one focused supervisor session |
| **C. Supervisor-candidate mode** (runner) | Stops Codex rewriting host-verified patches and charged no-op attempts; one attempt = one review | Harness change: needs independent review and its own commit; touches attempt accounting |
| **D. rustfmt/cargo in the edit sandbox**, or a non-charged `cargo fmt` before gates | Eliminates formatting-only failures (≥ 6 wasted attempts across both tasks) | Harness change; the fmt check must remain mandatory |
| **E(i). Defer P2 to TASK-010** (owner decision, recorded in the journal) | Keeps TASK-009 within its approved scope; TASK-010 already owns `history_page` IPC | Until TASK-010 lands, the desktop cannot reach completed history older than 50 records (a temporary regression) |
| **E(ii). Widen TASK-009 scope** to a minimal desktop change | Closes P2 inside TASK-009 | Touches IPC (`apps/desktop/src-tauri`); needs plan authority and expands review surface |
| **F. Split TASK-009** into migration/recovery and shutdown durability | Lets the reviewer-confirmed part integrate and unblock dependents sooner | Register or plan change (digest-protected `MASTER_PLAN.md`); needs owner authority |
| Status quo (grant attempts only) | No process change | Shown not to converge: each round finds new edges and burns 2 attempts |

## Recommendation (supervisor)

**B + C + D, with E(i).** First implement B on the host and verify it with the full existing suite plus two new regressions (forced rename/rejection interleaving; launch cancelled while SQLite is locked, then shutdown and recovery of an unrelated session). Land C and D as one reviewed harness change. Record the owner's decision to defer P2 to TASK-010. Grant 2 attempts and requeue in supervisor-candidate mode. Then rebase TASK-017's patch onto the integrated TASK-009, address its scan-bound gap and requeue it the same way.

## Decision needed (exact)

1. Approve or reject strategy B (redesign) for TASK-009.
2. Approve or reject runner changes C and/or D.
3. Choose E(i) (defer P2 to TASK-010) or E(ii) (widen scope), or F (split).
4. Attempt grant for TASK-009 (proposed: +2) and for TASK-017 (proposed: +2, after rebase).
5. Context: continue in this supervisor session, or start fresh from `SESSION_HANDOFF.md` (recommended: fresh).
