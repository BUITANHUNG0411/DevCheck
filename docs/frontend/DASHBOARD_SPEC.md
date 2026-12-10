# Dashboard specification (frontend phase 2)

Status: approved plan, 2026-12-10. The source mockup is the claude.ai canvas `WKKmb3iBoeuFFE2zNQMPcH` (artboard `Dashboard.dc.html`). Where this file and the mockup disagree, this file wins. Types and commands are defined in [ARCHITECTURE.md](ARCHITECTURE.md). Build order is in [TASKS.md](TASKS.md).

## 0. Global rules for every card

| Rule | Detail |
| --- | --- |
| Honest data | A value the backend cannot read is `null` and renders as `—` with the word `unknown` in the accessible name. Never show `0`, a guess, or sample data outside the mock harness. |
| Generic wording | Public, cross-platform app. No OS, distribution, desktop-environment or vendor names or logos in UI copy. Say "music player", "CPU temperature", "this system". |
| No network | Every value comes from local Tauri commands or the typed mock harness. No `fetch`, no remote images, no album art URLs. |
| No secrets | Never display or log environment variables, tokens, credential files or full home paths. Shorten paths to the project name. |
| Units | Bytes in decimal units: `1 GB = 10^9 bytes`, `1 TB = 10^12 bytes`. Percent is rounded to an integer. Temperature is in `°C` with no decimals. Memory has one decimal place (`16.7 GB`). Disk free has none (`412 GB`), or one decimal below 10 GB. Times use the local 24 h clock `HH:MM`. |
| Number style | `font-variant-numeric: tabular-nums` on all numbers. A unit sits next to the number in `text-secondary`, at a smaller size. |
| States | Every card defines **loading** (skeleton bars, `aria-busy="true"`), **unknown** (per field), **unavailable** (the whole source is absent, e.g. browser preview or no music support), **empty** (a source works but has nothing) and **error** (the source failed; short message plus `Retry` where retry makes sense). These five states must look different. |
| Status words | Only `done`, `working`, `waiting`, `failed`, `sleeping` for agent/task state. Health uses its own three labels (section 6). Colour is always paired with a word or icon. |
| Theme | Dark is the default. Light, dark and system come from `data-theme` on `<html>`. Cards use only semantic tokens (`bg-card`, `text-foreground`, `text-muted-foreground`, `border-border`, `--status-*-bg/fg`), so no per-card dark variants are needed. |
| Motion | Only duration tokens are used. With reduced motion there are no sparkline transitions and no mascot animation (the mascot SVGs already gate theirs). |

## 1. Page layout

```
┌ header: logo · "DevDeck" · tagline · harness pill · theme button ───────────┐
├ nav ─────┬ main ─────────────────────────────────────────────────────────────┤
│Dashboard │ H1 "Dashboard" + verdict headline           [1h|6h|24h] switch   │
│Workspace1│ ┌CPU load┐ ┌Memory in use┐ ┌CPU temperature┐ ┌Disk free┐        │
│Terminal  │ ┌Machine health (+battery, disk writes)┐ ┌Harness summary┐      │
│Projects  │ ┌Git status + recent commits┐        ┌Now playing┐             │
│Focus     │                                                                 │
│Settings  │                                                                 │
├ status bar: branch ↑n · tasks done · machine verdict · "updated HH:MM" ───────┤
```

- Navigation: rename `Overview` to **Dashboard** and `Agents` to **Workspace**. Terminal, Projects, Focus and Settings are kept. Workspace shows a count badge from the harness "needs you" count (hidden when 0, `aria-label="1 decision waits for you"`).
- Metric grid: `grid-template-columns: repeat(auto-fit, minmax(220px, 1fr))`, gap `space-3`. That is 4 columns at ≥ 1100 px of content width, then 2, then 1.
- Lower rows: `repeat(auto-fit, minmax(340px, 1fr))`. That is 2 columns on wide windows and 1 on narrow ones.
- Narrow width: below 640 px window width the nav collapses to `--sidebar-collapsed-width` (icons with `aria-label`s and a tooltip). Everything is a single column. The range switch wraps under the title. Nothing scrolls horizontally except a long commit line, which truncates with an ellipsis and keeps the full text in `title`.
- The verdict headline under H1 combines the health verdict with the decision count: `All quiet.` when health is Safe and there are 0 decisions. Otherwise `<health label> · <n> decision(s) wait for you in Workspace.` When the count is 0 the second part is omitted. When health is unknown: `Machine health unknown.`

## 2. Range switch (1h / 6h / 24h)

| Item | Value |
| --- | --- |
| Purpose | Selects the window for the 4 metric sparklines, their trend line and their sub-line. It does **not** change the health verdict, which is always the last 6 h. |
| State | Zustand `ui.range`, default `6h`, persisted in localStorage `devdeck.dashboard.range`. |
| Control | `role="group" aria-label="Chart time range"` with three `<button aria-pressed>`. Arrow Left/Right move between buttons. Enter or Space selects. |
| Effect | Refetch `machine_history{range}` (Query key `['machine','history',range]`). |

## 3. Metric cards (CPU load, Memory in use, CPU temperature, Disk free)

Shared anatomy (`MetricCard` = `StatCard` + `Sparkline`):

1. Header: an icon tile (`machine-cpu|ram|temperature|disk`), an uppercase label, and on the right `now` or, when hovering a point, that point's `HH:MM`.
2. The big value and its unit.
3. Trend line: `↑ n <unit> vs <range> ago` or `↓ …`, or `no change vs …`. This compares the first and last point of the window. It is hidden when fewer than 2 points exist.
4. Sub-line (per card, below).
5. Sparkline, 56 px high: an area under the line, a hover/focus crosshair and a dot.

| Card | Field | Type / unit | Source | Sub-line |
| --- | --- | --- | --- | --- |
| CPU load | `cpuPercent` | number 0–100, `%` | snapshot + history | `avg N% over <range>` |
| Memory in use | `memUsedBytes`, `memTotalBytes` | bytes → `GB`, 1 dp | snapshot + history | `of T GB · P% used` |
| CPU temperature | `cpuTempC` | number, `°C` | snapshot + history | `peak N °C over <range>` |
| Disk free | `diskFreeBytes`, `diskTotalBytes` | bytes → `GB` (total in TB when ≥ 1000 GB) | snapshot + history | `of T` plus ` · cleanup starts below N GB` only when the harness reports a disk-guard threshold (`HarnessSummary.diskGuardGb`, mock for now). Never hard-code it. |

- Disk free measures the filesystem that holds the user's home directory (the generic "main disk"). The label is `Disk free`, never a device or mount name.
- **Refresh:** the backend samples every 2 s and emits `machine://sample`. The card shows the latest sample. History is refetched when the range changes and on mount. The 1h window refetches every 30 s and 6h/24h every 60 s, so new points append.
- **Loading:** skeleton for the value, trend and sparkline.
- **Unknown:** the value is `—`, the unit is hidden, and the sub-line reads `Not available on this system`. The sparkline is replaced by a flat dashed baseline with `aria-label="No data"`. This is typical for temperature on some machines and in virtual machines.
- **Short history:** the app was started less than one window ago. The sparkline draws only the points it has, right-aligned. The trend line says `vs HH:MM` (the oldest sample time) instead of `vs 6 h ago`.
- **Error:** the command failed. The value is `—`, a `state-label failed` line reads `Could not read machine data`, and there is a `Retry` button (refetch).
- **Unavailable (browser preview):** `Unavailable · requires the desktop app`.
- **Sparkline colour:** `--action-accent`. The temperature sparkline uses `--status-waiting` when the verdict is Should rest and `--status-failed` when Too hot. The text verdict is still shown elsewhere, so colour is not the only signal.
- **Interactions:**
  - Hover or keyboard focus on the sparkline (it is focusable, `tabIndex=0`) shows a readout. Arrow Left/Right move the point and Escape clears it.
  - The header's `now` changes to the point's time and the big value shows that point.
  - Leaving restores `now`.
- **Accessibility:** the sparkline has `role="img"` and `aria-label="CPU load over the last 6 h, from 41 to 25 %"`. The big value is plain text. Hover-only readouts are also reachable by keyboard.

## 4. Machine health card

**Purpose:** a single answer to "Can I leave the machine running agents for days?", judged by the Watchdog.

| Field | Type | Source |
| --- | --- | --- |
| `verdict` | `'safe' \| 'rest' \| 'hot' \| 'unknown'` | computed in `lib/health.ts` from `machine_history{range:'6h'}` |
| `peakTempC` | number? | max of `cpuTempC` over the last 6 h |
| `minutesAtOrAbove85` | number? | count of samples ≥ 85 °C × the sample step, in minutes |
| `avgCpuPercent` | number? | mean `cpuPercent` over the last 6 h |
| `coverageMinutes` | number | minutes of history available |

### 4.1 Health thresholds

Constants live in `lib/health.ts` (owner decision: constants, not settings).

| Verdict | Condition (evaluated top to bottom, last 6 h) | Label | Badge (status pair) | Mascot | Explanation line |
| --- | --- | --- | --- | --- | --- |
| unknown | no temperature samples **or** `coverageMinutes < 30` | `Not enough data yet` (no sensor: `Temperature unknown`) | sleeping | `watchdog-sleeping` | `Health needs 30 minutes of readings.` / `This system does not report CPU temperature.` |
| hot | `peakTempC ≥ 95` | `Too hot` | failed | `watchdog-failed` | `Reached N °C. Let it cool below 80 °C before long runs.` |
| rest | `minutesAtOrAbove85 ≥ 30` | `Should rest` | waiting | `watchdog-waiting` | `Warm for a long stretch (N min at 85 °C or above).` |
| safe | otherwise | `Safe for multi-day runs` | done | `watchdog-done` | `Cool and steady.` |

Check rows under the verdict show a coloured dot, a name and a value.

| Row | Value text | Dot |
| --- | --- | --- |
| Peak temperature | `N °C (rest at 85, stop at 95)` | failed if ≥ 95, waiting if ≥ 85, else done; sleeping if unknown |
| Time at 85 °C or above | `N min` | waiting if ≥ 30, else done |
| Average CPU load | `N%` | waiting if ≥ 85, else done |

Notes:
- DevDeck only **displays** the verdict. The mockup's "Watchdog will pause new tasks" wording belongs to the harness. Show it only when the harness reports that it paused, which is the mock for now.
- The Watchdog mascot is 64 px with `alt=""` (decorative), because the verdict text carries the meaning.
- **Refresh:** recomputed whenever the 6 h history query updates (every 60 s).
- **Error:** the whole card shows `Could not read machine data` with `Retry`.
- **Unavailable:** browser preview.

### 4.2 Battery panel (inside the health card)

| Field | Type / unit | Notes |
| --- | --- | --- |
| `percent` | 0–100 `%` | big number |
| `state` | `'charging' \| 'discharging' \| 'full' \| 'notCharging' \| 'unknown'` | shown as `plugged in` (charging, full or notCharging) or `on battery` |
| `chargeLimitPercent` | number? | `Charge limit 80%` only when reported |
| `healthPercent` | number? | `health 91%` only when reported (full-charge capacity ÷ design capacity) |

- Progress bar fill: `--status-done` above 20 %, `--status-waiting` from 10 to 20 %, `--status-failed` below 10 %, always alongside the number.
- No battery present (desktop): the panel shows `No battery` in muted text. This is not an error.
- Unknown: the battery reader failed or the system does not report a battery state. Show `—` and `Battery unknown`.
- Refresh with each snapshot (2 s event).

### 4.3 Disk writes per day (inside the health card)

| Field | Type / unit | Notes |
| --- | --- | --- |
| `todayBytes` | bytes → `GB` | writes since local midnight, all physical disks |
| `days[7]` | `{date: 'YYYY-MM-DD', bytes}` | stored in SQLite (owner decision D7), today last |
| `avg7Bytes` | bytes | mean of the stored days, excluding today, shown when ≥ 1 full day exists |

- The bar chart is 22 px high, with 7 bars. Today uses `--action-accent` and older days `--border-strong`. Each bar has a `title` such as `2 days ago: 155 GB`. The chart has `role="img"` with an aria-label that lists all values.
- **Do not show** a drive lifetime estimate. There is no reliable endurance rating, so it is never faked.
- Missing days (app not running) are shown as empty bars labelled `no data`, not as 0.
- Unknown (counters not readable): `—` and `Disk writes unknown`.
- Refresh: `machine_disk_writes` every 60 s.

## 5. Harness summary card (deferred until devdeck-harness exists, D20)

Not built in phase 2 (see TASKS.md "Deferred"). Until then the card is absent, and the header harness pill and the status-bar task item are hidden.

**Purpose:** progress of the autonomous harness at a glance. DevDeck displays only. All data comes from the `HarnessSource` interface (ARCHITECTURE §6). Phase 2 uses `mockHarness`.

| Field | Type | Display |
| --- | --- | --- |
| `project` | string | header `Harness · <project>` |
| `state` | `'running' \| 'paused' \| 'stopped' \| 'unknown'` | header pill `harness running` (working pair) / `paused` (waiting) / `stopped` (sleeping) |
| `tasksDone`, `tasksTotal` | int | `26/30 tasks done`, a percentage and a progress bar (`--action-accent`) |
| `needsYou` | int | waiting-pair tile; a link to Workspace filtered on Needs you |
| `handled` | int | neutral tile `Handled by harness` |
| `agentsWorking`, `agentsTotal` | int | neutral tile `4/5 Agents working` |
| `agents[]` | `{id, name, role, status}` | 32 px mascots (`<role>-<status>.svg`), `title` and `alt` set to `Coder B · waiting` |
| `quota[]` | `{provider, window, usedPercent \| null, resetsAt \| null, note?}` | bars filled with `--action-accent` below 60 %, waiting 60–84 %, failed at 85 % or more. `null` shows `?` and `unknown`. |

- Mock label: while the source is the mock, the card footer reads `Sample data — harness not connected` and the header pill reads `harness: sample`. Users must never mistake mock data for real data.
- Empty: harness connected but no tasks: `No tasks yet`.
- Error: `Harness data unavailable` (real source only).
- Interactions: `Open workspace` link, and the Needs-you tile → Workspace. They are keyboard reachable.
- Refresh: mock is static. The real source will be event-driven later (out of scope).

## 6. Git status card

**Purpose:** branch state and recent work for the selected project.

| Field | Type | Source |
| --- | --- | --- |
| project name | string | `project_list` + Zustand `ui.selectedProjectId` (default: first registered project) |
| `head` | branch / unborn / detached | `project_git_status` |
| `ahead`, `behind` | int? | `upstream` from `project_git_status` |
| `changedFiles` | int | `status.changes.length` |
| `commits[≤5]` | `{sha (7 chars), summary, author, timeSecs, pushed}` | new `project_git_log{id, limit:5}` |

Display:
- Branch name in mono. Pills read `↑3 not pushed` (waiting pair when > 0, else neutral), `↓0 behind` and `2 files changed`.
- No upstream: a single pill `no upstream`.
- Detached: `detached at abc1234`.
- Unborn: `<branch> · no commits yet`.
- Commit rows show a dot (done = pushed, waiting = not pushed), the sha, the summary truncated with the full text in `title`, and `author · HH:MM` (or `D Mon` if older than today). Below the rows, a legend line names the dot meanings in words.

States:
- **No project registered:** empty state `No project selected` with a link to Projects.
- **Not a repository:** `Not a Git repository`.
- `directoryUnavailable` → `Project folder not found`.
- `timedOut` / `outputLimit` / `unstableObservation` / `repositoryChanged` → `Git status is busy, retrying…`. Retry automatically on the next interval.
- `failed` → `Could not read Git status` + `Retry`.
- Browser preview: unavailable.

Refresh: every 10 s while the Dashboard is visible, plus on window focus. Paused when the page is hidden.

Interactions: a project switcher (the same Zustand value as Workspace) when more than one project exists. `See diffs` is **disabled with the tooltip `Coming later`** until a diff view exists. Do not invent one.

## 7. Now playing card (read-only in phase 2)

| Field | Type | Source |
| --- | --- | --- |
| `title`, `artist` | string (sanitized by the backend) | `media_now_playing` |
| `player` | string | as above, shown muted |
| `state` | `'playing' \| 'paused' \| 'stopped'` | as above, shown as text + `music-play/pause` icon |

- Layout: a 112 px tile with the `music-note` icon (never album art, no network), then title (one line, ellipsis), `artist · player`, and the state word.
- Album, position, length and transport controls are **not in phase 2** (owner decision: optional task FE-23 after review).
- **Unavailable:** the backend returns `unavailable`. This happens on systems without the supported media interface, in the browser preview, or when the session bus is unreadable. Text: `Not available on this system`, muted, **not** an error style.
- **Empty:** `ready` with `track: null` → `Nothing playing`.
- **Error:** the command threw → `Could not read the music player` (failed label) and keep polling.
- Unknown fields: an empty title → `Untitled`, an empty artist → `Unknown artist`. This matches today's behaviour in `shell.tsx`.
- Refresh: 2 s polling. This is the existing behaviour, now via a Query `refetchInterval: 2000`.
- Footer: `From the music player already running on your computer.`

## 8. Status bar

24 px (`--statusbar-height`), mono, `text-2xs`. Items left to right:

1. `⎇ <branch> ↑n` from Git, hidden when no project.
2. `<done>/<total> tasks done` from the harness, prefixed `sample ·` while mocked.
3. `machine: <verdict label>`.
4. Right side: `updated HH:MM` (time of the last machine sample).

Each item is plain text inside `role="status"` with `aria-live="off"`, so it does not chatter. It wraps on narrow width.

## 9. Accessibility checklist (all cards)

- One `<h1>` per page. Each card is a `<section aria-labelledby>` with an `<h2>` (styled as the small uppercase label).
- Every interactive element is a real `<button>` or `<a>`, with a visible focus ring (`ring-ring` + offset) and a target of 44×32 px minimum.
- Charts: `role="img"` + a text summary. The data is also available as text (big value, sub-line).
- Live regions: only error banners use `role="alert"`. Values do not announce every 2 s.
- Contrast: only the token pairs listed in the design-system README.
- Verified in both themes and at 360, 800 and 1440 px widths.
