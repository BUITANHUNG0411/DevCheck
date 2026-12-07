# DevDeck development plan

## Product and scope

DevDeck is a local-first Developer Command Center for Fedora Linux. Its long-term scope includes a focus timer and study statistics, an integrated terminal and a dedicated Terminal Workspace backed by multiple PTY sessions, AI CLI management for Codex and Antigravity, and eventually multi-agent orchestration. The workspace may also bring together project, Git, environment and build workflows and show what music is currently playing on the desktop.

This foundation task establishes the development plan and repository instructions. Each product milestone requires its own implementation authorization and acceptance criteria.

## Repository baseline

At inspection, `main` had no commits and the existing files were untracked. The on-disk checkout is named `DevCheck`, while the product and desktop package use DevDeck. No repository agent instructions were found before this task.

| Existing path | Observed contents |
| --- | --- |
| Root `Cargo.toml` and `Cargo.lock` | Rust workspace, with the backend crates as default members |
| `apps/desktop/src/` | React overview, xterm.js terminal view and TypeScript IPC wrapper |
| `apps/desktop/src-tauri/` | Tauri 2 host, terminal IPC commands and desktop capability configuration |
| `crates/app-core/` | Application startup and shutdown, data-directory ownership and terminal lifecycle coordination |
| `crates/terminal-engine/` | PTY process supervision, session state and bounded output buffering, with real-shell integration tests |
| `crates/persistence/` | SQLx SQLite migrations, terminal metadata, recovery and recovery tests |
| `docs/development/terminal-foundation.md` | Existing terminal development notes. The master specification it references was not found in this checkout. |
| `docs/architecture/` and `.github/workflows/` | Empty directories at inspection |

Static inspection found that the React entry point imports `./styles.css`, which is absent from `apps/desktop/src/`. The desktop manifest also declares a Playwright test command, but no project-owned Playwright tests were found. Build and runtime status were not established in this documentation task.

## Architectural direction

- Keep React and TypeScript responsible for presentation and interaction. Use a typed IPC wrapper and validate inputs again at the Tauri/Rust boundary. Keep workflow and lifecycle decisions in Rust.
- Build on the current Rust crate boundaries. The Tauri host adapts desktop lifecycle and IPC to the backend, application core coordinates workflows, the terminal engine manages PTY resources, and persistence owns SQL and data recovery. Current Cargo manifests are the reference for actual dependency edges.
- Use Tokio for asynchronous coordination and keep blocking process and filesystem work off async executor threads when it could stall other tasks. Make ownership, shutdown, and cancellation explicit.
- Use SQLite for locally owned durable data and versioned migrations. The terminal foundation stores session metadata and keeps terminal output in memory. Any future recording, retention, sync, or export requires a data and privacy decision.
- When both terminal views exist, have them use the same backend session service. For future CLI management, define process ownership and explicit execution permissions before adding provider-specific behavior. Decide how these features fit the existing code when they are approved.

## Proposed repository organization

- Keep desktop presentation and native integration under `apps/desktop/`, with the Tauri host in its existing `src-tauri/` directory.
- Keep backend logic in the existing `crates/` workspace. Add a module or crate only when approved work establishes a responsibility that benefits from a separate boundary.
- Keep implementation notes under `docs/development/` and consider using the existing `docs/architecture/` directory for durable decisions as they are accepted. Add CI configuration under `.github/workflows/` if CI setup is approved.

## Agent responsibilities and handoff

**Codex, Tech Lead and Orchestrator.** Inspect the current state, clarify approved scope, sequence work, define ownership and acceptance criteria, and review the actual changes and verification before integration. Raise architecture, permission, data-handling and scope decisions with the user when they exceed the task. The role describes development coordination. A multi-agent feature inside DevDeck is a separate future milestone.

**Antigravity, future Coding Worker.** When delegation is authorized, take a bounded implementation task with a known baseline, read the root `AGENTS.md` and relevant code, stay within the assigned scope, and return the diff and evidence for review. The worker raises blockers and boundary changes before expanding scope. Integration authorization stays with the task owner.

1. Give each worker an objective, base branch or worktree and starting revision when available, owned files or subsystem, dependencies, explicit exclusions, acceptance criteria, and commands or manual checks to run. Include the canonical instructions in the handoff and require the worker to acknowledge reading them.
2. Assign disjoint write ownership for concurrent work and sequence tasks that share files or contracts. Review a proposed contract change before another task relies on it.
3. Require the report format in `AGENTS.md`. The Tech Lead inspects the diff, verifies results, and resolves findings within the approved scope before integration.

## Quality, testing and security

- Keep changes small and preserve existing callers and stored data unless the task explicitly changes a contract. Use focused tests for changed behavior, regressions and failure paths. Add shared dependencies or abstraction only when they serve a demonstrated need.
- Verify backend crates separately from the desktop when possible. Cover PTY isolation, ownership, exit and shutdown with real local test shells, and cover migrations and recovery with temporary databases. Validate TypeScript and the frontend build for UI changes, and use a Fedora desktop smoke test for native IPC or WebView behavior when relevant.
- Validate and bound inputs crossing IPC, filesystem, process and database boundaries. Use narrow Tauri capabilities and separate executable and argument values for programmatic launches. Limit access to DevDeck-owned processes and keep credential material, raw terminal output and private paths out of shared logs and fixtures.
- Review the diff and record exact check commands, outcomes and any blocked or skipped coverage. Select CI checks after establishing a reproducible baseline with the current manifests and toolchain.

## Established direction and open decisions

| Status | Item |
| --- | --- |
| Established | DevDeck is Fedora-first and local-first. The stack direction is Rust, Tauri 2, React, TypeScript, SQLite and Tokio, all visible in the current tree. Root `AGENTS.md` is the canonical repository guide. |
| Current implementation | The terminal foundation uses `portable-pty`, xterm.js and SQLx. Existing code and manifests describe the current interfaces. |
| Proposed | Retain the current layout, verify the existing terminal foundation first, then add narrowly scoped milestones after approval. Codex coordinates future work and Antigravity is a candidate Coding Worker. |
| Open | First product milestone and release scope, the dedicated workspace experience, supported Fedora versions and packaging, CI and release checks, data retention and export, and provider discovery and execution permission policy. |
| Open | Desktop media integration, future agent orchestration contracts and authority, and the Antigravity client and version to use for future worker tasks. |
| Open | Harness retry policy: `ATTEMPTS` in `tools/devdeck_harness/coordinator.py` is currently unlimited (`None`). New sessions must ask the user whether to keep `ATTEMPTS` unlimited or switch back to a finite cap. |

## Recommended milestones

1. **Verify the existing baseline.** Reconcile the terminal foundation notes with the code, investigate the missing stylesheet and test coverage, and establish reproducible backend and Fedora desktop checks. Record observed behavior and failures before choosing fixes.
2. **Stabilize the terminal foundation.** Agree on the required lifecycle, recovery and privacy behavior. Verify isolation, shutdown and desktop IPC, then add automated checks for the agreed baseline.
3. **Scope the Terminal Workspace.** Agree on how users create, switch, split and resize sessions across the integrated terminal and dedicated workspace. Reuse the PTY engine and validate the flow on Fedora.
4. **Evaluate a single AI CLI workflow.** Agree on executable discovery, process authority and approval UX before implementing a bounded provider integration. Evaluate the second provider against that experience. Scope multi-agent orchestration in a later milestone once ownership and verification are understood.
5. **Prioritize the remaining product workflows.** Choose independently deliverable slices for the timer and statistics, project/Git/environment/build tools, and desktop music information. Set their relative priority after the baseline is known.

## Agent instruction compatibility

The root [AGENTS.md](../AGENTS.md) is the canonical repository guide. The official documentation checked on 2026-12-07 describes automatic discovery for both tools. The root Markdown file is sufficient for their documented defaults, so DevDeck uses one instruction file.

- **OpenAI Codex.** Codex builds its instruction chain at startup. It reads optional global guidance from Codex home, then walks from the project root down to its starting working directory. It selects at most one file per directory, preferring `AGENTS.override.md`, then `AGENTS.md`, then any configured `project_doc_fallback_filenames`. Guidance from deeper directories can override broader guidance. The default project instruction limit is 32 KiB. [OpenAI Codex instruction guide](https://learn.chatgpt.com/docs/agent-configuration/agents-md#how-codex-discovers-guidance)
- **Google Antigravity.** The current App, CLI, IDE and extensions load root `AGENTS.md` automatically as an always-active workspace rule in plain Markdown. Local discovery starts at the workspace folder and checks parents up to the repository root. It does not automatically load instructions in descendant folders below the workspace folder. Discovered rules are cumulative. `GEMINI.md` and `.agents/rules/` are optional alternatives. Modular rule files in `.agents/rules/` require YAML frontmatter with a valid `trigger`. The per-file limit is 24,000 bytes. [Google Antigravity Rules](https://antigravity.google/docs/rules/) · [Customization discovery](https://antigravity.google/docs/customization-discovery/#workspace-folders-and-parent-directories)
- **Antigravity Remote Agents.** Google documents automatic loading from attached repositories. For a future remote task, ensure the attached revision contains the canonical file. [Google Antigravity Remote Agents](https://antigravity.google/docs/remote-agents/#rules-and-skills)
- **Runtime verification pending.** Discovery was verified against the official docs. The installed clients and future worker environment were not exercised. Before the first authorized Antigravity assignment, record the selected client and version and confirm discovery in that workspace. If it fails, have the worker read the canonical file explicitly and diagnose the difference before proposing any compatibility file.
