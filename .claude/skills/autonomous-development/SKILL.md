---
name: autonomous-development
description: Drive DevDeck product tasks through the existing runner until all approved tasks are DONE. Use when starting or continuing product work, after a task is accepted, or when the runner finishes a task.
---

# Autonomous development

Loop: select ready task → load only its requirements → plan (minimal) → implement → verify → review → correct → accept → integrate → persist → next. The runner does selection, journal transitions, Codex dispatch, gates, review dispatch and integration. Do not repeat its work by hand.

```sh
repo=/home/thinkpadx13gen6/Github_Project/DevCheck
state=$HOME/.local/state/devdeck/development
run() { PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.coordinator "$@" --repo "$repo" --state "$state"; }
run status | grep -v '"DONE"'                       # what is left
systemctl --user status devdeck-development --no-pager | head -5
```

Start or resume: the `systemd-run` command in `docs/development/autonomous-harness.md` (toolchain bin first on PATH). Watch for completion with a `Monitor` until-loop on `systemctl --user is-active devdeck-development` or new journal events; do not poll in a busy loop.

1. Runner active → leave it alone. Check at task boundaries only.
2. Runner exited `RELEASE READY` → run the release gates named in MASTER_PLAN and report.
3. Runner exited `STOPPED`/`BLOCKED`, or a task is BLOCKED → `blocked-recovery`.
4. Work the runner cannot do (fallback implementation, supervisor repair) → `agent-delegation`, then commit the accepted change and `requeue`/`resume`.

After an accepted task, push per `AGENTS.md` §17 (checkpoint A). Checkpoint per task, one line: task, status, worker/model, commit or candidate, gate result, review verdict, attempts, blocker, next ready task.

Stop only for an escalation listed in `CLAUDE.md`.
