# Autonomous development runner

The approved release graph and acceptance criteria live in [MASTER_PLAN.md](../MASTER_PLAN.md). The [task register](../../TASKS.md) is the durable project record. The runner keeps attempt and integration state in a private SQLite journal outside the repository. Each change is applied by the runner and verified independently of the provider's report.

## Verification

Run from the repository root.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness
PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.canary
```

The canary uses an authorized Codex session with synthetic files. It exercises restricted read access, a failed deterministic check followed by repair, fresh review, task dependencies, and resumption after interruption at an integration boundary.

## Start and inspect

Start a transient Fedora user service. Use the same private state directory on restart. The service does not need a chat or terminal to stay open. Put the pinned toolchain's real `bin` directory first on `PATH`; the rustup shim in `~/.cargo/bin` defeats toolchain detection.

```sh
repo="$(git rev-parse --show-toplevel)"
state="${XDG_STATE_HOME:-$HOME/.local/state}/devdeck/development"
channel="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' "$repo/rust-toolchain.toml")"
toolchain="$HOME/.rustup/toolchains/$channel-x86_64-unknown-linux-gnu/bin"
systemd-run --user --unit=devdeck-development --working-directory="$repo" \
  --property=Restart=on-failure --property=RestartSec=5s \
  --property=RestartPreventExitStatus=2 \
  --setenv=PYTHONDONTWRITEBYTECODE=1 --setenv="PATH=$toolchain:$HOME/.local/bin:/usr/bin" \
  /usr/bin/python3 -m tools.devdeck_harness.coordinator resume --repo "$repo" --state "$state"
PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.coordinator status --repo "$repo" --state "$state"
```

`stop` requests a pause at a task boundary; `resume` clears that marker and runs. `requeue TASK-… [TASK-…]` moves BLOCKED tasks back to TODO in one locked transaction: it validates every ID first, refuses tasks at the attempt limit, never resets attempts, and records the retained candidate and patch in the event log. Requeue only with evidence of a changed prerequisite or corrected candidate. The run checks its approved-plan and coordinator digests before selecting work; a mismatch exits with status 2.

## Providers

Codex is the only provider the runner executes (`ROLE_ALLOWLIST` in `coordinator.py`):

- `edit` — `gpt-6-luna`, medium. The worker runs in the attempt checkout under systemd with the run directory and integration repository read-only and write access only to the task's approved paths (the parent directory for single-file targets, to allow atomic edits). The changed-path check rejects anything outside scope.
- `review` — `gpt-6.2-sol`, medium, in a fresh invocation on a read-only verified clone. It never continues the coding session.

Failures are classified from Codex's final result:

- Quota, authentication or a missing binary during `edit`: the runner saves the partial patch, returns the task to TODO without charging an attempt and stops. The supervisor confirms the cause and, for confirmed quota exhaustion, completes the work with the fallback worker outside the runner (`AGENTS.md` §13).
- The same during `review`: the verified candidate stays in review wait and the runner stops. A missing reviewer never marks a task DONE.
- Any other failure before a completed report (network, schema, sandbox, timeout): the task is BLOCKED with its partial patch saved and the attempt refunded; independent ready tasks continue.

The runner never switches provider on its own and never grants write access based on output text.

## Attempts and recovery

On an interrupted edit or a provider failure before a completed report, the runner validates changed paths, saves a reusable patch beside the isolated checkout and does not charge an attempt. Once a completed implementation report is recorded, the attempt counts even if verification is later interrupted. If patch inspection fails, the task stops for inspection while independent ready tasks continue. Three identical implementation failures pause the task for a different recovery strategy before the six-attempt maximum; the comparison includes the patch digest. `DEVDECK_NO_PROGRESS_SECONDS` (default 3600) is evaluated after an attempt ends; an unchanged patch older than the deadline requires a materially different strategy.

Attempts use isolated Git checkouts. Gates run named checks with no credentials in a Bubblewrap sandbox using a read-only candidate and offline build caches. A failed host check names the command and exit code, keeps the matching diagnostics (including rustfmt `Diff in` lines) and saves the full raw output under `~/.local/state/devdeck/host-gates/failed-*.log`. The reviewed commit is fast-forwarded only from its recorded base; a changed integration checkout prevents automatic integration. A task without its verified prerequisites stays blocked, and the scheduler continues with independent tasks. A blocker in native packaging or provider checks cannot produce a release-ready verdict.

## Environment

Before charging an attempt, the runner probes the user manager and runs the relevant Node/npm or Cargo/rustc version commands in the offline build sandbox; browser tasks also launch the locked Chromium. The Rust host gate uses the personal Cargo registry cache and temporary build space under the private user state directory, avoiding the quota-limited `/tmp`. The real PTY scope tests need a delegated cgroup v2 hierarchy and an isolated systemd user manager. Keep the host session bus outside candidate sandboxes.

## Coordinator upgrades (HARNESS-004)

Before registering a reviewed coordinator change: stop at a task boundary, verify the harness tests and the committed revision, take the journal lock, back up SQLite with its backup API, and check the registered plan and previous coordinator hashes. Compare-and-swap only the coordinator digest, append a HARNESS-004 event with both hashes and verify completed task records are unchanged. Resume the managed unit and check for a new task event.
