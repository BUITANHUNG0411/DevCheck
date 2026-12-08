---
name: context-management
description: Keep the supervisor's context small and resume cleanly after compaction or a new session. Use when context is filling, after compaction, or when starting a session that continues earlier work.
---

# Context management

- Read targeted ranges and grep by task ID or symbol; never reread unchanged files or dump full logs. Raw logs stay on disk; read the failing command and its error.
- Reuse existing evidence (journal events, attempt directories, review outputs) instead of regenerating it.
- Keep handoffs to the fields in `agent-delegation`.
- At each task boundary the journal is the checkpoint. Before compaction or ending a session, write a short state note to `docs/development/session-handoff.md`: runner state, current task and phase, candidate path, open findings, next action. Replace its content; do not append history. Then sync per `AGENTS.md` §17 (checkpoints C and F).
- Resuming: read the handoff, then verify it with `run status`, `git status` and `systemctl --user status devdeck-development`. Evidence beats the note. Continue the task; never restart it from scratch.
- A full context window is not a quota limit. Compact or start fresh and continue.
