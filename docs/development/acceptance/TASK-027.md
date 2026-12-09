# TASK-027 frozen acceptance list, v1 (install, upgrade and removal on Fedora)

Source: `docs/MASTER_PLAN.md` TASK-027 ("Rebuild and verify clean install, launch, upgrade with seeded data, removal, preservation of user data, and process cleanup on Fedora.") (runs in an authorized disposable Fedora environment; never `sudo` on the owner's host without approval). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Clean install of the RPM in a disposable Fedora 45 environment succeeds and the app launches to the Overview. |
| A2 | Upgrade from the previous build with seeded user data (sessions, projects, profiles, focus history) keeps all data and migrates the schema. |
| A3 | Removal uninstalls the package and leaves the user's data directory untouched. |
| A4 | After launch, use and quit, no DevDeck-owned process or scope remains. |
| A5 | The rebuilt RPM's checksum is recorded and matches the artifact verified here. |
| A6 | If no authorized disposable environment is available, the gate is recorded BLOCKED with the exact missing prerequisite; it is never marked passed. |
