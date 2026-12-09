# TASK-026 frozen acceptance list, v1 (RPM candidate)

Source: `docs/MASTER_PLAN.md` TASK-026 ("Build the RPM candidate, verify metadata, icon, desktop entry, dependencies, and checksum.") and §5 (`npm run tauri -- build --bundles rpm`). Written by the supervisor under the owner's standing autonomous-supervision decision of 2026-12-08. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.
- Gate verifiers (`tools/devdeck_verify/<task>.py`, if added) run only checks that work offline in the runner and exit 0 when they pass. Behaviour that needs the native WebView, a display or a real user session is covered by a separate script the supervisor runs on the Fedora host, which fails closed on a missing tool; the gate never fails merely because that script was not run.

| ID | Situation that must be handled |
|---|---|
| A1 | `npm run tauri -- build --bundles rpm` produces one RPM for Fedora 45 x86_64 from the locked sources, offline where the dependency cache allows. |
| A2 | Metadata: name, version 0.1.0, release, summary, licence, URL and architecture are correct (`rpm -qip`). |
| A3 | The icon and the `.desktop` entry are installed to the standard locations and pass `desktop-file-validate`. |
| A4 | Runtime dependencies are declared (`rpm -qpR`) and match what the binary needs (webkit2gtk, gtk3 and libraries it links); nothing undeclared is required. |
| A5 | A SHA-256 checksum file is produced next to the RPM and verifies. |
| A6 | No secrets, development state or test fixtures are packaged (`rpm -qlp` reviewed). |
