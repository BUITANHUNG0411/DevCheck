# Project registration

Projects accepts an absolute local directory path. Registration resolves aliases to a single canonical path, and SQLite assigns a stable project ID. Re-registering the same canonical path returns that ID. Migration 0003 adds a projects table and preserves the terminal and settings records.

Discovery lists immediate subdirectories of a chosen root for explicit registration. It checks at most 1,024 entries for candidates and reports when more entries remain. Linux `openat2` constrains traversal beneath the root and rejects symlinks and mount crossings, including bind mounts. Discovery rejects procfs and sysfs as roots.

The Projects view rechecks availability when opened or refreshed. Launch and restart revalidate the registered path and reject a missing directory, a non-directory, or a path redirected by a symlink. The PTY child changes into the open directory, then checks that the registered path still resolves to the same device and inode before executing systemd-run. A rename or replacement during launch fails with a stale-directory error.

Run `python3 tools/devdeck_verify/task-013-native.py` on Fedora with an active systemd user manager, an X11 or XWayland display with an EWMH window manager, `xprop`, `tauri-driver`, `WebKitWebDriver`, and installed desktop dependencies. It verifies discovery and confirmation, the real PTY working directory, unavailable state after removal, and scope cleanup through the production WebView.
