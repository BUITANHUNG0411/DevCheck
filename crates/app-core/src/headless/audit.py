"""Make sandbox policy decisions on a private seccomp notification fd."""

import ctypes
import errno
import fcntl
import os
import platform
import posixpath
import resource
import select
import socket
import struct
import time

libc = ctypes.CDLL(None, use_errno=True)
x86 = platform.machine() == "x86_64"
arch, seccomp_nr = {
    "x86_64": (0xc000003e, 317),
    "aarch64": (0xc00000b7, 277),
}[platform.machine()]

# Native syscall numbers. The mount and network namespace remain the hard
# boundary: notification CONTINUE never grants access that the kernel denied.
plain = (
    {76, 83, 85, 87, 90, 92, 94, 132, 133, 188, 189, 197, 198, 235}
    if x86 else {5, 6, 14, 15, 45}
)
relative = (
    {258, 259, 260, 261, 263, 268, 280} if x86 else {33, 34, 35, 53, 54, 88}
) | {452, 463, 466}
pair = {264, 265, 316} if x86 else {37, 38, 276}
plain_pair = {82, 86} if x86 else set()
symlink_at = 266 if x86 else 36
opens = {2, 257, 437} if x86 else {56, 437}
socket_nr, socketpair_nr, connect_nr, bind_nr, sendto_nr, sendmsg_nr, sendmmsg_nr = (
    (41, 53, 42, 49, 44, 46, 307) if x86 else (198, 199, 203, 200, 206, 211, 269)
)
# Descriptor-only mutations (including writes and destination descriptors for
# zero-copy writes). Pipes, local sockets and anonymous eventfds are allowed.
output_fd = dict.fromkeys(
    (1, 18, 20, 40, 77, 91, 93, 190, 199, 285, 296, 328) if x86
    else (7, 16, 46, 47, 52, 55, 64, 66, 68, 70, 71, 287), 0
)
output_fd.update(dict.fromkeys((275, 326) if x86 else (76, 285), 2))
mmap_nr = 9 if x86 else 222
network = {socket_nr, socketpair_nr, connect_nr, bind_nr, sendto_nr, sendmsg_nr, sendmmsg_nr}
blocked = {165, 272, 304, 308} if x86 else {40, 97, 265, 268}
blocked |= {425, 426, 427, 428, 429, 430, 431, 432, 433, 442, 467}
# Linux keyrings can outlive a process and are not isolated by the PID namespace.
blocked |= {248, 249, 250} if x86 else {217, 218, 219}  # add_key, request_key, keyctl
notify = plain | relative | plain_pair | pair | opens | network | blocked | {symlink_at}
if x86:
    notify.add(88)  # symlink
clone_nr = 56 if x86 else 220
prctl_nr = 157 if x86 else 167
setrlimit_nr, prlimit_nr = (160, 302) if x86 else (164, 261)
blocked.add(seccomp_nr)
notify.update({seccomp_nr, prctl_nr, setrlimit_nr, prlimit_nr, mmap_nr} | output_fd.keys())


class Filter(ctypes.Structure):
    _fields_ = [("code", ctypes.c_ushort), ("jt", ctypes.c_ubyte), ("jf", ctypes.c_ubyte),
                ("k", ctypes.c_uint)]


class Program(ctypes.Structure):
    _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.POINTER(Filter))]


def install():
    allow, watch, kill = 0x7fff0000, 0x7fc00000, 0x80000000
    rules = [
        (0x20, 0, 0, 4),                # seccomp_data.arch
        (0x15, 1, 0, arch),
        (0x06, 0, 0, kill),
        (0x20, 0, 0, 0),                # seccomp_data.nr
        (0x35, 0, 1, 0x40000000),       # reject x32 aliases
        (0x06, 0, 0, kill),
        (0x15, 0, 1, 435),              # clone3 falls back to inspectable clone
        (0x06, 0, 0, 0x00050000 | errno.ENOSYS),
        (0x15, 0, 4, clone_nr),
        (0x20, 0, 0, 16),               # clone flags on these two little-endian ABIs
        (0x45, 0, 1, 0x7e020080),       # no nested namespaces
        (0x06, 0, 0, watch),
        (0x06, 0, 0, allow),
    ]
    for number in sorted(notify):
        rules.extend([(0x15, 0, 1, number), (0x06, 0, 0, watch)])
    rules.append((0x06, 0, 0, allow))
    filters = (Filter * len(rules))(*rules)
    program = Program(len(filters), filters)
    if libc.prctl(38, 1, 0, 0, 0) != 0:  # PR_SET_NO_NEW_PRIVS
        raise OSError(ctypes.get_errno(), "set no_new_privs")
    fd = libc.syscall(seccomp_nr, 1, 8, ctypes.byref(program))  # SET_MODE_FILTER, NEW_LISTENER
    if fd < 0:
        raise OSError(ctypes.get_errno(), "install provider syscall policy")
    return fd


def wait_for_listener(pid, fd):
    pidfd = os.pidfd_open(pid)
    try:
        for _ in range(200):
            listener = libc.syscall(438, pidfd, fd, 0)  # pidfd_getfd on both ABIs
            if listener >= 0:
                if not os.fstat(listener).st_mode & 0o170000:
                    return listener
                os.close(listener)
                time.sleep(0.005)
                continue
            error = ctypes.get_errno()
            # The child initially holds the placeholder pipe. Wait until the
            # trusted child has published its seccomp fd before duplicating it.
            if error != errno.EBADF:
                raise OSError(error, "open provider policy listener")
            time.sleep(0.005)
        raise RuntimeError("provider policy listener did not start")
    finally:
        os.close(pidfd)


def loopback(address):
    family = struct.unpack_from("=H", address)[0]
    if family == socket.AF_INET:
        return len(address) >= 16 and address[4] == 127
    if family == socket.AF_INET6:
        return len(address) >= 28 and address[8:24] == b"\0" * 15 + b"\1"
    # AF_UNSPEC disconnects a datagram socket.
    return family == socket.AF_UNSPEC


def allowed(proc, pid, number, args):
    if number in blocked or number == clone_nr:
        return False
    if number == prctl_nr:
        # Preserve the monitor's visibility and prevent untrusted replacement
        # seccomp notification filters. setpriv still uses other prctl options.
        return args[0] not in (4, 22)
    if number == setrlimit_nr:
        return ctypes.c_uint(args[0]).value != resource.RLIMIT_CORE
    if number == prlimit_nr:
        return not args[2] or ctypes.c_uint(args[1]).value != resource.RLIMIT_CORE
    if number in (socket_nr, socketpair_nr):
        return args[0] in (socket.AF_INET, socket.AF_INET6)

    def permitted_fd(fd):
        try:
            path = os.readlink(f"{pid}/fd/{ctypes.c_int(fd).value}", dir_fd=proc)
        except FileNotFoundError:
            return True  # The kernel will reject an invalid descriptor.
        return (path in ("/workspace", "/dev/null") or path.startswith(
            ("/workspace/", "pipe:[", "socket:[", "anon_inode:", "/memfd:")
        ))

    if number in output_fd:
        return permitted_fd(args[output_fd[number]])
    if number == mmap_nr:
        protection, flags, fd = args[2:5]
        return not (protection & 2 and flags & 1 and not flags & 32) or permitted_fd(fd)
    if number in opens and number != 437:
        flags = args[1 if x86 and number == 2 else 2]
        if not flags & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC | (os.O_TMPFILE & ~os.O_DIRECTORY)):
            return True
    memory = os.open(f"{pid}/mem", os.O_RDONLY, dir_fd=proc)
    try:
        def read(pointer, length):
            return os.pread(memory, length, pointer)

        def permitted_path(pointer, directory=None, follow=True, device=False):
            if pointer:
                raw = read(pointer, 4096)
                name, separator, _ = raw.partition(b"\0")
                if not separator:
                    return False
                name = os.fsdecode(name)
            else:
                name = ""
            if not name.startswith("/"):
                signed = ctypes.c_int(directory).value if directory is not None else -100
                link = "cwd" if signed == -100 else f"fd/{signed}"
                base = os.readlink(f"{pid}/{link}", dir_fd=proc)
                name = posixpath.join(base, name) if name else base
            path = os.path.realpath(name) if follow else posixpath.join(
                os.path.realpath(posixpath.dirname(name)), posixpath.basename(name)
            )
            # Normalize '.'/'..' after resolving parent symlinks.
            path = posixpath.normpath(path)
            return (path == "/workspace" or path.startswith("/workspace/")
                    or (device and path == "/dev/null"))

        if number in opens:
            direct = x86 and number == 2
            if number == 437:
                flags = struct.unpack("=Q", read(args[2], 8))[0]
                if not flags & (os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC
                                | (os.O_TMPFILE & ~os.O_DIRECTORY)):
                    return True
            return permitted_path(args[0] if direct else args[1], None if direct else args[0],
                                  follow=not flags & os.O_NOFOLLOW, device=True)
        if number in network:
            if number in (connect_nr, bind_nr, sendto_nr):
                index = 4 if number == sendto_nr else 1
                pointer, length = args[index:index + 2]
                return (not pointer and number == sendto_nr
                        or 2 <= length <= 128 and loopback(read(pointer, length)))
            # Linux 64-bit msghdr begins with msg_name and msg_namelen.
            count = args[2] if number == sendmmsg_nr else 1
            if count > 1024:
                return False
            for index in range(count):
                pointer, length = struct.unpack("=QI", read(args[1] + index * 64, 12))
                if pointer and not (2 <= length <= 128 and loopback(read(pointer, length))):
                    return False
            return True
        if number in plain:
            nofollow = {87, 94, 189, 198, 83, 133} if x86 else {6, 15}
            return permitted_path(args[0], follow=number not in nofollow)
        if number in relative:
            nofollow = {258, 259, 263} if x86 else {33, 34, 35}
            return permitted_path(args[1], args[0], follow=number not in nofollow)
        if number in pair:
            return permitted_path(args[1], args[0], follow=False) and permitted_path(args[3], args[2], follow=False)
        if number in plain_pair:
            return permitted_path(args[0], follow=False) and permitted_path(args[1], follow=False)
        if number == symlink_at:
            return permitted_path(args[2], args[1], follow=False)
        return x86 and number == 88 and permitted_path(args[1], follow=False)
    finally:
        os.close(memory)


def monitor(listener, proc, record, done):
    poll = select.poll()
    poll.register(listener, select.POLLIN)
    while not done.is_set():
        events = poll.poll(20)
        if not events:
            continue
        if events[0][1] & select.POLLHUP:
            return
        request = bytearray(80)  # struct seccomp_notif
        try:
            fcntl.ioctl(listener, 0xc0502100, request)  # SECCOMP_IOCTL_NOTIF_RECV
        except OSError as error:
            if error.errno == errno.ENOENT:
                continue
            raise
        identity, pid, _, number, _, _, *args = struct.unpack("=QIIiIQ6Q", request)
        try:
            permit = allowed(proc, pid, number, args)
        except (OSError, ValueError, OverflowError, struct.error):
            permit = False
        if not permit:
            record()
        # CONTINUE is safe here because the namespace and read-only mounts
        # independently contain even arguments changed by another thread.
        response = struct.pack("=QqiI", identity, 0, 0 if permit else -errno.EPERM, int(permit))
        try:
            fcntl.ioctl(listener, 0xc0182101, response)  # SECCOMP_IOCTL_NOTIF_SEND
        except OSError as error:
            if error.errno != errno.ENOENT:
                raise
