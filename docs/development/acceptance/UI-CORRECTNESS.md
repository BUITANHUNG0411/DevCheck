# UI correctness work package — BL-088, BL-081, BL-080 (frozen acceptance)

Source: `docs/development/BACKLOG.md` rows BL-080, BL-081, BL-088. Scope: `apps/desktop/src/`
and `apps/desktop/tests/` only; no IPC, Rust or schema change. Written by the supervisor
before coding; do not edit to make a candidate pass.

Verified baseline: `cancel_headless` returns "Headless attempt is no longer active" for a
snapshot token only when that snapshot was already admitted (queued or running); an unknown or
expired snapshot token is discarded without error (`crates/app-core/src/headless.rs`).

## Items

- **U1 (BL-088) Admitted discard.** When discarding a snapshot fails with "Headless attempt is
  no longer active", the form does not say the snapshot expired: it leaves the form, refreshes
  the attempt history and shows a notice that the run was already admitted and can be
  cancelled from History. Unit-level coverage in `headlessApproval.ts` plus a Playwright test.
- **U2 (BL-088) Stale approve results.** Approve and discard results are tagged with the
  snapshot they belong to; a result that arrives after that snapshot was discarded or replaced
  (for example a late approve reply after a standalone discard and a new Prepare) does not
  change the newer snapshot, its phase or its error. Playwright test with a delayed approve.
- **U3 (BL-081) Projects launch fence.** The Projects launch path passes the list-request
  counter captured when the launch began (as create/restart do), so a launch reply cannot
  regress a newer polled snapshot. The BL-025 test waits for a deterministic condition, not a
  fixed number of animation frames, and a Projects-launch variant is added.
- **U4 (BL-080) Retained-output search.** The fallback search over retained output is debounced
  (about 250 ms), superseded searches stop, a "Searching…" status shows until the retained
  check finishes (no early "No match"), matching ignores ANSI escape sequences, and no error
  banner appears after the terminal view unmounts. Playwright coverage for debounce, early
  "No match" and an escape-split match.
- **U5 No regression.** `npm run build` (tsc + vite), all Playwright tests and native
  `task-024-native.py all` pass; keyboard navigation and accessible labels unchanged or improved.
