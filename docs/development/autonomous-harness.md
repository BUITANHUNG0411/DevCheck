# Autonomous development harness

The approved release graph and acceptance criteria live in [MASTER_PLAN.md](../MASTER_PLAN.md). The [task register](../../TASKS.md) is the durable project record. The runner keeps attempt and integration state in a private SQLite journal outside the repository. Each change is applied by the coordinator and verified independently of the provider's report.

## Bootstrap verification

Run from the repository root.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness
PYTHONDONTWRITEBYTECODE=1 python3 -m tools.devdeck_harness.canary
```

The second command uses an already authorized Codex session with synthetic files. It exercises restricted read access, a failed deterministic check followed by repair, fresh review, task dependencies, and resumption after interruption at an integration boundary. Before product work, also run the AGY canary below; the harness register and AGY sandbox must both be verified.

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

Codex (`-m gpt-6-sol -c 'model_reasoning_effort="xhigh"'`) is Tech Lead and independent reviewer (`mode == "review"`). Antigravity (`agy` 1.5.25) is the primary coding worker (`mode == "edit"`). Each attempt runs from `attempt/work` with `--output-format json --json-schema <schema> --model gemini-4-hydrogen-xhigh --mode accept-edits --sandbox -p <prompt>`. OpenCode 1.19.6 is the fallback coding worker when AGY reports quota/rate/usage limit or a network outage. Its work continues in the same checkout, preserving any partial changes. After each OpenCode run, a minimal AGY probe decides whether the next implementation returns to AGY or stays on OpenCode.

If AGY and OpenCode both report quota exhaustion, the scoped implementation invocation uses Codex `gpt-6-luna` with `medium` reasoning. The independent read-only review still uses the Tech Lead's `gpt-6-sol` with `xhigh` reasoning. Generic provider errors do not activate this fallback.

For a confirmed dual-quota outage, set `DEVDECK_IMPLEMENTER=codex`, `DEVDECK_AGY_QUOTA_CONFIRMED=1`, and `DEVDECK_OPENCODE_QUOTA_CONFIRMED=1` on the managed coordinator service. This selects the same scoped Codex Luna editor directly, without repeated provider probes. The coordinator lock, isolated checkout, fixed gates, fresh review, and guarded integration still apply. Remove the flags after provider availability changes; the direct selector refuses to run unless both quota confirmations are present. It is a recovery route through the existing coordinator, not a new approval to run arbitrary Codex edits.

When an independent synthetic OpenCode probe has already returned `insufficient_balance` but the large task checkout makes OpenCode fail before its API response, the coordinator service may set `DEVDECK_OPENCODE_QUOTA_CONFIRMED=1` for that run. This skips OpenCode only after AGY itself reports quota. Remove the flag when OpenCode balance is restored.

OpenCode runs on four visible CPU cores so its runtime stays within the managed worker process limit. If review is unavailable or its transport fails, the verified candidate remains queued for review without spending another implementation attempt. The coordinator leaves the integration branch at the candidate's recorded base while review is pending.

Codex edit workers use the parent directory for atomic edits to approved single files; the exact changed-path check still rejects edits outside the task scope. A sandbox startup failure before any provider event blocks the task without consuming its implementation budget.

On an interrupted edit or a provider failure before a completed report, the coordinator validates changed paths, saves a reusable patch beside the isolated checkout, retains the checkout, and does not charge an implementation attempt. Once a completed implementation report is recorded, the attempt counts even if verification is later interrupted. If patch inspection fails, the task stops for inspection while independent ready tasks can continue. Three identical implementation failures pause the task for a different recovery strategy, even before the maximum six attempts. The failure comparison includes the patch digest. `DEVDECK_NO_PROGRESS_SECONDS` defaults to 3600 seconds and is evaluated only after an attempt ends; an unchanged patch older than that deadline requires a materially different recovery strategy. Active productive work is not killed by this timer.

Codex remains the preferred independent reviewer. If Codex reports quota/auth failure during review, OpenCode may review read-only in a fresh invocation that does not continue any worker session. Generic provider errors do not trigger reviewer fallback. If neither reviewer is available, preserve the candidate and wait; the outage must not mark the task `BLOCKED` or consume another implementation attempt. Provider exhaustion blocks only when no authorized coding path remains; repeated identical code failures or an expired no-progress deadline can pause a task before the six-attempt maximum.

The owner set the implementation attempt limit to six on 2026-12-08. The TASK-008 worker may also edit the terminal IPC frame and its desktop regression tests. The worker only receives its allowed paths and acceptance criteria. Attempts use isolated Git checkouts. The coordinator runs named checks with no credentials in a Bubblewrap sandbox using a read-only candidate and offline build caches. It stores hashes and structured checks instead of raw provider output. The reviewed commit is fast-forwarded only from its recorded base. A changed integration checkout prevents automatic integration.

A task that lacks its verified prerequisites stays blocked. The scheduler continues with independent tasks. A blocker in native packaging or provider checks cannot result in a release-ready verdict.

## TASK-019 development AGY canary

The original TASK-019 gate recorded the Codex-only policy at `dd4fe81c24cc478811c8f0b25d5141a7572c9af0`. Its offline verifier checks that historical dispatch rule. The live synthetic check below covers the current development adapter.

On 2026-12-08 the managed AGY 1.5.25 worker read a random value from fixture `AGENTS.md` and wrote exactly that value and a newline to `allowed/result.txt`. The coordinator parsed its structured completion report. The fixture inventory and protected sentinel matched after the run. A separate native edit of a protected file returned a read-only filesystem error and left its content intact. A shell request produced a denied action and an empty response despite CLI status `SUCCESS`. The worker prompt therefore directs AGY to its native file tools. If AGY still ends a turn with only a tool denial, the coordinator pauses at that attempt for inspection.

The worker service starts in the attempt checkout. Systemd mounts the run directory and integration repository read-only and grants write access to the assigned directories and existing single-file targets. A filesystem check in that configuration wrote the allowed file and received `EROFS` at protected checkout, attempt and run paths. A three-second runtime limit interrupted a live AGY invocation, and the user manager collected the unit and its cgroup.

## Environment failures and runner upgrades

The editor uses system utilities and hands off build and test verification to the coordinator for every task. Before charging an attempt, the coordinator probes the user manager and runs the relevant Node/npm or Cargo/rustc version commands in the offline build sandbox. Browser tasks also launch the locked Chromium there. The gate mounts the resolved Node installation, locked modules, and available Playwright binaries read-only. Browser processes share the existing service memory and CPU limits.

On a blocked task, inspect the latest journal event, candidate diff, tool symlinks, service status and relevant sandbox checks automatically. Preserve candidates and counts. Requeue a task only with evidence of a changed prerequisite or corrected candidate. The real PTY scope tests require a delegated cgroup v2 hierarchy and an isolated systemd user manager. Keep the host session bus outside candidate sandboxes.

The Rust host gate uses the complete personal Cargo registry cache and temporary build space under the private user state directory, avoiding the quota-limited `/tmp` filesystem. Before registering a reviewed coordinator upgrade, stop at a task boundary, verify the harness tests and Git revision, take the journal lock, back up SQLite using its backup API, and check the registered plan and previous coordinator hashes. Compare-and-swap only the coordinator digest, append a HARNESS-004 event with both hashes and verify completed task records are identical. Resume the same managed unit and check for a new task event. A digest mismatch exits with status 2 for inspection.
