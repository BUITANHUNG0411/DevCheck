# TASK-016 frozen acceptance list, v1 (focus and statistics)

Source: `docs/MASTER_PLAN.md` TASK-016 ("Own focus and statistics. Verify pause, resume, interruption, daylight-saving transitions, attribution, and duplicate completion."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Focus timing uses a monotonic clock; records are stored in UTC and grouped by local calendar day. |
| A2 | Pause and resume exclude paused time; repeated pause/resume is idempotent. |
| A3 | Interruption: an app crash or restart mid-session recovers the record as interrupted with the time accrued up to the last durable checkpoint, never inflated. |
| A4 | Daylight-saving transitions (spring forward and fall back) and sessions crossing local midnight are attributed to the right local days (tests with a fixed time zone). |
| A5 | Attribution: a focus record is attributed to the selected project (or none) and statistics sum per project and per day correctly. |
| A6 | Duplicate completion: completing the same session twice (double click, retry after error) records it once. |
