# Application shell

TASK-011 adds Overview, Terminal, Projects, Focus, Agents, and Settings. Overview and Terminal share the existing session list and terminal view. Navigating away hides the active terminal while preserving its selection and output. Tab and Enter operate shell navigation. The skip link and view changes focus the destination heading. Ctrl+F6 returns focus from xterm input to the terminal toolbar.

Settings stores the selected appearance in WebView local storage as `devdeck.theme`. System follows the OS color scheme. The terminal console uses its own dark palette and follows the OS reduced-motion preference for cursor blinking. The Overview uses terminal list results for its live count and distinguishes loading, an empty list, and list errors. Browser preview shows the terminal service as unavailable. Projects, Focus, and Agents show unavailable states until their integrations are implemented. Now playing reads MPRIS through the Rust backend (see [now-playing.md](now-playing.md)) and shows unavailable in browser preview.

## Verification

From `apps/desktop`, run `npm run build` and `npm test` with Node 22.14.0, the locked frontend dependencies, and the Playwright Chromium binary and runtime libraries available locally. The browser suite intercepts requests and serves the built assets from memory. It uses mock terminal IPC and requires no server, app backend, or shell process. The existing production stylesheet regression runs as part of the same command.

At revision `db93c8b5feba97fcae39cc980ddcf5c78fc8df73`, the implementation checkout lacked npm and the locked frontend dependencies. Both npm commands exited 127 at command lookup. The TypeScript transpiler bundled with VS Code reported zero diagnostics across the seven configured source and test files. Full type checking, production bundling, and browser acceptance require a runner with the prerequisites above. The existing CI and coordinator commands also need a locally provisioned Playwright browser. Native WebView and IPC verification is tracked in TASK-010.
