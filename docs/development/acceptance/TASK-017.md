# TASK-017 frozen acceptance list, v1 (MPRIS now-playing)

Source: `docs/development/executive-review/EXECUTIVE_DECISION_Q.md` §3.4 on `devdeck/executive-review` @ `9d364ec` (owner decision Q, 2026-12-08), copied verbatim below. Plan entry: `docs/MASTER_PLAN.md` TASK-017. Frozen: changing this file needs a new executive decision with a recorded digest. The runner reads it at the attempt base (harness H1).

Rules for this list:

- It is frozen. Only the owner or the Executive Supervisor can change it, by a new version with a recorded digest.
- A review finding is **BLOCKING** only if it cites one of: `A<n>` (the candidate fails that item); `REGRESSION` (named behaviour that works on the base commit and fails with the diff); or `SECURITY` (sandbox, IPC validation, secrets, or signalling a process DevDeck does not own).
- Every other finding is **FOLLOW-UP** and goes to `docs/development/BACKLOG.md` with an owner task, or `unassigned`.
- "Handled" means: implemented, and covered by a named test that fails when the behaviour is removed.

| ID | Situation that must be handled | Plan source |
|---|---|---|
| A1 | Several MPRIS players: selection is Playing > Paused > Stopped, ties broken by bus name; a player whose `Metadata` read fails is skipped. | multiple sources |
| A2 | Reads are bounded: at most 64 names per poll from a rotating offset, 8 concurrent reads, 2 s per read; with more than 64 players every player is read within ⌈N/64⌉ polls (test with more than 64). | multiple sources, review |
| A3 | The bus disappears and returns: reconnect with backoff, status `Unavailable` meanwhile. | reconnect |
| A4 | No session bus: `Unavailable`, no panic, no `unsafe` environment writes in tests. | absent bus |
| A5 | Title, artist and album are sanitised and bounded before cloning or display; arrays are bounded. | sanitized metadata |
| A6 | Read-only: no player method is called. | release exclusions |
| A7 | Real-player check: `examples/mpris_probe` against a real player on the host (evidence recorded, or NOT RUN with the reason). | real player |

Non-goals: player control (play, pause, seek), artwork, and anything outside the plan entry.
