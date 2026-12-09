# TASK-023 live provider evidence: Codex

Live evidence from the host. Kept separate from development-delegation evidence and fixture runs, which never count here.

- Date: 2026-12-09
- Provider version: codex-cli 0.174.0
- Command: `cargo test --locked -p devdeck-core headless::tests::headless_live_codex_smoke -- --ignored --exact --nocapture`
- Outcome: UNVERIFIED
- Reason: headless attempt ended in state 'invalidStream'. The shipped runtime does not expose provider error text, so quota or authentication cannot be confirmed from this run; the provider console or the supervisor must confirm the cause
- Release gate: BLOCKED

## Redacted excerpt

```text
running 1 test
DEVDECK_LIVE_SMOKE provider=codex state=invalidStream
test headless::tests::headless_live_codex_smoke ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 131 filtered out; finished in 0.27s


running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s


running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s


running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 4 filtered out; finished in 0.00s


running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

```
