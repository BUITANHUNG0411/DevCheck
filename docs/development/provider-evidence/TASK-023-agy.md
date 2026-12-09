# TASK-023 live provider evidence: AGY

Live evidence from the host. Kept separate from development-delegation evidence and fixture runs, which never count here.

- Date: 2026-12-09
- Provider version: 1.5.26
- Command: `agy --version (only); headless: none; interactive PTY smoke: not automated`
- Outcome: UNVERIFIED
- Reason: headless AGY is unavailable by design (installed_provider rejects it: no private prompt input is configured), so no headless live run exists. The interactive PTY launch needs the Fedora WebView harness (tools/devdeck_verify/task-018-native.py) and was not run; release gate stays blocked
- Release gate: BLOCKED

## Redacted excerpt

```text
(none: no provider output is exposed by this path)
```
