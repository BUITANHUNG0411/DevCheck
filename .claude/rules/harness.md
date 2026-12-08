---
paths:
  - "tools/devdeck_harness/**"
  - "TASKS.md"
  - "docs/MASTER_PLAN.md"
  - ".github/workflows/**"
---

# Development runner, task register and CI

- `tools/devdeck_harness/` is the Codex-only runner; `gates.py` holds the trusted build commands. These files, `TASKS.md`, `docs/MASTER_PLAN.md` and `.github/workflows/ci.yml` are trusted gate definitions: change them only to fix a real runner defect, never to loosen a check, and get independent review for any change.
- `TASKS.md` and the journal are written by the runner. Never hand-edit them or the SQLite journal; use `requeue` and the HARNESS-004 digest procedure in `docs/development/autonomous-harness.md`.
- A coordinator change alters its digest; the runner refuses to start until the reviewed change is committed and registered.
- Harness tests: `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/devdeck_harness`.
