# DevDeck v1 release notes (draft)

Status: draft prepared in TASK-025 (acceptance A2). TASK-028 completes the user documentation and TASK-029 records the release verdict. Nothing here is published.

## Known limitations

- **Codex headless runs are UNVERIFIED against the live service.** The live smoke (TASK-023) could not complete because the Codex workspace had no credits. Rerun `python3 -I tools/devdeck_verify/task-023-live.py` when credits return (BL-069).
- **AGY is UNVERIFIED.** Headless AGY is disabled by design, and the interactive PTY launch smoke is not automated. Whether AGY ships in v1 is an owner decision (BL-070).
- **Focus statistics and daylight saving time.** Statistics use SQLite `localtime`, which applies the wrong DST rules for years outside SQLite's supported range (for example New York in 2040). Deferred after v1 (BL-044).
- **Git LFS paths cannot be applied from a headless patch.** Any `filter` attribute on a patched path is refused (BL-066), and patches that touch `.gitattributes` are refused.
- **Dropped log lines.** When stderr stalls, DevDeck drops log lines instead of blocking, and reports how many were dropped once output resumes (BL-006, BL-082).
- **Quitting during a long command.** If a command such as preparing a headless snapshot is still running 5 s after quit, DevDeck exits without its final SQLite reconciliation and may leave a temporary snapshot copy; the next start recovers open sessions (BL-090).
- **Deferred fixes.** BL-035, BL-041 (983/993 checks), BL-049 (verifier part), BL-058 (1112, 1120, status codes), BL-071 (stored provider reason) and BL-075 (rest) were deferred in TASK-025 with written reasons in `docs/development/BACKLOG.md`.
- **Placeholder package metadata.** The RPM licence and homepage are placeholders until the owner decides them (BL-061).

## Owner-accepted risks

Each of these needs a process already running as the same user, unless stated otherwise. None is reachable from cloned repository content or the network.

| Row | Risk |
| --- | --- |
| BL-023 | The native test verifier trusts X11 window properties, its WebDriver loopback port and PID files from its own isolated run (test tooling only). |
| BL-031 | A rename of the project directory between DevDeck's identity check and the shell start can start the shell in the moved directory. |
| BL-034 | Git helper suppression is per filter name; a process that rewrites repository config between the preflight and `git status` can enable a helper. |
| BL-038 | Scope control by unit name: a same-name replacement scope created in the gap between the identity check and `systemctl kill/stop` could receive the signal. Closed by BL-042. |
| BL-048 | A process with write access to a PATH directory could swap the AI CLI executable between discovery and launch. |
| BL-052 | The network broker enforces host:443 and the TLS SNI but cannot see the HTTP authority inside the tunnel (domain fronting through a shared upstream). |
| BL-067 | A concurrent edit by the same user between the clean-tree check and the patch write is not prevented. |
| BL-077 | A stored patch tampered with in SQLite could create `.gitattributes` at apply through an old-style diff section. |
| BL-083 | The headless namespace-retention retry (teardown unconfirmed) has no regression test yet. |
| BL-086 | The MPRIS reader's size limits apply after zbus has decoded a reply, so a misbehaving session-bus player can make DevDeck decode a large reply (bounded by a 2 s timeout and 8 concurrent reads). |

## Before release (owner)

- BL-042 process-lifecycle hardening (owned cgroup handle for terminals, agents and run profiles) is marked required before release.
- BL-061 licence and homepage, BL-066 LFS support, BL-069 Codex live smoke, BL-070 AGY in v1.
