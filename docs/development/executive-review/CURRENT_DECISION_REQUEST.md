# Current decision request — TASK-015 run profiles: scope-signal identity (security)

**Status:** decided: A (2026-12-09, owner). Accept attempt 5. Finding 1000 becomes an owner-accepted risk. The remaining findings go to BACKLOG, plus one item for a dedicated process-lifecycle hardening task before release, using the cgroup-handle approach from option B. Integration waits for the current TASK-016 attempt to end, because the runner needs an unchanged HEAD. The previous request (TASK-014, decided A) is in this file's Git history.

## Tóm tắt (tiếng Việt)
TASK-015 qua gate ở cả 5 lượt, và lượt 3 chạy ổn định trong 10 lần trên host. Nhưng mỗi lần sửa phần huỷ/dọn scope lại phát sinh finding mới. Lượt 5 vẫn còn **1 finding SECURITY**: kiểm tra danh tính scope và lệnh kill/stop theo tên unit là hai bước rời nhau. Tôi dừng riêng task này để owner chọn. Candidate được giữ nguyên, chưa chấp nhận.

## History (attempts 1–5, Codex gpt-6.2-sol)
- 1: review 968–970 (A1: `env` fell back to `/bin/sh`; A6: no cancellation deadline; cancel lost when the queue was full).
- 2: those were fixed, but the gate failed. The core tests regressed and flaked (host 1/6, runner); base was 0/8.
- 3: stable (0/10 on the host). Review: REGRESSION 982 (close during slow activation skips scope signals), plus A6 981 and A2 980.
- 4: 982 was fixed. Its fixes introduced SECURITY 990 (deferred retry signals by unit name) and REGRESSION 991 (800 ms SIGHUP grace cut short).
- 5: 990 and 991 were addressed: InvocationID is recorded and re-checked, and the grace now starts after SIGHUP. Review still blocks:
  - **1000 SECURITY/high:** the InvocationID check and the following `systemctl kill/stop <unit-name>` are separate calls, so a replacement unit between them could receive the signal.
  - **999 A6:** cancelling during activation can leave a descendant running, because no InvocationID is recorded yet.
  - **1001 A6:** a cancel accepted during natural-exit cleanup can lose its retries.
  - **1002:** follow-up only.
- **Supervisor assessment of 1000.** Scope names are `devdeck-<random UUID>.scope`. Reusing one requires a process running as the same user to deliberately create a unit with that exact name in the gap. No privilege boundary is crossed, but the race is real. The base (before TASK-015) already signals by unit name. The structural fix is to act on an owned handle instead of a name, such as the scope's cgroup directory opened as an fd and `cgroup.kill`, or the pidfds of its processes.

## Candidate (not accepted)
`task-015/candidate-attempt-5.UNACCEPTED.patch` (sha256 `e33633e21538617eaa95dfc9970a99463917d19cf99f4c261a630fafc63ff3ba`). The same file is at `<state>/task-015-5-8206e7b5/change.patch`. Runner gates PASS: fmt, clippy, tests, Vite, Playwright.

## Decision needed (pick one)
- **Option A (recommended): accept attempt 5 by owner decision.** Record 1000 as an owner-held residual risk, like BL-034 for TASK-014. Move 999, 1001 and 1002 to BACKLOG (owner TASK-025 or TASK-030), with the structural fix (an owned cgroup handle) as the follow-up.
- **Option B: one last attempt (6/6).** Switch scope control to an owned cgroup handle: open the scope's cgroup directory when it becomes active, then kill through `cgroup.kill` and confirm `cgroup.events` via that fd. This also closes 999 and 1001. Afterwards apply the one-round rule (A if review still repairs without a new security finding).
- **Option C: leave TASK-015 BLOCKED** and revisit after the other tasks. Only TASK-024 depends on it.
