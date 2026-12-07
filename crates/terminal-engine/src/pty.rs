use super::{Command, Entry, Launch, Operation, SessionState};
use anyhow::{Context, Result, bail};
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};
use std::{
    io::{self, Read, Write},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

pub(super) fn run(entry: &Entry, launch: &Launch, commands: &Receiver<Command>) {
    if let Err(error) = supervise(entry, launch, commands) {
        let state = entry.state.lock().unwrap().session.state;
        let next = if state == SessionState::Starting {
            SessionState::Failed
        } else {
            SessionState::Lost
        };
        tracing::warn!(?next, "Terminal supervisor failed");
        let _ = entry.transition(next, |session| session.error = Some(error.to_string()));
    }
}

fn supervise(entry: &Entry, launch: &Launch, commands: &Receiver<Command>) -> Result<()> {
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
    let mut builder = CommandBuilder::new(&launch.executable);
    builder.cwd(&launch.cwd);
    builder.args(&launch.args);
    builder.env("TERM", "xterm-256color");
    builder.env("COLORTERM", "truecolor");
    let mut child = pair
        .slave
        .spawn_command(builder)
        .context("Launch terminal executable")?;
    drop(pair.slave);
    let pid = child.process_id();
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
            return finish(entry, exit, stopping.is_some());
        }
        if let Some(deadline) = stopping
            && Instant::now() >= deadline
        {
            force_stop(child.as_mut())?;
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
                force_stop(child.as_mut())?;
                return finish(entry, child.wait()?, stopping.is_some());
            }
        };
        let result = match command.operation {
            Operation::Stop if stopping.is_some() => Ok(()),
            Operation::Stop => {
                let result = hangup(pid);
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

fn hangup(pid: Option<u32>) -> Result<()> {
    let Some(pid) = pid
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
    else {
        bail!("The terminal child has no usable process ID");
    };
    // The supervisor still owns this unreaped child. An unreaped PID cannot be reused.
    if unsafe { libc::kill(pid, libc::SIGHUP) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error).context("Send hangup to terminal");
        }
    }
    Ok(())
}

fn force_stop(child: &mut (dyn Child + Send + Sync)) -> Result<()> {
    if let Err(error) = child.kill()
        && error.raw_os_error() != Some(libc::ESRCH)
    {
        return Err(error).context("Stop managed terminal child");
    }
    Ok(())
}

fn finish(entry: &Entry, exit: ExitStatus, stopped: bool) -> Result<()> {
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
