# DevDeck v1 release notes (draft)

Status: draft prepared in TASK-025 (acceptance A2). TASK-028 completes the user documentation and TASK-029 records the release verdict. Nothing here is published.

## Known limitations

- **Codex is shipped UNVERIFIED against the live service (owner decision BL-069, 2026-12-10).** The live smoke (TASK-023) could not complete because the Codex workspace had no credits. Codex headless runs and interactive sessions are not verified live; rerun `python3 -I tools/devdeck_verify/task-023-live.py` when credits return.
- **Antigravity (AGY) is not in v1 (owner decision BL-070).** Discovery and the UI offer only Codex. The AGY code paths remain but are not offered.
- **Focus statistics and daylight saving time.** Statistics use SQLite `localtime`, which applies the wrong DST rules for years outside SQLite's supported range (for example New York in 2040). Deferred after v1 (BL-044).
- **No Git LFS in v1 (owner decision BL-066).** Git LFS-tracked paths cannot be applied from a headless patch: any `filter` attribute on a patched path is refused, and patches that touch `.gitattributes` are refused.
- **Dropped log lines.** When stderr stalls, DevDeck drops log lines instead of blocking, and reports how many were dropped once output resumes (BL-006, BL-082).
- **Quitting during a long command.** If a command such as preparing a headless snapshot is still running 5 s after quit, DevDeck exits without its final SQLite reconciliation and may leave a temporary snapshot copy; the next start recovers open sessions (BL-090).
- **Deferred fixes.** BL-035, BL-041 (983/993 checks), BL-049 (verifier part), BL-058 (1112, 1120, status codes), BL-071 (stored provider reason) and BL-075 (rest) were deferred in TASK-025 with written reasons in `docs/development/BACKLOG.md`.

## Owner-accepted risks

Each of these needs a process already running as the same user, unless stated otherwise. None is reachable from cloned repository content or the network.

| Row | Risk |
| --- | --- |
| BL-023 | The native test verifier trusts X11 window properties, its WebDriver loopback port and PID files from its own isolated run (test tooling only). |
| BL-031 | A rename of the project directory between DevDeck's identity check and the shell start can start the shell in the moved directory. |
| BL-034 | Git helper suppression is per filter name; a process that rewrites repository config between the preflight and `git status` can enable a helper. |
| BL-038 | Scope control by unit name: a same-name replacement scope created in the gap between the identity check and `systemctl kill/stop` could receive the signal. To be closed by BL-042 (open). |
| BL-048 | A process with write access to a PATH directory could swap the AI CLI executable between discovery and launch. |
| BL-052 | The network broker enforces host:443 and the TLS SNI but cannot see the HTTP authority inside the tunnel (domain fronting through a shared upstream). |
| BL-067 | A concurrent edit by the same user between the clean-tree check and the patch write is not prevented. |
| BL-077 | A stored patch tampered with in SQLite could create `.gitattributes` at apply through an old-style diff section. |
| BL-083 | The headless namespace-retention retry (teardown unconfirmed) has no regression test yet. |
| BL-086 | The MPRIS reader's size limits apply after zbus has decoded a reply, so a misbehaving session-bus player can make DevDeck decode a large reply (bounded by a 2 s timeout and 8 concurrent reads). |

## Owner decisions (2026-12-10)

- **BL-061 licence and homepage:** MIT licence (`LICENSE`); homepage is the public repository `https://github.com/BUITANHUNG0411/DevCheck`.
- **BL-066 Git LFS:** not supported in v1; listed as a known limitation above.
- **BL-069 Codex:** shipped marked UNVERIFIED; release gate G13 accepted as a known limitation.
- **BL-070 AGY:** not in v1; not offered by discovery or the UI.
- **BL-042** (owned cgroup handles for terminal, agent and run-profile scopes) is closed and included in this release.

## Open BACKLOG items not listed above

These rows are not closed in `docs/development/BACKLOG.md` and are not in the tables above. Each one is listed with the owner field it records. Full text is in the BACKLOG. Rows that the BACKLOG notes record as closed are marked `closed` in the BACKLOG and are not listed here.

| Row | Owner (as recorded) | Finding (summary) | Status note |
| --- | --- | --- | --- |
| BL-022 | unassigned (harness) | `tools/devdeck_harness/gates.py` requires the WebDriver executables before running TASK-010's offline verifier, so a runner without them fails the offline gate. Drop ... | Open. |
| BL-033 | TASK-030 | Project listing and discovery hold the Tauri Core read lock across filesystem work; an unresponsive mount can delay `finish_shutdown`'s exclusive lock. Decouple ... | Open. |
| BL-037 | TASK-030 | The 3-second deadline bounds Git subprocesses but not the directory revalidation and submodule metadata reads, which run while the Tauri command holds the shared core ... | Open. |
| BL-039 | BL-042 | Cancelling during scope activation can leave a descendant running: ownership (InvocationID) is recorded only after a successful active-scope probe, so cleanup and ... | Open. |
| BL-040 | BL-042 | A cancel accepted during natural-exit cleanup can lose its retries: `finish` reads `stop_requested` once before cleanup, so transient failures take the natural-exit path ... | Open. |
| BL-047 | TASK-024 | Verify the Focus flow in the Fedora WebView end to end (the Tauri IPC test passes on the host; no native Focus scenario exists yet). | Open. |
| BL-050 | BL-042 | Scope ownership, cleanup retries and shutdown deadlines have produced repeated findings across tasks. Fold them into the process-lifecycle hardening task BL-042 (owned ... | Open. |
| BL-059 | TASK-027 | The verifier's ELF dependency check covers only `/usr/bin/devdeck-desktop`; include the bundled `libgsttauriasset.so` (`elfdeps --requires`) in the clean Fedora release ... | Open. |
| BL-060 | BACKLOG | `publish()` moves the RPM and its checksum separately; an interruption between them can leave a new RPM beside an old checksum. Remove the old checksum first or publish ... | Open. |
| BL-062 | BACKLOG | Release `1.fc45` and the accepted RPM name spellings are hard-coded in the verifier; parameterise them for version bumps and new Fedora releases. | Open. |
| BL-072 | BACKLOG | Redaction misses bare JWTs, long hex strings and `sess-` tokens; the live test panics (FAIL) instead of printing `state=registerFailed` when the synthetic repo path is ... | Open. |
| BL-076 | BACKLOG | An inherited `DEVDECK_NATIVE_BUILD` is trusted without a freshness check; record the HEAD hash in `main-title` and compare on reuse. | Open. |
| BL-078 | BACKLOG | `EXPORT_TIMEOUT` appears unreachable: `unshare --fork` keeps stdout open until the bootstrap exits, so the export wait happens inside `RUN_TIMEOUT`. The BL-063 ... | Open. |
| BL-079 | BACKLOG | `headless_restore_attempts_every_step_after_a_failed_removal` relies on a 0555 directory blocking removal; skip it when running as root. | Open. |
| BL-080 | BACKLOG | Terminal search fallback over retained output (BL-026) re-reads up to 512 KiB per missed keystroke with no debounce or cancellation, announces "No match" before the ... | Open. |
| BL-081 | BACKLOG | The Projects `onLaunch` path calls `showLaunched` without `launchStarted`, so it keeps the unconditional replace (BL-025 covered create/restart only); the BL-025 test ... | Open. |
| BL-084 | BACKLOG | The BL-055 test mutates the process environment (`set_var`) while other test threads run; pass the extra environment into the fixture helper instead. The BL-051 test ... | Open. |
| BL-085 | BACKLOG | Discovery: a symlink inside the user's tree pointing into `/proc` (e.g. from a cloned repository) is still resolved when the user submits that symlink as the root; it ... | Open. |
| BL-087 | BACKLOG | Codex stream: a denied item followed by an `error` event and EOF reports `failed` instead of `denied` (`crates/app-core/src/headless/stream.rs:140`, use `None if failed && !denied`); the item-id map ... | Open. |
| BL-088 | BACKLOG | Headless form: the cancel error "Headless attempt is no longer active" (token already admitted) is shown as "snapshot expired" although the run is queued — add an ... | Open. |
| BL-089 | BACKLOG | Verifiers: `stop_child_group` sends no SIGKILL if the group leader exits within the grace period, so a member ignoring SIGTERM can survive (send SIGKILL to the group ... | Open. |
| BL-091 | BACKLOG | Clean-install verifier hardening (TASK-027 review follow-ups: SIGHUP-independent scope check, stricter A2 seed checks, BLOCKED reporting of missing host prerequisites, RPM source commit in the manifest). Verification tooling only; no product behaviour. | Open |
