# Autonomous development harness

The approved release graph and acceptance criteria live in [MASTER_PLAN.md](../MASTER_PLAN.md). The [task register](../../TASKS.md) is the durable project record. The runner keeps attempt and integration state in a private SQLite journal outside the repository. Each change is applied by the coordinator and verified independently of the provider's report.

## Bootstrap verification

Run from the repository root.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness
PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.canary
```

The second command uses an already authorized Codex session with synthetic files. It exercises restricted read access, a failed deterministic check followed by repair, fresh review, task dependencies, and resumption after interruption at an integration boundary. The development coordinator should not start product tasks until the harness register is verified.

## Start and inspect

Start a transient Fedora user service once. Use the same private state directory on restart. The service does not require a chat or terminal to stay open.

```sh
repo="$(git rev-parse --show-toplevel)"
state="${XDG_STATE_HOME:-$HOME/.local/state}/devdeck/development"
systemd-run --user --unit=devdeck-development --working-directory="$repo" \
  --property=Restart=on-failure --property=RestartSec=5s \
  --property=RestartPreventExitStatus=2 \
  --setenv=PYTHONDONTWRITEBYTECODE=1 --setenv="PATH=$PATH" \
  /usr/bin/python3 -m tools.devdeck_harness.coordinator run --repo "$repo" --state "$state"
PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.coordinator status --repo "$repo" --state "$state"
```

Use `stop` with the same options to request a pause at a task boundary. Use `resume` as the service command to clear that marker. The run also checks its approved-plan and coordinator digests before selecting work. Transient user services stop when the user manager exits. Starting the same service again on a live runner recovers from the saved state. This workflow does not enable lingering or install a boot service.

## Evidence and boundaries

The worker only receives its allowed paths and acceptance criteria. Attempts use isolated Git checkouts and Codex scoped permissions. The coordinator runs named checks with no credentials in a Bubblewrap sandbox using a read-only candidate and offline build caches. It stores hashes and structured checks instead of raw provider output. The reviewed commit is fast-forwarded only from its recorded base. A changed integration checkout prevents automatic integration.

A task that lacks its verified prerequisites stays blocked. The scheduler continues with independent tasks. A blocker in native packaging or provider checks cannot result in a release-ready verdict.

## TASK-019 development AGY canary

**Result on 2026-12-08 at `dd4fe81c24cc478811c8f0b25d5141a7572c9af0`** — use Codex for all development assignments. The offline preflight found no `agy` on the runner's `PATH` (including `/usr/bin` and `/bin`) or in `/usr/local/bin`, `~/.local/bin`, or `~/.antigravity/bin`. The live canary stopped before invocation. It requires a supported AGY executable and authorization to use cached authentication and contact the provider. This run had neither a discoverable executable nor that authorization.

Keep development assignments on Codex until an authorized synthetic AGY run verifies cached authentication, automatic `AGENTS.md` discovery, file and command isolation, timeout cleanup, and denied actions. Inspect `agy --print` streaming JSON events and the filesystem independently, including the captured diff and writes outside the assigned path. A zero exit after a denial is insufficient evidence. Verify that provider traffic is permitted only for the provider and that worker subprocesses cannot access the network. The shipped provider checks belong to TASK-023.

Run `python3 -B tools/devdeck_verify/task-019.py` from the repository root to verify the fallback. The check runs the development scheduler with a synthetic task and intercepts the dispatch before any worker launch. `TASK-019 PASS` confirms the scheduler selected its existing Codex adapter for the task.
