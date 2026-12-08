# DevDeck — session handoff

Point-in-time note (2026-12-08 ~19:40 local, UTC+7); verify with `status`, `git status` and `systemctl --user status devdeck-development` before acting. Evidence beats this note.

## Layout
- Main worktree `DevCheck` on `devdeck/implementation` @ `802c42c`: holds the owner's uncommitted `apps/desktop/src-tauri/Cargo.toml` edit. Never commit or revert it.
- Runner worktree `../DevCheck-runner` on `devdeck/runner` @ `ad8e876`. Service `devdeck-development` is **stopped** (ended BLOCKED, no ready task). Do not restart until the strategy decision is made.
- Executive export worktree `../DevCheck-executive-review` on local branch `devdeck/executive-review` (base `ad8e876`); export in `docs/development/executive-review/`. **Not pushed**: `origin` (github.com/BUITANHUNG0411/DevCheck) is PUBLIC and empty; the owner authorized pushing only to a private repo.
- Journal and attempts: `~/.local/state/devdeck/development/`. Supervisor scratch: `~/.local/state/devdeck/claude-wp/`.
- The runner applies the newest applicable `task-XXX-*/change.patch` to a new attempt; supervisor patches go in `task-XXX-supervisor-<ts>/`.
- Budget grant procedure: back up the journal (`journal-before-budget-grant-*.db`), set `attempts` 6 → 4 plus an event row in one transaction, `requeue`, restart the service.

## State
- TASK-009 BLOCKED 6/6 after two owner grants. Latest reviewed candidate `task-009-6-091e63cd` (gates PASS, 47 tests; review = repair: rename/rejection race, cancelled launch blocks shutdown, history >50 not reachable from desktop). Host-verified patch `task-009-supervisor-20261208T184609` (worktree `claude-wp/t009-r7/work`).
- TASK-017 BLOCKED 6/6 after one grant. Host-verified salvage `task-017-supervisor-20261208T184609` (attempt 6 + rustfmt; 42 tests; unreviewed; removed the 64-name scan bound, which the review asked to keep bounded). Worktree `claude-wp/t017-r8/work`. Conflicts with TASK-009 in `crates/app-core/src/lib.rs`.
- Open decision: `docs/development/executive-review/CURRENT_DECISION_REQUEST.md` (strategy B/C/D/E/F). The owner deferred it to the Executive Supervisor.

## Next
Wait for the executive decision. Do not dispatch implementation. Once the repo is private (owner action), push `devdeck/executive-review` (no force).
