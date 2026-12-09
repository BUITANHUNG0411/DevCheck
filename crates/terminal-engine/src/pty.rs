use super::{
    Command, Entry, Launch, Operation, RunEnvironment, ScopeManager, SessionKind, SessionState,
    ShutdownRequest,
};
use crate::directory::open_canonical_directory_cstr;
use anyhow::{Context, Result, bail, ensure};
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::{CString, OsString},
    fs::File,
    io::{self, PipeReader, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Command as Process, Stdio},
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

pub(super) const STOP_BUDGET: Duration = Duration::from_millis(4500);
const SIGNAL_GRACE: Duration = Duration::from_millis(800);
const CTL_LIMIT: Duration = Duration::from_millis(800);
const CLEANUP_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const RUN_EXEC_MODE: &str = "--devdeck-run-exec";
const AI_EXEC_MODE: &str = "--devdeck-ai-exec";
const RUN_ENV_PREFIX: &str = "DEVDECK_RUN_ENV_";

const INPUT_LIMIT: usize = 256 * 1024;
const INPUT_FRAME_LIMIT: usize = 64;

struct InputFrame {
    bytes: Vec<u8>,
    written: usize,
    result: oneshot::Sender<Result<()>>,
}

#[derive(Default)]
struct PendingInput {
    frames: VecDeque<InputFrame>,
    bytes: usize,
}

impl PendingInput {
    fn enqueue(&mut self, bytes: Vec<u8>, result: oneshot::Sender<Result<()>>) {
        if self.bytes + bytes.len() > INPUT_LIMIT || self.frames.len() == INPUT_FRAME_LIMIT {
            let error = anyhow::anyhow!("Terminal input is busy; 0 bytes written");
            let _ = result.send(Err(error));
            return;
        }
        self.bytes += bytes.len();
        self.frames.push_back(InputFrame {
            bytes,
            written: 0,
            result,
        });
    }

    fn flush(&mut self, writer: &mut impl Write) -> io::Result<()> {
        while let Some(frame) = self.frames.front_mut() {
            if frame.written < frame.bytes.len() {
                match writer.write(&frame.bytes[frame.written..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => frame.written += count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
            if frame.written == frame.bytes.len() {
                let frame = self.frames.pop_front().unwrap();
                self.bytes -= frame.bytes.len();
                let _ = frame.result.send(Ok(()));
            }
        }
        Ok(())
    }

    fn fail(&mut self, reason: &str) {
        for frame in self.frames.drain(..) {
            let _ = frame.result.send(Err(anyhow::anyhow!(
                "{reason}; wrote {} of {} bytes to the PTY",
                frame.written,
                frame.bytes.len()
            )));
        }
        self.bytes = 0;
    }
}

pub(super) type CheckCollection =
    fn(&mut (dyn Child + Send + Sync)) -> io::Result<Option<ExitStatus>>;

struct DirectChild {
    handle: Option<Box<dyn Child + Send + Sync>>,
    collected: bool,
    check_collection: CheckCollection,
    activation_ended: Option<Instant>,
}

pub(super) struct Cleanup {
    pub child_collected: bool,
    pub scope_stopped: bool,
}

impl Cleanup {
    pub fn complete(&self) -> bool {
        self.child_collected && self.scope_stopped
    }
}

/// Supervises one session. A spawned child and its scope must both be cleaned up
/// before the caller can treat the session's processes as gone.
pub(super) fn run(
    entry: &Arc<Entry>,
    launch: &Launch,
    environment: RunEnvironment,
    manager: &ScopeManager,
    commands: &Receiver<Command>,
    shutdown_requested: &OnceLock<ShutdownRequest>,
    check_collection: CheckCollection,
) -> Cleanup {
    let mut input = PendingInput::default();
    let mut child = DirectChild {
        handle: None,
        collected: false,
        check_collection,
        activation_ended: None,
    };
    let result = supervise(
        entry,
        (launch, environment),
        manager,
        commands,
        shutdown_requested,
        &mut input,
        &mut child,
    );
    input.fail("Terminal closed before input delivery");
    let error = match result {
        Ok(scope_stopped) => {
            return Cleanup {
                child_collected: true,
                scope_stopped,
            };
        }
        Err(error) => error,
    };
    let deadline = cleanup_deadline(
        cleanup_requested_at(entry, shutdown_requested, child.activation_ended)
            .unwrap_or_else(Instant::now),
        shutdown_requested,
        matches!(launch.kind, SessionKind::InteractiveAi),
    );
    let state = entry.state.lock().unwrap().session.state;
    let next = if state == SessionState::Starting {
        SessionState::Failed
    } else {
        SessionState::Lost
    };
    let collected = match child.handle.as_deref_mut() {
        None => true,
        Some(_) if child.collected => true,
        Some(_) if error.is::<ChildNotCollected>() => false,
        Some(handle) => match collect_child(handle, check_collection, deadline) {
            Ok(_) => true,
            Err(cleanup) => {
                tracing::error!(%cleanup, "Terminal child could not be collected");
                false
            }
        },
    };
    let cleanup = if child.handle.is_some() {
        let unit = scope_unit(entry);
        // A descendant may have activated the scope after the probe deadline.
        // Adopt its identity so the name-based cleanup below can act on it.
        adopt_late_scope(manager, &unit, entry, deadline);
        // Closing an unreleased launcher's input and collecting it leaves no target
        // processes. Give systemd time to unload that empty scope without signalling
        // a unit whose InvocationID we never confirmed.
        reap_scope(
            manager,
            entry,
            deadline,
            entry.stop_requested.get().is_some()
                || matches!(launch.kind, SessionKind::InteractiveAi),
        )
    } else {
        Ok(())
    };
    let scope_stopped = cleanup.is_ok();
    let error = if let Err(cleanup) = cleanup {
        tracing::error!(%cleanup, "Terminal scope could not be stopped");
        *entry.scope_diagnostic.lock().unwrap() = Some(cleanup.to_string());
        format!("{error}. {cleanup}")
    } else {
        error.to_string()
    };
    tracing::warn!(?next, "Terminal supervisor failed");
    if let Err(transition_error) = entry.transition(next, |session| session.error = Some(error)) {
        tracing::error!(%transition_error, "Could not record terminal supervisor failure");
    }
    Cleanup {
        child_collected: collected,
        scope_stopped,
    }
}

/// Name of the transient systemd user scope that owns this session's process tree.
fn scope_unit(entry: &Entry) -> String {
    format!("devdeck-{}.scope", entry.state.lock().unwrap().session.id)
}

fn stop_requested_at(entry: &Entry, shutdown: &OnceLock<ShutdownRequest>) -> Option<Instant> {
    entry
        .stop_requested
        .get()
        .into_iter()
        .chain(shutdown.get().map(|request| &request.requested_at))
        .min()
        .copied()
}

fn cleanup_requested_at(
    entry: &Entry,
    shutdown: &OnceLock<ShutdownRequest>,
    activation_ended: Option<Instant>,
) -> Option<Instant> {
    // A shell or agent can still enter the scope for the full startup window.
    // Reserve a cleanup budget after that handoff for a stop requested during it.
    stop_requested_at(entry, shutdown)
        .map(|requested| activation_ended.map_or(requested, |ended| requested.max(ended)))
}

fn cleanup_deadline(
    requested: Instant,
    shutdown: &OnceLock<ShutdownRequest>,
    interactive_ai: bool,
) -> Instant {
    let deadline = requested + STOP_BUDGET;
    match shutdown.get() {
        Some(request) if interactive_ai => deadline.min(request.ai_deadline),
        _ => deadline,
    }
}

pub(super) fn retry_scope_cleanup(
    entry: &Entry,
    manager: &ScopeManager,
    deadline: Instant,
) -> Result<()> {
    reap_scope(manager, entry, deadline, true)
}

/// Runs a scope command without letting a stalled systemctl or its output block cleanup.
fn scope_ctl(
    manager: &ScopeManager,
    args: &[&str],
    deadline: Instant,
) -> Result<std::process::Output> {
    ensure!(
        Instant::now() < deadline,
        "Terminal scope command timed out"
    );
    let (stderr, child_stderr) = UnixStream::pair().context("Open systemctl diagnostics")?;
    stderr.set_nonblocking(true)?;
    let child_stderr: std::os::fd::OwnedFd = child_stderr.into();
    // Only capture the requested scope properties. The manager environment may contain secrets.
    let stdout = if args.first() == Some(&"show") {
        let (reader, writer) = UnixStream::pair().context("Open systemctl property output")?;
        reader.set_nonblocking(true)?;
        Some((reader, std::os::fd::OwnedFd::from(writer)))
    } else {
        None
    };
    let (stdout, child_stdout) = stdout.map_or((None, Stdio::null()), |(reader, writer)| {
        (Some(reader), Stdio::from(writer))
    });
    let mut child = Process::new(&manager.ctl)
        .env("LC_ALL", "C")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(child_stdout)
        .stderr(child_stderr)
        .spawn()
        .context("Start terminal scope command")?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(
                    POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            result => {
                let _ = child.kill();
                // SIGKILL normally makes the direct systemctl child waitable at once.
                // Keep a child stuck in the kernel from blocking the supervisor.
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                result.context("Check terminal scope command")?;
                bail!("Terminal scope command timed out");
            }
        }
    };
    let mut detail = Vec::new();
    let _ = stderr.take(8192).read_to_end(&mut detail);
    let mut properties = Vec::new();
    if let Some(stdout) = stdout {
        match stdout.take(8193).read_to_end(&mut properties) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error).context("Read terminal scope properties"),
        }
        ensure!(
            properties.len() <= 8192,
            "Terminal scope properties exceed output limit"
        );
    }
    Ok(std::process::Output {
        status,
        stdout: properties,
        stderr: detail,
    })
}

fn ensure_success(output: &std::process::Output, context: &str) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    bail!("{context}: {}", detail.trim())
}

fn require_user_manager(manager: &ScopeManager, is_run: bool) -> Result<()> {
    let output = if is_run {
        scope_ctl(manager, &["show-environment"], Instant::now() + CTL_LIMIT)
    } else {
        // Keep the existing startup handshake for admitted shells and agents.
        Process::new(&manager.ctl)
            .args(["--user", "show-environment"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(Into::into)
    }
    .context("Check systemd user manager; refusing to launch uncontained")?;
    ensure_success(
        &output,
        "systemd user manager is unavailable; refusing to launch uncontained",
    )
}

#[derive(Default)]
struct ScopeStatus {
    active: bool,
    invocation_id: Option<String>,
    control_group: Option<String>,
}

fn scope_status(manager: &ScopeManager, unit: &str, deadline: Instant) -> Result<ScopeStatus> {
    let output = scope_ctl(
        manager,
        &[
            "show",
            "-p",
            "LoadState",
            "-p",
            "ActiveState",
            "-p",
            "InvocationID",
            "-p",
            "ControlGroup",
            "--all",
            "--",
            unit,
        ],
        deadline,
    )
    .context("Check terminal scope")?;
    let properties =
        std::str::from_utf8(&output.stdout).context("Read terminal scope properties")?;
    let property = |name: &str| {
        properties
            .lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    };
    if property("LoadState") == Some("not-found")
        || (!output.status.success()
            && String::from_utf8_lossy(&output.stderr).trim()
                == format!("Unit {unit} could not be found."))
    {
        return Ok(ScopeStatus::default());
    }
    ensure_success(&output, "Check terminal scope")?;
    let state = property("ActiveState").context("Missing terminal scope ActiveState")?;
    let invocation = property("InvocationID").context("Missing terminal scope InvocationID")?;
    let invocation_id = match invocation {
        "" | "00000000000000000000000000000000" => {
            ensure!(state == "inactive", "Terminal scope has no InvocationID");
            None
        }
        id if id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            Some(id.to_owned())
        }
        _ => bail!("Invalid terminal scope InvocationID"),
    };
    Ok(ScopeStatus {
        active: state == "active",
        invocation_id,
        control_group: property("ControlGroup")
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    })
}

/// Adopts a scope that activated after the active-scope probe deadline (BL-042 A4).
///
/// The scope was launched under DevDeck's own `devdeck-<uuid>.scope` name. If it is
/// active with an InvocationID by the time failure cleanup runs, record its identity so
/// `reap_scope` can signal it. Never fails: errors only disable late adoption.
fn adopt_late_scope(manager: &ScopeManager, unit: &str, entry: &Entry, deadline: Instant) {
    if entry.scope_invocation.get().is_some() {
        return;
    }
    for _ in 0..3 {
        if Instant::now() >= deadline {
            return;
        }
        let bound = deadline.min(Instant::now() + CTL_LIMIT);
        match scope_status(manager, unit, bound) {
            Ok(status) if status.active && status.invocation_id.is_some() => {
                let Some(id) = status.invocation_id.clone() else {
                    return;
                };
                let _ = entry.scope_invocation.set(id);
                let control_group = status.control_group;
                take_scope_handle(manager, unit, entry, control_group, bound);
                return;
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%unit, %error, "Late scope adoption probe failed"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until systemd reports the session scope active, proving scope assignment before use.
fn wait_for_scope(
    manager: &ScopeManager,
    unit: &str,
    mut run: Option<&mut (dyn Child + Send + Sync)>,
    entry: &Entry,
    shutdown: &OnceLock<ShutdownRequest>,
) -> Result<Option<ExitStatus>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let requested = stop_requested_at(entry, shutdown);
        let probe_deadline = if run.is_some() {
            // Allow a run launcher a grace period to enter its scope before cleanup.
            let stop_deadline = requested.map_or(deadline, |at| at + SIGNAL_GRACE);
            deadline.min(Instant::now() + CTL_LIMIT).min(stop_deadline)
        } else {
            // Shells and agents retain the full activation window even after a
            // close. A stop against a scope that has yet to load can miss it.
            deadline
        };
        // Observe child exit before the scope probe. Otherwise a quick exit
        // between the two observations could hide an activated scope with descendants.
        let exit = match run.as_deref_mut() {
            Some(child) => child.try_wait().context("Check run status")?,
            None => None,
        };
        let status = scope_status(manager, unit, probe_deadline)?;
        if let Some(id) = status.invocation_id.filter(|_| status.active) {
            // There is one activation handoff per session. Cleanup only reads this identity.
            let _ = entry.scope_invocation.set(id);
            let control_group = status.control_group;
            take_scope_handle(manager, unit, entry, control_group, probe_deadline);
            return Ok(exit);
        }
        // A short-lived command can finish and its empty scope can disappear
        // before the manager observes it.
        if exit.is_some() {
            return Ok(exit);
        }
        ensure!(
            Instant::now() < deadline,
            "systemd did not activate the terminal scope {unit}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Resolves and opens the scope's cgroup handle once it is confirmed active (BL-042 A1).
///
/// Never fails the launch: if the handle is unavailable, cleanup falls back to the
/// InvocationID-checked name-based path (BL-042 A6).
fn take_scope_handle(
    manager: &ScopeManager,
    unit: &str,
    entry: &Entry,
    control_group: Option<String>,
    probe_deadline: Instant,
) {
    let Some(cg) = control_group else {
        return;
    };
    let handle = match crate::cgroup::ScopeHandle::open(Path::new("/sys/fs/cgroup"), &cg) {
        Ok(handle) => handle,
        Err(error) => {
            tracing::warn!(%unit, %error, "Scope cgroup handle unavailable; using name-based cleanup");
            return;
        }
    };
    // Re-check that the scope is still active and unchanged before trusting the handle.
    match scope_status(manager, unit, probe_deadline) {
        Ok(status)
            if status.active
                && status.invocation_id.as_deref()
                    == entry.scope_invocation.get().map(|x| x.as_str()) =>
        {
            let _ = entry.scope_handle.set(handle);
        }
        _ => {
            tracing::warn!(%unit, "Scope changed while opening cgroup handle; using name-based cleanup");
        }
    }
}

#[derive(Debug)]
struct ScopeReplaced;

impl std::fmt::Display for ScopeReplaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Terminal scope InvocationID changed; skipped cleanup")
    }
}

impl std::error::Error for ScopeReplaced {}

/// Checks the retained identity before every mutation, even between kill and stop.
fn scope_action(
    manager: &ScopeManager,
    entry: &Entry,
    action: &[&str],
    deadline: Instant,
) -> Result<bool> {
    let unit = scope_unit(entry);
    let status = scope_status(manager, &unit, deadline.min(Instant::now() + CTL_LIMIT))?;
    let Some(current_id) = status.invocation_id else {
        if entry.scope_invocation.get().is_some() {
            tracing::warn!(%unit, ?action, "Terminal scope no longer exists; skipped cleanup command");
        }
        return Ok(false);
    };
    let original = entry
        .scope_invocation
        .get()
        .context("Terminal scope identity was never established; skipped cleanup")?;
    ensure!(*original == current_id, ScopeReplaced);

    let mut args = action.to_vec();
    args.push(&unit);
    let output = scope_ctl(manager, &args, deadline.min(Instant::now() + CTL_LIMIT))?;
    let context = if action[0] == "kill" {
        "Signal terminal scope"
    } else {
        "Stop terminal scope"
    };
    // The original scope can disappear after the probe as its last process exits.
    if !output.status.success() && String::from_utf8_lossy(&output.stderr).contains("not loaded") {
        tracing::warn!(%unit, ?action, "Terminal scope unloaded during cleanup command");
        return Ok(false);
    }
    ensure_success(&output, context)?;
    Ok(true)
}

/// Kill the terminal scope. When a scope handle is held (BL-042 A2), signal the
/// cgroup directly. Otherwise fall back to the name-based systemctl path (BL-042 A6).
fn scope_kill(
    manager: &ScopeManager,
    entry: &Entry,
    signal: &str,
    deadline: Instant,
) -> Result<bool> {
    if let Some(handle) = entry.scope_handle.get() {
        let gone = match signal {
            "SIGKILL" => handle.kill(),
            "SIGHUP" => handle.signal(libc::SIGHUP),
            other => bail!("Unsupported scope signal {other}"),
        }
        .context("Signal terminal scope through its cgroup")?;
        return Ok(match gone {
            crate::cgroup::Gone::Yes => false,
            crate::cgroup::Gone::No => true,
        });
    }
    scope_action(
        manager,
        entry,
        &["kill", "--kill-whom=all", "--signal", signal],
        deadline,
    )
}

/// Reap the terminal scope. When a scope handle is held (BL-042 A2), kill through
/// it and poll until the cgroup is empty, without issuing `systemctl stop`.
/// Otherwise fall back to the name-based systemctl path (BL-042 A6).
fn reap_scope_once(manager: &ScopeManager, entry: &Entry, deadline: Instant) -> Result<()> {
    if let Some(handle) = entry.scope_handle.get() {
        if !scope_kill(manager, entry, "SIGKILL", deadline)? {
            return Ok(());
        }
        let bound = deadline.min(Instant::now() + CTL_LIMIT);
        loop {
            let Some(populated) = handle
                .populated()
                .context("Poll terminal scope population")?
            else {
                return Ok(());
            };
            if !populated {
                return Ok(());
            }
            if Instant::now() >= bound {
                bail!("Terminal scope still has processes after cgroup.kill");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    match scope_kill(manager, entry, "SIGKILL", deadline) {
        Ok(false) => return Ok(()),
        // An active AI scope can still contain descendants after its PTY child
        // exits. Retry a failed escalation before accepting scope cleanup.
        Err(error) if error.is::<ScopeReplaced>() || is_interactive_ai(entry) => return Err(error),
        _ => {}
    }
    scope_action(manager, entry, &["stop"], deadline)?;
    Ok(())
}

/// Stop and wait for the original scope, retrying recoverable failures within one budget.
fn reap_scope(manager: &ScopeManager, entry: &Entry, deadline: Instant, retry: bool) -> Result<()> {
    let mut first_error = None;
    loop {
        match reap_scope_once(manager, entry, deadline) {
            Ok(()) => return Ok(()),
            Err(error) if error.is::<ScopeReplaced>() => return Err(error),
            Err(error) if !retry && entry.stop_requested.get().is_none() => return Err(error),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining <= CLEANUP_RETRY_INTERVAL {
            return Err(first_error.unwrap());
        }
        std::thread::sleep(CLEANUP_RETRY_INTERVAL);
    }
}

fn spawn_project_command(
    master_fd: RawFd,
    path: &Path,
    build: impl FnOnce((u64, u64)) -> Process,
    activation_reader: Option<PipeReader>,
    before_spawn: impl FnOnce(),
) -> Result<std::process::Child> {
    let path =
        CString::new(path.as_os_str().as_bytes()).context("Project directory is unavailable")?;
    let directory =
        open_canonical_directory_cstr(&path).context("Project directory is unavailable")?;
    let metadata = directory
        .metadata()
        .context("Read project directory identity")?;
    let identity = (metadata.dev(), metadata.ino());
    let mut command = build(identity);

    // SAFETY: master_fd belongs to the open PTY master. The ioctl opens its paired slave.
    let slave_fd = unsafe {
        libc::ioctl(
            master_fd,
            libc::TIOCGPTPEER,
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    if slave_fd < 0 {
        return Err(io::Error::last_os_error()).context("Open PTY slave for project");
    }
    // SAFETY: The ioctl returned a new, owned descriptor.
    let slave = unsafe { File::from_raw_fd(slave_fd) };
    let stdin = match activation_reader {
        Some(reader) => Stdio::from(reader),
        None => Stdio::from(slave.try_clone().context("Duplicate project PTY slave")?),
    };
    command
        .stdin(stdin)
        .stdout(slave.try_clone().context("Duplicate project PTY slave")?)
        .stderr(slave);

    // portable-pty does not expose a pre-exec hook. Set up the controlling terminal
    // here so a stale cwd can abort spawn before systemd-run starts the shell.
    // Mark inherited descriptors close-on-exec to preserve Rust's spawn error pipe.
    // SAFETY: The child uses only async-signal-safe operations and captures all
    // storage and the owned directory descriptor before fork.
    unsafe {
        command.pre_exec(move || {
            for signal in [
                libc::SIGCHLD,
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGALRM,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            let mut mask = MaybeUninit::uninit();
            if libc::sigemptyset(mask.as_mut_ptr()) == -1
                || libc::sigprocmask(libc::SIG_SETMASK, mask.as_ptr(), std::ptr::null_mut()) == -1
                || libc::setsid() == -1
                || libc::ioctl(libc::STDOUT_FILENO, libc::TIOCSCTTY, 0) == -1
                || libc::syscall(
                    libc::SYS_close_range,
                    3_u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) == -1
                || libc::fchdir(directory.as_raw_fd()) == -1
            {
                return Err(io::Error::last_os_error());
            }

            let stale = || io::Error::from_raw_os_error(libc::ESTALE);
            let resolved = open_canonical_directory_cstr(&path).map_err(|_| stale())?;
            let mut stats = MaybeUninit::uninit();
            if libc::fstat(resolved.as_raw_fd(), stats.as_mut_ptr()) == -1 {
                return Err(stale());
            }
            let stats = stats.assume_init();
            if (stats.st_dev, stats.st_ino) != identity {
                return Err(stale());
            }
            Ok(())
        });
    }
    before_spawn();
    match command.spawn() {
        Err(error) if error.raw_os_error() == Some(libc::ESTALE) => {
            Err(error).context("Project directory is unavailable")
        }
        result => result.context("Launch terminal executable"),
    }
}

fn scope_command(
    manager: &ScopeManager,
    unit: &str,
    launch: &Launch,
    run: Option<(RunEnvironment, (u64, u64))>,
) -> Process {
    // systemd-run stays in the foreground as the PTY's job, so the scope keeps the controlling terminal.
    let mut command = Process::new(&manager.run);
    if run.is_some() {
        command.arg("--expand-environment=no");
    }
    command.args([
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        &format!("--unit={}", unit.trim_end_matches(".scope")),
    ]);
    command.arg("--");
    if let Some((environment, (device, inode))) = run {
        // systemd-run uses execvpe for scopes, which can interpret an ENOEXEC
        // target as a shell script. Enter the scope with our own executable first.
        let prefix = format!(
            "{RUN_ENV_PREFIX}{}_",
            unit.trim_end_matches(".scope").replace('-', "_")
        );
        command.args([
            format!("/proc/{}/exe", std::process::id()).as_str(),
            if matches!(launch.kind, SessionKind::InteractiveAi) {
                AI_EXEC_MODE
            } else {
                RUN_EXEC_MODE
            },
            &prefix,
            &environment.0.len().to_string(),
        ]);
        command.arg(launch.cwd.as_os_str());
        command.arg(device.to_string());
        command.arg(inode.to_string());
        // Keep values out of argv and out of the scope launcher's own variables.
        for (index, (name, value)) in environment.0.into_iter().enumerate() {
            command.env(format!("{prefix}{index}"), format!("{name}={value}"));
        }
    }
    command.arg(&launch.executable);
    command.args(&launch.args);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command
}

/// Handles the internal scope entry point before the desktop initializes.
pub fn run_profile_exec_if_requested() {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let result = match mode.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some(AI_EXEC_MODE) => await_scope_release().and_then(|()| run_profile_exec(args)),
        Some(RUN_EXEC_MODE) => run_profile_exec(args),
        _ => return,
    };
    let error = result.unwrap_err();
    eprintln!("Launch run executable: {error:#}");
    std::process::exit(126);
}

/// stdin carries the private supervisor handshake through systemd-run.
fn await_scope_release() -> Result<()> {
    let mut release = [0];
    io::stdin()
        .lock()
        .read_exact(&mut release)
        .context("Terminal scope activation was cancelled")?;
    ensure!(release == [1], "Invalid terminal scope activation");
    // SAFETY: stdout is the read/write PTY slave opened by spawn_project_command.
    // Replacing stdin closes the handshake descriptor before the target runs.
    if unsafe { libc::dup2(libc::STDOUT_FILENO, libc::STDIN_FILENO) } == -1 {
        return Err(io::Error::last_os_error()).context("Restore terminal input");
    }
    Ok(())
}

fn run_profile_exec(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let prefix = args
        .next()
        .and_then(|prefix| prefix.into_string().ok())
        .filter(|prefix| prefix.starts_with(RUN_ENV_PREFIX))
        .context("Invalid run environment")?;
    let overrides = args
        .next()
        .and_then(|count| count.to_str()?.parse::<usize>().ok())
        .filter(|count| *count <= 64)
        .context("Invalid run environment")?;
    let cwd = args.next().context("Missing run working directory")?;
    let mut identity_part = || {
        args.next()
            .and_then(|value| value.to_str()?.parse::<u64>().ok())
            .context("Invalid run working directory identity")
    };
    let identity = (identity_part()?, identity_part()?);
    exec_profile(
        args,
        &prefix,
        overrides,
        (overrides != 0).then(|| std::env::vars_os().collect()),
        Path::new(&cwd),
        identity,
    )
}

fn exec_profile(
    args: impl Iterator<Item = OsString>,
    prefix: &str,
    overrides: usize,
    environment: Option<BTreeMap<OsString, OsString>>,
    cwd: &Path,
    identity: (u64, u64),
) -> Result<()> {
    let args = args
        .map(|arg| CString::new(arg.as_bytes()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let executable = args.first().context("Missing run executable")?;
    ensure!(
        executable.as_bytes().starts_with(b"/"),
        "Expected an absolute run executable"
    );
    let pointers = |items: &[CString]| {
        items
            .iter()
            .map(|item| item.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect::<Vec<_>>()
    };
    let argv = pointers(&args);

    let validate_directory = || -> Result<()> {
        ensure!(
            cwd.is_absolute(),
            "Expected an absolute run working directory"
        );
        let resolved = crate::directory::open_canonical_directory(cwd)?.metadata()?;
        let current = std::fs::metadata(".")?;
        ensure!(
            (resolved.dev(), resolved.ino()) == identity
                && (current.dev(), current.ino()) == identity,
            "Run working directory changed"
        );
        Ok(())
    };
    validate_directory().context("Project directory is unavailable")?;

    if let Some(mut environment) = environment {
        let mut values = BTreeMap::new();
        for index in 0..overrides {
            let assignment = environment
                .remove(std::ffi::OsStr::new(&format!("{prefix}{index}")))
                .context("Missing run environment")?;
            let assignment = assignment.to_str().context("Invalid run environment")?;
            let (key, value) = assignment
                .split_once('=')
                .context("Invalid run environment")?;
            values.insert(key.to_owned(), value.to_owned());
        }
        for (key, value) in RunEnvironment::new(values)?.0 {
            environment.insert(key.into(), value.into());
        }
        let environment = environment
            .into_iter()
            .map(|(mut key, value)| {
                key.push("=");
                key.push(value);
                CString::new(key.as_bytes())
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let envp = pointers(&environment);
        // SAFETY: The CString storage outlives the call and both pointer arrays end in NULL.
        unsafe { libc::execve(executable.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    } else {
        // SAFETY: The CString storage outlives the call and argv ends in NULL.
        // execv passes the inherited environment directly when there are no overrides.
        unsafe { libc::execv(executable.as_ptr(), argv.as_ptr()) };
    }
    Err(io::Error::last_os_error().into())
}

fn supervise(
    entry: &Arc<Entry>,
    job: (&Launch, RunEnvironment),
    manager: &ScopeManager,
    commands: &Receiver<Command>,
    shutdown_requested: &OnceLock<ShutdownRequest>,
    input: &mut PendingInput,
    process: &mut DirectChild,
) -> Result<bool> {
    let (launch, environment) = job;
    let interactive_ai = matches!(launch.kind, SessionKind::InteractiveAi);
    let direct_exec = matches!(launch.kind, SessionKind::Run) || interactive_ai;
    ensure!(
        manager.run.is_absolute() && manager.ctl.is_absolute(),
        "Terminal scope tools require absolute paths"
    );
    require_user_manager(manager, direct_exec)?;
    ensure!(
        !direct_exec || stop_requested_at(entry, shutdown_requested).is_none(),
        "Terminal launch was cancelled"
    );
    let unit = scope_unit(entry);
    let pair = native_pty_system()
        .openpty(size(80, 24))
        .context("Open PTY")?;
    let fd = pair.master.as_raw_fd().context("Get PTY descriptor")?;
    // The PTY master owns this fd for the duration of the supervisor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error()).context("Set PTY nonblocking");
    }
    let mut reader = pair.master.try_clone_reader().context("Open PTY reader")?;
    let mut writer = pair.master.take_writer().context("Open PTY writer")?;
    let (mut activation_writer, activation_reader) = if interactive_ai {
        let (reader, writer) = io::pipe().context("Open terminal scope activation pipe")?;
        (Some(writer), Some(reader))
    } else {
        (None, None)
    };
    let launched: Box<dyn Child + Send + Sync> = if direct_exec || launch.project_id.is_some() {
        Box::new(spawn_project_command(
            fd,
            &launch.cwd,
            |identity| {
                let mut command = scope_command(
                    manager,
                    &unit,
                    launch,
                    direct_exec.then_some((environment, identity)),
                );
                // Preserve shell/profile behavior. Interactive AI CLIs inherit
                // their environment without DevDeck enumerating its values.
                if !interactive_ai {
                    command.env("SHELL", CommandBuilder::new(&manager.run).get_shell());
                }
                command
            },
            activation_reader,
            || {},
        )?)
    } else {
        let command = scope_command(manager, &unit, launch, None);
        let mut builder = CommandBuilder::new(command.get_program());
        builder.args(command.get_args());
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                builder.env(key, value);
            }
        }
        builder.cwd(&launch.cwd);
        pair.slave
            .spawn_command(builder)
            .context("Launch terminal executable")?
    };
    let child = process.handle.insert(launched);
    drop(pair.slave);
    let pid = child.process_id();
    let activation = wait_for_scope(
        manager,
        &unit,
        direct_exec.then_some(child.as_mut()),
        entry,
        shutdown_requested,
    );
    process.activation_ended = (!direct_exec).then(Instant::now);
    let mut early_exit = activation?;
    if let Some(writer) = activation_writer.as_mut() {
        ensure!(
            entry.scope_invocation.get().is_some(),
            "Terminal scope activation ended before ownership was confirmed"
        );
        ensure!(
            stop_requested_at(entry, shutdown_requested).is_none(),
            "Terminal launch was cancelled"
        );
        writer
            .write_all(&[1])
            .map_err(|error| anyhow::anyhow!("Release AI CLI after scope activation: {error}"))?;
    }
    drop(activation_writer);
    let group = pair
        .master
        .process_group_leader()
        .filter(|group| *group > 0);
    entry.transition(SessionState::Running, |session| {
        session.pid = pid;
        session.process_group = group;
    })?;

    let mut stopping = None;
    let mut output = [0; 8192];
    let mut eof = false;
    loop {
        if stopping.is_none()
            && let Some(requested) =
                cleanup_requested_at(entry, shutdown_requested, process.activation_ended)
        {
            let deadline = cleanup_deadline(requested, shutdown_requested, interactive_ai);
            entry.transition(SessionState::Terminating, |_| {})?;
            input.fail("Terminal is closing");
            // Leave time to verify the scope and escalate within the same deadline.
            let escalation_budget = if interactive_ai {
                2 * CTL_LIMIT
            } else {
                CTL_LIMIT
            };
            let force_at = match scope_kill(manager, entry, "SIGHUP", deadline) {
                Ok(true) => (Instant::now() + SIGNAL_GRACE).min(deadline - escalation_budget),
                Ok(false) => Instant::now(),
                Err(error) => {
                    tracing::warn!(%error, "Graceful terminal stop failed; forcing it");
                    Instant::now()
                }
            };
            stopping = Some((force_at, deadline));
        }
        let readable = if eof {
            false
        } else {
            drain(entry, &mut reader, &mut output, &mut eof)?
        };
        let mut exit = match early_exit.take() {
            Some(exit) => Some(exit),
            None => child.try_wait().context("Check PTY child status")?,
        };
        if exit.is_none()
            && let Some((force_at, deadline)) = stopping
            && Instant::now() >= force_at
        {
            exit = Some(force_stop(
                child.as_mut(),
                manager,
                entry,
                process.check_collection,
                deadline,
            )?);
        }
        if let Some(exit) = exit {
            process.collected = true;
            input.fail("Terminal exited before input delivery");
            // The child may have written its final bytes between the read and wait calls.
            for _ in 0..64 {
                if !drain(entry, &mut reader, &mut output, &mut eof)? {
                    break;
                }
            }
            let deadline = stopping.map_or_else(
                || cleanup_deadline(Instant::now(), shutdown_requested, interactive_ai),
                |(_, deadline)| deadline,
            );
            return finish(entry, manager, exit, stopping.is_some(), deadline);
        }
        if eof {
            input.fail("Terminal closed before input delivery");
        } else if let Err(error) = input.flush(&mut writer) {
            if error.raw_os_error() == Some(libc::EIO) {
                input.fail("Terminal closed before input delivery");
            } else {
                input.fail("Write terminal input failed");
                return Err(error).context("Write terminal input");
            }
        }

        let wait = if readable {
            Duration::ZERO
        } else if input.frames.is_empty() {
            Duration::from_millis(12)
        } else {
            // Retry pending writes promptly so large pastes are not paced at one write per timeout.
            Duration::from_millis(1)
        };
        let command = match commands.recv_timeout(wait) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                let deadline =
                    stopping.map_or_else(|| Instant::now() + STOP_BUDGET, |(_, deadline)| deadline);
                let exit = force_stop(
                    child.as_mut(),
                    manager,
                    entry,
                    process.check_collection,
                    deadline,
                )?;
                process.collected = true;
                return finish(entry, manager, exit, stopping.is_some(), deadline);
            }
        };
        let result = match command.operation {
            _ if stopping.is_some() => Err(anyhow::anyhow!("Terminal is closing")),
            Operation::Input(_) if eof => Err(anyhow::anyhow!("Terminal input is closed")),
            Operation::Input(bytes) => {
                entry.state.lock().unwrap().session.last_activity = super::now();
                input.enqueue(bytes, command.result);
                continue;
            }
            Operation::Resize(cols, rows) => pair.master.resize(size(cols, rows)),
        };
        let _ = command.result.send(result);
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn drain(entry: &Entry, reader: &mut impl Read, output: &mut [u8], eof: &mut bool) -> Result<bool> {
    for _ in 0..8 {
        match reader.read(output) {
            Ok(0) => {
                *eof = true;
                return Ok(false);
            }
            Ok(count) => entry.append(&output[..count]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.raw_os_error() == Some(libc::EIO) => {
                *eof = true;
                return Ok(false);
            }
            Err(error) => return Err(error).context("Read PTY output"),
        }
    }
    Ok(true)
}

fn is_interactive_ai(entry: &Entry) -> bool {
    matches!(
        entry.state.lock().unwrap().session.launch.kind,
        SessionKind::InteractiveAi
    )
}

fn force_stop(
    child: &mut (dyn Child + Send + Sync),
    manager: &ScopeManager,
    entry: &Entry,
    check_collection: CheckCollection,
    deadline: Instant,
) -> Result<ExitStatus> {
    if let Err(error) = scope_kill(manager, entry, "SIGKILL", deadline) {
        if entry.stop_requested.get().is_none() && !is_interactive_ai(entry) {
            return Err(error);
        }
        tracing::warn!(%error, "Forced scope signal failed; collecting the direct child before cleanup");
    }
    collect_child(child, check_collection, deadline)
}

/// The supervisor gave up on a direct child whose exit status it could not collect, so
/// its process cannot be counted as stopped even if the scope was.
#[derive(Debug)]
struct ChildNotCollected;

impl std::fmt::Display for ChildNotCollected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Terminal child did not exit after it was killed")
    }
}

impl std::error::Error for ChildNotCollected {}

/// Kills the direct child and collects its exit status within two seconds.
fn collect_child(
    child: &mut (dyn Child + Send + Sync),
    check_collection: CheckCollection,
    deadline: Instant,
) -> Result<ExitStatus> {
    if let Err(error) = child.kill()
        && error.raw_os_error() != Some(libc::ESRCH)
    {
        tracing::warn!(%error, "Kill terminal child");
    }
    let deadline = deadline.min(Instant::now() + Duration::from_secs(2));
    loop {
        match check_collection(child) {
            Ok(Some(exit)) => return Ok(exit),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "Check PTY child status");
                return Err(ChildNotCollected.into());
            }
        }
        if Instant::now() >= deadline {
            return Err(ChildNotCollected.into());
        }
        std::thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn finish(
    entry: &Arc<Entry>,
    manager: &ScopeManager,
    exit: ExitStatus,
    stopped: bool,
    deadline: Instant,
) -> Result<bool> {
    // Record the collected direct-child status even when scope cleanup fails. The
    // supervisor reports cleanup failure separately and shutdown still sees it as
    // unreaped until cleanup succeeds.
    let retry = entry.stop_requested.get().is_some() || (stopped && is_interactive_ai(entry));
    let cleanup = reap_scope(manager, entry, deadline, retry);
    let next = if stopped {
        SessionState::Terminated
    } else {
        SessionState::Exited
    };
    let diagnostic = cleanup.as_ref().err().map(ToString::to_string);
    *entry.scope_diagnostic.lock().unwrap() = diagnostic.clone();
    entry.transition(next, |session| {
        session.exit_signal = exit.signal().map(str::to_owned);
        session.exit_code = session.exit_signal.is_none().then(|| exit.exit_code());
        session.error = diagnostic;
    })?;
    match cleanup {
        Ok(()) => Ok(true),
        Err(error)
            if retry || error.is::<ScopeReplaced>() || entry.stop_requested.get().is_some() =>
        {
            tracing::error!(%error, "Terminal scope could not be stopped");
            Ok(false)
        }
        Err(_) => {
            // Preserve the exit record before the final natural-exit or shutdown cleanup attempt.
            if let Err(error) = reap_scope_once(manager, entry, deadline) {
                tracing::error!(%error, "Terminal scope could not be stopped");
                return Ok(false);
            }
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::Engine;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
    use tokio::time::{sleep, timeout};

    struct ScopeFixture(PathBuf);

    impl ScopeFixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn script(&self, name: &str, source: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, source).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }

        async fn wait_for(&self, name: &str) {
            timeout(Duration::from_secs(3), async {
                while !self.0.join(name).exists() {
                    sleep(POLL_INTERVAL).await;
                }
            })
            .await
            .unwrap();
        }
    }

    impl Drop for ScopeFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn project_scope_tools_ignore_empty_and_relative_path_entries() {
        let project = ScopeFixture::new();
        fs::create_dir(project.0.join("relative")).unwrap();
        for name in [
            "systemd-run",
            "systemctl",
            "relative/systemd-run",
            "relative/systemctl",
        ] {
            project.script(name, "#!/bin/sh\n: > project-tool-executed\n");
        }

        let manager = ScopeManager::default();
        let mut launch = Launch::shell(project.0.clone(), "/bin/sh".into());
        launch.project_id = Some("test-project".into());
        for kind in [
            SessionKind::Shell,
            SessionKind::Run,
            SessionKind::InteractiveAi,
        ] {
            launch.kind = kind;
            let run = matches!(kind, SessionKind::Run | SessionKind::InteractiveAi)
                .then_some((RunEnvironment::default(), (0, 0)));
            let command = scope_command(&manager, "devdeck-test.scope", &launch, run);
            for tool in [command.get_program(), manager.ctl.as_os_str()] {
                // Exercise executable dispatch from the project without starting a real scope.
                let output = Process::new(tool)
                    .current_dir(&project.0)
                    .env("PATH", ":relative:/usr/bin:/bin")
                    .arg("--version")
                    .output()
                    .unwrap();
                assert!(!project.0.join("project-tool-executed").exists());
                assert!(Path::new(tool).is_absolute());
                assert!(output.status.success());
                assert!(output.stdout.starts_with(b"systemd "));
            }
        }
    }

    #[test]
    fn ai_cli_keeps_scope_identity_when_child_exits_during_the_first_probe() {
        let fixture = ScopeFixture::new();
        let target = fixture.script(
            "codex",
            "#!/bin/sh\nwhile [ ! -e \"$0.release\" ]; do sleep .01; done\nexit 41\n",
        );
        let mut child = Process::new(&target).spawn().unwrap();
        fs::write(fixture.0.join("child-pid"), child.id().to_string()).unwrap();
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
directory=${0%/*}
if [ ! -e "$directory/codex.release" ]; then
    read -r pid < "$directory/child-pid"
    : > "$directory/codex.release"
    while ! grep -q ') Z ' "/proc/$pid/stat"; do sleep .01; done
    echo LoadState=not-found
    exit 1
fi
printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
"#,
        );
        let (engine, _) = Engine::with_scope_manager(
            vec![],
            ScopeManager {
                run: target.clone(),
                ctl,
            },
        );
        let mut launch = Launch::shell(fixture.0.clone(), target);
        launch.kind = SessionKind::InteractiveAi;
        let session = engine.register("quick exit", launch).unwrap();
        let entry = engine.entry(&session.id).unwrap();
        let result = wait_for_scope(
            &engine.manager,
            &scope_unit(&entry),
            Some(&mut child),
            &entry,
            &OnceLock::new(),
        );
        assert_eq!(result.unwrap().unwrap().exit_code(), 41);
        assert_eq!(
            entry.scope_invocation.get().unwrap(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
    }

    #[tokio::test]
    async fn ai_cli_delayed_first_probe_cannot_start_a_descendant() {
        const EXEC_ARG: &str = "DEVDECK_TEST_AI_EXEC_ARG";
        if let Some(mode) = std::env::var_os(format!("{EXEC_ARG}0")) {
            let args = (1..7).map(|index| std::env::var_os(format!("{EXEC_ARG}{index}")).unwrap());
            let result = if mode == AI_EXEC_MODE {
                await_scope_release().and_then(|()| run_profile_exec(args))
            } else {
                run_profile_exec(args)
            };
            eprintln!("{:#}", result.unwrap_err());
            std::process::exit(126);
        }
        let fixture = ScopeFixture::new();
        let run = fixture.script(
            "run",
            r#"#!/bin/sh
shift 7
launcher=$1
shift
i=0
for arg do
    export "DEVDECK_TEST_AI_EXEC_ARG$i=$arg"
    i=$((i + 1))
done
printf '%s
' "$$" > launcher-pid.tmp
mv launcher-pid.tmp launcher-pid
exec "$launcher" --exact pty::tests::ai_cli_delayed_first_probe_cannot_start_a_descendant
"#,
        );
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
cd "${0%/*}" || exit 1
case "$2" in
    show)
        if [ ! -e first-probe ]; then
            while [ ! -e launcher-pid ]; do sleep .01; done
            : > first-probe
            exec sleep 2
        fi
        if [ -e launcher-pid ] && read -r pid < launcher-pid && kill -0 "$pid" 2>/dev/null; then
            : > confirmed
            printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
        else
            echo LoadState=not-found
        fi
        ;;
    kill|stop) : > signalled ;;
esac
"#,
        );
        let target = fixture.script(
            "codex",
            r#"#!/bin/sh
: > target-ran
(sleep .05) &
printf '%s\n' "$!" > descendant-pid
wait
[ -e confirmed ] && [ -t 0 ] && [ -t 1 ]
"#,
        );
        let (engine, _) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), target);
        launch.kind = SessionKind::InteractiveAi;
        launch.args.clear();
        let session = engine
            .register("delayed scope activation", launch.clone())
            .unwrap();
        engine.start(&session.id).unwrap();
        timeout(Duration::from_secs(5), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        assert!(fixture.0.join("first-probe").exists());
        assert!(!fixture.0.join("target-ran").exists());
        assert!(!fixture.0.join("descendant-pid").exists());
        let pid = fs::read_to_string(fixture.0.join("launcher-pid")).unwrap();
        assert!(!Path::new(&format!("/proc/{}", pid.trim())).exists());
        assert!(!fixture.0.join("signalled").exists());
        assert_eq!(engine.unreaped_scopes(), 0);
        let session = engine.session(&session.id).unwrap();
        assert_eq!(session.state, SessionState::Failed);
        assert!(session.error.unwrap().contains("Check terminal scope"));

        // With the manager responding normally, the same entry point releases
        // the job and gives it a usable PTY.
        fs::remove_file(fixture.0.join("launcher-pid")).unwrap();
        let session = engine
            .register("confirmed scope activation", launch)
            .unwrap();
        engine.start(&session.id).unwrap();
        timeout(Duration::from_secs(3), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        let output = engine.read(&session.id, 0).await.unwrap();
        let session = engine.session(&session.id).unwrap();
        assert_eq!(
            session.exit_code,
            Some(0),
            "{session:?}; output: {}",
            String::from_utf8_lossy(&output.bytes)
        );
        assert!(fixture.0.join("descendant-pid").exists());
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    #[tokio::test]
    async fn close_during_slow_shell_activation_still_stops_its_scope() {
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show)
        if [ ! -e "$0.checking" ]; then
            : > "$0.checking"
            sleep 4.7
        fi
        printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
        ;;
    kill) printf '%s\n' "$5" >> "$0.signals";;
    stop) : > "$0.stopped";;
esac
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sleep".into());
        launch.args = vec!["8".into()];
        let session = engine.register("slow shell", launch).unwrap();
        engine.start(&session.id).unwrap();
        fixture.wait_for("ctl.checking").await;
        engine.stop(&session.id).await.unwrap();
        timeout(Duration::from_secs(7), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        assert!(fixture.0.join("ctl.stopped").exists());
        let signals = fs::read_to_string(fixture.0.join("ctl.signals")).unwrap();
        assert!(signals.contains("SIGHUP"));
        assert!(signals.contains("SIGKILL"));
        assert_eq!(
            engine.session(&session.id).unwrap().state,
            SessionState::Terminated
        );
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    #[tokio::test]
    async fn cancel_during_activation_still_cleans_a_late_activated_scope() {
        // A shell is spawned straight into the (fake) scope, so its descendant runs
        // before DevDeck confirms ownership. The first probe outlasts the 5 s
        // activation window, so activation ends unconfirmed; the next probe, made by
        // failure cleanup, reports the scope active (BL-042 A4).
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show)
        if [ ! -e "$0.checking" ]; then
            : > "$0.checking"
            sleep 6
        fi
        printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n'
        ;;
    kill)
        printf '%s\n' "$5" >> "$0.signals"
        if [ "$5" = "SIGKILL" ] && [ -s "$(dirname "$0")/descendant.pid" ]; then
            kill -9 "$(cat "$(dirname "$0")/descendant.pid")" 2>/dev/null
        fi
        ;;
    stop) : > "$0.stopped";;
esac
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sh".into());
        launch.args = vec![
            "-c".into(),
            "sleep 300 & echo $! > descendant.pid; : > target-ran".into(),
        ];
        let session = engine.register("cancel during activation", launch).unwrap();
        engine.start(&session.id).unwrap();
        fixture.wait_for("ctl.checking").await;
        fixture.wait_for("descendant.pid").await;
        engine.stop(&session.id).await.unwrap();
        timeout(Duration::from_secs(8), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        assert!(fixture.0.join("ctl.stopped").exists());
        let signals = fs::read_to_string(fixture.0.join("ctl.signals")).unwrap();
        assert!(signals.contains("SIGKILL"));
        let desc: u32 = fs::read_to_string(fixture.0.join("descendant.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        timeout(Duration::from_secs(1), async {
            while PathBuf::from(format!("/proc/{desc}")).exists() {
                sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    #[tokio::test]
    async fn stop_retries_scope_cleanup_when_hup_exits_the_child_but_a_descendant_survives() {
        const SUBREAPER: &str = "DEVDECK_TEST_SCOPE_SUBREAPER";
        if std::env::var_os(SUBREAPER).is_none() {
            let status = Process::new(std::env::current_exe().unwrap())
                .args(["--exact", "pty::tests::stop_retries_scope_cleanup_when_hup_exits_the_child_but_a_descendant_survives", "--nocapture"])
                .env(SUBREAPER, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // SAFETY: This isolated test process adopts only its own orphaned fixture processes.
        assert_eq!(
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) },
            0
        );
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2:$5" in
    show:*) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    kill:SIGHUP) : > "$0.hup";;
    kill:SIGKILL) [ -e "$0.allow-stop" ];;
    stop:*)
        if [ ! -e "$0.allow-stop" ]; then
            echo "injected scope stop failure" >&2
            exit 1
        fi
        : > "$0.release"
        while [ ! -e "$0.descendant-exited" ]; do sleep .01; done
        ;;
esac
"#,
        );
        let job = fixture.script(
            "job",
            r#"#!/usr/bin/python3
import os
from pathlib import Path
import signal
import time

signal.signal(signal.SIGHUP, signal.SIG_IGN)
pid = os.fork()
if pid == 0:
    Path('descendant.tmp').write_text(str(os.getpid()))
    Path('descendant.tmp').rename('descendant')
    until = time.monotonic() + 8
    while not Path('ctl.release').exists() and time.monotonic() < until:
        time.sleep(.01)
    Path('ctl.descendant-exited').touch()
    os._exit(0)
signal.signal(signal.SIGHUP, signal.SIG_DFL)
while not Path('ctl.hup').exists():
    time.sleep(.01)
signal.raise_signal(signal.SIGHUP)
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let session = engine
            .register(
                "surviving descendant",
                Launch::shell(fixture.0.clone(), job),
            )
            .unwrap();
        engine.start(&session.id).unwrap();
        fixture.wait_for("descendant").await;
        let pid = fs::read_to_string(fixture.0.join("descendant"))
            .unwrap()
            .parse::<libc::pid_t>()
            .unwrap();

        engine.stop(&session.id).await.unwrap();
        timeout(
            STOP_BUDGET + Duration::from_secs(1),
            engine.join(&session.id),
        )
        .await
        .unwrap()
        .unwrap();
        let ended = engine.session(&session.id).unwrap();
        assert!(ended.scope_cleanup_pending);
        assert_eq!(ended.state, SessionState::Terminated);
        assert!(ended.exit_signal.is_some());
        assert!(ended.error.unwrap().contains("injected scope stop failure"));
        assert_eq!(engine.unreaped_scopes(), 1);
        assert!(!fixture.0.join("ctl.descendant-exited").exists());

        fs::write(fixture.0.join("ctl.allow-stop"), "").unwrap();
        let (first, second) = tokio::join!(engine.stop(&session.id), engine.stop(&session.id));
        first.unwrap();
        second.unwrap();
        let stopped_by_retry = fixture.0.join("ctl.descendant-exited").exists();
        // Release the fixture even when the implementation under test failed to do so.
        fs::write(fixture.0.join("ctl.release"), "").unwrap();
        timeout(Duration::from_secs(3), async {
            loop {
                // SAFETY: pid is the orphan adopted by this isolated subreaper.
                let reaped = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
                if reaped == pid {
                    break;
                }
                assert_eq!(reaped, 0);
                sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap();
        assert!(stopped_by_retry, "the descendant survived the retry");
        assert!(!engine.session(&session.id).unwrap().scope_cleanup_pending);
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    #[tokio::test]
    async fn deferred_retry_cannot_signal_a_replacement_scope() {
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show)
        if [ -e "$0.replaced" ]; then
            echo InvocationID=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
        else
            echo InvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
        fi
        echo ActiveState=active
        ;;
    kill|stop)
        if [ -e "$0.replaced" ]; then : > "$0.signalled-replacement"; fi
        if [ "$2" = stop ]; then exit 1; fi
        ;;
esac
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sh".into());
        launch.args = vec!["-c".into(), "exit 12".into()];
        let session = engine.register("original scope", launch).unwrap();
        engine.start(&session.id).unwrap();
        timeout(Duration::from_secs(3), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();
        let ended = engine.session(&session.id).unwrap();
        assert_eq!(ended.exit_code, Some(12));
        assert_eq!(engine.unreaped_scopes(), 1);
        fs::write(fixture.0.join("ctl.replaced"), "").unwrap();

        let error = engine.stop(&session.id).await.unwrap_err();
        assert!(
            error.to_string().contains("InvocationID changed"),
            "{error:#}"
        );
        assert!(!fixture.0.join("ctl.signalled-replacement").exists());
    }

    #[tokio::test]
    async fn slow_hup_delivery_still_allows_a_full_grace_period_before_sigkill() {
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/usr/bin/python3
import sys
import time
from pathlib import Path

args = sys.argv[1:]
if args[1] == 'show':
    print('ActiveState=active')
    print('InvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')
if args[1] == 'kill' and args[4] == 'SIGHUP':
    time.sleep(.7)
    Path(__file__ + '.hup').write_text(str(time.monotonic_ns()))
if args[1] == 'kill' and args[4] == 'SIGKILL':
    with Path(__file__ + '.kill').open('a') as log:
        print(time.monotonic_ns(), file=log)
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sleep".into());
        launch.args = vec!["8".into()];
        let session = engine.register("slow HUP", launch).unwrap();
        engine.start(&session.id).unwrap();
        wait_running(&engine, &session.id).await;
        engine.stop(&session.id).await.unwrap();
        timeout(Duration::from_secs(5), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        let timestamp = |name| {
            fs::read_to_string(fixture.0.join(name))
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        let grace = Duration::from_nanos(timestamp("ctl.kill") - timestamp("ctl.hup"));
        assert!(grace >= SIGNAL_GRACE, "only {grace:?} after HUP delivery");
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    #[tokio::test]
    async fn cancellation_retries_transient_scope_cleanup_before_deadline() {
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    stop)
        count=$(wc -l < "$0.stops")
        echo stop >> "$0.stops"
        [ "$count" -ge 2 ]
        ;;
esac
"#,
        );
        fs::write(fixture.0.join("ctl.stops"), "").unwrap();
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sleep".into());
        launch.args = vec!["8".into()];
        let session = engine.register("transient cleanup", launch).unwrap();
        engine.start(&session.id).unwrap();
        wait_running(&engine, &session.id).await;
        let requested = Instant::now();
        engine.stop(&session.id).await.unwrap();
        timeout(STOP_BUDGET, engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        let ended = engine.session(&session.id).unwrap();
        assert_eq!(ended.state, SessionState::Terminated);
        assert_eq!(ended.error, None);
        assert!(!ended.scope_cleanup_pending);
        assert_eq!(engine.unreaped_scopes(), 0);
        assert_eq!(
            fs::read_to_string(fixture.0.join("ctl.stops"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        assert!(requested.elapsed() < STOP_BUDGET);
        assert!(!Path::new(&format!("/proc/{}", ended.pid.unwrap())).exists());
    }

    #[tokio::test]
    async fn stop_during_natural_exit_cleanup_keeps_cancel_retries() {
        let fixture = ScopeFixture::new();
        let run = fixture.script("run", "#!/bin/sh\nshift 6\nexec \"$@\"\n");
        // Kill and the systemctl-stop fallback both fail transiently for the first
        // three kill attempts. A failing kill alone is masked by the fallback stop.
        let ctl = fixture.script(
            "ctl",
            r#"#!/bin/sh
case "$2" in
    show) printf 'ActiveState=active\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n';;
    kill)
        count=$( [ -e "$0.kills" ] && wc -l < "$0.kills" || echo 0 )
        echo kill >> "$0.kills"
        if [ "$count" -lt 3 ]; then
            [ "$count" -eq 0 ] && sleep 0.5
            exit 1
        fi
        ;;
    stop)
        count=$( [ -e "$0.kills" ] && wc -l < "$0.kills" || echo 0 )
        [ "$count" -ge 3 ] || exit 1
        ;;
esac
"#,
        );
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let mut launch = Launch::shell(fixture.0.clone(), "/bin/sh".into());
        launch.args = vec!["-c".into(), "exit 0".into()];
        let session = engine.register("natural exit stop", launch).unwrap();
        engine.start(&session.id).unwrap();
        // The shell exits by itself; the first kill (which sleeps) is under way.
        fixture.wait_for("ctl.kills").await;
        engine.stop(&session.id).await.unwrap();
        timeout(Duration::from_secs(8), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        // Two transient failures are retried within the cancel budget; the third
        // kill and the following stop succeed. A single natural-exit retry gives 2.
        let kills = fs::read_to_string(fixture.0.join("ctl.kills")).unwrap();
        assert_eq!(
            kills.lines().count(),
            3,
            "expected cancel retries to reach the third kill"
        );
        let ended = engine.session(&session.id).unwrap();
        assert_eq!(ended.error, None);
        assert_eq!(engine.unreaped_scopes(), 0);
    }

    async fn wait_running(engine: &Engine, id: &str) {
        timeout(Duration::from_secs(3), async {
            loop {
                let session = engine.session(id).unwrap();
                if session.state == SessionState::Running {
                    break;
                }
                assert!(!session.state.finished(), "{:?}", session.error);
                sleep(POLL_INTERVAL).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn run_profile_refuses_a_working_directory_replaced_during_scope_activation() {
        const TEST_PREFIX: &str = "DEVDECK_TEST_EXEC_ARG_";
        if std::env::var_os(format!("{TEST_PREFIX}0")).is_some() {
            let args =
                (0..8).map(|index| std::env::var_os(format!("{TEST_PREFIX}{index}")).unwrap());
            let error = run_profile_exec(args).unwrap_err();
            eprintln!("{error:#}");
            std::process::exit(126);
        }

        let fixture = ScopeFixture::new();
        let work = fixture.0.join("project");
        fs::create_dir(&work).unwrap();
        let run = fixture.script(
            "run",
            r#"#!/bin/sh
shift 7
launcher=$1
shift 2
# Simulate a directory replacement after the launcher inherits the old cwd.
mv "$3" "$3-moved"
mkdir "$3"
i=0
for arg do
    export "DEVDECK_TEST_EXEC_ARG_$i=$arg"
    i=$((i + 1))
done
exec "$launcher" --exact pty::tests::run_profile_refuses_a_working_directory_replaced_during_scope_activation --nocapture
"#,
        );
        let ctl = fixture.script("ctl", "#!/bin/sh\ncase \"$2\" in show) printf 'ActiveState=active\\nInvocationID=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\\n';; esac\n");
        let (engine, _changes) = Engine::with_scope_manager(vec![], ScopeManager { run, ctl });
        let launch = Launch {
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), ": > target-ran".into()],
            cwd: work.clone(),
            kind: SessionKind::Run,
            project_id: Some("project".into()),
            agent_id: None,
        };
        let session = engine.register("replaced directory", launch).unwrap();
        engine.start(&session.id).unwrap();
        timeout(Duration::from_secs(3), engine.join(&session.id))
            .await
            .unwrap()
            .unwrap();

        let moved = fixture.0.join("project-moved");
        assert!(moved.is_dir() && work.is_dir());
        assert!(!moved.join("target-ran").exists() && !work.join("target-ran").exists());
        assert_eq!(engine.session(&session.id).unwrap().exit_code, Some(126));
        let output = engine.read(&session.id, 0).await.unwrap();
        assert!(
            String::from_utf8_lossy(&output.bytes).contains("Project directory is unavailable")
        );
    }

    #[test]
    fn override_with_executable_text_without_shebang_fails_with_exec_format_error() {
        const TEST_PATH: &str = "DEVDECK_TEST_ENOEXEC_PATH";
        let prefix = "DEVDECK_RUN_ENV_test_";
        if let Some(executable) = std::env::var_os(TEST_PATH) {
            let cwd = std::env::current_dir().unwrap();
            let metadata = fs::metadata(&cwd).unwrap();
            let error = exec_profile(
                std::iter::once(executable),
                prefix,
                1,
                Some(
                    [(
                        format!("{prefix}0").into(),
                        "BUILD_FLAG=synthetic value".into(),
                    )]
                    .into(),
                ),
                &cwd,
                (metadata.dev(), metadata.ino()),
            )
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<io::Error>().unwrap().raw_os_error(),
                Some(libc::ENOEXEC)
            );
            std::process::exit(126);
        }

        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let executable = root.join("build= ü");
        let marker = root.join("shell-ran");
        std::fs::write(&executable, format!(": > '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let status = Process::new(std::env::current_exe().unwrap())
            .args(["--exact", "pty::tests::override_with_executable_text_without_shebang_fails_with_exec_format_error"])
            .env(TEST_PATH, executable)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        let ran_in_shell = marker.exists();
        std::fs::remove_dir_all(root).unwrap();

        assert_eq!(status.code(), Some(126));
        assert!(!ran_in_shell);
    }

    #[test]
    fn project_launch_refuses_a_directory_renamed_after_open() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = root.join("registered");
        let moved = root.join("moved");
        std::fs::create_dir_all(&path).unwrap();
        let pair = native_pty_system().openpty(size(80, 24)).unwrap();
        let mut command = Process::new("/bin/sh");
        command.args(["-c", ": > shell-ran"]);
        let mut result = spawn_project_command(
            pair.master.as_raw_fd().unwrap(),
            &path,
            |_| command,
            None,
            || {
                std::fs::rename(&path, &moved).unwrap();
                std::fs::create_dir(&path).unwrap();
            },
        );
        if let Ok(child) = &mut result {
            child.wait().unwrap();
        }
        let shell_ran = moved.join("shell-ran").exists() || path.join("shell-ran").exists();
        std::fs::remove_dir_all(root).unwrap();

        assert_eq!(
            result.unwrap_err().to_string(),
            "Project directory is unavailable"
        );
        assert!(!shell_ran);
    }

    #[test]
    fn child_collection_failure_with_successful_scope_cleanup_is_unreaped() {
        assert!(
            !Cleanup {
                child_collected: false,
                scope_stopped: true
            }
            .complete()
        );
        assert!(
            Cleanup {
                child_collected: true,
                scope_stopped: true
            }
            .complete()
        );
    }

    struct LimitedWriter {
        remaining: usize,
        output: Vec<u8>,
    }

    impl Write for LimitedWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = bytes.len().min(self.remaining);
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.output.extend_from_slice(&bytes[..count]);
            self.remaining -= count;
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn partial_writes_defer_acknowledgement_and_preserve_order() {
        let mut input = PendingInput::default();
        let mut writer = LimitedWriter {
            remaining: 2,
            output: Vec::new(),
        };
        let (first, mut first_result) = oneshot::channel();
        input.enqueue(b"first".to_vec(), first);
        input.flush(&mut writer).unwrap();
        assert_eq!(writer.output, b"fi");
        assert!(matches!(
            first_result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));

        let (second, mut second_result) = oneshot::channel();
        input.enqueue(b"second".to_vec(), second);
        writer.remaining = 4;
        input.flush(&mut writer).unwrap();
        first_result.try_recv().unwrap().unwrap();
        assert!(matches!(
            second_result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert_eq!(writer.output, b"firsts");

        writer.remaining = 5;
        input.flush(&mut writer).unwrap();
        second_result.try_recv().unwrap().unwrap();
        assert_eq!(writer.output, b"firstsecond");
    }

    #[test]
    fn closing_reports_partial_and_undelivered_frames() {
        let mut input = PendingInput::default();
        let (first, mut first_result) = oneshot::channel();
        let (second, mut second_result) = oneshot::channel();
        input.enqueue(b"first".to_vec(), first);
        input.enqueue(b"second".to_vec(), second);
        input
            .flush(&mut LimitedWriter {
                remaining: 2,
                output: Vec::new(),
            })
            .unwrap();
        input.fail("Terminal is closing");

        let first_error = first_result.try_recv().unwrap().unwrap_err();
        let second_error = second_result.try_recv().unwrap().unwrap_err();
        assert!(first_error.to_string().contains("wrote 2 of 5 bytes"));
        assert!(second_error.to_string().contains("wrote 0 of 6 bytes"));
    }

    #[test]
    fn deferred_input_is_bounded() {
        let mut input = PendingInput::default();
        for _ in 0..4 {
            let (result, mut ack) = oneshot::channel();
            input.enqueue(vec![0; 64 * 1024], result);
            assert!(matches!(
                ack.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        let (overflow, mut ack) = oneshot::channel();
        input.enqueue(vec![0], overflow);
        let error = ack.try_recv().unwrap().unwrap_err();
        assert!(error.to_string().contains("busy"));
        assert_eq!(input.frames.len(), 4);
    }

    #[test]
    fn frame_count_limit_rejects_excess_frames_as_busy() {
        let mut input = PendingInput::default();
        for _ in 0..INPUT_FRAME_LIMIT {
            let (result, mut ack) = oneshot::channel();
            input.enqueue(vec![b'x'], result);
            assert!(matches!(
                ack.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        let (overflow, mut ack) = oneshot::channel();
        input.enqueue(vec![b'y'], overflow);
        let error = ack.try_recv().unwrap().unwrap_err();
        assert!(error.to_string().contains("busy"));
        assert_eq!(input.frames.len(), INPUT_FRAME_LIMIT);
    }
}
