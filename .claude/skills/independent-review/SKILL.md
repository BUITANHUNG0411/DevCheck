---
name: independent-review
description: Run or perform an independent read-only review of a candidate diff against its task's acceptance criteria and security boundaries. Use before accepting any product task or runner change.
---

# Independent review

## Dispatch
Primary: a fresh read-only Codex invocation on a clean clone of the candidate:
```sh
codex exec -C "$w" -m gpt-6.2-sol -c 'model_reasoning_effort="medium"' --ignore-user-config --json --color never \
  -s read-only -c 'approval_policy="never"' -c 'web_search="disabled"' \
  --output-schema schema.json -o out.json - < review-prompt.txt
```
Use effort `high` for security-sensitive changes. Fallback when Codex cannot review: a fresh `Agent` (Opus, read-only tools such as `Explore`) given only the diff, requirements, check results and file paths.

## Prompt contents
Task ID and acceptance criteria; base and candidate revisions; changed paths; deterministic check results; "inspect the actual diff and connected code; do not modify anything; return accept, repair or blocked".

## Standard
Check correctness against acceptance criteria, security boundaries (IPC validation, path/argv handling, capability scope, process control), resource lifecycle, concurrency, regressions and test adequacy. Separate confirmed defects from suggestions. Only confirmed defects against requirements block. When `docs/development/acceptance/<TASK>.md` exists, only findings citing an item, a regression with the base behaviour named, or security block; everything else goes to `docs/development/BACKLOG.md`. No style preferences, speculative optimisation or architecture redesign. No blocking findings → accept.

If neither reviewer is available, keep the candidate waiting. Never mark DONE without a review.
