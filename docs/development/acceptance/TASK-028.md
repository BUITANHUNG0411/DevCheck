# TASK-028 frozen acceptance list, v1 (documentation and traceability)

Source: `docs/MASTER_PLAN.md` TASK-028 ("Finish developer and user docs, incident recovery and harness runbook, and requirement-to-evidence traceability."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | User documentation covers install, first launch, every R2–R8 feature, data location and removal. |
| A2 | Developer documentation covers build, test, native verification and the repository layout, matching the actual commands in CI and the verifiers. |
| A3 | Incident recovery and harness runbook: stopping, resuming, requeueing, journal backups, provider failure and quota exhaustion handling. |
| A4 | Traceability: every R0–R9 requirement maps to the tasks, tests and evidence (commits, verifier output) that satisfy it; gaps are listed explicitly. |
| A5 | Owner-accepted risks and open BACKLOG items are listed in the release notes. |
| A6 | All paths, commands and facts in the docs are checked against the repository. |
