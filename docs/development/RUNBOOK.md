# Harness runbook and incident recovery

This runbook covers the autonomous development runner in `tools/devdeck_harness/`: how to start, stop, resume and inspect it; how to requeue a blocked task; where its journal lives and how to back it up; and how provider failures and quota exhaustion are handled. The runner develops DevDeck. It is not part of the shipped product.

Sources: [autonomous-harness.md](autonomous-harness.md) (operation), `tools/devdeck_harness/coordinator.py` (behaviour and CLI), root [AGENTS.md](../../AGENTS.md) §13 (roles and fallback), and the standing rules in the root `CLAUDE.md`. If this runbook and the code disagree, the code is authoritative. Report the difference rather than working around it.

## Files and locations

| Item | Location | Notes |
| --- | --- | --- |
| Run directory (`--state`) | `${XDG_STATE_HOME:-$HOME/.local/state}/devdeck/development` (the documented default in `autonomous-harness.md`) | Must be private (mode `0700`) and outside the repository. The coordinator refuses otherwise. |
| Journal | `<state>/journal.db` | SQLite in WAL mode. Tables: `tasks` (id, status, evidence, attempts, base, candidate, patch, unit), `events` (append-only log), `run`, `supervisor_candidates`. |
| Stop marker | `<state>/stop` | Created by `stop` or by the runner at a task boundary. `resume` removes it. |
| Run lock | `<state>/coordinator.lock` | `flock`, exclusive. A second coordinator for the same state directory cannot run. |
| Final status | `<state>/status.json` | Written when a `run`/`resume` loop ends: `{"outcome": ..., "head": ...}`. |
| Prior-findings ledger | `<attempt parent>/<task-id, lowercase>-findings.md` (for example `task-028-findings.md`) | Read by the review prompt when present. |
| Supervisor candidates | `<state>/supervisor-candidates/` | Private snapshots of `requeue --candidate` patches. |
| Attempt checkouts | Under the state directory | Isolated Git checkouts. Not the repository working tree. |

The coordinator is `tools/devdeck_harness/coordinator.py`. Run it from the repository root with `python3 -m tools.devdeck_harness.coordinator`. Its CLI is `coordinator.py {run,resume,status,stop,requeue} [TASK-ID ...] [--candidate PATH] --repo PATH --state PATH`. `--repo` and `--state` are required.

## Start and resume

Start the runner as a transient user service so that it survives a closed chat or terminal. The command is from [autonomous-harness.md](autonomous-harness.md):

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
```

- The unit name is `devdeck-development`. It uses `Restart=on-failure` with `RestartSec=5s`. Exit status `2` is excluded from restart (`RestartPreventExitStatus=2`).
- `resume` removes the stop marker and runs the loop. `run` runs the loop without removing the stop marker.
- The runner checks the approved-plan and coordinator digests before it selects work. A mismatch, a configuration error or a refused requeue exits with status `2`, and the unit does not restart.
- The unit needs the pinned toolchain's real `bin` directory first on `PATH`. The rustup shim in `~/.cargo/bin` breaks toolchain detection.
- Initial launch must be a managed systemd user service. The coordinator checks `INVOCATION_ID` before it marks `HARNESS-004` done.
- Before it charges an attempt, the runner probes the user manager and the toolchain versions in the offline build sandbox. See `autonomous-harness.md` (Environment).

Check the unit with `systemctl --user status devdeck-development` (standard systemd query, `UNVERIFIED` as a repository command).

## Status

```sh
python3 -m tools.devdeck_harness.coordinator status --repo "$repo" --state "$state"
```

Prints one JSON line per task from the `tasks` table: `id`, `status`, `attempts`, `evidence`. Use it from a new session; it needs no running unit. Inspect the event log with `sqlite3`, read-only, if the `sqlite3` tool is installed (`UNVERIFIED` on the host), or with Python's `sqlite3` module:

```sh
python3 - "$state/journal.db" <<'EOF'
import sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
for row in db.execute("SELECT number, at, task, status, detail FROM events ORDER BY number DESC LIMIT 20"):
    print(row)
EOF
```

The journal is the runtime source of truth. `TASKS.md` is a projection of accepted status and evidence (see `autonomous-harness.md`).

## Stop and pause

```sh
python3 -m tools.devdeck_harness.coordinator stop --repo "$repo" --state "$state"
```

`stop` only creates `<state>/stop`. The runner checks the marker at a task boundary and returns `STOPPED`. It does not kill a running coder attempt. To stop the unit now as well:

```sh
systemctl --user stop devdeck-development
```

Stopping the unit sends the signal to the coordinator process. Wait for an active attempt to finish or be reaped before you change the journal. Do not edit `journal.db` by hand.

The supervisor's pause rule is in the root `CLAUDE.md` (**Pausing**): a task-only pause marks the task `BLOCKED`, keeps its candidate and writes a decision request. Only a state with no runnable task stops the whole loop.

## Resume after interruption

1. Confirm no coordinator holds the lock. If `flock` on `<state>/coordinator.lock` is held, a run is active. Do not start a second one.
2. Check `status`.
3. Start or restart with `resume` (see above). Checkpoints in the journal let the runner reconcile Git ancestry and resume. A `REVIEW_WAIT` candidate waits for its reviewer. An interrupted edit keeps its saved patch and is not charged as an attempt.

## Requeue a blocked task

```sh
python3 -m tools.devdeck_harness.coordinator requeue TASK-ID [TASK-ID ...] --repo "$repo" --state "$state"
```

- It moves `BLOCKED` tasks back to `TODO` in one locked transaction. It validates every ID first and refuses unknown IDs, duplicates and tasks that reached the attempt limit.
- It never resets `attempts`. The attempt limit is 6 implementation failures per task (`ATTEMPTS = 6` in `tools/devdeck_harness/coordinator.py`).
- It records the retained candidate and patch in the event log.
- Requeue only with evidence that a prerequisite changed or the candidate was corrected.

With a supervisor patch:

```sh
python3 -m tools.devdeck_harness.coordinator requeue TASK-ID --candidate /abs/change.patch --repo "$repo" --state "$state"
```

- Exactly one task, and an absolute path. The file must be a regular file, not a symlink, at most 16 MiB (`PATCH_LIMIT`).
- The runner copies it into `<state>/supervisor-candidates/`, applies the copy to a clone of the integration HEAD with `git apply --check`, and checks every touched path against the task's approved write scope, including ignored paths. The event records `origin=supervisor`, the SHA-256 and the changed paths.
- The next attempt is charged one attempt.

## Journal backups

The runner has no automatic journal backup command. `UNVERIFIED`: no backup subcommand exists in `tools/devdeck_harness/coordinator.py` (`grep -n backup` finds none). The documented procedure is the one used for coordinator upgrades in `autonomous-harness.md`: back up with SQLite's backup API while the coordinator cannot write. Stop the unit first (`systemctl --user stop devdeck-development`), then run:

```sh
python3 - "$state" <<'EOF'
import sqlite3, sys, pathlib, time
state = pathlib.Path(sys.argv[1])
dest = state / f"journal-backup-{time.strftime('%Y%m%dT%H%M%S')}.db"
src = sqlite3.connect(state / "journal.db")
out = sqlite3.connect(dest)
src.backup(out)
out.close(); src.close()
print(dest)
EOF
```

- Keep backups inside the private state directory (mode `0700`), not in the repository. Backups hold the journal's attempt history and evidence.
- Never delete journal rows or events to recover from a failure. Never reset attempts.
- The journal uses WAL. A backup taken with `cp` while the coordinator is writing can be inconsistent. Use the backup API.

## Failure classification and recovery

The runner classifies a provider failure from Codex's final result (`autonomous-harness.md`, Providers and Attempts):

| Situation | Runner behaviour | Next step |
| --- | --- | --- |
| Quota, authentication or missing binary during `edit` | Saves the partial patch, returns the task to `TODO` without charging an attempt, stops. | Supervisor confirms the cause. Authentication needs a human login. Confirmed quota exhaustion goes to the fallback below. |
| Same during `review` | The verified candidate stays in `REVIEW_WAIT`; the runner stops. A missing reviewer never marks a task `DONE`. | Restore the reviewer, then resume. |
| Any other failure before a completed report (network, schema, sandbox, timeout) | Task `BLOCKED`, partial patch saved, attempt refunded. Other ready tasks continue. | Diagnose, then requeue if a prerequisite changed. |
| Completed implementation report, verification later interrupted | The attempt counts. | Inspect the evidence. |
| Three identical implementation failures (the patch digest is part of the comparison) | Task paused for a different recovery strategy before the six-attempt maximum. | Change the approach or the candidate. |
| No progress for `DEVDECK_NO_PROGRESS_SECONDS` (default `3600`) | Pauses the task. | Investigate, then requeue with evidence. |
| Checks fail | Repair within the attempt budget. | Gates are deterministic and cannot be waived. |

Rules that apply to every row (`AGENTS.md` §13, §14):

- Implementation and review are separate, fresh invocations. The reviewer is read-only.
- The runner never switches provider on its own, and output text never grants write access.
- A Codex attempt that runs longer than 90 minutes counts as failed (root `CLAUDE.md`, **Attempt time cap**). The supervisor stops it, keeps the partial work as a candidate and applies the loop check.
- Do not run a real `codex` or `agy` process to test recovery. Test with the offline suite below.

### Quota exhaustion (supervisor fallback)

The runner runs only Codex (`ROLE_ALLOWLIST = {"edit": ("codex",), "review": ("codex",)}`). When Codex quota exhaustion is confirmed, the runner preserves the work, refunds the attempt and stops. The supervisor then performs the fallback outside the runner, under the root `CLAUDE.md` standing rules (**Codex out of credits**):

1. Confirm the cause from the final result. Do not infer it from output text.
2. Preserve the partial diff and the attempt history.
3. Hand the task to a Claude Haiku coder with the full task context: the frozen acceptance list, relevant files, prior review findings and the current candidate.
4. Review with a fresh Claude Opus reviewer, read-only, on a write-protected copy.
5. Gates, host verification and the one-round, loop-check and pause rules apply unchanged.
6. If a task fails the loop check twice with Haiku, switch that task to Claude Sonnet.
7. Switch back to Codex and the runner when credits return.

Never move to paid API billing, extra usage or another account to get around quota (`AGENTS.md` §13).

### Disk guard

The root `CLAUDE.md` requires the supervisor to run the host disk guard before it starts a task. The guard's location and implementation are outside this repository, so they are `UNVERIFIED` here. Do not delete other build caches by hand to get around it.

## Acceptance and the one-round rule

A review finding blocks acceptance only when it cites an acceptance item (`A<n>`), a named regression, or a security boundary. Everything else goes to `docs/development/BACKLOG.md` with an owner task. Owner-accepted risks and deferrals are listed in [RELEASE_NOTES.md](../release/RELEASE_NOTES.md). Owner decisions are recorded in `CURRENT_DECISION_REQUEST.md`, `EXECUTIVE_CONTEXT.md` and the executive-review branch described in `AGENTS.md` §17. Those files are not in this checkout (`UNVERIFIED` on this branch).

## Coordinator upgrades

A change to `tools/devdeck_harness/` is a harness change. Follow the procedure in `autonomous-harness.md` (Coordinator upgrades, HARNESS-004): stop at a task boundary, run the harness tests, take the journal lock, back up the journal with the backup API, check the plan and coordinator digests, compare-and-swap only the coordinator digest, append a HARNESS-004 event, verify completed records are unchanged, and resume the unit.

## Verification of the harness

Offline, from the repository root (`autonomous-harness.md`):

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness
```

`tools/devdeck_harness/test_harness.py` contains the harness tests (88 `test_*` functions counted by grep in this checkout).

The canary, `python3 -m tools.devdeck_harness.canary`, runs a real authorized Codex session on synthetic files. It is not part of routine recovery and must not run without authorization.
