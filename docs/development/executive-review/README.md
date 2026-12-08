# Executive review export — 2026-12-08

A snapshot for an independent Executive Supervisor. This branch (`devdeck/executive-review`) is the runner integration branch `devdeck/runner` at `ad8e876` plus this folder. It is **not** an implementation branch. The candidate patches here are for review only and are not applied to the source tree.

| File | Contents |
|---|---|
| `EXECUTIVE_CONTEXT.md` | Product, architecture, agent system, current state, TASK-009 and TASK-017 deep dives, executive decisions requested |
| `CURRENT_DECISION_REQUEST.md` | The open TASK-009 strategy decision, with options, evidence and recommendation |
| `SESSION_HANDOFF.md` | Copy of the supervisor's handoff note at export time |
| `task-009/CANDIDATES.md` | Candidate manifest: origin, base and candidate commits, SHA-256, gate results, review status, unresolved findings |
| `task-009/*.patch` | Latest reviewed runner candidate; host-verified supervisor patch; failed attempt 5 |
| `task-009/CODEX_SESSIONS.md` | Final structured report (decision plus full summary) of every Codex implementation and review session for the task, untruncated |
| `task-009/JOURNAL_TIMELINE.md` | Runner journal events (truncated details; repeated retry loops collapsed) |
| `task-017/…` | Same set for TASK-017 |

Use this branch, `devdeck/executive-review`. The branch `devdeck/executive-review-snapshot` is an obsolete interim copy without full history.

## Evidence rules

- Review findings are taken from the untruncated reviewer reports in `CODEX_SESSIONS.md`, not from the 1,500-character journal summaries.
- Gate results are labelled by where they ran: the runner's offline sandbox or the supervisor's host run with the pinned toolchain.
- Status per candidate: *reviewed (rejected)*, *gate-failed*, or *host-verified, unreviewed*. Nothing here is accepted.

## Omitted

- Raw runner SQLite journal and journal backups (they contain local paths and full prompts). Only derived summaries are included.
- Raw Codex session logs (`~/.codex/sessions/*.jsonl`): they contain full prompts, tool calls and environment context. Only each session's final structured message is included.
- Attempt checkouts, build targets and caches. Older rejected TASK-009 and TASK-017 patches (attempts 1–4, the first supervisor patches) stay local; their outcomes are in the timelines.
- The owner's uncommitted `apps/desktop/src-tauri/Cargo.toml` edit (described in `EXECUTIVE_CONTEXT.md` §D, not included).

Home-directory paths are written as `~`.
