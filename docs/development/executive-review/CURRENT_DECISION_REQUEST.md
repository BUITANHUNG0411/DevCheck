# Current decision request — TASK-020 dependency edges (no pause)

**Status:** decided: A (2026-12-09, owner). The `serde_json`, `uuid` and `tempfile` edges are approved, and `python3` becomes a runtime requirement (TASK-026 must declare it in the RPM). New standing rule, recorded in CLAUDE.md: crates already in `Cargo.lock` are auto-approved; ask only for crates new to the lockfile or new system packages. The previous request (Codex credits, decided A) is in this file's Git history.

## Tóm tắt (tiếng Việt)
Candidate TASK-020 (headless runner) thêm vào `crates/app-core` ba cạnh dependency: `serde_json` (workspace), `uuid` và `tempfile` (chuyển từ dev-dependency sang dependency thường). Cả ba crate **đã có trong `Cargo.lock`**, nên không tải thêm package nào; chỉ danh sách dependency của `devdeck-core` trong lockfile thay đổi. CLAUDE.md yêu cầu owner duyệt việc này.

## Facts
- `serde_json` is declared in `[workspace.dependencies]` and already used by `crates/persistence`. `app-core` needs it to parse the providers' JSONL streams.
- `uuid` (v4) is already a dependency of `crates/terminal-engine`; it is used for run IDs.
- `tempfile` is already a dev-dependency of `app-core` and `persistence`; the candidate uses it at runtime for disposable snapshot directories.
- The candidate's sandbox bootstrap is a Python script (`crates/app-core/src/headless/sandbox.py`) run through `/usr/bin/python3` under `unshare`. The RPM (TASK-026) would then require `python3`. Fedora installs it by default, but it is a new runtime requirement of the shipped app.

## Decision needed
- **Option A (recommended): approve the three dependency edges and the `python3` runtime requirement for TASK-020.** No new packages are downloaded. I record the approval and accept TASK-020 under the normal rules: gates, review and the one-round rule.
- **Option B: approve the dependency edges, but reject the Python bootstrap.** A later attempt would have to rewrite the sandbox bootstrap in Rust, which is larger and riskier.
- **Option C: reject the new edges.** The worker would route JSON, IDs and temporary directories through existing crates or hand-written code. That is a larger rewrite.

Until you answer, the loop runs TASK-020's repair round. If the review accepts, the candidate waits integrated-pending and the runner moves on only if another task is ready.
