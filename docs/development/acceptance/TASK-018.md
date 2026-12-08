# TASK-018 frozen acceptance list, v1 (interactive AI CLI launch)

Source: `docs/MASTER_PLAN.md` TASK-018 ("Own interactive AI CLI launch. Verify discovery, native approvals, auth-required behavior, and process cleanup."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Discovery: supported AI CLIs are found on `PATH` (and known install paths) without executing untrusted binaries beyond a bounded version probe; missing tools are reported as unavailable. |
| A2 | Launch: the CLI runs in a PTY in the project's revalidated directory, as a managed session, with the executable and arguments passed separately. |
| A3 | Native approvals: the CLI's own permission prompts are shown and answered in the terminal; DevDeck never auto-approves or injects input. |
| A4 | Auth-required: a CLI that needs login is detected or surfaced as such, and DevDeck never reads, stores or logs credentials or tokens. |
| A5 | Process cleanup: stopping the session or closing the app stops the whole process tree within the shutdown bound (no leftover processes). |
| A6 | No prompts, transcripts or environment values are written to SQLite. |
