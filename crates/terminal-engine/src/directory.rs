//! Linux directory handles shared by PTY launch and project discovery.

use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};

/// Hold a directory open without following symlinks in its canonical path.
pub fn open_canonical_directory(path: &Path) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    open_canonical_directory_cstr(&path)
}

pub(crate) fn open_canonical_directory_cstr(path: &CStr) -> io::Result<File> {
    open_directory(libc::AT_FDCWD, path, libc::RESOLVE_NO_SYMLINKS)
}

/// Resolve through a live descriptor, even if the original directory path changes.
pub fn descriptor_path(directory: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

pub fn is_proc_or_sysfs(directory: &File) -> io::Result<bool> {
    let mut stats = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: The directory is held open and stats points to writable statfs storage.
    if unsafe { libc::fstatfs(directory.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: A successful fstatfs initialized the output.
    let stats = unsafe { stats.assume_init() };
    Ok(matches!(
        stats.f_type,
        libc::PROC_SUPER_MAGIC | libc::SYSFS_MAGIC
    ))
}

/// Check a discovery entry relative to the open root, staying on that mount.
pub fn is_same_mount_directory(root: &File, name: &OsStr) -> io::Result<bool> {
    let name = CString::new(name.as_bytes())?;
    match open_directory(
        root.as_raw_fd(),
        &name,
        libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_XDEV,
    ) {
        Ok(_) => Ok(true),
        Err(error) => match error.raw_os_error() {
            Some(
                libc::EXDEV
                | libc::ELOOP
                | libc::ENOTDIR
                | libc::ENOENT
                | libc::EACCES
                | libc::EPERM,
            ) => Ok(false),
            _ => Err(error),
        },
    }
}

fn open_directory(base: RawFd, path: &CStr, resolve: u64) -> io::Result<File> {
    // SAFETY: open_how is an integer-only kernel ABI struct with zero defaults.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64;
    how.resolve = resolve;
    // SAFETY: path is NUL-terminated and how is readable for the supplied ABI size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            base,
            path.as_ptr(),
            &how as *const libc::open_how,
            size_of::<libc::open_how>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: A successful openat2 returns a fresh descriptor owned by this call.
    Ok(unsafe { File::from_raw_fd(fd as RawFd) })
}
