# Engineering workflow and quality gates

## Discover / analyse / design
- Read actual code, manifests and tests first; do not rely on docs or earlier sessions. Mark conclusions as verified, inferred or unverified.
- For bugs, find the root cause before choosing a fix. Prefer the simplest change that meets the requirement; no speculative abstraction or new dependencies.
- Escalate to the user before changing: public/IPC contracts, persisted data or migrations, security boundaries (Tauri capabilities, process control), crate dependency edges, or anything destructive.

## Plan (only when the task is non-trivial or risky)
Include: objective, verified baseline, scope / non-scope, approach, work packages with order, affected paths, acceptance criteria, test strategy, risks and rollback, Definition of Done. Detail must match risk.

## Verify and accept
Accept only when: acceptance criteria are each mapped to evidence; relevant checks ran (commands in `CLAUDE.md`); no unresolved blocking findings; an independent review artifact exists where required; `git diff` plus untracked files contain only intended changes; residual risk is stated.
- Status words: **PASS** (ran, passed), **FAIL**, **BLOCKED** (cannot run — name the missing prerequisite), **NOT RUN**. Verify tool availability at the time of the check rather than trusting an earlier report.
- A missing toolchain blocks a gate; it never waives one.
- Behaviour depending on native IPC or the WebView needs a desktop build/smoke test; browser mocks do not prove it.
- Baseline comparison includes pre-existing untracked files.
- Documentation-only work: check paths, facts, internal consistency and the diff.

## Context hygiene
- Keep persistent rules for durable conventions only. Never record transient state in them: branch names, commit hashes, task status, missing toolchains, specific uncommitted files, service status or CLI versions. Replace such facts with a dynamic verification step.
- Prefer targeted search over bulk reads; delegate wide read-only sweeps to an `Explore` subagent when an answer spans many files.

## Frontend phase 2 (owner decisions 2026-12-10)

Applies to the tasks in `docs/frontend/TASKS.md` (FE-NN). Frontend phase 2 is independent of any harness or runner: the runner, AGENTS.md §13 roles and the supervisor standing rules in `CLAUDE.md` do not apply to FE tasks. Where this section conflicts with other rules, this section wins for FE tasks only (see the conflict list in `CLAUDE.md`).

- **Branch:** work on `feat/dashboard`, created once from `devdeck/runner` (`main` only holds releases). Never commit FE work to `devdeck/runner` or `main` directly.
- **One task per commit:** the message starts with `FE-NN: `. Stage only the files listed for that task (`git add <path>…`, never `git add -A` or `.`). Name any approved new dependency in the commit body.
- **Gates (all must PASS before the commit):** `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, the relevant `cargo test --locked -p …`, and in `apps/desktop`: `npm run typecheck`, `npm run lint`, `npm run test:unit`, `npm run build`, `npm test`. Exact commands are in `docs/frontend/TASKS.md`. Report each gate as PASS/FAIL/BLOCKED/NOT RUN.
- **Stop after each task** and wait for the owner's check before starting the next one. This overrides "do not stop at task boundaries" for FE tasks.
- **45-minute cap per task.** When it is reached, stop, don't commit partial work, and report what is done, what is left and why.
- **Same failure twice:** if a test fails twice the same way, suspect the test first (selector, timing, fixture, mock) and read it before changing product code. Never delete or weaken an assertion; if the test is truly wrong, say why in the report.
- **Background waits need timeouts:** every background command or wait has an explicit timeout (`timeout 600 …` or the tool's timeout). Never wait without a bound.
- **Deleting files:** only with absolute paths, named one by one (`rm /home/…/apps/desktop/src/lib/smoke.test.ts`). Never `cd dir && rm *`, never `rm -rf` with a wildcard or a variable that could be empty.
- **Never without the owner:** `git push`, merge, rebase onto another branch, tags, releases, CI workflow edits or triggering CI.
- **Scope:** touch only the files listed in the task. If more are needed, stop and report.
- **Review:** FE-11, FE-17 and FE-20 (and FE-23 if started) get a read-only review of the diff by a fresh Claude session before the owner's check. No other review process applies.
- **Deferred tasks:** FE-D1…FE-D3 (Harness card, Workspace) are not started until devdeck-harness exists.
