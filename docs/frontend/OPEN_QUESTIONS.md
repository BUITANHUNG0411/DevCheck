# Frontend phase 2: open questions

Only items that are still open. Decided items are listed in [ARCHITECTURE.md §0](ARCHITECTURE.md). Each question has a recommended answer. Until it is answered, the tasks follow the "until then" line.

## Q1. Battery crate: approve `starship-battery`?

- **Context:** sysinfo does not report battery. The app is cross-platform, so the owner prefers a small cross-platform crate over platform-only sysfs code (D6). `starship-battery` (a maintained fork of `battery`) is **not** in `Cargo.lock`, so per the CLAUDE.md dependency rule it needs the owner's explicit yes. Before adding it, the coder must report its licence, its transitive crates new to the lockfile, and whether it reports charge limit and health on all supported platforms. If not, those fields are `null`.
- **Recommendation:** yes, as a normal dependency of `devdeck-core` only, behind the `BatteryReader` trait, with `UnknownBattery` as the fallback on error.
- **Until then:** FE-16 ships `UnknownBattery`. The panel shows `—` / `Battery unknown` (or `No battery` once a reader can tell).

## Q2. Keep the R2 dashboard cards (active terminals, recent projects, focus state)?

- **Context:** `docs/MASTER_PLAN.md` R2 (TASK-011, accepted) says the Dashboard shows active terminals, recent projects, focus state and now playing. The approved mockup has no terminal, project or focus cards. Removing them would regress an accepted requirement, and the MASTER_PLAN is digest-enforced and must not be edited to fit.
- **Recommendation:** keep them as a compact third row called "Activity" below the mockup rows, unchanged in behaviour. The owner can later decide to amend R2 through the normal plan process.
- **Until then:** FE-13 keeps them (see TASKS.md FE-13 step 3).

## Q3. Approve `@axe-core/playwright` (dev only) for the polish audit?

- **Context:** FE-26 A2 wants an automated accessibility check. It is new to `package-lock.json`.
- **Recommendation:** yes, dev dependency only, used in one Playwright spec.
- **Until then:** FE-26 uses the manual checklist in `.claude/rules/frontend-accessibility.md`.

## Q4. Independent review for the risky FE tasks?

- **Context:** `.claude/rules/delegation-review.md` requires an independent read-only review before accepting any product task, and always for IPC, persisted data and untrusted input. Phase 2 adds an owner check after every task (D15), but the owner check is not the same as a code review.
- **Recommendation:** run an independent review (Codex review, or a fresh Opus if Codex is out) for the tasks touching IPC, persistence or untrusted repository content: **FE-11, FE-17, FE-20** (and FE-25 if started). For the other FE tasks the gates plus the owner check are enough, and this is recorded per task in the commit body.
- **Until then:** run the review for FE-11, FE-17 and FE-20 anyway. The rule requires it, so it is the safe default.
