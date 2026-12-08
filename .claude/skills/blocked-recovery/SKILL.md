---
name: blocked-recovery
description: Recover from a BLOCKED or unexpectedly STOPPED runner, preflight/build/test/format failure, review repair, provider failure, sandbox failure, integration conflict, no-progress pause or interrupted execution. Use whenever the runner or a task cannot proceed.
---

# Blocked recovery

BLOCKED triggers recovery, not a question to the user. Never bypass digests, gates, acceptance criteria or security checks.

## Gather evidence (raw, not summaries)
```sh
run status | grep -v '"DONE"'                                   # task, attempts, evidence
journalctl --user -u devdeck-development -n 40 --no-pager       # exit status, traceback
sqlite3 "file:$state/journal.db?mode=ro" "select * from events where task='TASK-NNN' order by rowid desc limit 5"
ls -t $state | grep -i task-nnn | head -3                       # latest attempt dir: change.patch, verification.json
ls -t ~/.local/state/devdeck/host-gates/failed-*.log | head -1  # full raw gate output
```
Read only the failing command and its diagnostics. If a summary contradicts the raw log or exit code, trust the raw log.

## Classify → smallest fix
- **Infrastructure** (PATH, temp dir, sandbox mount, cgroup, missing build artifact, stale unit, cache): fix the configuration directly. Not an implementation attempt.
- **Format**: run `cargo fmt` on the candidate in scope.
- **Build/test/lint**: reproduce with the exact command on the candidate (`git apply` the patch in a scratch clone). Real defect → Codex repair via the runner, or direct repair if small and clear. Never edit a test to hide a bug.
- **Review repair**: verify each finding against source; fix only confirmed blocking findings; re-review the changed areas.
- **Provider**: classify per `AGENTS.md` §13 (context / quota / network / auth / implementation). Confirmed Codex quota → `agent-delegation` with Haiku.
- **Runner defect**: minimal fix in `tools/devdeck_harness/`, tests, independent review, commit, HARNESS-004 digest registration, resume.

## Resume
Commit any accepted correction, then `run requeue TASK-NNN` (refuses at the attempt limit; never resets attempts) and resume the service. If a task cannot recover now, leave it BLOCKED and let independent ready tasks run.

## Repeated failure
Same signature twice → stop that approach. Identify what is unverified, reproduce independently, choose a materially different strategy (root cause analysis with `gpt-6.2-sol` high). Never resend the same prompt reworded.

Escalate only per `CLAUDE.md`, with blocker, evidence, recovery tried, remaining options and the decision needed. Before escalating, sync the executive-review snapshot per `AGENTS.md` §17 (checkpoints B and E).
