# Frontend phase 2: task list

Status: approved plan, 2026-12-10. This file is **not** the runner's root `TASKS.md`. These tasks are independent of any harness or runner (owner decision D20). The runner rules (AGENTS.md §13 roles, the supervisor standing rules, attempt budgets, Codex dispatch) do **not** apply. Tasks are run by a Claude session, one at a time, and checked by the owner. Read first: [DASHBOARD_SPEC.md](DASHBOARD_SPEC.md), [ARCHITECTURE.md](ARCHITECTURE.md), and the `.claude/rules/frontend-*.md`, `backend-metrics.md` and `workflow.md` rules.

## How to run a task

1. Branch: `feat/dashboard`, created from `devdeck/runner` once (main only holds releases). One task = one commit: `FE-NN: <summary>`.
2. Read only the files listed under **Files** plus the referenced spec sections. If you need to touch a file outside the list, stop and report.
3. Time cap: 45 min. When it is reached, stop, commit nothing, and report what is done and what is left.
4. Run the gates below. All must PASS. Then **stop and wait for the owner's check** before the next task.
5. Review: FE-11, FE-17 and FE-20 (and FE-23 if started) also get a review by a **fresh Claude session** that reads only the diff, the task section and the spec, read-only, and reports findings. That is all; no other review process applies (D19).
6. If a test fails twice the same way, check the test (wrong selector, timing, fixture) before changing product code. Never weaken an assertion to make it pass.

### Gates (every task, from the repo root unless noted)

```sh
export PATH="$HOME/.rustup/toolchains/$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)-x86_64-unknown-linux-gnu/bin:$PATH"
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked -p devdeck-core -p devdeck-persistence      # Rust tasks; add -p devdeck-terminal if touched
cargo build --locked -p devdeck-desktop --features custom-protocol   # tasks touching src-tauri
cd apps/desktop
npm run typecheck      # from FE-01; before it exists: npx tsc --noEmit
npm run lint           # from FE-01
npm run test:unit      # from FE-01 (Vitest)
npm run build
npm test               # Playwright
```
Report each gate as PASS / FAIL / BLOCKED / NOT RUN with the exact command. A gate that is NOT RUN blocks the commit unless the owner accepts it.

### Dependency graph

```
FE-01 → FE-02 → FE-03 → FE-04 → FE-05 → FE-06 → FE-07 → FE-08
FE-09 → FE-10 → FE-11 → FE-12            (Rust track, can start after FE-01)
FE-04 + FE-12 → FE-13 → FE-14 → FE-15
FE-11 → FE-16 ;  FE-11 → FE-17 → FE-18
FE-13 → FE-19 ;  FE-20 → FE-21 (needs FE-13)
FE-21 + FE-15 → FE-22
FE-23 (optional, owner go) ;  FE-01…FE-22 → FE-24 (polish, last)
Deferred (not scheduled): FE-D1 → FE-D2 → FE-D3, after devdeck-harness exists
```

---

## FE-01: Tooling: ESLint, Vitest, scripts

- **Depends on:** none
- **Files:** `apps/desktop/package.json`, `apps/desktop/package-lock.json`, `apps/desktop/eslint.config.js` (new), `apps/desktop/vitest.config.ts` (new), `apps/desktop/src/lib/smoke.test.ts` (new, deleted in FE-07), `apps/desktop/tsconfig.json`
- **Steps:**
  1. Install the dev deps: `eslint`, `@eslint/js`, `typescript-eslint`, `eslint-plugin-react-hooks`, `globals`, `vitest`. Approved; list them in the commit body.
  2. Add the scripts `"typecheck": "tsc --noEmit"`, `"lint": "eslint ."`, and `"test:unit": "vitest run"`. Keep `build` and `test` unchanged.
  3. ESLint: the recommended + typescript-eslint recommended + react-hooks rules. Ignore `dist`, `src-tauri` and `src/styles/design-system/*.html`.
  4. Vitest includes only `src/**/*.test.ts` and must not pick up the Playwright specs.
- **Acceptance:**
  - A1: `npm run lint` exits 0 on the current tree. Fix real lint errors in existing files only if the fix is trivial; otherwise disable that rule with a TODO comment that names FE-24.
  - A2: `npm run test:unit` runs 1 test, which passes.
  - A3: `npm run build` and `npm test` give the same results as before the change.
  - A4: no Playwright spec is executed by Vitest, and no Vitest file is executed by Playwright.

## FE-02: Tailwind 4, design tokens, svgr

- **Depends on:** FE-01
- **Files:** `package.json`, `package-lock.json`, `vite.config.ts`, `src/vite-env.d.ts` (new), `src/index.css` (new), `src/main.tsx` (import only), `tsconfig.json` (path alias `@/*` → `src/*`)
- **Steps:**
  1. Add `tailwindcss`, `@tailwindcss/vite` and `vite-plugin-svgr`. Add `tailwindcss()` and `svgr()` to the existing plugins array, keeping `react()` and the server settings.
  2. In `src/index.css`: `@import "tailwindcss"; @import "./styles/design-system/tokens.css"; @import "./styles/design-system/tailwind.theme.css";`. Import it before `styles.css` in `main.tsx`.
  3. Add the alias `@` in both Vite and TS.
- **Acceptance:**
  - A1: The build passes, and the emitted CSS contains `--bg-app` and the utility `bg-card` (grep `dist/assets/*.css`).
  - A2: The existing Playwright suite passes unchanged, so the current screens do not regress.
  - A3: `import X from '@/assets/icons/inbox.svg?react'` type-checks in a scratch line that is removed before commit.
  - A4: No component file has changed yet.

## FE-03: shadcn/ui base

- **Depends on:** FE-02
- **Files:** `apps/desktop/components.json` (new), `src/lib/utils.ts` (new, `cn`), `src/components/ui/{button,card,skeleton,tooltip,toggle-group}.tsx` (new), `package.json`, `package-lock.json`
- **Steps:**
  1. Run `npx shadcn@latest init` with Tailwind v4 and `cssVariables: true`. Remove any theme colour and radius block it generates, because the design-system bridge provides them.
  2. Add the 5 components.
  3. Audit their recipes per the design-system README: `hover:bg-primary-hover` instead of `/90` opacity, `ring-ring` with an offset, and the destructive pair.
- **Acceptance:**
  - A1: No hex colour and no `hsl(var(...))` in `src/components/ui/*` (`grep -nE '#[0-9a-fA-F]{3,8}|hsl\(' src/components/ui` is empty).
  - A2: The `index.css` token imports are unchanged, and shadcn added no `:root {` colour block.
  - A3: All the gates pass.

## FE-04: UI store, Query provider, theme migration

- **Depends on:** FE-03
- **Files:** `src/stores/ui.ts`, `src/stores/ui.test.ts`, `src/app/Providers.tsx`, `src/queries/keys.ts` (all new), `src/shell.tsx` (remove `useTheme`, keep `Appearance` using the store), `src/main.tsx`, `package.json`, `package-lock.json`
- **Steps:**
  1. Add `zustand` and `@tanstack/react-query`.
  2. Store fields: `theme`, `range`, `selectedProjectId` and `navCollapsed`, persisted to the keys in ARCHITECTURE §4. The theme keeps the key `devdeck.theme` and the values `System|Dark|Light`.
  3. `Providers` wraps the app in `QueryClientProvider` with the §4 defaults and syncs `data-theme`.
- **Acceptance:**
  - A1: Vitest: the default range is `6h`. `setRange('1h')` persists to `devdeck.dashboard.range`. An invalid stored value falls back to the default. A localStorage that throws does not crash.
  - A2: The existing Playwright theme tests pass unchanged (`tests/shell.spec.ts`).
  - A3: `grep -n "useTheme" src` shows no remaining definition in `shell.tsx`.
  - A4: Switching the theme in Settings still sets `<html data-theme>`, checked by the existing test.

## FE-05: Icon and MascotStatus

- **Depends on:** FE-04
- **Files:** `src/components/Icon.tsx`, `src/components/MascotStatus.tsx`, `src/components/icons.test.ts` (all new)
- **Steps:**
  1. `Icon` maps `IconName` (the 24 file stems) to svgr components through a static import map, with no dynamic `import()` of user input.
  2. `MascotStatus` maps `(role, state)` to the 24 mascots, using `<img>` from the `?url` import so the internal CSS animation and the reduced-motion gate keep working.
  3. The status dot uses `--status-<s>` with a 2 px `bg-card` ring.
- **Acceptance:**
  - A1: Vitest: every `IconName` and every role×state pair resolves (48 entries) to a defined module.
  - A2: Without `label`: `aria-hidden="true"` for an icon and `alt=""` for a mascot. With `label`: `role="img"` + `aria-label` for an icon and `alt=label` for a mascot.
  - A3: No hex colour in either file.

## FE-06: Card, StatusBadge, ProgressBar, ValueOrUnknown, StateMessage, MiniBars

- **Depends on:** FE-05
- **Files:** `src/components/{Card,StatusBadge,ProgressBar,ValueOrUnknown,StateMessage,MiniBars}.tsx`, `src/app/DevComponents.tsx` (new, dev-only route), `tests/components.spec.ts` (new, Playwright)
- **Steps:**
  1. Implement the props exactly as in ARCHITECTURE §3.
  2. Add a dev-only route `#/__components` (rendered only when `import.meta.env.DEV`), excluded from production by a dead-code check. It renders each component in all states for the Playwright tests.
- **Acceptance:**
  - A1: `StatusBadge` renders the status word as visible text for all 5 statuses, using the `-bg`/`-fg` token classes.
  - A2: `ProgressBar` has `role="progressbar"`, `aria-valuenow`, `aria-valuemin=0` and `aria-valuemax`. A `null` value omits `aria-valuenow` and shows `—`.
  - A3: `ValueOrUnknown(null)` renders `—` with the screen-reader text `unknown`.
  - A4: `StateMessage` kinds render 5 distinct labels. `error` with `onRetry` shows a focusable `Retry` button.
  - A5: `npm run build` output contains no `__components` string.

## FE-07: Format helpers and Sparkline

- **Depends on:** FE-06
- **Files:** `src/lib/format.ts`, `src/lib/format.test.ts`, `src/lib/sparkline.ts`, `src/lib/sparkline.test.ts`, `src/components/Sparkline.tsx`; delete `src/lib/smoke.test.ts`
- **Steps:**
  1. `format.ts` provides `formatBytesGB`, `formatPercent`, `formatTempC`, `formatClock`, `formatTrend(first, last, unit, rangeLabel)` and `formatRangeLabel`, all following spec §0 units.
  2. `sparkline.ts` turns points into an SVG path in a 0..100×0..40 box. `null` values split the path, and clamping applies to min/max.
  3. `Sparkline.tsx` has the area and line paths, hover and keyboard readout, `role="img"`, and the label from props.
- **Acceptance:**
  - A1: `formatBytesGB(16_700_000_000)` gives `16.7`. `formatBytesGB(null)` gives `—`. TB switching happens at ≥ 1000 GB.
  - A2: `formatTrend` gives `↑ 3 pts`, `↓ 0.6 GB` and `no change`.
  - A3: The path for `[1, null, 3]` has 2 separate `M` segments. An empty input gives an empty path, and the component shows the "No data" baseline.
  - A4: Keyboard: Left/Right move the readout, Escape clears it, and `onHover` is called. Checked on the dev route with Playwright.

## FE-08: Health verdict logic

- **Depends on:** FE-07
- **Files:** `src/lib/health.ts`, `src/lib/health.test.ts`
- **Steps:**
  1. Constants `REST_TEMP_C=85`, `STOP_TEMP_C=95`, `REST_MINUTES=30`, `COOL_TEMP_C=80`, `CPU_WARN_PERCENT=85` and `MIN_COVERAGE_MINUTES=30`.
  2. `computeHealth(history: MachineHistory): Health` returns the verdict, check rows and explanation text exactly as in spec §4.1.
- **Acceptance:**
  - A1: Peak 95 → `hot`. Peak 94.9 with 30 min ≥ 85 → `rest`. 29 min → `safe`.
  - A2: No temperature values → `unknown` with the "does not report" text. Coverage below 30 min → `unknown` with the "needs 30 minutes" text.
  - A3: The ≥ 85 minutes are counted from `cpuTempCMax × stepSeconds`, not from the averages. A test proves a single 3-minute spike is counted.
  - A4: The check-row dot statuses match the spec table for boundary values (84.9 / 85 / 95).

## FE-09: Rust: metrics types and sysinfo sampler

- **Depends on:** FE-01 (independent of FE-02..08)
- **Files:** `crates/app-core/Cargo.toml`, `Cargo.lock`, `crates/app-core/src/lib.rs` (`pub mod metrics;`), `crates/app-core/src/metrics/{mod.rs,types.rs,sampler.rs}` (new)
- **Steps:**
  1. Add `sysinfo` (owner-approved crate, new to the lockfile; name it in the commit body). Use only the default-features you need.
  2. Write the snapshot types per ARCHITECTURE §5.1 with serde camelCase.
  3. `trait Sampler`, `SysinfoSampler` (CPU global usage, memory used/total, CPU temperature by label pattern, home filesystem free/total) and `FakeSampler`.
  4. Battery here is always `batteryStatus: Unknown`, which FE-16 replaces.
- **Acceptance:**
  - A1: Unit test: the serialised `MachineSnapshot` JSON has camelCase keys and `null` for `None`. That is a snapshot of an exact JSON string.
  - A2: Unit test: a temperature label that does not match → `None`, never another sensor's value.
  - A3: `SysinfoSampler::sample()` on the dev machine returns `cpu_percent` in 0..=100 after a second call. This is a test marked `#[ignore]` plus a manual run noted in the report.
  - A4: The disk total and free are taken from the mount that contains `$HOME` (found as the disk whose mount point is the longest prefix of the home path, with no new crate). The path is never serialised.
  - A5: Clippy is clean and there is no `unwrap()` on sensor data.

## FE-10: Rust: ring buffer and history down-sampling

- **Depends on:** FE-09
- **Files:** `crates/app-core/src/metrics/history.rs` (new), `metrics/mod.rs`
- **Steps:** `Ring<T>`, `History { raw, minute, pending }` and `query(range) -> MachineHistory` per ARCHITECTURE §5.2 and §6, including gap insertion.
- **Acceptance:**
  - A1: Pushing 721 items into a 720 ring keeps the newest 720 in order, with no reallocation (capacity is unchanged).
  - A2: `query(H1)` returns ≤ 120 points with `step_seconds = 30`. `H6` returns ≤ 120 points with `step_seconds = 180`, and `H24` returns ≤ 120 points with `step_seconds = 720`.
  - A3: Average and max: down-sampling `[10, 90]` gives avg 50 and max 90.
  - A4: A clock jump of more than 3 × step inserts exactly one all-`None` point.
  - A5: Empty history → `points: []`, `oldest_ts: None`.

## FE-11: Rust/Tauri: MetricsService, commands, event

- **Depends on:** FE-10
- **Files:** `crates/app-core/src/metrics/service.rs` (new), `apps/desktop/src-tauri/src/main.rs`, `apps/desktop/src-tauri/capabilities/main.json` (only if the event needs a permission), `apps/desktop/src-tauri/src/ipc_tests.rs`
- **Steps:**
  1. A sampler thread with a stop flag. 2 s snapshot → event `machine://sample`. 5 s raw push, 60 s minute close.
  2. The commands `machine_snapshot` and `machine_history{range}`, added to `generate_handler!`.
  3. Start the service at app setup and stop and join it (≤ 3 s) on exit.
- **Acceptance:**
  - A1: Unit test with `FakeSampler` and an injected clock: after 13 simulated minutes, `query(H1)` has ≥ 12 points and the minute ring has 13.
  - A2: The IPC test calls `machine_history` with `"bogus"` and gets an error, not a panic.
  - A3: Stopping the service joins within 3 s (test with a timeout).
  - A4: The lock is never held across `.await`. Reviewer check: `grep -n "await" metrics/service.rs` shows no await inside a lock scope.
  - A5: `cargo build -p devdeck-desktop --features custom-protocol` passes.

## FE-12: TS: machine API, queries and event bridge

- **Depends on:** FE-11, FE-04
- **Files:** `src/api/tauri.ts`, `src/api/machine.ts`, `src/queries/machine.ts`, `src/mocks/machine.browser.ts`, `src/app/Providers.tsx`, `src/api/machine.test.ts`
- **Steps:**
  1. Write the typed wrappers per ARCHITECTURE §5.1/§5.2.
  2. Add `useMachineSnapshot`, `useMachineHistory(range)` and `useMachineSampleEvents` (mounted in Providers).
  3. Browser preview (no Tauri) returns an `unavailable` marker, never numbers.
- **Acceptance:**
  - A1: The TS types match the Rust JSON. A Vitest test parses the A1 JSON string from FE-09 into `MachineSnapshot` and checks the fields.
  - A2: In the browser preview, `useMachineSnapshot` resolves to the unavailable state. Playwright checks the dev route.
  - A3: The event listener is removed on unmount. A Vitest test with a mocked `listen` checks that the unlisten was called.
  - A4: `grep -rn "invoke(" src | grep -v "src/api/\|terminal-api.ts"` is empty.

## FE-13: App shell: nav rename, Dashboard page, range switch

- **Depends on:** FE-12, FE-06
- **Files:** `src/app/App.tsx`, `src/app/nav.ts`, `src/features/dashboard/DashboardPage.tsx`, `src/components/RangeSwitch.tsx`, `src/main.tsx`, `src/shell.tsx`, `tests/shell.spec.ts` (update the names only, keeping the assertions' intent)
- **Steps:**
  1. Nav: Dashboard, Workspace, Terminal, Projects, Focus, Settings.
  2. The Dashboard page has a header, H1, verdict-headline placeholder, the range switch and empty grid slots.
  3. The existing active-terminals / recent-projects / focus cards stay in a third row ("Activity"), because MASTER_PLAN R2 requires them (D17).
  4. The Workspace view shows only the unavailable state `Agent workspace is not connected yet.` with no badge (the Workspace itself is deferred, D20).
- **Acceptance:**
  - A1: Playwright: the nav shows the 6 names. Tab and Enter navigate, and focus moves to the H1 (existing behaviour preserved).
  - A2: Range switch: 3 buttons with `aria-pressed`. Arrow keys move between them, and the choice persists across a reload.
  - A3: The existing Dashboard tests for terminals, focus and now playing still pass. Only label text changes (`Overview` → `Dashboard`) are allowed in the test diff.
  - A4: Window width 360 px: no horizontal scroll (`document.documentElement.scrollWidth <= innerWidth`).

## FE-14: Metric cards ×4

- **Depends on:** FE-13, FE-07
- **Files:** `src/features/dashboard/MetricCard.tsx`, `src/components/StatCard.tsx`, `DashboardPage.tsx`, `tests/dashboard.spec.ts` (new, with mocked IPC like `tests/shell.spec.ts`)
- **Acceptance:**
  - A1: With a mocked snapshot `{cpuPercent: 25, memUsedBytes: 16.7e9, memTotalBytes: 32e9, cpuTempC: 55, diskFreeBytes: 412e9, diskTotalBytes: 1e12}`, the page shows `25 %`, `16.7 GB`, `of 32 GB · 52% used`, `55 °C`, `412 GB` and `of 1 TB`.
  - A2: `cpuTempC: null` → the temperature card shows `—` and `Not available on this system`, with no sparkline line.
  - A3: History with 2+ points shows the trend line. With fewer than 2 it is hidden.
  - A4: Command error → `Could not read machine data` + `Retry`, and Retry calls the command again.
  - A5: Changing the range refetches history with the new range argument.

## FE-15: Machine health card

- **Depends on:** FE-14, FE-08, FE-05
- **Files:** `src/features/dashboard/HealthCard.tsx`, `DashboardPage.tsx`, `tests/dashboard.spec.ts`
- **Acceptance:**
  - A1: Three mocked histories (safe, rest, hot) render the exact labels from spec §4.1, the matching mascot (`watchdog-done|waiting|failed`), the badge word and the explanation.
  - A2: Short history → `Not enough data yet` + `watchdog-sleeping`.
  - A3: The verdict headline under the H1 follows spec §1 for 0 and for 1 decision.
  - A4: The verdict ignores the range switch. Switching to 1h does not change it.

## FE-16: Battery reader and panel

- **Depends on:** FE-11, FE-15
- **Files:** `crates/app-core/Cargo.toml`, `Cargo.lock`, `crates/app-core/src/metrics/battery.rs` (new), `metrics/sampler.rs`, `src/features/dashboard/BatteryPanel.tsx`, `HealthCard.tsx`, tests
- **Steps:**
  1. Define `trait BatteryReader { fn read(&mut self) -> (BatteryStatus, Option<BatteryInfo>); }`. The default is `UnknownBattery` (always `Unknown`).
  2. Add `starship-battery` (approved, D16) and a `CrateBatteryReader` that falls back to `UnknownBattery` on any error. Name the crate, its licence and any new transitive crates in the commit body.
  3. Write the UI per spec §4.2.
- **Acceptance:**
  - A1: The UI shows a `Present` mock as `80%`, `plugged in`, `Charge limit 80% · health 91%`. When the limit and health are null they are omitted.
  - A2: `NoBattery` → `No battery` (muted, not an error). `Unknown` → `—` + `Battery unknown`.
  - A3: The bar tone changes at 20 % and 10 % (tested at 21/20/10/9).
  - A4: Rust tests with a failing fake reader prove the snapshot falls back to `batteryStatus: "unknown"` without panicking. A machine without a battery gives `noBattery`, checked by an `#[ignore]` test run manually and noted in the report.

## FE-17: Disk writes: migration, counter, command

- **Depends on:** FE-11
- **Files:** `crates/persistence/migrations/0011_machine_disk_writes.sql` (new), `crates/persistence/src/` (a new `machine.rs` + `lib.rs` export), `crates/app-core/src/metrics/disk_writes.rs` (new), `metrics/service.rs`, `apps/desktop/src-tauri/src/main.rs`
- **Steps:** Implement the schema, upsert, prune and counter logic per ARCHITECTURE §5.3, and the command `machine_disk_writes`.
- **Acceptance:**
  - A1: The migration applies on a fresh DB and on a DB at migration 0010 (persistence test). Existing migrations are untouched.
  - A2: Counter logic: baseline then +5 GB → today +5 GB. A counter reset (smaller value) adds the new value. Midnight rollover splits into two days (injected clock).
  - A3: Rows older than 30 days are pruned in the same transaction as the upsert.
  - A4: `days` returns 7 entries, oldest to newest, with `bytes: null` for missing days.
  - A5: No device name or path is stored (schema has only `day`, `bytes`, `updated_at`).

## FE-18: Disk writes panel

- **Depends on:** FE-17, FE-15
- **Files:** `src/api/machine.ts`, `src/queries/machine.ts`, `src/features/dashboard/DiskWritesPanel.tsx`, `src/components/MiniBars.tsx` (if not done), tests
- **Acceptance:**
  - A1: The mock `[188,171,155,149,162,153,142] GB` shows `142 GB` today, `7-day avg 163 GB` (rounded mean of the first 6), 7 bars with titles, and an aria-label that lists all of them.
  - A2: A missing day renders an empty bar titled `no data`, not 0.
  - A3: `todayBytes: null` → `Disk writes unknown`.
  - A4: There is no lifetime or endurance text anywhere (`grep -n "lasts\|years" src/features` is empty).

## FE-19: Now playing card (read-only)

- **Depends on:** FE-13
- **Files:** `src/api/media.ts` (moved from `terminal-api.ts`, re-exported there), `src/queries/media.ts`, `src/features/dashboard/NowPlayingCard.tsx`, `src/shell.tsx` (remove the old `useNowPlaying`/`NowPlayingBody` once nothing else uses them), `tests/media.spec.ts`
- **Acceptance:**
  - A1: `ready` with a track shows the title, `artist · player` and the state word with its icon.
  - A2: `unavailable` → `Not available on this system` in muted style, with no error/failed class (`tests/media.spec.ts` updated for the new text only).
  - A3: `track: null` → `Nothing playing`. A thrown error → `Could not read the music player`, and polling continues.
  - A4: Polling interval 2 s via Query; no timer remains after navigating away.
  - A5: There are no transport buttons and no album art.

## FE-20: Rust+TS: `project_git_log`

- **Depends on:** FE-01
- **Files:** `crates/app-core/src/git.rs`, `apps/desktop/src-tauri/src/main.rs`, `src/api/git.ts`, tests
- **Steps:** Implement per ARCHITECTURE §5.4, reusing `run_git`, the timeouts, output limits and environment hardening.
- **Acceptance:**
  - A1: Temp repo with 3 commits and an upstream 1 behind: returns 3 commits, the newest first, with `pushed` = [false, true, true].
  - A2: No upstream → `pushed: null` for all. Unborn repo → `Unborn`. A non-repository → `NotRepository`.
  - A3: `limit` 0 → 1 and 999 → 20 (clamped).
  - A4: A commit summary with control and bidi characters is sanitised (test with `‮`). A summary longer than 200 characters is cut.
  - A5: The command arguments are a fixed vector with no shell. The repository's `core.pager`, aliases and hooks have no effect (test: a repo with `core.pager = false-command` still works).

## FE-21: Git card and project selection

- **Depends on:** FE-20, FE-13
- **Files:** `src/queries/git.ts`, `src/features/dashboard/GitCard.tsx`, `src/features/workspace/ProjectSwitcher.tsx`, `src/stores/ui.ts`, `tests/dashboard.spec.ts`
- **Acceptance:**
  - A1: A mocked status (branch `devdeck/runner`, ahead 3, behind 0, 2 changes) and 5 commits render the pills `↑3 not pushed`, `↓0 behind` and `2 files changed`, plus 5 rows with the dot words in the legend.
  - A2: Each `GitInspection` kind maps to the text in spec §6 (one Playwright case per kind group).
  - A3: No projects → `No project selected` with a link to Projects. With 2 projects the switcher shows both, and the selection persists.
  - A4: Polling stops when the Dashboard is not the active page (check that the mocked IPC call count does not increase for 15 s on another page).
  - A5: `See diffs` is disabled with the tooltip `Coming later`.

## FE-22: Status bar (machine and Git items)

- **Depends on:** FE-21, FE-15
- **Files:** `src/features/dashboard/StatusBar.tsx` (new), `src/app/App.tsx`, `tests/dashboard.spec.ts`
- **Steps:** Implement spec §8 without the harness item (that item is added by the deferred task FE-D1).
- **Acceptance:**
  - A1: With mocked data the bar shows `⎇ devdeck/runner ↑3`, `machine: Safe for multi-day runs` and `updated HH:MM`.
  - A2: With no project selected the Git item is hidden. With unknown health it shows `machine: Not enough data yet`.
  - A3: The bar has `role="status"` and `aria-live="off"`, and it wraps at 360 px without horizontal scroll.

## FE-23 (optional, needs the owner's go after FE-22 review): Media transport controls

- **Depends on:** FE-19
- **Scope if approved:**
  - A `media_control{action: 'playPause'|'next'|'previous'}` command to the selected player only.
  - `Track` gains `album`, `positionMs` and `lengthMs` (all optional).
  - Systems without the supported media interface keep returning `unavailable`.
- **Acceptance (draft):**
  - A1: The buttons appear only when the player reports that it can control playback.
  - A2: No control is sent to a player other than the one displayed.
  - A3: Unavailable systems show no buttons.
- Not started without an explicit owner "go".

## FE-24: Polish

- **Depends on:** FE-01 … FE-22 (not the deferred tasks)
- **Files:** any file touched in phase 2, `src/styles.css` (remove dead rules), `docs/frontend/*.md` (update facts), `docs/development/application-shell.md`
- **Acceptance:**
  - A1: Playwright runs the Dashboard in dark and light at 360, 800 and 1440 px: no horizontal scroll, no clipped text in the value elements.
  - A2: An axe-style check (`@axe-core/playwright`, approved in D18, plus the manual checklist from `frontend-accessibility.md`) has no serious issues.
  - A3: Reduced motion (`page.emulateMedia({reducedMotion:'reduce'})`): no running CSS animations (`document.getAnimations().length === 0`).
  - A4: `grep -rnE '#[0-9a-fA-F]{3,8}\b' src --include=*.tsx` is empty outside `styles/design-system`.
  - A5: The lint rules disabled in FE-01 are re-enabled or each has a written reason.
  - A6: A desktop build smoke test on the dev machine shows real values for CPU and memory. The result is recorded in the report.

---

# Deferred until devdeck-harness exists

Owner decision 2026-12-10 (D20). Frontend phase 2 is independent of any harness or runner. The tasks below need data from `devdeck-harness`, so they are **not started** until that project exposes an API. When they start, they should use the live source behind `HarnessSource` (ARCHITECTURE §7), and the typed mock only for tests and the browser preview. Their IDs are `FE-D1…FE-D3`, so the main sequence keeps no gaps. Until then:

- the Dashboard has no Harness card (the Machine health card sits alone in its row, full width up to its grid track);
- the verdict headline omits the decisions part (spec §1, count treated as 0);
- the nav item **Workspace** opens a plain unavailable view: `Agent workspace is not connected yet.`, with no badge.

## FE-D1: Harness source, Harness card, status-bar harness item, Workspace badge

- **Depends on:** devdeck-harness exposing an API; FE-22
- **Files:** `src/api/harness.ts`, `src/mocks/harness.fixtures.ts`, `src/mocks/harness.mock.ts`, `src/mocks/harness.mock.test.ts`, `src/queries/harness.ts`, `src/features/dashboard/HarnessCard.tsx`, `src/features/dashboard/StatusBar.tsx`, `src/features/dashboard/DashboardPage.tsx`, `src/app/nav.ts`
- **Acceptance:**
  - A1: Vitest: `mockHarness.sendDecision` removes the decision, adds one `HandledItem` with `by: 'you'`, and does not mutate the fixture module (a deep copy is used).
  - A2: The card shows `26/30 tasks done`, `87%`, the tiles `1 Needs you`, `5 Handled by harness` and `4/5 Agents working`, 5 mascots with alt text, and the quota bars, where `null` shows `?`.
  - A3: The `Sample data — harness not connected` marker is visible on the card and in the status bar (`sample ·`) while `kind === 'mock'`.
  - A4: The Workspace nav badge shows `1` with `aria-label="1 decision waits for you"`, and it is hidden at 0.
  - A5: No `fetch`, `XMLHttpRequest` or `WebSocket` in `src/` (grep).

## FE-D2: Workspace: layout, project switcher, agent list, Needs you

- **Depends on:** FE-D1
- **Files:** `src/features/workspace/{WorkspacePage,AgentList,AgentRow}.tsx`, `src/app/nav.ts`, `tests/workspace.spec.ts` (new)
- **Steps:**
  1. Two panes like the mockup. Left: Needs you (count + items), a `Handled by harness` row with its count, and the agent list (mascot 32 px, name, status badge, activity line).
  2. Right: the detail pane placeholder.
  3. The header has the project switcher, a harness state pill and a `Pause` button (disabled, tooltip `Coming with the live harness`).
- **Acceptance:**
  - A1: The list is navigable with Up/Down. Enter selects, and the detail pane updates.
  - A2: The status shows as a word badge plus the mascot state. A Coder `waiting` uses `coder-waiting`.
  - A3: Below 800 px the panes stack, and Back returns from detail to list (a button, focus restored).
  - A4: With 0 decisions, Needs you shows `Nothing needs you` (empty state).

## FE-D3: Workspace: decision pane and Handled log

- **Depends on:** FE-D2
- **Files:** `src/features/workspace/{DecisionPane,HandledLog}.tsx`, `src/queries/harness.ts`, `tests/workspace.spec.ts`
- **Acceptance:**
  - A1: The decision view shows the category badge, task id, `raised by … N min ago`, the title (H2), the context, the "why asked" line, and the option buttons with the recommended option first and the primary style. The line below reads `The first option is what Lead recommends.`
  - A2: Clicking an option calls `sendDecision(id, optionId)` once. The buttons disable while it is pending. On success the item moves to the Handled log and focus moves to the next item or the empty state.
  - A3: On failure (mock forced to reject) a `role="alert"` message appears, the buttons are re-enabled, and nothing moves.
  - A4: The Handled log lists items newest first, with time, task id, summary and `by`.
