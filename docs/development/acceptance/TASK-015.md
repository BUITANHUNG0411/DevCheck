# TASK-015 frozen acceptance list, v1 (environment and run profiles)

Source: `docs/MASTER_PLAN.md` TASK-015 ("Own environment and run profiles. Verify argument fidelity, working directory, output, scoped overrides, nonzero exit, and cancellation."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Argument fidelity: executable and arguments are stored and passed separately (no shell), preserving spaces, quotes, empty strings and non-ASCII exactly. |
| A2 | Working directory: a profile runs in its project's revalidated directory or a validated subdirectory inside it; escapes are rejected. |
| A3 | Output: run output is shown live and retained within the per-session bound; it is not stored in SQLite. |
| A4 | Scoped overrides: environment overrides apply only to that run and never leak into other sessions or the app; values are not persisted to SQLite (only names/references where needed); secrets are never logged. |
| A5 | Nonzero exit and spawn failure are reported with the exit code or error. |
| A6 | Cancellation stops the whole managed process tree (scope) within the shutdown bound and leaves no process behind. |
