---
paths:
  - "apps/desktop/src/**"
  - "apps/desktop/tests/**"
  - "apps/desktop/*.json"
  - "apps/desktop/*.ts"
  - "apps/desktop/index.html"
---

# Frontend rules (React 19, TypeScript 5.9, Vite 7, xterm.js 6)

- React owns rendering and interaction state only. All Tauri calls go through `src/terminal-api.ts`; keep command names and payload types aligned with `generate_handler!` in `apps/desktop/src-tauri/src/main.rs` and change both sides together.
- Session lifecycle decisions stay in the backend. Handle loading, failure and disconnected states.
- Clean up timers, listeners and xterm instances on unmount. Changed UI needs keyboard navigation, visible focus and accessible labels.
- `npm run build` runs `tsc --noEmit && vite build`; `npm test` runs Playwright (`tests/build.spec.ts`, `tests/shell.spec.ts`) and must discover real tests. Run `npm ci`/`npm install` only when approved (it changes `node_modules`; never alter `package-lock.json` without approval).
- Playwright in a plain browser does not prove native IPC or WebView behaviour; those need a desktop build on Fedora.
