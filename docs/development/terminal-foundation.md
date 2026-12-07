# Terminal foundation implementation plan

The DevDeck master specification defines Fedora Linux, local persistence, a real PTY, and a shared engine for both terminal views.

1. Establish the Cargo workspace, React desktop app, Tauri command boundary, SQLx migrations, tracing, and CI. Verify the backend independently of WebKitGTK.
2. Implement a PTY session service that owns child handles, validates transitions, and exposes bounded byte reads with an offset. Verify isolation, terminal geometry, control input, and exit status with real shells.
3. Persist initial metadata before launching a process. Persist ordered lifecycle changes and recover interrupted rows as Lost while holding a per-data-directory lock. Verify recovery against a temporary database.
4. Connect xterm.js to the shared service. Verify creation, switching, splitting, resizing, search, restart, and switching between the two views.
5. Build and launch on Fedora and run the frontend and backend checks in CI.

Process ownership comes from the child handle created by DevDeck. Terminal output stays in memory. Session restart starts a fresh process with a new session ID so readers can never confuse old and new output.
