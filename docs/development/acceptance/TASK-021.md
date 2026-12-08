# TASK-021 frozen acceptance list, v1 (shipped task scheduler)

Source: `docs/MASTER_PLAN.md` TASK-021 ("Own the shipped task scheduler. Verify dependency validation, two-worker limit, retries, recovery, cancellation, and readiness after integration."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Dependency validation: unknown dependencies, cycles and self-dependencies are rejected before scheduling. |
| A2 | At most two workers run at once; extra ready tasks wait in a stable order. |
| A3 | Retries: a failed attempt is retried only by explicit user action (or a documented bounded policy); attempt history is kept. |
| A4 | Recovery: after an app restart, running tasks become `Interrupted`, the queue is reconstructed from persisted state, and nothing runs twice. |
| A5 | Cancellation of a task stops its worker and does not start dependants. |
| A6 | Readiness after integration: a dependant becomes ready only when its dependencies' results are integrated (applied), not merely produced. |
