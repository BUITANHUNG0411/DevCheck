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
