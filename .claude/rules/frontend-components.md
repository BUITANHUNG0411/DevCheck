---
paths:
  - "apps/desktop/src/components/**"
  - "apps/desktop/src/features/**"
  - "apps/desktop/src/app/**"
---

# Frontend components

Contract: `docs/frontend/ARCHITECTURE.md` §2–§3. Spec: `docs/frontend/DASHBOARD_SPEC.md`.

## Where things go

| Kind | Folder | Calls IPC/queries? |
| --- | --- | --- |
| shadcn primitive | `src/components/ui/` | never |
| Shared presentational (Card, StatCard, Sparkline…) | `src/components/` | never |
| Feature card / page | `src/features/<feature>/` | yes, through `src/queries/*` hooks only |
| Pure logic | `src/lib/` | never (no React, no IPC) |

```tsx
// Do: feature maps query → presentational
export function NowPlayingCard() {
  const q = useNowPlaying();
  if (q.isPending) return <Card title="Now playing" busy><Skeleton /></Card>;
  ...
}
// Don't: presentational component fetching
export function StatCard() { const v = await invoke('machine_snapshot'); ... }
```

## Rules

- One exported component per file, named like the file. Props are a named `type XxxProps` exactly as in ARCHITECTURE §3. Changing a shared prop means updating ARCHITECTURE.md in the same commit.
- Keep files under ~200 lines. If a feature card grows past that, extract a presentational sub-component.
- Every data component renders all five states: loading, unknown, unavailable, empty and error (spec §0). Use `StateMessage`; don't write ad-hoc strings.
- Show `null` with `ValueOrUnknown`. Never `value ?? 0` or `value || 0` for display.

```tsx
// Do
<ValueOrUnknown value={s.cpuTempC == null ? null : formatTempC(s.cpuTempC)} />
// Don't
<span>{Math.round(s.cpuTempC ?? 0)} °C</span>
```

- Format numbers only through `src/lib/format.ts`. Don't use inline `toFixed` in components.
- Copy comes from the spec text. If the spec has no wording, use neutral, generic wording and no OS or vendor names. Add the new text to DASHBOARD_SPEC.md in the same commit.
- Clean up effects: every `setInterval`, `listen` or `addEventListener` is cleared or removed in the effect cleanup. Prefer Query intervals over hand-written timers.
- Never mutate fixtures or props. Use `structuredClone` in mocks.
- The existing `terminal` views (`TerminalView.tsx`, xterm) stay as they are unless a task names them.
