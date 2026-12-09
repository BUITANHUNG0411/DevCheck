# DevDeck user guide

DevDeck is a local-first developer command center for Fedora Linux. It keeps terminals, registered projects, run profiles, focus sessions, now-playing information, interactive AI CLIs and reviewed headless runs in one desktop app. Everything stays on your machine. DevDeck never commits or pushes to Git.

This guide describes what the application does today. Items marked `UNVERIFIED` have not been confirmed on a Fedora desktop and are not release claims. Known limitations are listed at the end and in [RELEASE_NOTES.md](../release/RELEASE_NOTES.md).

## Requirements

- Fedora 45, x86_64, with a desktop session (KDE Plasma Wayland is the verified target in [MASTER_PLAN.md](../MASTER_PLAN.md)).
- Runtime packages declared by the RPM: `gtk3`, `webkit2gtk4.1`, `glib2`, `dbus-libs`, `bash`, `git-core`, `systemd`, `coreutils`, `util-linux`, `python3` (from `apps/desktop/src-tauri/tauri.conf.json`).
- A running systemd user manager. Terminals, AI CLI sessions and run profiles are started in transient user scopes.
- Headless runs also need unprivileged user namespaces, seccomp user notifications and pidfd support. See [Headless runs](#headless-runs-r8).

## Install

The release candidate is a local RPM. Build it with the packaging gate described in [DEVELOPING.md](../development/DEVELOPING.md), then install the file yourself:

```sh
sudo dnf install ./<rpm>
```

`<rpm>` is the RPM produced by the build. Its file name is `DevDeck-0.1.0-1.fc45.x86_64.rpm` (verified on a clean Fedora 45 install, see [docs/development/verification/TASK-027-results.md](../development/verification/TASK-027-results.md)). The RPM installs:

- `/usr/bin/devdeck-desktop`, the application binary;
- a desktop entry under `/usr/share/applications/` and an icon under `/usr/share/icons/hicolor/`;
- `/usr/share/doc/devdeck/about.txt`, the product information page.

The package does not install a service, does not enable lingering and does not change host configuration.

### Upgrading

To upgrade an existing install to a newer version, replace `<version>` with the version you are installing:

```sh
sudo dnf upgrade ./DevDeck-<version>-1.fc45.x86_64.rpm
```

Your projects, run profiles, terminal session records and focus history are kept and the database schema is migrated (verified on the 0.0.9 to 0.1.0 upgrade, see [docs/development/verification/TASK-027-results.md](../development/verification/TASK-027-results.md)).

## First launch

1. Open **DevDeck** from the application menu, or run `devdeck-desktop` from a terminal.
2. The window opens on **Overview**. On a fresh data directory the cards show empty states, for example "No active terminals", "No registered projects" and "No active focus session".
3. Choose a page from the left navigation: **Overview**, **Terminal**, **Projects**, **Focus**, **Agents** or **Settings**. Tab and Enter move through the navigation. The skip link at the top moves focus to the page content.

DevDeck stores its data as described in [Data location](#data-location). Starting the app creates that directory.

## Overview

The Overview shows four cards:

- **Active terminals**: the live terminal count and the list of sessions.
- **Recent projects**: registered projects.
- **Focus state**: the current focus timer, if any.
- **Now playing**: the track title, artist and player name from the desktop's media players (see [Now playing](#now-playing-r6)).

Each card shows a loading, empty, unavailable or error state when its data is not ready.

## Settings and themes (R2)

**Settings** has an **Appearance** panel with **System**, **Dark** and **Light** themes. **System** follows the operating system color scheme. The choice is stored in the WebView's local storage under the key `devdeck.theme`.

Reduced motion follows the operating system setting. Settings reports whether reduced motion is on. The terminal cursor stops blinking in that case.

## Terminal workspace (R3)

Open **Terminal** to create and manage shell sessions.

- **New terminal** (aria label "Create terminal") starts an interactive shell in your home directory or a chosen working directory. Each session is isolated in its own process.
- **Rename terminal** and **Restart terminal** change the name or start a new session with the same launch.
- **Close terminal** stops the session after confirmation.
- **Split terminal** adds a second pane. Each pane has its own session. Drag the **Terminal split position** slider to resize both panes.
- **Close pane** removes the pane from the view. The session keeps running and can be reopened from the session list.
- **Find in terminal** searches the retained output. Use **Previous match** and **Next match**.
- **Copy terminal selection** and **Paste into terminal** use the clipboard.
- **Clear terminal display** clears the view.
- **Terminal history** lists completed sessions, 50 at a time. **Load more history** shows the next page.

Keyboard: **Ctrl+F6** moves focus to the terminal toolbar. When the view is split, **Ctrl+Shift+F6** moves focus to the other pane's selector, then Tab reaches its controls and terminal input.

Limits: a session's live process does not reattach after DevDeck restarts. A session that was running when DevDeck stopped is shown as lost, and a restart creates a new session ID. Live PTY reattachment is a release exclusion.

## Projects (R4)

Open **Projects**.

- **Register a directory** (**Register project**): enter an absolute path to a local directory. DevDeck stores one entry per canonical path. Registering the same path again returns the existing entry.
- **Discover projects** (**Find directories**): choose a discovery root. DevDeck lists its immediate subdirectories that can be registered. It checks at most 1,024 entries. It does not follow symlinks or cross mount points, and it refuses `/proc` and `/sys` as roots.
- **Refresh projects** rechecks whether each path still exists. A removed or replaced directory shows **Directory unavailable** and cannot be launched.
- **Git status** shows, for a registered Git working tree, the current branch, divergence from the upstream tracking branch, the changed files, untracked paths and conflicts. Inspection is read-only. It does not fetch, change files or change the index.
- **Open terminal** starts a shell in the project directory.

### Run profiles

In a project, open **Run profiles** and choose **New profile**.

- **Profile name**, **Executable path** (absolute path) and **Working subdirectory** (relative, optional).
- Arguments are entered as a JSON list of strings, for example `["build", "--package", "my package", ""]`. Each item is passed as one literal argument.
- **Add environment override** adds a variable for one run. Override values are not stored. If the program prints a value, the value appears in that run's output.
- **Save profile** stores the profile. **Run profile** starts it. Output and the exit status appear in the terminal workspace.
- **Cancel run** stops the run and its child processes. If cleanup cannot finish, the session shows an error and **Retry cleanup**.
- **Delete profile** removes the saved definition.

DevDeck never runs a profile automatically.

## Focus (R5)

Open **Focus**.

- The timer starts at **25 minutes** by default. Set a duration from 1 to 180 minutes.
- **Start focus** starts a session. You may attribute it to a registered project, including a project whose directory is currently unavailable.
- **Pause** and **Resume** stop and continue the timer. **Finish** completes the session early. **Discard** ends it without recording it as completed.
- The timer completes automatically when the target time is reached.
- Time keeps running with a monotonic clock while the app is open. Pausing commits the current segment.
- **Focus history** lists sessions, 50 at a time (**Load more focus history**). Completed statistics show today and the current Monday-started week, with per-day and per-project totals and session counts.
- If DevDeck closes during a session, the next start marks that session **interrupted** and keeps the last saved time. No time is added for the period when the app was closed.

Known limitation: statistics use SQLite's local-time conversion. Its daylight saving time rules may be wrong for dates outside SQLite's supported range (BL-044).

## Now playing (R6)

The Overview's **Now playing** card reads the title, artist and player name from media players that publish MPRIS on your session bus. It refreshes about every two seconds. DevDeck only reads this information. It cannot play, pause or skip tracks.

- When several players are active, DevDeck prefers a playing player, then a paused one, then a stopped one. Ties go to the bus name in alphabetical order.
- If the session bus is unavailable, the card shows **Unavailable** and DevDeck retries with backoff.
- With no player, the card shows **No active player**.
- Empty fields show `Untitled`, `Unknown artist` or `Unknown player`.

Media controls and remote artwork are release exclusions.

## Agents and AI CLIs (R7)

The **Agents** page is a placeholder and shows "Agent management is unavailable." Use **Projects** for the AI CLI features:

- Open a registered, available project and choose **AI CLIs** (**Interactive AI CLIs**).
- DevDeck looks for **Codex** and **Antigravity** on your `PATH` and in `~/.local/bin`, `~/bin`, `~/.npm-global/bin`, `/usr/local/bin` and `/usr/bin`. Relative and empty `PATH` entries are ignored.
- It reports each tool as missing, present, or present but not runnable.
- **Launch Codex** or **Launch Antigravity** opens the tool in a terminal in the project directory. Sign in and answer the tool's permission prompts inside that terminal. DevDeck does not read authentication state and does not change the tool's approval policy.
- **Close terminal** stops the tool and its process scope.

Whether the live Codex and Antigravity sessions work end to end is `UNVERIFIED`. The live Codex smoke ran on 2026-12-09 and ended in an `invalidStream` state. The cause (quota or authentication) could not be confirmed. Antigravity in v1 is an open owner decision (BL-069, BL-070). See [TASK-023 provider evidence](../development/provider-evidence/README.md).

## Headless runs (R8)

Headless runs let a provider work in an isolated copy of a project. You review the result before anything is applied.

1. Open **Projects**, select a project, and open **Headless runs**. Choose a provider, enter a prompt and select **Prepare task snapshot**. DevDeck records the exact Git commit the snapshot is taken from and shows the approved HTTPS destinations.
2. Review the approval and select **Approve and run**. Nothing starts before this approval.
3. At most two workers run at once across all projects. **Cancel run** stops a queued or running attempt.
4. When the attempt succeeds, **Review diff** shows the produced patch read-only, with its digest.
5. **Apply reviewed diff** applies exactly the reviewed patch to the project working tree. It runs only when the working tree is clean at the recorded base and `git apply --check` succeeds. It never commits or pushes. A conflict keeps the patch for later. In v1 the apply scope is the whole project root: there is no per-run limit on which paths a reviewed patch may change, so review the diff before applying it.

Scheduled tasks: under **Scheduled tasks**, add tasks with prerequisites in the same project. A dependent task becomes ready only after its prerequisites have been applied. Cancelling a task keeps its dependants blocked. After a restart, in-flight work and queued standalone attempts are marked **interrupted**. Queued scheduled tasks keep their order and need a fresh snapshot and approval. Nothing replays on its own.

Requirements: the headless sandbox needs Python 3, util-linux (`unshare`, `mount`, `setpriv`), unprivileged user namespaces and seccomp user notifications. If containment cannot be verified, DevDeck does not start the provider. It does not fall back to an unrestricted launch. Patches that delete files, add symlinks, change file modes, add binaries or touch Git metadata are rejected.

## Data location

DevDeck's data directory follows the Tauri 2 convention: `$XDG_DATA_HOME/dev.devdeck.desktop/`, or `~/.local/share/dev.devdeck.desktop/` when `XDG_DATA_HOME` is unset. The source is `app_local_data_dir` in `apps/desktop/src-tauri/src/main.rs` and the Tauri path resolver, which uses the data-local directory plus the bundle identifier `dev.devdeck.desktop` from `apps/desktop/src-tauri/tauri.conf.json`.

| Item | Contents |
| --- | --- |
| `devdeck.sqlite` | Terminal session metadata, projects, run profiles, focus records, headless attempts and patch records (SQLx migrations in `crates/persistence/migrations/`). No raw terminal output, prompts or credentials. |
| `instance.lock` | Ownership lock. A second DevDeck instance on the same data directory refuses to start. |

Other places:

- Logs go to standard error. DevDeck does not write a log file.
- The theme is in WebView local storage (`devdeck.theme`). Its path is `UNVERIFIED`.
- Headless snapshots are temporary copies. A quit during a long preparation step can leave one behind (BL-090).

## Removal

1. Remove the package:

   ```sh
   sudo dnf remove dev-deck
   ```

   Confirm the package is installed with `rpm -q dev-deck` before removing.
2. Your data stays. Removal keeps both data directories, `~/.local/share/dev.devdeck.desktop/` and `~/.config/dev.devdeck.desktop/`, which were byte-identical before and after removal on Fedora 45 (see [docs/development/verification/TASK-027-results.md](../development/verification/TASK-027-results.md)).
3. To delete your DevDeck data, remove both directories yourself. This is irreversible, and it deletes the registered projects, profiles, focus history and session records:

   ```sh
   rm -r ~/.local/share/dev.devdeck.desktop ~/.config/dev.devdeck.desktop
   ```

   Check `$XDG_DATA_HOME` first if it is set.

DevDeck does not remove anything from your projects, Git repositories or provider configuration.

## Known limitations

- Live PTY reattachment after a restart is excluded. Sessions show as lost.
- Media controls, remote artwork, cloud sync, remote agent execution, automatic updates and publication are excluded.
- The Agents page is a placeholder.
- Codex and Antigravity live verification is `UNVERIFIED` (BL-069, BL-070).
- Focus daylight saving time statistics for dates outside SQLite's range (BL-044).
- Quitting during a long command (for example, a headless snapshot being prepared) can exit before SQLite's final reconciliation and leave a temporary copy. The next start recovers open sessions (BL-090).
- Git LFS paths and `.gitattributes` changes cannot be applied from a headless patch (BL-066, BL-077).

The full list, with owner decisions and open backlog rows, is in [RELEASE_NOTES.md](../release/RELEASE_NOTES.md).
