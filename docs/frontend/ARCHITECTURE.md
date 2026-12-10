# Frontend phase 2 architecture

Companion to [DASHBOARD_SPEC.md](DASHBOARD_SPEC.md) (what each card shows) and [TASKS.md](TASKS.md) (build order). Decisions recorded here were made by the owner on 2026-12-10. Still-open items are in [OPEN_QUESTIONS.md](OPEN_QUESTIONS.md).

## 0. Owner decisions (2026-12-10)

| ID | Decision |
| --- | --- |
| D1 | Add ESLint + typescript-eslint as a real `npm run lint` gate. |
| D2 | IPC may live in `src/api/*` modules as well as `terminal-api.ts`. The `.claude/rules/frontend.md` rule is updated to match. |
| D3 | Vitest for pure TS units. |
| D4 | shadcn/ui transitive dependencies are accepted. |
| D5 | Media transport controls are a separate optional task (FE-23) after review. Now playing stays read-only. Systems without the supported media interface show "Not available on this system", never an error. |
| D6 | Battery: a small cross-platform crate rather than platform-only sysfs code (see D16). Keep the "unknown" fallback. |
| D7 | Disk writes per day are stored in SQLite through a new migration. |
| D8 | Metric history is memory only. |
| D9 | The Git and Harness cards show the last selected project, defaulting to the first registered project. |
| D10 | Rename the nav: Overview → Dashboard, Agents → Workspace. Keep the other views. |
| D11 | `feat/dashboard` branches from `devdeck/runner`. `main` only holds releases. |
| D12 | Health thresholds are code constants, not settings. |
| D13 | The model quota in the Harness card comes from the harness only (deferred, D20). |
| D14 | Keep lucide-react for generic UI icons. |
| D15 | Phase 2 stops after each task for the owner's check. |
| D16 | Battery crate `starship-battery` approved: a normal dependency of `devdeck-core` only, behind the `BatteryReader` trait, with `UnknownBattery` as the fallback on error. The coder reports its licence and any transitive crates new to `Cargo.lock` in the FE-16 commit body; fields it cannot report are `null`. |
| D17 | Keep the MASTER_PLAN R2 cards (active terminals, recent projects, focus state) as a compact "Activity" row at the bottom of the Dashboard, behaviour unchanged. `docs/MASTER_PLAN.md` is not edited. |
| D18 | `@axe-core/playwright` is approved as a dev dependency only, used in the FE-24 accessibility spec. |
| D19 | FE-11, FE-17 and FE-20 (and FE-23 if started) get one extra check: a review of the diff by a fresh Claude session, read-only. No runner review rules apply. |
| D20 | Frontend phase 2 is independent of any harness or runner. AGENTS.md §13 and the CLAUDE.md supervisor standing rules do not apply to FE tasks. The Harness card and the Workspace (FE-D1…FE-D3) are deferred until devdeck-harness exists. |

## 1. Stack and approved additions

| Layer | Choice | Status |
| --- | --- | --- |
| Shell | Tauri 2 + React 19 + TypeScript 5.9 + Vite 7 | existing |
| Styling | Tailwind CSS 4 (`tailwindcss`, `@tailwindcss/vite`) + `src/styles/design-system/tailwind.theme.css` bridge | approved |
| Components | shadcn/ui (copied source in `src/components/ui/`) + its transitive deps (Radix packages it pulls in, `clsx`, `tailwind-merge`, `class-variance-authority`, `tw-animate-css`) | approved |
| UI state | Zustand | approved |
| Backend data | TanStack Query v5 (`@tanstack/react-query`) | approved |
| SVG | `vite-plugin-svgr` | approved |
| Lint | ESLint 9 flat config + `typescript-eslint` + `eslint-plugin-react-hooks` | approved (D1) |
| Unit tests (TS) | Vitest (pure functions in `lib/`, stores, mock harness) | approved (D3) |
| Browser tests | Playwright (existing) | existing |
| Generic icons | lucide-react (existing) for UI chrome only (chevrons, close, retry). Domain icons come from `src/assets/icons/` | kept (D14) |
| Metrics | Rust `sysinfo` crate in `devdeck-core` | approved |
| Battery | `starship-battery` in `devdeck-core`, behind `BatteryReader` | approved (D16) |
| Accessibility tests | `@axe-core/playwright` (dev only) | approved (D18) |

Anything else needs the owner: write it into OPEN_QUESTIONS.md and do not install it.

## 2. Folder layout (`apps/desktop/src/`)

```
src/
  main.tsx                 # entry: providers + <App/>; existing terminal code moves out gradually
  app/
    App.tsx                # shell: header, nav, main, status bar
    Providers.tsx          # QueryClientProvider, theme sync
    nav.ts                 # destinations: Dashboard, Workspace, Terminal, Projects, Focus, Settings
  api/                     # ONLY place that calls invoke()/listen() (D2)
    tauri.ts               # re-exports desktop, invoke wrapper with typed errors
    machine.ts             # machine_snapshot, machine_history, machine_disk_writes, sample event
    media.ts               # media_now_playing (moved from terminal-api.ts, re-exported there)
    git.ts                 # project_git_status, project_git_log, project_list
    harness.ts             # HarnessSource interface + active source (mock now)
  terminal-api.ts          # existing; keeps its exports (re-exports from api/ where moved)
  stores/
    ui.ts                  # Zustand: theme, range, selectedProjectId, navCollapsed
  queries/
    keys.ts                # query key factory
    machine.ts git.ts media.ts harness.ts   # useXxx hooks (useQuery + event bridge)
  mocks/
    harness.fixtures.ts    # typed fixture data
    harness.mock.ts        # mockHarness: HarnessSource
    machine.browser.ts     # browser-preview fallback = "unavailable", never fake numbers
  lib/
    format.ts              # bytes, percent, °C, time, trend text (pure)
    health.ts              # verdict + thresholds (pure)
    sparkline.ts           # points → SVG path (pure)
  components/
    ui/                    # shadcn primitives (button, card, tooltip, toggle-group, skeleton)
    Card.tsx StatCard.tsx Sparkline.tsx ProgressBar.tsx StatusBadge.tsx
    MascotStatus.tsx Icon.tsx RangeSwitch.tsx ValueOrUnknown.tsx StateMessage.tsx MiniBars.tsx
  features/
    dashboard/  DashboardPage.tsx MetricCard.tsx HealthCard.tsx BatteryPanel.tsx
                DiskWritesPanel.tsx HarnessCard.tsx GitCard.tsx NowPlayingCard.tsx StatusBar.tsx
    workspace/  WorkspacePage.tsx AgentList.tsx AgentRow.tsx DecisionPane.tsx HandledLog.tsx ProjectSwitcher.tsx
  assets/icons/  assets/mascots/  styles/design-system/   # existing, unchanged
  styles.css               # existing; shrinks as views migrate; must not redefine token colours
```

Tests: `apps/desktop/src/**/*.test.ts` (Vitest) and `apps/desktop/tests/*.spec.ts` (Playwright, existing location).

## 3. Shared components (props)

```ts
// Card: section wrapper with labelled heading.
type CardProps = { title: string; icon?: IconName; actions?: ReactNode; footer?: ReactNode;
  busy?: boolean; children: ReactNode; className?: string };

// StatCard: label + big value + unit + trend + sub-line. value null → "—".
type StatCardProps = { label: string; icon: IconName; value: number | null; unit: string;
  format: (v: number) => string; when: string /* "now" | "HH:MM" */;
  trend?: string | null; sub?: string | null; children?: ReactNode /* sparkline slot */ };

// Sparkline: pure SVG, viewBox 0 0 100 40, preserveAspectRatio none.
type SparklinePoint = { t: number /* unix s */; v: number | null };
type SparklineProps = { points: SparklinePoint[]; min: number; max: number;
  label: string /* aria summary */; tone?: 'accent' | 'waiting' | 'failed';
  formatValue: (v: number) => string; onHover?: (p: SparklinePoint | null) => void };
// null values break the line (gap), never drawn as 0. Keyboard: Left/Right/Escape.

type ProgressBarProps = { value: number | null; max?: number /* 100 */; label: string;
  tone?: 'accent' | 'done' | 'waiting' | 'failed'; size?: 'sm' | 'md' };  // role="progressbar"

type Status = 'done' | 'working' | 'waiting' | 'failed' | 'sleeping';
type StatusBadgeProps = { status: Status; label?: string /* default = status word */; dotOnly?: false };

type Role = 'lead' | 'coder' | 'reviewer' | 'watchdog';
type MascotState = 'idle' | 'working' | 'waiting' | 'failed' | 'done' | 'sleeping';
type MascotStatusProps = { role: Role; state: MascotState; size: 32 | 48 | 64;
  label?: string /* omit → decorative alt="" */; showDot?: boolean };

type IconName = 'status-done' | 'status-working' | /* … all 24 file stems … */ 'settings';
type IconProps = { name: IconName; size?: 16 | 20 | 24; label?: string /* omit → aria-hidden */ };

type RangeSwitchProps = { value: Range; onChange: (r: Range) => void };  // Range = '1h'|'6h'|'24h'
type ValueOrUnknownProps = { value: string | null; unknownLabel?: string /* sr text */ };
type StateMessageProps = { kind: 'loading' | 'empty' | 'unknown' | 'unavailable' | 'error';
  title: string; detail?: string; onRetry?: () => void };
type MiniBarsProps = { bars: { label: string; value: number | null; highlight?: boolean }[]; label: string };
```

Feature components (`MetricCard`, `HealthCard`, `NowPlayingCard`, `GitCard`, `HarnessCard`, `BatteryPanel`, `DiskWritesPanel`, `StatusBar`) take **no props for data**. Each calls its own query hook and maps the result to shared components. Exception: `MetricCard` takes `{ metric: 'cpu' | 'mem' | 'temp' | 'disk' }`.

## 4. State split

| Kind | Where | Examples |
| --- | --- | --- |
| UI-only, survives navigation | Zustand `stores/ui.ts`, persisted keys below | theme, range, selectedProjectId, navCollapsed |
| Backend data | TanStack Query cache | snapshots, history, git, media, harness |
| Ephemeral view state | `useState` in the component | hover index, open tooltip |

Persisted localStorage keys: `devdeck.theme` (existing, keep values `System|Dark|Light`), `devdeck.dashboard.range`, `devdeck.selectedProject`. Never store backend data in Zustand, and never store UI state in Query.

Query defaults: `retry: 1`, `refetchOnWindowFocus: true`, and `refetchIntervalInBackground: false`.

| Key | Fn | Interval |
| --- | --- | --- |
| `['machine','snapshot']` | `machine_snapshot` | event-driven (`setQueryData` on `machine://sample`), fallback poll 5 s if no event for 10 s |
| `['machine','history',range]` | `machine_history` | 30 s (1h) / 60 s (6h, 24h) |
| `['machine','diskWrites']` | `machine_disk_writes` | 60 s |
| `['media','nowPlaying']` | `media_now_playing` | 2 s |
| `['projects']` | `project_list` | on mount + focus |
| `['git','status',id]` / `['git','log',id]` | `project_git_status` / `project_git_log` | 10 s while Dashboard visible |
| `['harness', …]` | `HarnessSource` methods | mock: none |

Event bridge: `useMachineSampleEvents()` is mounted once in `Providers` and calls `listen('machine://sample')`. It writes the snapshot with `queryClient.setQueryData` and unlistens on unmount.

## 5. Backend contract (Rust ↔ TS)

All new commands live in `apps/desktop/src-tauri/src/main.rs` (thin adapters) and call `devdeck-core` (`crates/app-core/src/metrics/`). They are added to `generate_handler!` and to `api/*.ts` in the same commit. All structs use `#[serde(rename_all = "camelCase")]`. Every measurement is `Option<_>`, serialised as `null`, which means unknown.

### 5.1 `machine_snapshot` → `MachineSnapshot`

```rust
pub struct MachineSnapshot {
    pub ts: u64,                      // unix seconds
    pub cpu_percent: Option<f32>,     // 0..=100, global usage
    pub mem_used_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
    pub cpu_temp_c: Option<f32>,      // CPU package sensor; None if no CPU-labelled sensor
    pub disk_free_bytes: Option<u64>, // filesystem holding the user's home dir
    pub disk_total_bytes: Option<u64>,
    pub battery: Option<BatteryInfo>, // None = no battery OR reader unavailable, see `battery_status`
    pub battery_status: BatteryStatus,
}
pub enum BatteryStatus { Present, NoBattery, Unknown }
pub struct BatteryInfo {
    pub percent: f32,
    pub state: BatteryState,                 // charging | discharging | full | notCharging | unknown
    pub charge_limit_percent: Option<f32>,
    pub health_percent: Option<f32>,
}
```
```ts
export type BatteryState = 'charging' | 'discharging' | 'full' | 'notCharging' | 'unknown';
export interface MachineSnapshot {
  ts: number; cpuPercent: number | null; memUsedBytes: number | null; memTotalBytes: number | null;
  cpuTempC: number | null; diskFreeBytes: number | null; diskTotalBytes: number | null;
  battery: { percent: number; state: BatteryState; chargeLimitPercent: number | null; healthPercent: number | null } | null;
  batteryStatus: 'present' | 'noBattery' | 'unknown';
}
```
Event `machine://sample` carries the same payload every 2 s.

### 5.2 `machine_history { range }` → `MachineHistory`

```rust
#[serde(rename_all = "camelCase")] pub enum Range { #[serde(rename = "1h")] H1, #[serde(rename = "6h")] H6, #[serde(rename = "24h")] H24 }
pub struct MachineHistory { pub step_seconds: u32, pub oldest_ts: Option<u64>, pub points: Vec<HistoryPoint> }
pub struct HistoryPoint {
    pub ts: u64,
    pub cpu_percent: Option<f32>, pub cpu_percent_max: Option<f32>,
    pub mem_used_bytes: Option<u64>,
    pub cpu_temp_c: Option<f32>, pub cpu_temp_c_max: Option<f32>,
    pub disk_free_bytes: Option<u64>,
}
```
- `1h`: raw 5 s points down-sampled to 30 s → ≤ 120 points.
- `6h`: 1 min aggregates down-sampled to 3 min → ≤ 120 points.
- `24h`: 1 min aggregates down-sampled to 12 min → ≤ 120 points.
- Down-sampling uses the average for `*` and the max for `*_max`. Health uses `cpu_temp_c_max`, so a short spike is not averaged away. `health.ts` counts minutes ≥ 85 from `cpu_temp_c_max` × `step_seconds`.
- Unknown range string → a command error (typed). It must never panic.

### 5.3 `machine_disk_writes` → `DiskWrites`

```rust
pub struct DiskWrites { pub today_bytes: Option<u64>, pub days: Vec<DayWrites> /* oldest→newest, ≤7, today last */ }
pub struct DayWrites { pub date: String /* YYYY-MM-DD local */, pub bytes: Option<u64> /* None = no data that day */ }
```
- Counting: every 60 s, read the cumulative written bytes per physical disk from `sysinfo` (the per-disk usage counters), sum them, and add the delta since the last reading to today's row. A counter that went backwards (reboot or device change) counts the new value as the delta. The first reading after start only sets the baseline.
- Persistence (owner decision D7): new migration `crates/persistence/migrations/0011_machine_disk_writes.sql`:
  ```sql
  CREATE TABLE machine_disk_writes (
      day TEXT PRIMARY KEY,          -- 'YYYY-MM-DD' local date
      bytes INTEGER NOT NULL CHECK (bytes >= 0),
      updated_at INTEGER NOT NULL    -- unix seconds
  );
  ```
  Upsert with bound parameters in `devdeck-persistence`. Keep 30 days and prune older rows in the same transaction. No raw device names or paths are stored. Verify on a fresh DB and on an upgrade from migration 0010.
- If the installed `sysinfo` version exposes no per-disk write counter on a platform, return `today_bytes: None` and the UI shows `Disk writes unknown`.

### 5.4 `project_git_log { id, limit }` → `GitLog`

```rust
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GitLog { Ready { commits: Vec<GitCommit> }, NotRepository, DirectoryUnavailable, Unborn, TimedOut, OutputLimit, Failed }
pub struct GitCommit { pub sha: String /* full */, pub summary: String, pub author: String, pub time_secs: i64, pub pushed: Option<bool> /* None = no upstream */ }
```
- Reuse `git.rs`: `GIT` (`/usr/bin/git` today; keep the existing resolution), `run_git`, `STATUS_TIMEOUT`, `OUTPUT_LIMIT` and the same environment hardening as `project_git_status`. Arguments are passed separately and never through a shell. Use `git log -n <limit> --format=%H%x1f%s%x1f%an%x1f%ct%x1e`.
- `limit` is clamped to `1..=20`.
- `summary` and `author` go through the same sanitising as media text (`media::sanitize_text` or a shared helper). Bound them to 200/100 characters.
- `pushed`: a commit is not pushed if it appears in `git rev-list @{upstream}..HEAD` (bounded by the same limit). No upstream → `None`.
- Untrusted repository content: no hooks run, no pager, no config-driven external commands. Read-only plumbing only. Tests use a temporary repository.

### 5.5 Existing commands reused unchanged

`media_now_playing` → `NowPlaying`, `project_list` → `Project[]` and `project_git_status` → `GitInspection` (types already in `terminal-api.ts`). Media controls (`media_control`) are **not** part of phase 2 (FE-25 optional, after review). Systems without the supported media interface return `unavailable`, which the UI shows as "Not available on this system".

## 6. Ring-buffer history (Rust, `crates/app-core/src/metrics/history.rs`)

```rust
pub struct Ring<T> { buf: Box<[Option<T>]>, head: usize, len: usize }   // fixed capacity, no realloc
impl<T: Copy> Ring<T> { fn with_capacity(n: usize) -> Self; fn push(&mut self, v: T); fn iter(&self) -> impl Iterator<Item = &T> /* oldest→newest */ }

pub struct History {
    raw: Ring<Sample>,          // 5 s samples, capacity 720  (= 1 h)
    minute: Ring<MinuteAgg>,    // 60 s aggregates, capacity 1440 (= 24 h), avg + max per field
    pending: MinuteAccumulator, // folds raw samples into the current minute
}
```
- Memory only (owner decision D8). Lost on restart. The UI handles short history (spec §3).
- **Sampler:** a dedicated `std::thread` (sysinfo calls block) owned by a `MetricsService` in `devdeck-core`.
  - It samples every 2 s for the live snapshot and emits the event. It pushes into `raw` every 5 s and closes a minute aggregate every 60 s.
  - Shared state is `Arc<Mutex<History>>`. The lock is never held across `.await`, and command handlers copy the data out under the lock.
  - Shutdown: an `AtomicBool` stop flag + `JoinHandle`, joined on app exit with a bounded wait (≤ 3 s).
  - A `trait Sampler { fn sample(&mut self) -> RawReading; }` with a `SysinfoSampler` and a `FakeSampler` for unit tests.
- Gaps (sleep/suspend): if the wall clock jumped more than 3 × step, insert one `None` point so the sparkline breaks instead of drawing a false line.
- CPU temperature: choose a `sysinfo` component whose label matches a CPU-package pattern (case-insensitive list in one constant). If none matches → `None`. **Never** fall back to "max of all sensors".

## 7. Harness interface (`src/api/harness.ts`), deferred (D20)

Not built in phase 2. This section is the planned contract for FE-D1…FE-D3.

The harness is the source of truth. DevDeck displays its state and sends the owner's decisions back. Until `devdeck-harness` exposes an API, the app uses a typed mock behind one interface.

```ts
export type AgentRole = 'lead' | 'coder' | 'reviewer' | 'watchdog';
export type AgentStatus = 'working' | 'waiting' | 'done' | 'failed' | 'sleeping';
export interface HarnessSummary {
  project: string; state: 'running' | 'paused' | 'stopped' | 'unknown';
  tasksDone: number; tasksTotal: number; needsYou: number; handled: number;
  agentsWorking: number; agentsTotal: number; diskGuardGb: number | null;
  quota: { provider: string; window: string; usedPercent: number | null; resetsAt: number | null; note?: string }[];
  updatedAt: number;
}
export interface Agent { id: string; name: string; role: AgentRole; status: AgentStatus; taskId: string | null; activity: string }
export interface DecisionOption { id: string; label: string; recommended: boolean }
export interface Decision {
  id: string; taskId: string; category: 'security' | 'dependency' | 'scope' | 'other';
  raisedBy: string; raisedAt: number; title: string; question: string; context: string;
  why: string; options: DecisionOption[];
}
export interface HandledItem { id: string; taskId: string; at: number; summary: string; by: string }
export interface HarnessSource {
  readonly kind: 'mock' | 'live';
  projects(): Promise<string[]>;
  summary(project: string): Promise<HarnessSummary>;
  agents(project: string): Promise<Agent[]>;
  decisions(project: string): Promise<Decision[]>;     // "Needs you", expected 0–1
  handled(project: string): Promise<HandledItem[]>;    // "Handled by harness" log
  sendDecision(decisionId: string, optionId: string): Promise<void>;
}
export const harness: HarnessSource = mockHarness;     // single switch point
```

- `mockHarness` returns deep-copied fixtures. `sendDecision` removes the decision from the in-memory list, appends a `HandledItem` `by: 'you'`, and resolves. It makes **no** network calls and writes no files.
- Fixture provider names (Claude, Codex, Gemini) are product names of AI tools, not OS names. That is allowed, and they are labelled sample data in the UI.
- Every view shows the `Sample data` marker while `harness.kind === 'mock'`.
- Replacing the mock later means one new `liveHarness` implementation plus the one-line switch. No component changes.

## 8. Theme

`stores/ui.ts` owns `theme: 'System' | 'Dark' | 'Light'` (same values and same localStorage key as the current `useTheme` in `shell.tsx`). `Providers` writes `document.documentElement.dataset.theme = theme.toLowerCase()`. The token CSS handles `system`. xterm keeps its existing theme handling. FE-03 moves the hook without changing its behaviour, and the existing Playwright theme tests must keep passing.
