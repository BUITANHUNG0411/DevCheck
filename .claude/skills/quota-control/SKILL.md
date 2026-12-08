---
name: quota-control
description: Keep Claude Pro and Codex usage within subscription limits and route work to the cheapest adequate model. Use at session start, at task boundaries, after a provider failure, and before a large invocation.
---

# Quota control

Use only signals the providers expose: the limit message in a failed run's final result, Claude Code's `/usage` and Codex's `/status` views, and reset times they state. Never estimate remaining quota from token counts, and never invent a percentage. Check at session start, task boundaries, provider failure, before large invocations and at a known reset time; never poll.

When a reliable percentage is visible: >50% normal; 20–50% trim context and prefer cheaper workers; 10–20% avoid large implementations and keep capacity for review; <10% finish the current candidate, review and checkpoint. These are routing thresholds, not provider facts.

Routing:
- Deterministic work (git, tests, formatter, logs, journal) → shell or runner, never a model.
- Implementation → Codex `gpt-6.2-sol` medium (owner decision 2026-12-08: `gpt-6-luna` stalled on every task).
- Review → Codex `gpt-6.2-sol` medium; high only for security-sensitive changes.
- Codex quota confirmed exhausted → Haiku implements, fresh Opus reviews. Haiku and Opus share the Claude Pro quota.
- Claude Pro nearly exhausted → minimise Opus turns, keep enough for review and acceptance; if unavailable, checkpoint.

Context-window exhaustion is not quota exhaustion (`context-management`). Never enable paid API billing, extra usage, API keys or another account. One reviewer per diff unless a specific risk justifies more.
