# Delegation and independent review

Roles and model routing: `AGENTS.md` §13. Procedures: the `agent-delegation` and `independent-review` skills.

- Invoke an external CLI only with its command, authentication and sandbox verified for that run; never simulate its output. Never change accounts, providers, endpoints or billing.
- Disjoint write scopes only; sequence work that shares files, IPC contracts, schema, lockfiles or build config.
- Never put secrets or private credentials in a prompt. A completion report is a claim; inspect the real diff and rerun the checks.
- Independent review is required before acceptance for every product task and for any change touching IPC, persisted data or schema, security boundaries, process control, crate dependency edges or the runner.
- Findings are Critical / High / Medium / Low with `path:line`, evidence, impact and remediation. Only confirmed defects against the requirements block acceptance; style preferences and speculative optimisation do not.
- When `docs/development/acceptance/<TASK>.md` exists, only findings citing an item, a regression with the base behaviour named, or security block; everything else goes to `docs/development/BACKLOG.md`.
