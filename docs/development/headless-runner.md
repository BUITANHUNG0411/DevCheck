# Shipped headless runner

In Projects, open **Headless runs**, select a provider and prepare the tracked snapshot. DevDeck shows the exact Git commit and approved HTTPS destinations. **Approve and run** confirms the run after SQLite records its queued attempt. If SQLite rejects the write, the form keeps the snapshot and prompt for retry. When a worker slot opens, the selected provider receives the prompt and can read the snapshot. **Cancel run** withdraws a queued run or stops its worker. Preparing, discarding or letting approval expire starts no provider. An interrupted attempt needs a fresh preparation and approval.

The runner reads committed Git objects and keeps local edits, untracked files, Git metadata and populated submodule worktrees out of the snapshot. It preserves tracked file modes and symlinks. The sandbox roots absolute symlinks inside its own filesystem. Workspace changes are disposable. Patch review and integration are covered by TASK-022.

## Scheduled tasks

Add a task in **Headless runs** and select any existing tasks in the same project as prerequisites. DevDeck rejects unknown prerequisites, self-dependencies and cycles. A task becomes ready for snapshot preparation when all prerequisites have been applied. The approval shows a fresh tracked snapshot at the current committed base.

**Approve and queue** places the task behind earlier approvals. At most two workers run across all projects, including standalone runs. A slot stays occupied until its process tree is reaped and its outcome recorded. Cancel a queued task to withdraw its approval, or cancel a running task to stop its worker. Either way its dependants stay blocked.

Task definitions, prerequisites, queue positions and attempt history live in SQLite. A restart marks in-flight work and queued standalone attempts interrupted and restores queued tasks in admission order. Prompts and approval tokens stay in memory. Each restored task keeps its position while it waits for a fresh snapshot and approval. Workers start later entries only after earlier entries have been approved or cancelled. If SQLite rejects a scheduled claim, the task keeps its position and requires fresh approval. Failed, cancelled and interrupted tasks require a fresh snapshot and explicit retry approval.

Headless runs lists all active attempts alongside the 50 most recent settled attempts. If SQLite rejects a standalone claim, the queued attempt keeps its position and is retried up to five times with backoff from 100 ms to 1.6 s. After those retries it remains queued and cancellable, and the next scheduler event can try the claim again. Claim retries happen before the provider starts. A scheduled snapshot can be discarded before submission. If discard fails, the approval form keeps the prompt.

A successful worker records **Result produced**. Its dependants can prepare a snapshot only after the integration code records the exact successful attempt as applied through `App::mark_headless_applied`. TASK-022 owns applying the patch and calling that hook. Run `python3 tools/devdeck_verify/task-021-native.py` on a configured Fedora desktop to exercise the scheduled task controls with a synthetic provider.

## Runtime boundary

The Fedora runtime requires Python 3, util-linux (`unshare`, `mount` and `setpriv`), unprivileged user namespaces, seccomp user notifications and pidfd support on x86-64 or AArch64. The bootstrap checks the PID and network namespaces, verifies the mounts and the syscall policy, and starts the provider only after these checks pass. The provider can write in a private tmpfs workspace capped at 512 MiB and 65,536 inodes. System binaries and runtime files are read-only. DevDeck supplies a fresh home and does not mount the user's home, project, or session sockets.

The provider and its descendants cannot use Linux keyring syscalls. The bootstrap disables regular core files and piped core handlers with Linux's one-byte core limit. It verifies the inherited limit after exec and blocks provider changes to it. If the limit cannot be set, the runner reports containment unavailable before reading the prompt or credential.

A private network namespace exposes only a loopback relay. Its host-side HTTP CONNECT broker accepts exact provider authorities on port 443. It verifies the TLS ClientHello server name before resolving the approved host or relaying bytes. Seccomp notifications record denied network operations and attempts to write outside the private workspace. The read-only mounts and private network namespace enforce containment independently of the monitor. There is no fallback to an unrestricted launch. An install must supply a CLI that can run from the read-only system runtime or as a standalone executable. Codex can receive an existing `OPENAI_API_KEY` from the DevDeck process environment. The runner does not import interactive provider profiles or their credential stores. Codex receives its prompt over stdin. AGY headless reports unavailable until DevDeck can use a private input channel.

Cancellation remains active through teardown. The supervisor stops the PID namespace and waits for its init to be reaped before recording cancellation, including when it must force the init to exit. SQLite retains the registered project, provider, base and outcome. The runner validates event order and required fields, caps each JSONL event and the aggregate stream, and retains no prompts, provider output or credential values in SQLite. **Provider or sandbox policy denied an action** identifies a recognized soft denial, including a broker rejection, even when the provider exits successfully.

Run `tools/devdeck_verify/task-020.py` for the offline behavioral gate. It uses synthetic providers, exercises real PID and mount containment, and tests the broker against a stub transport that cannot contact any service.

On a configured Fedora desktop, `tools/devdeck_verify/task-020-native.py` drives the WebView using a local synthetic Codex executable. It requires the frontend build tools and WebKit WebDriver.
