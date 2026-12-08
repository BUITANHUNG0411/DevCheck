# TASK-012 frozen acceptance list, v1 (Terminal Workspace)

Source: `docs/MASTER_PLAN.md` TASK-012 ("Own Terminal Workspace. Verify two-pane geometry, shared session selection, closing panes without killing sessions, search, clipboard, and native restart.") and backlog BL-004. Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Two panes: each shows one session; resizing the window or the split keeps both terminals sized correctly (rows/cols sent to the PTY match the visible grid). |
| A2 | Shared session selection: the session list and both panes use the same revisioned snapshot; selecting a session in a pane never shows another pane's session by mistake, and a session can be open in one pane at a time unless explicitly duplicated. |
| A3 | Closing a pane never stops its session; the session stays listed and can be reopened in a pane with its retained output. |
| A4 | Search within a terminal's retained output finds matches, steps between them and reports no match. |
| A5 | Clipboard: copy of the selection and paste into the terminal go through the input path with the 64 KiB per-call bound; paste larger than the bound is rejected or split explicitly, never silently truncated. |
| A6 | Native restart (BL-004): restarting an ended session from the UI creates a new session ID through the native command and shows it in the workspace (native script on host). |
| A7 | Keyboard: panes, the session list and dialogs are reachable and operable by keyboard with accessible labels. |
| A8 | Rename dialog (BL-001, UI half): the dialog waits for the durable rename result and shows a commit failure instead of closing as success. |
| A9 | History view (BL-003, UI half): it lists completed history through the paged IPC (50 per page) and loads further pages on request. |
