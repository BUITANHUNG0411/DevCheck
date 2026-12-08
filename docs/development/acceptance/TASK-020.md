# TASK-020 frozen acceptance list, v1 (shipped headless runner)

Source: `docs/MASTER_PLAN.md` TASK-020 ("Own the shipped headless runner. Verify isolated snapshots, safe path and network boundaries, canceled processes, soft-denied actions, and malformed streams.") and §3 "Shipped agent execution". Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Isolated snapshots: a headless run works in a disposable snapshot of the project's tracked files at a recorded base; the user's working tree is never modified by the run. |
| A2 | Approval before transfer: the app user approves the provider and the snapshot before anything is sent; without approval nothing runs. |
| A3 | Path and network boundaries are enforced (not only requested): writes outside the snapshot and network access outside the provider's allowance are blocked; if containment cannot be verified, that headless mode is reported unavailable and does not run. |
| A4 | Cancellation stops the whole run's process tree within the shutdown bound, leaves no process behind and marks the attempt cancelled. |
| A5 | Soft-denied actions (the provider declines or the policy denies a tool call) are recorded and surfaced, not treated as success or retried silently. |
| A6 | Malformed, truncated or oversized JSONL / streaming events are rejected with a bounded error; the parser never panics or grows without bound. |
| A7 | Attempts are persisted; in-flight work becomes `Interrupted` after an app restart and needs an explicit retry. Prompts, transcripts, credentials and environment values are not stored in SQLite. |
| A8 | Only fixtures or synthetic providers are used in tests; no live provider account is called by the gate. |
