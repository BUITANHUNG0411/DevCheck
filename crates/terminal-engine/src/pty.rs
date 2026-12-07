use super::{Command, Entry, Launch, Operation, ScopeManager, SessionState};
use anyhow::{Context, Result, bail, ensure};
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    process::{Command as Process, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub(super) fn run(
    entry: &Entry,
    launch: &Launch,
    manager: &ScopeManager,
    commands: &Receiver<Command>,
) {
    if let Err(error) = supervise(entry, launch, manager, commands) {
        let state = entry.state.lock().unwrap().session.state;
        let next = if state == SessionState::Starting {
            SessionState::Failed
        } else {
            SessionState::Lost
        };
        let unit = scope_unit(entry);
        reap_scope(manager, &unit);
        tracing::warn!(?next, "Terminal supervisor failed");
        let _ = entry.transition(next, |session| session.error = Some(error.to_string()));
    }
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
fn reap_scope(manager: &ScopeManager, unit: &str) {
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
    let _ = Process::new(&manager.ctl)
        .args(["--user", "stop", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn supervise(
    entry: &Entry,
    launch: &Launch,
    manager: &ScopeManager,
    commands: &Receiver<Command>,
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
    builder.cwd(&launch.cwd);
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
    let mut child = pair
        .slave
        .spawn_command(builder)
        .context("Launch terminal executable")?;
    drop(pair.slave);
    let pid = child.process_id();
    if let Err(error) = wait_for_scope(manager, &unit) {
        let _ = child.kill();
        return Err(error);
    }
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
    let mut input = None::<(Vec<u8>, usize)>;
    loop {
        let readable = if eof {
            false
        } else {
            drain(entry, &mut reader, &mut output, &mut eof)?
        };
        if let Some(exit) = child.try_wait().context("Check PTY child status")? {
            // The child may have written its final bytes between the read and wait calls.
            for _ in 0..8 {
                if !drain(entry, &mut reader, &mut output, &mut eof)? {
                    break;
                }
            }
            return finish(entry, manager, &unit, exit, stopping.is_some());
        }
        if let Some(deadline) = stopping
            && Instant::now() >= deadline
        {
            force_stop(child.as_mut(), manager, &unit)?;
            stopping = Some(Instant::now() + Duration::from_secs(2));
        }
        if let Some((bytes, written)) = &mut input {
            match writer.write(&bytes[*written..]) {
                Ok(count) => {
                    *written += count;
                    if *written == bytes.len() {
                        input = None;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.raw_os_error() == Some(libc::EIO) => input = None,
                Err(error) => return Err(error).context("Write terminal input"),
            }
        }

        let wait = if readable {
            Duration::ZERO
        } else {
            Duration::from_millis(12)
        };
        let command = match commands.recv_timeout(wait) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                force_stop(child.as_mut(), manager, &unit)?;
                return finish(entry, manager, &unit, child.wait()?, stopping.is_some());
            }
        };
        let result = match command.operation {
            Operation::Stop if stopping.is_some() => Ok(()),
            Operation::Stop => {
                let result = scope_kill(manager, &unit, "SIGHUP");
                if result.is_ok() {
                    entry.transition(SessionState::Terminating, |_| {})?;
                    stopping = Some(Instant::now() + Duration::from_millis(800));
                }
                result
            }
            _ if stopping.is_some() => Err(anyhow::anyhow!("Terminal is closing")),
            Operation::Input(_) if input.is_some() => {
                Err(anyhow::anyhow!("Terminal input is busy"))
            }
            Operation::Input(bytes) => {
                entry.state.lock().unwrap().session.last_activity = super::now();
                input = Some((bytes, 0));
                Ok(())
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

fn force_stop(
    child: &mut (dyn Child + Send + Sync),
    manager: &ScopeManager,
    unit: &str,
) -> Result<()> {
    scope_kill(manager, unit, "SIGKILL")?;
    if let Err(error) = child.kill()
        && error.raw_os_error() != Some(libc::ESRCH)
    {
        return Err(error).context("Stop managed terminal child");
    }
    Ok(())
}

fn finish(
    entry: &Entry,
    manager: &ScopeManager,
    unit: &str,
    exit: ExitStatus,
    stopped: bool,
) -> Result<()> {
    // Reap before publishing the final state so no scope descendant survives a finished session.
    reap_scope(manager, unit);
    let next = if stopped {
        SessionState::Terminated
    } else {
        SessionState::Exited
    };
    entry.transition(next, |session| {
        session.exit_signal = exit.signal().map(str::to_owned);
        session.exit_code = session.exit_signal.is_none().then(|| exit.exit_code());
    })
}
