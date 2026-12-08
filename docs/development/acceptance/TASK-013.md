# TASK-013 frozen acceptance list, v1 (project registration and discovery)

Source: `docs/MASTER_PLAN.md` TASK-013 ("Own project registration and discovery. Verify stale paths, duplicates, directory boundaries, and project working directories."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Register a project from a directory: the path is canonicalised (symlinks, `..`, trailing slash) and stored with a stable ID; the record is persisted through the SQLx layer with a versioned migration (fresh DB and upgrade from the previous schema both tested). |
| A2 | Duplicates: registering the same directory again (including via a different spelling or symlink) is rejected or returns the existing project, never a second record. |
| A3 | Stale paths: a registered directory that disappears or stops being a directory is shown as unavailable, is not used as a working directory, and is revalidated (not trusted from the DB) on every use. |
| A4 | Directory boundaries: discovery never follows symlinks out of the chosen root, never crosses into `/proc`, `/sys` or other filesystems unexpectedly, and is bounded in depth and entry count. |
| A5 | Project working directory: terminals launched for a project start in its revalidated canonical directory; a stale project refuses the launch with an error. |
| A6 | IPC: project commands validate input sizes and paths at the backend boundary; the TypeScript and Rust contracts match; the UI shows loading, empty, error and stale states. |
