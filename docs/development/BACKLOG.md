# DevDeck backlog

FOLLOW-UP review findings that do not block their task under a frozen acceptance list (`docs/development/acceptance/<TASK>.md`). Each entry names its source and owner task (`unassigned` if none). The owner task's handoff must pick its entries up.

| ID | Owner | Source | Finding |
|---|---|---|---|
| BL-001 | TASK-010 | TASK-009 review, journal events 715, 729 | The desktop rename command (`apps/desktop/src-tauri/src/main.rs`) returns after queueing. Move it to async IPC and await `App::rename`, so callers receive the durable write result and commit failures. |
| BL-002 | TASK-010 | TASK-009 review, journal events 716, 730 | The desktop exit hook awaits bounded `App::shutdown` and then exits even if the actor is still reconciling an already submitted write. Carry that reconciliation through the native exit path, and verify native exit with an in-flight write. |
| BL-003 | TASK-010 | TASK-009 review, journal events 717, 731 | `App::history_page` pages history in groups of 50, but the desktop still lists the full recovered history through the existing IPC command. Expose the paged API through IPC and the History view. |
| BL-004 | TASK-012 | TASK-009 review, journal event 718 | The recovery tests verify fresh restart IDs through backend calls. Exercise the actual native restart command and UI journey. |
| BL-005 | TASK-009 (TASK-009b if split) | TASK-009 decision-P review, journal event 746 | A deferred exit retried under rename pressure loses its deferred slot when that retry hits a SQLite error; if later writes concern other sessions, the last durable state can stay `Running` and recover as `Lost` after a crash. The reviewer filed it as FOLLOW-UP; the supervisor notes it is close to A12. |
