# TASK-023 frozen acceptance list, v1 (live provider smoke checks)

Source: `docs/MASTER_PLAN.md` TASK-023 ("Run authorized live Codex and AGY smoke checks with synthetic data. Record provider evidence independently of development delegation and fixture runs. If a shipped provider remains unverified, keep that gate blocked."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Live smoke checks run only through existing authorized provider accounts, with synthetic data and a disposable snapshot; no user project data is sent. |
| A2 | Evidence per provider (Codex, AGY): version, command, outcome and redacted transcript excerpt, recorded under `docs/development/` separately from development-delegation and fixture evidence. |
| A3 | A provider that cannot be verified (unavailable, unauthenticated, quota) is recorded as UNVERIFIED and its release gate stays blocked; no fixture result is presented as live evidence. |
| A4 | No credentials, tokens or account identifiers appear in the evidence or in Git. |
