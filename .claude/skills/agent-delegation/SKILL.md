---
name: agent-delegation
description: Hand a bounded implementation or repair to Codex or the Claude Haiku fallback outside the runner, with an exact scope and acceptance criteria. Use for supervisor-mediated repairs, recovery work, or when Codex quota is confirmed exhausted.
---

# Agent delegation

Prefer the runner (it already scopes writes and records evidence). Delegate manually only for supervisor repairs or fallback.

## Handoff (nothing more)
Task ID; the relevant requirement lines; exact write paths; base revision and existing candidate patch; prior findings; required checks; expected output (`decision` + `summary`); permission boundaries; stop conditions. Tell the worker to read `AGENTS.md`. Never send the whole MASTER_PLAN or secrets.

## Codex (primary)
Work in a scratch clone of the candidate, never the user's worktree:
```sh
git clone -q --no-local "$repo" "$w" && git -C "$w" checkout -q --detach <base> && git -C "$w" apply <patch>
codex exec -C "$w" -m gpt-6.2-sol -c 'model_reasoning_effort="medium"' --ignore-user-config \
  --json --color never -s workspace-write -c 'approval_policy="never"' -c 'web_search="disabled"' \
  --output-schema schema.json -o out.json - < prompt.txt > events.jsonl 2> err.txt
```
Use `gpt-6.2-sol` medium for complex work. Run long invocations in the background and classify only after the process exits. Afterwards check `git -C "$w" status` / `diff --stat` and reject changes outside scope.

## Claude Haiku (fallback, confirmed Codex quota only)
Use the `Agent` tool with `model: "haiku"` and `isolation: "worktree"`, or a scratch clone named in the prompt. Give the same handoff, the exact paths it may edit and the checks to run. It shares the Claude Pro quota with Opus.

## After
The report is a claim. Inspect the real diff, run the checks yourself, then `independent-review`. Never let the implementing invocation review its own work.
