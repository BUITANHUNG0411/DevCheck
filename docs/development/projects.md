# Project registration

Projects accepts an absolute local directory path. Registration resolves aliases to a single canonical path, and SQLite assigns a stable project ID. Re-registering the same canonical path returns that ID. Migration 0003 adds a projects table and preserves the terminal and settings records.

Discovery lists immediate subdirectories of a chosen root for explicit registration. It checks at most 1,024 entries for candidates and reports when more entries remain. Linux `openat2` constrains traversal beneath the root and rejects symlinks and mount crossings, including bind mounts. Discovery rejects procfs and sysfs as roots.

The Projects view rechecks availability when opened or refreshed. Launch and restart revalidate the registered path and reject a missing directory, a non-directory, or a path redirected by a symlink. The PTY child changes into the open directory, then checks that the registered path still resolves to the same device and inode before executing systemd-run. A rename or replacement during launch fails with a stale-directory error.

Run `python3 tools/devdeck_verify/task-013-native.py` on Fedora with an active systemd user manager, an X11 or XWayland display with an EWMH window manager, `xprop`, `tauri-driver`, `WebKitWebDriver`, and installed desktop dependencies. It verifies discovery and confirmation, the real PTY working directory, unavailable state after removal, and scope cleanup through the production WebView.

## Git status

Register the root of a Git working tree and choose **Git status** to inspect its current branch, upstream divergence and changed paths. Divergence uses local tracking refs. The two porcelain status positions describe index and worktree changes. The view also shows untracked paths and conflicts. Changes inside an initialized submodule appear as a modification to the submodule path in the parent. Register a submodule separately to inspect individual files.

Inspection runs Fedora's `/usr/bin/git` with optional locks, prompts, lazy fetches, filesystem monitors, and the untracked cache disabled. Git applies built-in text conversions and disables the filter drivers found in the parent and initialized submodules. DevDeck discards status if the filter keys, filesystem monitor settings, or submodule list differ between checks. It compares each status with branch readings taken before and after, and retries once if they disagree. Inspection shares a three-second deadline across both attempts, kills the active Git process group on timeout, and limits status output to 256 KiB and diagnostics per command to 8 KiB. Paths retain their original bytes through IPC.

Run `python3 tools/devdeck_verify/task-014-native.py` with the same Fedora desktop prerequisites and Git to verify the Projects view calls the native command and displays an unborn branch and an untracked filename containing a newline.
