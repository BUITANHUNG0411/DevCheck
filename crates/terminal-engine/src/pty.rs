use super::{Command, Entry, Launch, Operation, ScopeManager, SessionState};
use crate::directory::open_canonical_directory_cstr;
use anyhow::{Context, Result, bail, ensure};
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};
use std::{
    collections::VecDeque,
    ffi::CString,
    fs::File,
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    },
    path::Path,
    process::{Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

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
}

/// Supervises one session. A spawned child and its scope must both be cleaned up
/// before the caller can treat the session's processes as gone.
pub(super) fn run(
    entry: &Arc<Entry>,
    launch: &Launch,
    manager: &ScopeManager,
    commands: &Receiver<Command>,
    shutdown_requested: &AtomicBool,
    check_collection: CheckCollection,
) -> bool {
    let mut input = PendingInput::default();
    let mut child = DirectChild {
        handle: None,
        collected: false,
        check_collection,
    };
    let result = supervise(
        entry,
        launch,
        manager,
        commands,
        shutdown_requested,
        &mut input,
        &mut child,
    );
    input.fail("Terminal closed before input delivery");
    if let Err(error) = result {
        let state = entry.state.lock().unwrap().session.state;
        let next = if state == SessionState::Starting {
            SessionState::Failed
        } else {
            SessionState::Lost
        };
        let unit = scope_unit(entry);
        let collected = match child.handle.as_deref_mut() {
            None => true,
            Some(_) if child.collected => true,
            Some(_) if error.is::<ChildNotCollected>() => false,
            Some(handle) => match collect_child(handle, check_collection) {
                Ok(_) => true,
                Err(cleanup) => {
                    tracing::error!(%cleanup, "Terminal child could not be collected");
                    false
                }
            },
        };
        let scope_stopped = match reap_scope(manager, &unit) {
            Ok(()) => true,
            Err(reap) => {
                tracing::error!(%reap, "Terminal scope could not be stopped");
                child.handle.is_none()
            }
        };
        tracing::warn!(?next, "Terminal supervisor failed");
        // `finish` already queued the collected status and cleanup diagnostic
        // in the terminal transition.
        if !matches!(state, SessionState::Exited | SessionState::Terminated)
            && let Err(transition_error) =
                entry.transition(next, |session| session.error = Some(error.to_string()))
        {
            tracing::error!(%transition_error, "Could not record terminal supervisor failure");
        }
        return post_spawn_cleanup_succeeded(collected, scope_stopped);
    }
    true
}

fn post_spawn_cleanup_succeeded(child_collected: bool, scope_stopped: bool) -> bool {
    child_collected && scope_stopped
}

/// Name of the transient systemd user scope that owns this session's process tree.
fn scope_unit(entry: &Entry) -> String {
    format!("devdeck-{}.scope", entry.state.lock().unwrap().session.id)
}

/// Refuses to launch unless the systemd user manager is reachable, so no process runs uncontained.
fn require_user_manager(manager: &ScopeManager) -> Result<()> {
    let output = Process::new(&manager.ctl)
        .args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("Start systemd user manager check; refusing to launch uncontained")?;
    ensure_success(
        output,
        "systemd user manager is unavailable; refusing to launch uncontained",
    )
}

fn ensure_success(output: std::process::Output, context: &str) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    bail!("{context}: {}", detail.trim())
}

/// Waits until systemd reports the session scope active, proving scope assignment before use.
fn wait_for_scope(manager: &ScopeManager, unit: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let active = Process::new(&manager.ctl)
            .args(["--user", "is-active", "--quiet", unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("Check terminal scope")?
            .success();
        if active {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "systemd did not activate the terminal scope {unit}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sends a signal to every process in the session scope through systemd.
/// A scope that is not loaded holds no processes, so there is nothing to signal.
fn scope_kill(manager: &ScopeManager, unit: &str, signal: &str) -> Result<()> {
    let output = Process::new(&manager.ctl)
        .args([
            "--user",
            "kill",
            "--kill-whom=all",
            "--signal",
            signal,
            unit,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("Signal terminal scope")?;
    if output.status.success() || String::from_utf8_lossy(&output.stderr).contains("not loaded") {
        return Ok(());
    }
    ensure_success(output, "Signal terminal scope")
}

/// Stops the scope and waits for systemd to remove it, so descendants cannot outlive the session.
/// A scope that is not loaded holds no processes and counts as stopped.
fn reap_scope(manager: &ScopeManager, unit: &str) -> Result<()> {
    let _ = Process::new(&manager.ctl)
        .args([
            "--user",
            "kill",
            "--kill-whom=all",
            "--signal",
            "SIGKILL",
            unit,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let output = Process::new(&manager.ctl)
        .args(["--user", "stop", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("Stop terminal scope")?;
    if output.status.success() || String::from_utf8_lossy(&output.stderr).contains("not loaded") {
        return Ok(());
    }
    ensure_success(output, "Stop terminal scope")
}

fn spawn_project_command(
    builder: &CommandBuilder,
    master_fd: RawFd,
    path: &Path,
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
    let mut command = Process::new(&builder.get_argv()[0]);
    command
        .args(&builder.get_argv()[1..])
        .env("SHELL", builder.get_shell())
        .envs(builder.iter_extra_env_as_str())
        .stdin(slave.try_clone().context("Duplicate project PTY slave")?)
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
                || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1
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

fn supervise(
    entry: &Arc<Entry>,
    launch: &Launch,
    manager: &ScopeManager,
    commands: &Receiver<Command>,
    shutdown_requested: &AtomicBool,
    input: &mut PendingInput,
    process: &mut DirectChild,
) -> Result<()> {
    require_user_manager(manager)?;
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
    // systemd-run stays in the foreground as the PTY's job, so the scope keeps the controlling terminal.
    let mut builder = CommandBuilder::new(&manager.run);
    builder.args([
        "--user",
        "--scope",
        "--quiet",
        "--collect",
        &format!("--unit={}", unit.trim_end_matches(".scope")),
        "--",
    ]);
    builder.arg(&launch.executable);
    builder.args(&launch.args);
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    let launched: Box<dyn Child + Send + Sync> = if launch.project_id.is_some() {
        Box::new(spawn_project_command(&builder, fd, &launch.cwd, || {})?)
    } else {
        builder.cwd(&launch.cwd);
        pair.slave
            .spawn_command(builder)
            .context("Launch terminal executable")?
    };
    let child = process.handle.insert(launched);
    drop(pair.slave);
    let pid = child.process_id();
    wait_for_scope(manager, &unit)?;
    let group = pair
        .master
        .process_group_leader()
        .filter(|group| *group > 0);
    entry.transition(SessionState::Running, |session| {
        session.pid = pid;
        session.process_group = group;
    })?;

    let mut stopping: Option<Instant> = None;
    let mut output = [0; 8192];
    let mut eof = false;
    loop {
        let readable = if eof {
            false
        } else {
            drain(entry, &mut reader, &mut output, &mut eof)?
        };
        let mut exit = child.try_wait().context("Check PTY child status")?;
        if exit.is_none() && stopping.is_some_and(|deadline| Instant::now() >= deadline) {
            exit = Some(force_stop(
                child.as_mut(),
                manager,
                &unit,
                process.check_collection,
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
            return finish(entry, manager, &unit, exit, stopping.is_some());
        }
        if stopping.is_none()
            && shutdown_requested.load(Ordering::Acquire)
            && let Err(error) = begin_stop(entry, manager, &unit, &mut stopping, input)
        {
            // Keep the direct child through the failure: scope cleanup alone does not
            // prove it ended, so kill it and collect its exit status before finishing.
            tracing::warn!(%error, "Graceful terminal stop failed; forcing it");
            input.fail("Terminal is closing");
            let _ = scope_kill(manager, &unit, "SIGKILL");
            let exit = collect_child(child.as_mut(), process.check_collection)?;
            process.collected = true;
            entry.transition(SessionState::Terminating, |_| {})?;
            return finish(entry, manager, &unit, exit, true);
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
                let exit = force_stop(child.as_mut(), manager, &unit, process.check_collection)?;
                process.collected = true;
                return finish(entry, manager, &unit, exit, stopping.is_some());
            }
        };
        let result = match command.operation {
            Operation::Stop if stopping.is_some() => Ok(()),
            Operation::Stop => begin_stop(entry, manager, &unit, &mut stopping, input),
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

fn begin_stop(
    entry: &Arc<Entry>,
    manager: &ScopeManager,
    unit: &str,
    stopping: &mut Option<Instant>,
    input: &mut PendingInput,
) -> Result<()> {
    scope_kill(manager, unit, "SIGHUP")?;
    entry.transition(SessionState::Terminating, |_| {})?;
    *stopping = Some(Instant::now() + Duration::from_millis(800));
    input.fail("Terminal is closing");
    Ok(())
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

fn force_stop(
    child: &mut (dyn Child + Send + Sync),
    manager: &ScopeManager,
    unit: &str,
    check_collection: CheckCollection,
) -> Result<ExitStatus> {
    scope_kill(manager, unit, "SIGKILL")?;
    collect_child(child, check_collection)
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
) -> Result<ExitStatus> {
    if let Err(error) = child.kill()
        && error.raw_os_error() != Some(libc::ESRCH)
    {
        tracing::warn!(%error, "Kill terminal child");
    }
    let deadline = Instant::now() + Duration::from_secs(2);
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
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn finish(
    entry: &Arc<Entry>,
    manager: &ScopeManager,
    unit: &str,
    exit: ExitStatus,
    stopped: bool,
) -> Result<()> {
    // Record the collected direct-child status even when scope cleanup fails. The
    // supervisor reports cleanup failure separately and shutdown still sees it as
    // unreaped until cleanup succeeds.
    let cleanup = reap_scope(manager, unit);
    let next = if stopped {
        SessionState::Terminated
    } else {
        SessionState::Exited
    };
    entry.transition(next, |session| {
        session.exit_signal = exit.signal().map(str::to_owned);
        session.exit_code = session.exit_signal.is_none().then(|| exit.exit_code());
        session.error = cleanup.as_ref().err().map(ToString::to_string);
    })?;
    cleanup
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_launch_refuses_a_directory_renamed_after_open() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = root.join("registered");
        let moved = root.join("moved");
        std::fs::create_dir_all(&path).unwrap();
        let pair = native_pty_system().openpty(size(80, 24)).unwrap();
        let mut builder = CommandBuilder::new("/bin/sh");
        builder.args(["-c", ": > shell-ran"]);
        let mut result =
            spawn_project_command(&builder, pair.master.as_raw_fd().unwrap(), &path, || {
                std::fs::rename(&path, &moved).unwrap();
                std::fs::create_dir(&path).unwrap();
            });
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
        assert!(!post_spawn_cleanup_succeeded(false, true));
        assert!(post_spawn_cleanup_succeeded(true, true));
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
