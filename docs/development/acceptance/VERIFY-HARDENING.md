# Verifier hardening work package — BL-072, BL-060, BL-089, BL-091, BL-076 (frozen acceptance)

Source: `docs/development/BACKLOG.md` rows BL-060, BL-072, BL-076, BL-089, BL-091. Scope is
`tools/devdeck_verify/` only (verification scripts and their unit tests); no product code.
Written by the supervisor before coding; do not edit to make a candidate pass.

## Items

- **V1 (BL-072) Redaction classes.** `task-023-live.py` redaction also removes bare JWTs
  (three base64url segments, first starting `eyJ`), hexadecimal strings of 32 or more
  characters, and `sess-` tokens; `remaining_patterns` detects them, and the unit test sample
  contains each class and asserts none survives.
- **V2 (BL-060) Checksum publication order.** `task-026.py publish()` removes any existing
  published checksum before replacing the RPM, then publishes the new checksum last, so an
  interruption never leaves a new RPM beside an old checksum. A unit test simulates an
  interruption after the RPM replacement and asserts no stale checksum remains.
- **V3 (BL-089) Group kill.** `task-024-native.py stop_child_group` always sends SIGKILL to the
  process group after the grace period/`communicate()`, even when the group leader has
  exited; a unit test with a group member that ignores SIGTERM shows it does not survive.
- **V4 (BL-091) Clean-install verifier.** In `task-027-clean.py`: `verify` exits non-zero when
  any reason fails (unit test); a unit test asserts `--nogpgcheck` never appears in the
  install commands; A2 requires all four lists (projects, profiles, sessions, focus)
  non-empty before the upgrade; A4 requires exactly one PASS record per A4 id; the A4 owned
  terminal also starts a SIGHUP-ignoring child (`setsid sleep 601` or equivalent) and checks
  `/proc/<pid>/cgroup` names the DevDeck scope before quitting, and that it is gone after.
- **V5 (BL-076) Native build freshness.** A reused `DEVDECK_NATIVE_BUILD` is checked against
  the current `HEAD` (recorded at build time) and rebuilt or refused when stale; unit test.
- **V6 No regression.** Existing verifier unit tests pass; `task-024-native.py all` and
  `task-027-clean.py build` + `verify` pass on the host.

## Out of scope (supervisor deferral, recorded in BACKLOG)

BL-072's "live test prints `state=registerFailed`" half: no `registerFailed` string exists in
the tree any more and the live run is blocked on BL-069/BL-070. BL-089 reduced-motion positive
control and `scheduled_interrupted` polling; BL-091 BLOCKED reporting of missing host
prerequisites, image build inside `verify`, and the RPM source commit in the manifest
(verifier ergonomics; no product or evidence-integrity impact).
