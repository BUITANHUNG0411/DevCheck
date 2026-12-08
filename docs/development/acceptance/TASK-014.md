# TASK-014 frozen acceptance list, v1 (read-only Git status and changes)

Source: `docs/MASTER_PLAN.md` TASK-014 ("Own read-only Git status and changes. Verify detached or unborn branches, unusual filenames, dirty state, and divergence."). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Read-only: only `git` porcelain read commands run (no fetch, checkout, write or lock-taking command); executable and arguments are passed separately; `GIT_OPTIONAL_LOCKS=0`. |
| A2 | Detached HEAD and unborn branch (fresh `git init`) are reported correctly without errors. |
| A3 | Unusual filenames: NUL-delimited porcelain parsing handles spaces, newlines, non-UTF-8 bytes, leading dashes and renames/copies. |
| A4 | Dirty state: staged, unstaged, untracked, conflicted and deleted entries are classified correctly; output size is bounded. |
| A5 | Divergence: ahead/behind counts against the upstream, and a branch with no upstream, are reported. |
| A6 | A non-repository or stale project path reports a clear status instead of failing; a slow or hung `git` is bounded by a timeout and cancelled. |
