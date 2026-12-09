# Decision request — TASK-021 paused (2026-12-09) — DECIDED A, ACCEPTED

**Resolution:** owner chose A. Supervisor fixed regression 1128 with regression tests; a limited review confirmed it; integrated as `ce5b293` on `devdeck/runner`. TASK-021 is DONE.

**Status:** TASK-021 is BLOCKED (task-only pause), 4/6 attempts. The loop continues: TASK-026 (RPM) is the only runnable task and is running. TASK-022..025 and 027..029 wait on TASK-021.

## Why it stopped
Owner loop-check rule. Attempt 4's review has 1 BLOCKING finding (down from 2), but it hits the same area as the previous two reviews: the standalone approval/discard form in `apps/desktop/src/HeadlessRuns.tsx` (findings 1112 → 1120/1121 → 1128). That finding is a **regression against base**, so it cannot be accepted by owner decision.

- **1128 (REGRESSION, medium):** after the 5-minute snapshot expiry, *Discard snapshot* gets `Headless attempt is no longer active`. The candidate clears the form only on success, so the stale approval form hides the preparation controls until the panel remounts. Base cleared the form in `finally`. Refs: `apps/desktop/src/HeadlessRuns.tsx:132`, `crates/app-core/src/headless.rs:397`.
- Follow-ups (not blocking, to BACKLOG on acceptance): 1129 (rejected outcome write leaves a durable `running` task until restart), 1130 (abrupt-termination Fedora smoke case).

## Evidence
- Candidate: `docs/development/executive-review/task-021/attempt-4-candidate.patch` (sha256 `865fd6aa…62e5e`, on top of `devdeck/runner` `8ce73ea`). **Unaccepted — do not merge.**
- Gates for attempt 4 passed in the runner (event 1127). Journal events 1103–1133 hold the reviews and loop-check results.

## Options
- **A (recommended):** The supervisor makes the small deterministic fix: discard treats an already-expired snapshot as success (or the UI clears the form on that distinct status, keeping the prompt on retryable failures), plus a regression test for expiry → discard → fresh preparation. Host-verify the gates, run one independent review limited to the regression, then accept. The remaining findings go to BACKLOG. Unblocks TASK-022+ fastest.
- **B:** Requeue TASK-021 with this candidate for one more Codex repair (attempt 5/6). Higher cost; the same area has churned three times.
- **C:** Keep TASK-021 paused and redesign the standalone-approval flow as a separate plan item. This blocks the release chain.
