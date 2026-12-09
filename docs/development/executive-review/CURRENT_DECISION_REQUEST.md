# Decision request — TASK-025 deferrals (2026-12-10) — DECIDED

**Resolution (owner, 2026-12-10):** A for BL-044, BL-031 and BL-023 (deferred / owner-accepted risk as recommended, listed in release notes). BL-006: try a std-only fix first (bounded channel to a dedicated logging thread that drops logs when full and never blocks the executor); if it is small and passes review, fix it in TASK-025, otherwise defer to after v1. No new crates.

**Context:** TASK-025 acceptance A1 (`docs/development/acceptance/TASK-025.md`) requires every BACKLOG item owned by TASK-025 to be fixed with a named regression test **or explicitly deferred by the owner with the reason recorded**. The supervisor is fixing the rest in work packages (plan: `~/.local/state/devdeck/claude-wp/t025/PLAN.md`; first package integrated on `devdeck/runner` at `bf1d408`). The loop does not wait for this answer; these four rows are held until you decide.

| Row | Item | Why defer | Recommendation |
|---|---|---|---|
| BL-006 | Failed-write logging can block an executor if stderr stalls | Fix needs a non-blocking tracing writer, a crate not in `Cargo.lock` | Defer to post-v1; record as a known limitation |
| BL-044 | Focus statistics use SQLite `localtime`, wrong DST rules outside SQLite's supported year range | Fix needs a timezone source (new dependency) | Defer; document the supported date range in the user docs (TASK-028) |
| BL-031 | PTY start-directory rename race between the identity check and the shell start | Same-user TOCTOU, no privilege boundary crossed | Owner-accepted risk under the standing same-user rule; list in release notes (A2) |
| BL-023 | Native verifier trusts X11 window properties, the WebDriver port and PID files from its own isolated run | Same-user, test tooling only | Owner-accepted risk; list in release notes |

**Decision needed:** approve the four deferrals as recommended (A), or name the rows to fix now (B). Default if unanswered: the supervisor keeps them open and TASK-025 cannot be marked DONE on A1 for these rows.

---

# Decision request — Codex workspace credits depleted (2026-12-09) — DECIDED

**Resolution:** owner chose a fallback: Claude Haiku codes with full task context, a fresh Claude Opus reviews read-only, a task that fails the loop check twice with Haiku switches to Claude Sonnet, and work returns to Codex when credits return (CLAUDE.md, AGENTS.md §13 Sonnet row). TASK-026 accepted (`b485cad`); TASK-022 running with Haiku.

**Status:** Codex stopped at the start of TASK-022 attempt 1 with `usage_limit_exceeded` / `workspace_member_credits_depleted` ("Your workspace is out of credits"). The runner refunded the attempt and stopped (journal event 1158). This is confirmed quota exhaustion, not an implementation failure.

## What keeps running without Codex
- **TASK-026 (RPM):** the remaining repair is small (named test for RPM + checksum publication). The supervisor makes it directly, verifies on the host, and uses a fresh Claude Opus read-only review (AGENTS §13 fallback).
- **TASK-022 (shipped diff review and apply):** touches a security boundary (path escapes, clean base, no partial apply). It is not a small fix, so it waits for Codex unless you choose B.
- TASK-023..025 and 027..029 depend on TASK-022 or TASK-026.

## Options
- **A (recommended):** refill the Codex workspace credits. The supervisor then restarts the runner on TASK-022. No other change.
- **B:** run TASK-022 now with the Claude Haiku fallback worker (bounded spec from the frozen acceptance list) and a fresh Opus reviewer. Uses Claude subscription quota; Haiku is weaker on security-sensitive code, so expect more repair rounds.
- **C:** wait; the loop stays idle after TASK-026.

Refilling credits is your decision; the supervisor never moves to paid API billing or another account.
