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
- Keep changes limited to the assignment. Review the final diff and untracked additions. Commit or push only within authorized scope.
- Require explicit authorization before destructive Git actions, including hard resets, cleaning untracked files, discarding changes, rewriting shared history, and force-pushing.

## 13. AI Agent Collaboration Rules

- Codex (`-m gpt-6-sol -c 'model_reasoning_effort="xhigh"'`) is Tech Lead and the independent reviewer (`mode == "review"`). Antigravity (`agy` CLI 1.5.25) is the primary coding worker (`mode == "edit"`), using `--output-format json --json-schema <schema> --model gemini-4-hydrogen-xhigh --mode accept-edits --sandbox -p <prompt>` inside `attempt/work`. OpenCode 1.19.6 is the fallback coding worker when AGY is quota limited or disconnected. After each OpenCode run, probe AGY; return implementation work to AGY when the probe succeeds.
- When AGY and OpenCode both report quota exhaustion, Codex may implement the task in the scoped checkout using `-m gpt-6-luna -c 'model_reasoning_effort="medium"'`. Keep the independent review on the Tech Lead model in a fresh read-only invocation. Do not treat generic provider or tool errors as quota exhaustion.
- If Codex cannot review because of quota/auth, allow OpenCode to do a read-only review in a fresh invocation/session, separate from any OpenCode implementation run. Do not let a generic provider error trigger reviewer fallback. If neither Codex nor OpenCode can review, preserve the candidate and wait; do not mark the task `BLOCKED` or consume another implementation attempt solely for reviewer availability. Provider exhaustion blocks only when no authorized coding path remains. `ATTEMPTS` is a maximum of 6 implementation failures (set by the owner on 2026-12-08); repeated identical failures or an expired no-progress deadline may pause a task earlier for a materially different recovery strategy. Infrastructure, provider, review, and interrupted-execution failures do not spend the implementation budget.
- A handoff must identify the base, owned scope, exclusions, acceptance criteria and expected verification. Include the root `AGENTS.md` in the handoff or direct the worker to read it, and require acknowledgment.
- Workers inspect the relevant code, report blockers and seek direction before expanding scope or altering shared interfaces. Assign disjoint write scopes for parallel tasks. The Tech Lead verifies the diff and evidence before integration.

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
