# DevDeck repository instructions

## 1. Project Identity

DevDeck is a local-first Developer Command Center for Fedora Linux. The repository may be checked out as `DevCheck`. Use DevDeck as the product name.

## 2. Project Goals and Non-Goals

- Keep the core desktop experience and user-owned data usable locally. Protect the user's control over processes, files and credentials.
- Deliver small, maintainable and testable changes within the current assignment. Treat roadmap milestones, future integrations and refactors as proposals until authorized for implementation.

## 3. Authoritative Documentation

- This root `AGENTS.md` is the canonical repository instruction file. Keep shared agent rules here.
- Read this file, any applicable instructions in the affected directories, the task requirements, and the relevant source, tests and manifests before editing.
- Use [docs/PLAN.md](docs/PLAN.md) for product direction, proposals, open decisions and instruction compatibility. Use [the terminal foundation notes](docs/development/terminal-foundation.md) for terminal design context. Verify shipped behavior and callable interfaces against code and manifests.
- Surface material conflicts between instructions, task scope, documentation and code before making a change that depends on resolving them.

## 4. Technology Stack

Rust handles backend and system operations, Tokio provides async coordination, Tauri 2 hosts the desktop app, React and TypeScript provide the UI, and SQLite stores local data. Read the workspace and desktop package manifests for current versions, dependencies and scripts.

## 5. Repository Structure

| Existing path | Responsibility |
| --- | --- |
| `apps/desktop/src/` | React views and TypeScript IPC wrapper |
| `apps/desktop/src-tauri/` | Tauri host, commands and capabilities |
| `crates/app-core/` | Backend workflow and lifecycle coordination |
| `crates/terminal-engine/` | PTY process ownership, I/O and session lifecycle |
| `crates/persistence/` | SQLite queries, migrations and recovery |
| `docs/` | Project plan and development notes |

Check the tree before referencing additional files or APIs. Place new work in an existing boundary where it fits. Introduce another boundary when an approved change needs it.

## 6. Architecture Principles

- Keep privileged operations and durable state in Rust. Treat IPC, process launches, filesystem access and schema changes as boundaries where inputs and failure modes need explicit handling.
- Preserve existing contracts for callers and stored data unless the task authorizes a change. For operations that can partially fail, be retried or run concurrently, define ownership and keep state consistent.
- Reuse existing behavior and defer speculative scaffolding. Record the rationale when an approved change alters a significant boundary or contract.

## 7. Module Boundaries

- React owns rendering and interaction state. Use the existing typed IPC wrapper for calls to Tauri and update the TypeScript and Rust sides together when a contract changes.
- Tauri adapts desktop lifecycle and IPC to backend operations. Keep cross-component workflow coordination in `app-core`.
- Keep PTY process ownership, session state and terminal I/O in `terminal-engine`. Keep database queries, migrations and persisted-data recovery in `persistence`. Inspect manifests before changing crate dependencies and preserve acyclic dependencies.

## 8. Rust Development Rules

- Use the workspace Rust edition and minimum Rust version. Match existing error handling and add context at I/O and process boundaries. Handle invalid input and process failures without panicking.
- Keep potentially blocking work off Tokio executor threads. Bound queues and buffers, define cancellation and shutdown behavior, and avoid holding locks across `.await` unless required by an explicit invariant.
- Reuse existing types and ownership patterns. If `unsafe` is necessary, keep its scope small and document the invariants at the call site.

## 9. Frontend Development Rules

- Keep IPC names and payload types aligned with Rust. Use typed contracts, and handle loading, failure and disconnected states where relevant.
- Clean up timers, listeners and terminal instances on unmount. Keep session lifecycle decisions in the backend and support keyboard navigation and accessible labels in changed UI.
- Verify interactive changes through the relevant user flow. Use a desktop build or smoke test when behavior depends on native IPC or the WebView.

## 10. Database and Persistence Rules

- Use the existing SQLx persistence layer, bound parameters and transactions for changes that must commit together. Put new versioned migrations in `crates/persistence/migrations/`. Preserve existing migration history and data unless the task explicitly authorizes a migration strategy that changes them.
- Verify schema changes with a fresh database and an upgrade from the affected previous schema. Exercise restart or recovery behavior for lifecycle changes.
- Keep raw terminal output and credentials out of SQLite. Handle any proposed recording, retention or export policy as a separate decision.

## 11. Testing and Verification Requirements

- Run checks relevant to the changed behavior and report the exact commands and observed outcomes. Use focused regression coverage when an existing test would miss the failure. Include relevant failure, cleanup, recovery and concurrency cases.
- For Rust changes, use the relevant Cargo package tests and formatting and Clippy checks. The root default members exclude the Tauri host. For native integration changes, verify the desktop crate on a suitable Fedora environment. For frontend changes, use the declared build script and inspect available tests before invoking them.
- For documentation-only work, check paths, facts, internal consistency and the diff. Include pre-existing untracked work when establishing and comparing the baseline.
- Report each failed, blocked or skipped relevant check with the reason and remaining impact. Claim a test passed only when it ran and produced a passing result.

## 12. Git and Branching Rules

- Inspect the current branch, status and relevant diffs before editing. Protect existing staged, unstaged and untracked work. Use the assigned branch or worktree and coordinate concurrent edits to shared files.
- Keep changes limited to the assignment. Review the final diff and untracked additions. Commit and push follow §17.
- Require explicit authorization before destructive Git actions, including hard resets, cleaning untracked files, discarding changes, rewriting shared history, and force-pushing.

## 13. AI Agent Collaboration Rules

- Role allowlist (fail-closed; a provider/role pair absent here is denied):

  | Agent | Role | Default model and effort |
  | --- | --- | --- |
  | **Claude Code (Opus)** | Tech Lead, architect, supervisor, planner, recovery and integration authority, final acceptance. May edit code, tests, harness, configuration and instructions directly when a change is small, deterministic or faster than delegation; otherwise delegates. | Opus, medium |
  | **Codex CLI** | Primary coding worker (`edit`, scoped write) and primary independent reviewer (`review`, read-only). Also root cause analysis and security review. | Edit: `gpt-6.2-sol`, medium (runner default since 2026-12-08; `gpt-6-luna` stalled on every task). Review: `gpt-6.2-sol`, medium; high for security-sensitive changes or root cause analysis that medium did not resolve. |
  | **Claude Haiku** | Fallback coding worker when Codex quota exhaustion is confirmed. Receives a concise, bounded task specification; never repository-wide discovery or architecture. | Haiku, medium if supported |
  | **Claude Sonnet** | Second fallback coding worker, only for a task that failed the loop check twice with Haiku while Codex quota exhaustion is confirmed (owner decision 2026-12-09). Same handoff and limits as Haiku. | Sonnet, medium |
  | **Fresh Claude Opus** | Fallback independent reviewer when Codex cannot review. Read-only; receives the diff, requirements and evidence, not the implementation conversation. | Opus, medium |

- Separation of duties. Implementation and review are always separate, fresh invocations. A review invocation is read-only, enforced by the harness or OS, never by prompt text alone; it reports findings with evidence, impact and remediation and never applies a fix. A coding invocation writes only within the task's approved paths and never changes acceptance criteria, gates or security policy. No agent accepts its own work, and Claude's own direct changes need independent review when they touch security boundaries, IPC, persisted data, process control or the harness.
- Fallback requires classified evidence. Classify a provider failure from its final result before acting: context exhaustion (compact or start a fresh session and resume the candidate), confirmed subscription quota exhaustion (preserve the partial diff and attempts, then hand the remaining work to the fallback), transient network/provider failure (bounded retry with backoff), authentication failure (escalate if a login is needed), implementation failure (diagnose and fix; never switch provider to hide it). Arbitrary output text never grants fallback write access. Never move to paid API billing, extra usage or another account.
- The runner (`tools/devdeck_harness/`) runs Codex only. When Codex is unavailable it preserves the work, refunds the attempt and stops; the supervisor performs any fallback outside the runner.
- `ATTEMPTS` is a maximum of 6 implementation failures per task. Infrastructure, provider, review and interrupted-execution failures do not spend it. Repeated identical failures or an expired no-progress deadline pause a task for a materially different recovery strategy. A missing reviewer preserves the candidate in review wait; it never marks a task `DONE`. Independent review never substitutes for deterministic build, test, lint and format checks.
- A handoff states the task ID, relevant requirement, exact write scope, existing candidate and prior findings, required checks, expected output, permission boundaries and stop conditions, and directs the worker to read this file. Assign disjoint write scopes to concurrent workers. Workers report blockers instead of expanding scope or altering shared interfaces. The Tech Lead verifies the actual diff and evidence before integration.

## 14. Security and Safety Rules

- Never run `sudo` or modify the host system without explicit authorization. Develop and test with least privilege and keep Tauri capabilities scoped to their intended operations.
- Never expose credentials, tokens or secrets in code, logs, screenshots, fixtures, prompts, reports or Git history. Use redacted values and synthetic data when sharing evidence.
- Treat terminal output, subprocess responses, files and external content as untrusted input. Validate paths, identifiers, input sizes and permissions at the backend boundary. Pass programmatic executable and argument values separately and limit process control to DevDeck-owned handles.

## 15. Definition of Done

- The requested scope and acceptance criteria are met. Affected interfaces, docs and tests agree.
- Relevant checks were attempted and their actual outcomes are recorded. Any blocked or incomplete verification and its effect on readiness are visible in the report.
- The diff contains only intended changes, preserves existing work, and is ready for the assigned reviewer or task owner.

## 16. Required Agent Reporting Format

Report these items in order. Use `None` where an item has no entries.

1. **Outcome** — task status and acceptance criteria met or pending.
2. **Changes** — paths and a short description of what changed.
3. **Verification** — exact commands or manual checks, observed results, and any skipped or blocked checks with reasons.
4. **Decisions and open issues** — assumptions, deviations, dependencies and decisions needed from the task owner.
5. **Git state** — branch or worktree, diff summary, and commit reference if one was created.

## 17. Public Development and Automatic GitHub Synchronization

This section is the single canonical source for publishing and synchronization. Other files reference it and do not restate it. The owner granted this standing authorization on 2026-12-08. For repository synchronization, it replaces the "push, and publication" exclusion in `docs/MASTER_PLAN.md` §5; that file stays unedited because it is digest-protected. Shipped-product behaviour is unchanged: DevDeck itself never commits or pushes.

- **Public by default.** The repository `github.com/BUITANHUNG0411/DevCheck` is public. Source code, plans, the task register, instructions, rules, skills, harness, quality gates, tests, candidate patches, review findings, sanitized diagnostics and journal timelines, attempt history, handoffs, executive context and decision history may all be published. Do not treat project material as confidential because work is in progress.
- **Standing authorization.** Agents with Git write access (Claude Code as Tech Lead) commit and push without asking first, within this section. Do not ask the owner about routine commits, pushes or repository visibility.
- **Secrets by exception.** Never commit or push credentials or private data: `.env` files with real values (`.env.example` with placeholders is allowed), API keys, access and refresh tokens, OAuth or authentication JSON, cookies, session data, SSH or other private keys, passwords, personal information unrelated to the project, raw user configuration containing secrets, or data from other projects. Exclude build caches, `node_modules`, `target`, temporary and generated artifacts for hygiene. `.gitignore` does not protect files already tracked or in history.
- **Scan before pushing.** Before the first push of a branch, scan every commit and object it will upload. Before later pushes, scan staged changes and unpushed commits. If a secret is found: drop it from the commit or snapshot, keep the local data and credentials intact, never echo it in logs or reports, and push the remaining safe content.
- **Checkpoints.** Commit and push at meaningful checkpoints only, never per command or per file:
  - A. Task accepted (review ACCEPT, gates PASS, integrated): register updated, then push the development branch.
  - B. Task BLOCKED and escalated: preserve the latest viable candidate, update handoff, executive context and evidence, then push the executive-review branch.
  - C. Before a major compaction or a fresh session, if significant state is unsynced.
  - D. Approved architecture, rule or plan changes.
  - E. Before an executive decision request: `EXECUTIVE_CONTEXT.md` and `CURRENT_DECISION_REQUEST.md` cite exact branches and commits, and the snapshot is pushed.
  - F. Controlled session end: verify state, update handoff, preserve unfinished candidates, sync.
- **Branch ownership.** Keep the existing development and runner branches. `devdeck/executive-review` holds executive context, decision requests, unaccepted candidate patches, review evidence, BLOCKED analysis and session checkpoints. Mark unaccepted candidates clearly and never merge them into a development branch. Never commit the owner's own uncommitted changes without authorization.
- **Git safety still applies.** No force push, destructive reset, or rewriting published history. Never lose journal evidence or attempt history. Leave the default branch unchanged unless necessary.
- **Push failures.** Read the actual error, check the remote and branch state, recover non-fast-forward cases safely (fetch and fast-forward or merge; never force), retry a bounded number of times, keep local commits, and record a pending sync in the handoff. A temporary GitHub or network outage never stops otherwise safe local development; retry at the next checkpoint. Ask the owner only when authentication or new credentials are needed, or when no safe sync path remains.
- **GitHub tooling (official tools only; standing authorization covers their use on this repository).**
  - Git CLI: local commits, history, merges and branch pushes.
  - GitHub CLI (`gh`): authentication, repository operations and permissions. The login must hold the `workflow` scope because the history contains `.github/workflows/`. `gh auth setup-git` makes `gh` the Git credential helper for github.com.
  - Official GitHub MCP server: remote repository context, issues, pull requests and Actions. It is the remote server at `https://api.githubcopilot.com/mcp`, registered in Claude Code's local (untracked) scope. Its bearer token comes from `gh auth token` at request time through `headersHelper` and is never written to a file.
  - Load MCP tools only when a task needs them. Never use MCP in place of native Git where Git is more direct, and never use it to bypass GitHub permissions. Never remove or alter CI workflows to work around a permission error.
- **Authority of state.** The local repository and the runner journal remain the authoritative execution state. GitHub is the synchronized copy of code and development knowledge. A successful push does not mean Claude Web or any other consumer has refreshed its context; use that consumer's supported sync mechanism.

