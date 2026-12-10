---
paths:
  - "apps/desktop/src/api/**"
  - "apps/desktop/src/queries/**"
  - "apps/desktop/src/stores/**"
  - "apps/desktop/src/mocks/**"
  - "apps/desktop/src/features/**"
---

# Frontend data and state

Contract: `docs/frontend/ARCHITECTURE.md` §4–§7.

## IPC lives in `src/api/` only

```ts
// Do: src/api/machine.ts
export const machineApi = {
  history: (range: Range) => invoke<MachineHistory>('machine_history', { range }),
};
// Don't: invoke() in a component, hook, store or lib file
useEffect(() => { invoke('machine_history', { range }) }, []);
```

- `terminal-api.ts` keeps its existing exports. Moved functions are re-exported from it so old imports keep working.
- A new or changed command updates, in one commit: the Rust struct, `generate_handler!`, the TS type in `src/api/`, and ARCHITECTURE §5.
- TS types mirror Rust exactly: camelCase, `Option` → `T | null`, enums as string unions. Don't add optional `?` where Rust always sends `null`.

## Server data → TanStack Query, UI state → Zustand

```ts
// Do
const range = useUi(s => s.range);
const history = useQuery({ queryKey: keys.machine.history(range), queryFn: () => machineApi.history(range), refetchInterval: 60_000 });
// Don't
useUi.setState({ cpuHistory: await machineApi.history(range) });   // backend data in Zustand
const [snapshot, setSnapshot] = useState(); setInterval(poll, 2000); // hand-rolled polling
```

- Query keys come from `src/queries/keys.ts` only. Intervals follow the ARCHITECTURE §4 table. Background refetch is off.
- Events (`machine://sample`) are bridged once in `Providers` with `setQueryData`. Unlisten on unmount.

## Unknown is `null`, never a number

- Pass `null` through to `ValueOrUnknown`. Never coerce it to `0`, `''` or the last good value without marking it stale.
- The browser preview (no Tauri) returns the **unavailable** state, not sample numbers. Playwright tests mock IPC explicitly in the test, never in app code.

## The harness is always behind `HarnessSource`

- Components use `harness` from `src/api/harness.ts` through query hooks. They never import `mocks/` directly.
- While `harness.kind === 'mock'`, every harness view shows the `Sample data` marker.
- `sendDecision` is a mutation (`useMutation`) that invalidates `['harness', …]` on success.

## Forbidden

- Network: `fetch`, `XMLHttpRequest`, `WebSocket`, `EventSource`, remote `<img src>`, CDN fonts. The CSP must stay as it is.
- Secrets: never read, display or log env vars, tokens, credential files or full home paths. Don't `console.log` IPC payloads in committed code.
- localStorage holds only the keys in ARCHITECTURE §4 (UI preferences). It never holds backend data.
