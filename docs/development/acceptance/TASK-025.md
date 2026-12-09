# TASK-025 frozen acceptance list, v1 (release-blocking fixes and hardening)

Source: `docs/MASTER_PLAN.md` TASK-025 ("Reproduce failures, add regressions, and rerun affected gates. Review dependencies, permission boundaries, data handling, and process leaks. Close release-blocking issues.") and `docs/development/BACKLOG.md`. Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Every release-blocking defect from TASK-024 and every BACKLOG item owned by TASK-025 is either fixed with a named regression test or explicitly deferred by the owner with the reason recorded. |
| A2 | Owner-accepted risks (BACKLOG items owned by `owner`) are listed in the release notes, not silently closed. |
| A3 | Dependency review: the locked dependency set is listed with licences; no new unapproved dependency or lockfile change was introduced. |
| A4 | Permission boundaries: Tauri capabilities are scoped to the main window and the commands it needs; a test fails if a non-main window can call them. |
| A5 | Data handling: SQLite holds no credentials, prompts, transcripts, environment values or raw terminal output; checked by a test over a populated database. |
| A6 | Process leaks: after the full test and native suites, no DevDeck-owned process or scope remains; checked by the verifiers. |
| A7 | All affected gates are rerun after the fixes and pass. |
