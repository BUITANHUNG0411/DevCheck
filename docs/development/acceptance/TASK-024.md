# TASK-024 frozen acceptance list, v1 (integrated desktop verification)

Source: `docs/MASTER_PLAN.md` TASK-024 ("Verify complete desktop journeys, calibrated session and worker load, keyboard accessibility, trust boundaries, and recovery.") and §5 quality gates. Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | Desktop journeys: each R2–R8 journey (shell navigation and themes, terminal workspace, projects and Git, run profiles, focus, music, AI CLI launch, orchestration with review and apply) completes end to end in the native WebView on Fedora, recorded by host verifier scripts. |
| A2 | Load: eight live terminals and two workers run within the declared limits; 20 create/stop cycles leave no managed process or scope behind. |
| A3 | Shutdown: closing the app with active terminals, workers and pending writes finishes within the five-second bound and loses no committed state. |
| A4 | Accessibility: keyboard navigation, visible focus, dialogs and announcements meet the applicable WCAG 2.2 AA criteria; every failure is recorded with its criterion. |
| A5 | Trust boundaries: IPC commands reject non-main windows and invalid input; no credentials, prompts, transcripts or raw terminal output are stored in SQLite or logs. |
| A6 | Recovery: a killed app restarts with sessions, timers and runs marked interrupted (not running), and nothing executes twice. |
| A7 | Every defect found is recorded with reproduction steps and classified release-blocking or not; release-blocking ones are handed to TASK-025. |
