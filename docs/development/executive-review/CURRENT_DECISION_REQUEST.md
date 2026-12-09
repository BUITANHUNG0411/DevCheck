# Current decision request — TASK-014 Git inspection: security trade-off

**Status:** decided: A (2026-12-09, owner). Re-check git config after status and discard the result if it changed; fix 947–950 in the same attempt; accept if review finds no new security issue. Executed: TASK-014 requeued (attempts 2/6) with that evidence; loop resumed under the overnight rules. Opened 2026-12-09 ~02:40 UTC+7. The previous request (TASK-030, decided A) is in this file's Git history.

## Tóm tắt (tiếng Việt)
TASK-014 (trạng thái Git chỉ đọc) qua gate ở lượt 2, nhưng review vẫn còn **1 finding SECURITY**. Policy cấm chấp nhận khi còn finding bảo mật, và sửa triệt để cần chọn một đánh đổi bảo mật, nên tôi dừng để owner quyết định. TASK-014 hiện BLOCKED (2/6 attempts); candidate được giữ nguyên, chưa chấp nhận.

## What happened
- Attempt 1 (gates PASS): the worker built a hand-rolled Landlock sandbox and added direct deps `libc` and `linux-raw-sys` to `crates/app-core` plus a `Cargo.lock` edit (not approved). Review: **SECURITY critical 935**, since repository-controlled clean filters could still run the allowlisted ELF interpreter and `/usr/bin/git`; plus 936–939.
- Supervisor repair direction (one round): drop the sandbox and new deps. Never run repository helpers: `-c core.fsmonitor=false`, `-c core.attributesFile=/dev/null`, `--attr-source=<empty tree>`, and empty overrides for every configured `filter.<name>`. I probed this on the host (git 2.56): no helper ran with the overrides; without them the fsmonitor hook ran.
- Attempt 2 (gates PASS, no dependency or lockfile change): review still REPAIR:
  - **946 SECURITY/high:** the filter overrides are name-specific, taken from a preflight snapshot. If repository config or submodules change between the preflight and `git status`, a newly visible filter is not overridden and runs with the user's privileges.
  - **947 A4:** the empty attribute tree also drops built-in conversions (for example CRLF→LF normalization), so a clean normalized file can be shown as modified.
  - **948 A6:** on timeout, only the direct child is killed; Git's own submodule status subprocesses can survive.
  - **949 A2:** a race between `symbolic-ref` and porcelain status can mislabel a detached HEAD as a branch named `(detached)`.
  - **950 A1 (low):** `symbolic-ref` is plumbing, not porcelain.
  - **951:** follow-up only.
- **Supervisor assessment of 946.** Filter commands live only in Git config (`.git/config` and user/system config), never in cloned content. Exploiting the race needs a process that rewrites that config mid-inspection. Such a process already runs with the user's privileges, so no privilege boundary is crossed. A static malicious `.git/config` (for example a project unpacked from an archive) is covered by the overrides. This is still a residual risk, not a fix, so it is your call.

## Candidate (not accepted)
`task-014/candidate-attempt-2.UNACCEPTED.patch` (sha256 `d3f998cd7c3e6d69c9249bebc20a60704a0f1186e0263f71c60031251e8ddb51`). The same file is at `<state>/task-014-2-261c87c5/change.patch`. Runner gates PASS. Journal: TASK-014 BLOCKED, attempts 2/6, backup `journal-before-pause-20261208T193703Z.db`.

## Decision needed (pick one)
- **Option A (recommended): accept the residual risk of 946 with detection, plus one more repair round.** Grant +1 round (owner decision). The repair:
  - re-fingerprints config, attributes and the submodule list after status, and discards the result as "repository changed during inspection" if anything differs;
  - runs Git in its own process group and kills the whole group on timeout (948);
  - uses a porcelain HEAD query with a stability check (949, 950);
  - keeps built-in text conversions by only neutralising `filter`, not all attributes (947).

  If review still says REPAIR with gates passing and no new security finding, accept by owner decision and send the rest to BACKLOG.
- **Option B: real isolation.** Approve running Git inside a process-level sandbox for the whole tree: Landlock execute and write restriction plus no-new-privs. This needs `libc` (already in `Cargo.lock` through terminal-engine) as a direct dependency where the sandbox lives, preferably `crates/terminal-engine`, which owns process control. This is a larger change with a higher risk of further review rounds.
- **Option C: defer TASK-014.** Leave it BLOCKED and continue the loop with TASK-015, 016, 018, 020 and later; only TASK-024 depends on 014. Revisit TASK-014 later with A or B.

When you answer, also say whether the loop should resume automatically after the decision. (Default: yes, with the same overnight rules.)
