# TASK-029 frozen acceptance list, v1 (release verdict)

Source: `docs/MASTER_PLAN.md` TASK-029 ("Confirm the release revision, all gate results, package checksum, and Git state. Issue `RELEASE READY` only with complete evidence. Otherwise issue `PARTIAL/BLOCKED`."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | The release revision (commit) is recorded, and the working tree at that revision is clean. |
| A2 | Every §5 gate has a recorded result at that revision: PASS, or FAIL/BLOCKED with the reason; none is waived. |
| A3 | The RPM checksum recorded at release matches the verified artifact. |
| A4 | The verdict is `RELEASE READY` only if every requirement R0–R9 has complete evidence and every gate passed; otherwise `PARTIAL/BLOCKED` lists each missing item. |
| A5 | The verdict and its evidence are written to a release report in `docs/development/`. |
