# TASK-018 independent review — fresh Claude Opus fallback (Codex out of credits)

Read-only review (filesystem write-protected copy) of runner evidence `task-018-4-3c670f29` (attempt 4), against the frozen acceptance `docs/development/acceptance/TASK-018.md`, 2026-12-09.

**VERDICT: ACCEPT.** There are no blocking findings: no confirmed defect against A1–A6, no regression and no security issue.

**FOLLOW-UP (Low).** Discovery canonicalises and checks the executable, then the launch `execv`s it later. That leaves a check-then-use window. Exploiting it needs a same-user process with write access to a directory on PATH; it is not reachable from cloned repository content. → BACKLOG.

**Previous findings:**

| Finding | Status | Fix | Regression test |
| --- | --- | --- | --- |
| 1032 | FIXED | Private-pipe release only after the InvocationID is recorded | `ai_cli_delayed_first_probe_cannot_start_a_descendant` |
| 1033 | FIXED | AI cutoff = deadline − final-batch reserve | `ai_cli_app_close_waits_for_sigkill_scope_cleanup_past_three_seconds` |
| 1034 | FIXED (supervisor decision) | Relative PATH entries skipped with a `pathWarning`; documented | — |
| 1035 | FIXED | `faccessat(X_OK, AT_EACCESS)`; denied candidate continues the search | — |
| 1042 | FIXED | `systemd-run`/`systemctl` resolved from `/usr/bin` or `/bin`; absolute paths enforced | `project_scope_tools_ignore_empty_and_relative_path_entries` |
| 1043 | FIXED | Pending AI scopes retried within the shared cutoff | `ai_cli_app_close_retries_owned_scope_after_manager_recovers` |
| 1044 | FIXED | 3 s limit kept for other supervisors; final batch committed before the error | `shutdown_commits_final_snapshot_after_three_second_shell_supervisor_timeout` |
