//! An owned handle to a DevDeck-managed systemd user scope's cgroup v2 directory.
//!
//! Holding a directory fd to the scope's cgroup makes cleanup race-free: killing and
//! confirming population are done relative to this fd, never by unit name. If the cgroup
//! is removed, `openat`/write fail with `ENOENT`/`ENODEV`, which is treated as
//! "already gone" rather than retried by name.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use anyhow::{Context, Result, ensure};

/// A directory file descriptor for one owned scope's cgroup directory.
///
/// Kept as an `OwnedFd` so it is never inherited by children and always closed on drop.
pub(crate) struct ScopeHandle {
    dir: OwnedFd,
    /// The validated `ControlGroup` path (e.g. `/user.slice/.../devdeck-<uuid>.scope`),
    /// matched against the cgroup v2 `0::<path>` line when signalling per-pid.
    path: String,
}

impl ScopeHandle {
    /// Opens the cgroup v2 directory for `control_group` (systemd's `ControlGroup`
    /// property, e.g. `/user.slice/user-1000.slice/user@1000.service/app.slice/devdeck-<uuid>.scope`)
    /// under `root`, the cgroup2 mount.
    ///
    /// `O_NOFOLLOW` keeps the final component from being a symlink into an attacker-chosen
    /// directory. The caller must re-check the unit's `InvocationID` after opening (BL-042 A1).
    pub(crate) fn open(root: &Path, control_group: &str) -> Result<ScopeHandle> {
        let rel = validate_control_group(control_group)?;
        let path = root.join(rel);
        let cpath = CString::new(path.as_os_str().as_encoded_bytes())
            .context("cgroup path contains a NUL byte")?;
        // SAFETY: open is called with a valid, NUL-terminated path and flags; a negative
        // return is an error, otherwise the fd is freshly returned and owned exclusively here.
        let fd = unsafe {
            libc::open(
                cpath.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error()).context("Open scope cgroup directory");
        }
        // SAFETY: `fd` is a valid descriptor just returned by a successful open and is
        // owned exclusively by this handle.
        Ok(ScopeHandle {
            dir: unsafe { OwnedFd::from_raw_fd(fd) },
            path: control_group.to_string(),
        })
    }

    /// Sends `signal` to each process listed in `cgroup.procs` that is still a member of
    /// this scope's cgroup.
    ///
    /// Reads `cgroup.procs` relative to the held directory fd, opens a pidfd for each pid,
    /// and re-verifies the process's cgroup v2 path (`0::<path>`) equals this handle's path
    /// before signalling. This is the race-free graceful path (BL-042 A2/A3); `cgroup.kill`
    /// only delivers SIGKILL.
    ///
    /// Returns [`Gone::Yes`] when the cgroup was already removed. Returns [`Gone::No`] if
    /// `cgroup.procs` was readable, even if it listed no pids.
    pub(crate) fn signal(&self, signal: libc::c_int) -> Result<Gone> {
        let name = c"cgroup.procs";
        let fd = match self.openat(name, libc::O_RDONLY | libc::O_CLOEXEC) {
            Ok(fd) => fd,
            Err(error) if is_gone(&error) => return Ok(Gone::Yes),
            Err(error) => return Err(error).context("Read cgroup.procs"),
        };
        let file = File::from(fd);
        let mut buf = String::new();
        file.take(1024 * 1024).read_to_string(&mut buf)?;

        let mut first_error = None;
        for line in buf.lines() {
            if line.is_empty() {
                continue;
            }
            // A malformed line is remembered like any other failure so the remaining
            // members are still signalled.
            let result = match line.trim().parse::<libc::pid_t>() {
                Ok(pid) => self.signal_pid(pid, signal),
                Err(_) => Err(anyhow::anyhow!("Invalid cgroup.procs content: {line:?}")),
            };
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error).context("Signal scope process");
        }
        Ok(Gone::No)
    }

    /// Opens a pidfd for `pid` and signals it only if it still belongs to this scope's cgroup.
    fn signal_pid(&self, pid: libc::pid_t, signal: libc::c_int) -> Result<()> {
        // SAFETY: SYS_pidfd_open takes the pid as-is and a flags argument of 0; a negative
        // return is an errno, otherwise the descriptor is freshly owned here.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            // ESRCH: the process already exited; nothing of ours left to signal.
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(error.into());
        }
        // syscall returns c_long; a pidfd is an i32 fd.
        let fd: libc::c_int =
            i32::try_from(fd).context("pidfd_open returned an out-of-range descriptor")?;
        // SAFETY: `fd` is a valid descriptor just returned by a successful pidfd_open and is
        // owned exclusively here for the duration of this function.
        let pidfd = unsafe { OwnedFd::from_raw_fd(fd) };

        // The pid can be reused after the process exits, but the signal is sent through the
        // pidfd, which refers only to the original process and fails with ESRCH once it has
        // exited, so no other process can be signalled. Require the cgroup v2 line `0::<path>`
        // to match our own path exactly.
        let proc_cgroup = match std::fs::read_to_string(format!("/proc/{pid}/cgroup")) {
            Ok(content) => content,
            Err(_) => return Ok(()),
        };
        let ours = proc_cgroup.lines().any(|line| {
            line.strip_prefix("0::")
                .is_some_and(|path| path == self.path)
        });
        if !ours {
            return Ok(());
        }

        // SAFETY: pidfd is a valid pidfd and signal is a valid signal number; a negative
        // return is an errno, otherwise the signal was delivered.
        let ret = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                pidfd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if ret < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            return Err(anyhow::Error::new(error).context("Send signal via pidfd"));
        }
        Ok(())
    }

    /// Writes `1` to `cgroup.kill`, relative to this handle.
    ///
    /// Returns [`Gone::Yes`] when the cgroup was already removed (the openat or write
    /// failed with `ENOENT` or `ENODEV`): nothing of ours is left to signal.
    pub(crate) fn kill(&self) -> Result<Gone> {
        let name = c"cgroup.kill";
        let fd = match self.openat(name, libc::O_WRONLY | libc::O_CLOEXEC) {
            Ok(fd) => fd,
            Err(error) if is_gone(&error) => return Ok(Gone::Yes),
            Err(error) => return Err(error).context("Write cgroup.kill"),
        };
        let mut file = File::from(fd);
        match file.write_all(b"1") {
            Ok(()) => Ok(Gone::No),
            Err(error) if is_gone(&error) => Ok(Gone::Yes),
            Err(error) => Err(error).context("Write cgroup.kill"),
        }
    }

    /// Reports whether the scope still has members by reading `populated` from
    /// `cgroup.events`, relative to this handle.
    ///
    /// Returns `None` when the cgroup is gone.
    pub(crate) fn populated(&self) -> Result<Option<bool>> {
        let name = c"cgroup.events";
        let fd = match self.openat(name, libc::O_RDONLY | libc::O_CLOEXEC) {
            Ok(fd) => fd,
            Err(error) if is_gone(&error) => return Ok(None),
            Err(error) => return Err(error).context("Read cgroup.events"),
        };
        let file = File::from(fd);
        let mut buf = String::new();
        file.take(4096).read_to_string(&mut buf)?;
        let populated = buf
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                (key == "populated").then_some(value)
            })
            .context("cgroup.events has no populated line")?;
        ensure!(
            populated == "0" || populated == "1",
            "Invalid populated value"
        );
        Ok(Some(populated == "1"))
    }

    /// Opens a path relative to this handle, returning `errno` on failure instead of
    /// constructing an error, so callers can distinguish "gone" from other failures.
    ///
    /// SAFETY of the single `openat` call: `name` is a valid, NUL-terminated path with no
    /// embedded NULs, `dirfd` is a valid directory fd, and the flags never contain `O_CREAT`
    /// or `O_TRUNC` without a mode, so no unused-argument hazard exists. On a non-negative
    /// return the descriptor is freshly created and owned exclusively here.
    fn openat(&self, name: &CStr, flags: libc::c_int) -> std::io::Result<OwnedFd> {
        // SAFETY: see the comment above; a negative return is an error.
        let fd = unsafe { libc::openat(self.dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is a valid descriptor just returned by a successful openat and is
        // owned exclusively here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

/// Whether a scope was already removed, so acting through the held handle cannot reach
/// anything of ours.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Gone {
    No,
    Yes,
}

/// Validates a systemd `ControlGroup` property against this crate's safety contract
/// (BL-042 A9) and returns it with the leading `/` trimmed for joining onto the mount.
fn validate_control_group(control_group: &str) -> Result<&str> {
    ensure!(!control_group.is_empty(), "ControlGroup is empty");
    ensure!(
        control_group.starts_with('/'),
        "ControlGroup must be absolute"
    );
    ensure!(
        !control_group.as_bytes().contains(&0),
        "ControlGroup contains a NUL byte"
    );
    // Split on '/'. The leading slash yields the single allowed empty component (index 0);
    // every other component must be non-empty and not "." or "..".
    let mut components = control_group.split('/');
    ensure!(
        components.next() == Some(""),
        "ControlGroup must start with a leading slash"
    );
    let rest: Vec<&str> = components.collect();
    ensure!(!rest.is_empty(), "ControlGroup has no scope component");
    for component in &rest {
        ensure!(
            *component != "." && *component != ".." && !component.is_empty(),
            "ControlGroup has an invalid component"
        );
    }
    ensure!(
        rest.last()
            .context("ControlGroup has no scope component")?
            .ends_with(".scope"),
        "ControlGroup must end in a .scope"
    );
    Ok(control_group.trim_start_matches('/'))
}

fn is_gone(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOENT) | Some(libc::ENODEV)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "devdeck-scope-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn emulated_scope(root: &Path, events: &str) -> std::path::PathBuf {
        let dir = root.join("a.slice/devdeck-x.scope");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.kill"), "0").unwrap();
        std::fs::write(dir.join("cgroup.events"), events).unwrap();
        std::fs::write(dir.join("cgroup.procs"), "").unwrap();
        dir
    }

    fn remove_all(path: &Path) {
        let _ = std::fs::remove_dir_all(path);
    }

    fn path_is_dir_fd(handle: &ScopeHandle) -> bool {
        // SAFETY: zeroed() produces a value valid for stat, which fstat writes.
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        // SAFETY: handle.dir is a valid, open file descriptor owned by this handle; &mut stat
        // points to writable, properly aligned storage that fstat fills in.
        let ret = unsafe { libc::fstat(handle.dir.as_raw_fd(), &mut stat) };
        ret == 0 && (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR
    }

    #[test]
    fn open_accepts_valid_path_and_is_dir() {
        let root = temp_root();
        emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        assert!(path_is_dir_fd(&handle));
        remove_all(&root);
        drop(handle);
    }

    #[test]
    fn open_rejects_invalid_paths() {
        let root = temp_root();
        emulated_scope(&root, "populated 1\nfrozen 0\n");
        for bad in [
            "",
            "relative",
            "/a/../b.scope",
            "/a/./b.scope",
            "/a//b.scope",
            "/a/b",
            "/a/b\0.scope",
        ] {
            assert!(ScopeHandle::open(&root, bad).is_err(), "accepted {bad:?}");
        }
        remove_all(&root);
    }

    #[test]
    fn open_refuses_symlink_final_component() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        std::fs::create_dir(root.join("target.scope")).unwrap();
        std::os::unix::fs::symlink("target.scope", dir.join("link.scope")).unwrap();
        assert!(ScopeHandle::open(&root, "/a.slice/devdeck-x.scope/link.scope").is_err());
        remove_all(&root);
    }

    #[test]
    fn kill_writes_one_and_reports_not_gone() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        assert_eq!(handle.kill().unwrap(), Gone::No);
        assert_eq!(std::fs::read(dir.join("cgroup.kill")).unwrap(), b"1");
        remove_all(&root);
    }

    #[test]
    fn populated_reads_value_and_tracks_rewrite() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        assert_eq!(handle.populated().unwrap(), Some(true));
        std::fs::write(dir.join("cgroup.events"), "populated 0\nfrozen 0\n").unwrap();
        assert_eq!(handle.populated().unwrap(), Some(false));
        remove_all(&root);
    }

    #[test]
    fn signal_does_not_signal_child_in_wrong_cgroup() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        // The child's real cgroup does not match the handle's fake path, so the
        // membership check (A3) must skip it. We send SIGTERM, not SIGKILL, so a
        // "hit" would terminate sleep cleanly and try_wait would see it.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::write(dir.join("cgroup.procs"), format!("{}\n", child.id())).unwrap();
        assert_eq!(handle.signal(libc::SIGTERM).unwrap(), Gone::No);
        assert!(
            child.try_wait().unwrap().is_none(),
            "child was signalled despite not being a member"
        );
        let _ = child.kill();
        let _ = child.wait();
        remove_all(&root);
    }

    #[test]
    fn signal_with_nonexistent_pid_returns_not_gone() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        // A child we spawn and reap: its pid no longer resolves to a process.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let reaped_pid = child.id();
        child.wait().unwrap();
        std::fs::write(dir.join("cgroup.procs"), format!("{reaped_pid}\n")).unwrap();
        assert_eq!(handle.signal(libc::SIGTERM).unwrap(), Gone::No);
        remove_all(&root);
    }

    #[test]
    fn signal_after_removing_directory_returns_gone_yes() {
        let root = temp_root();
        emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        remove_all(&root);
        assert_eq!(handle.signal(libc::SIGTERM).unwrap(), Gone::Yes);
    }

    #[test]
    fn signal_malformed_cgroup_procs_returns_error() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        std::fs::write(dir.join("cgroup.procs"), "abc\n").unwrap();
        assert!(handle.signal(libc::SIGTERM).is_err());
        remove_all(&root);
    }

    #[test]
    fn gone_scope_reports_kill_yes_and_populated_none() {
        let root = temp_root();
        emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        remove_all(&root);
        assert_eq!(handle.kill().unwrap(), Gone::Yes);
        assert_eq!(handle.populated().unwrap(), None);
    }

    #[test]
    fn handle_never_touches_a_same_name_replacement_cgroup() {
        let root = temp_root();
        let dir = emulated_scope(&root, "populated 1\nfrozen 0\n");
        let handle = ScopeHandle::open(&root, "/a.slice/devdeck-x.scope").unwrap();
        remove_all(&root);

        // Recreate the same path as a replacement scope holding a live child.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.kill"), "0").unwrap();
        std::fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::write(dir.join("cgroup.procs"), format!("{}\n", child.id())).unwrap();

        // The held fd refers to the deleted original directory, so nothing in
        // the replacement is reachable: every op reports the scope gone.
        assert_eq!(handle.kill().unwrap(), Gone::Yes);
        assert_eq!(handle.signal(libc::SIGTERM).unwrap(), Gone::Yes);
        assert_eq!(handle.populated().unwrap(), None);

        // The replacement is untouched: kill file unchanged and child still alive.
        assert_eq!(
            std::fs::read(dir.join("cgroup.kill")).unwrap(),
            b"0",
            "handle touched the replacement cgroup's cgroup.kill"
        );
        assert!(
            child.try_wait().unwrap().is_none(),
            "handle killed the replacement cgroup's child"
        );

        child.kill().unwrap();
        child.wait().unwrap();
        remove_all(&root);
    }
}
