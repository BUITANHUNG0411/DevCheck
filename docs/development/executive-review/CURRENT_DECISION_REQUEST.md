# Current decision request — Codex out of credits; loop paused

**Status:** decided: A (2026-12-09, owner). Codex credits were restored, and a `codex exec` probe answered OK. The loop resumes from TASK-020 under the standing rules. The previous request (TASK-015, decided A) is in this file's Git history.

## Tóm tắt (tiếng Việt)
Codex báo **"Your workspace is out of credits"**. Runner chỉ dùng được Codex, nên không task nào chạy tiếp được. TASK-018 đã xong, được review bằng phương án dự phòng (một Opus mới, chỉ đọc) và tích hợp. Còn lại 10 task (TASK-020 đến 029). Tôi đã dừng vòng lặp, không tắt máy; cần owner chọn hướng đi tiếp.

## Facts
- Probe: `codex exec -m gpt-6.2-sol …` returned `ERROR: Your workspace is out of credits. Ask your workspace owner to refill in order to continue.` The runner's review step raised `ReviewUnavailable` and stopped. No reset time is stated.
- Done this session: TASK-010, 012, 013, 014, 015, 016 and 018. TASK-018 was reviewed by the AGENTS.md §13 fallback reviewer, a fresh Claude Opus working on a write-protected copy, with verdict ACCEPT. It was integrated by the supervisor as `6b35681`, with gates and native checks PASS.
- Remaining: TASK-020, 021, 022, 023, 024, 025, 026, 027, 028, 029.
  - In plan order the next ready task is TASK-020, the shipped headless runner. It is security-heavy architecture work (isolation, path and network boundaries).
  - TASK-026, RPM packaging, is also ready (deps 006, 010).
- The runner dispatches Codex only and cannot use the fallback workers. Fallback work would be done by the supervisor outside the runner, and it consumes the Claude Pro quota.

## Decision needed (pick one)
- **Option A (recommended): wait for Codex credits, then resume the runner unchanged.** Refilling credits is your spending decision; I will not do it. Once `codex exec` works again, the loop continues from TASK-020 under the standing rules.
- **Option B: continue with the AGENTS.md §13 fallback for bounded work only.** Haiku would implement and a fresh Opus would review, outside the runner, starting with TASK-026 (RPM packaging), and possibly bounded slices of 020–022. AGENTS.md says Haiku gets only bounded specifications, never architecture. That rules out TASK-020, 021 and 022 as whole tasks, so progress would be partial and use a lot of the Claude Pro quota.
- **Option C: stop here** and review the state yourself.

When answering A, say whether I should poll Codex availability at a low rate (for example hourly) and resume automatically once it works. The default is yes.
