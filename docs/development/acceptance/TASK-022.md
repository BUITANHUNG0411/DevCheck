# TASK-022 frozen acceptance list, v1 (shipped diff review and apply)

Source: `docs/MASTER_PLAN.md` TASK-022 ("Own the shipped diff review and apply. Verify allowed paths, clean base, explicit approval, conflict handling, and no partial application.") and §3 "Shipped agent execution". Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Patches are derived locally from the snapshot; deletions, binary files, symlink changes and path escapes are rejected in v1 with a clear reason. |
| A2 | Allowed paths: only files inside the project root and the run's allowed scope can be applied. |
| A3 | Clean base: apply requires the destination to be clean at the recorded base commit; otherwise it is refused without changes. |
| A4 | Explicit approval: nothing is applied without the user's explicit approval of the shown diff. |
| A5 | Conflicts: `git apply --check` runs first; on conflict nothing is applied, the conflict is reported and the patch is retained. |
| A6 | No partial application: a failure at any point leaves the working tree exactly as before. The product never commits or pushes. |
