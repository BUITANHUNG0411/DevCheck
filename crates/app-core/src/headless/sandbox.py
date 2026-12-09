"""Trusted PID 1 bootstrap, run by unshare before the provider is started."""

import ctypes
import errno
import fcntl
import os
import select
import resource
import socket
import struct
import subprocess
import sys
import threading

from contextlib import suppress

# A Python relay thread can only live as long as this PID namespace.

root, network, program, *args = sys.argv[1:]
# Load trusted code before entering the chroot. No provider-controlled import path.
with open(root + "/provider/audit.py", "rb") as script:
    audit = {}
    exec(compile(script.read(), "audit.py", "exec"), audit)
denied = os.open(root + "/provider/denied", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)


def policy_denied():
    os.pwrite(denied, b"1", 0)


def spawn(command, env, stdin, record, close=None):
    acknowledge, ready = os.pipe()
    # Reserve the lowest free descriptor before fork. The trusted child closes
    # this slot immediately before installing the filter; neither operation
    # opens another descriptor.
    slot = os.dup(ready)
    pid = os.fork()
    if pid == 0:
        try:
            # Linux treats a core limit of one byte as an opt-out for piped
            # core handlers, which ignore a zero limit. It is also too small
            # for a regular core file. The filter locks this across exec.
            resource.setrlimit(resource.RLIMIT_CORE, (1, 1))
            # Allow the trusted supervisor to duplicate the listener before exec.
            if ctypes.CDLL(None).prctl(4, 1, 0, 0, 0) != 0:
                raise RuntimeError("could not expose the private listener to the supervisor")
            os.close(slot)
            listener = audit["install"]()
            if listener != slot or os.read(acknowledge, 1) != b"1":
                os._exit(125)
            for fd in (listener, acknowledge, ready, denied, proc, close):
                if fd is not None:
                    os.close(fd)
            if stdin is not None:
                os.dup2(stdin, 0)
                os.close(stdin)
            _, ceiling = resource.getrlimit(resource.RLIMIT_NPROC)
            limit = 256 if ceiling == resource.RLIM_INFINITY else min(ceiling, 256)
            resource.setrlimit(resource.RLIMIT_NPROC, (limit, limit))
            os.execve(command[0], command, env)
        finally:
            os._exit(125)
    os.close(slot)
    os.close(acknowledge)
    with os.fdopen(ready, "wb") as ack:
        listener = audit["wait_for_listener"](pid, slot)
        ack.write(b"1")
    done = threading.Event()

    def supervise():
        try:
            audit["monitor"](listener, proc, record, done)
        except BaseException:
            os._exit(126)
        finally:
            os.close(listener)

    monitor = threading.Thread(target=supervise, daemon=True)
    monitor.start()
    return pid, done, monitor

host_net = os.environ["DEVDECK_HOST_NET"]
allowed_socket_errors = (errno.EPERM, errno.EACCES, errno.ENETUNREACH, errno.EHOSTUNREACH)


def mount(source, target, options):
    destination = root + target
    subprocess.run(["/usr/bin/mount", "--bind", source, destination], check=True)
    subprocess.run(
        ["/usr/bin/mount", "-o", "remount,bind," + options, destination], check=True
    )


def relay(source, destination):
    with source, destination:
        channels = {source: destination, destination: source}
        while channels:
            readable, _, _ = select.select(list(channels), [], [], 30)
            if not readable:
                return
            for channel in readable:
                data = channel.recv(65536)
                if data:
                    channels[channel].sendall(data)
                else:
                    channels.pop(channel).shutdown(socket.SHUT_WR)


def forward(client):
    with suppress(OSError), client:
        with socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect("/broker/proxy")
            relay(client, upstream)


def serve_proxy(listener):
    slots = threading.BoundedSemaphore(16)

    def handle(client):
        try:
            forward(client)
        finally:
            slots.release()

    while True:
        client, _ = listener.accept()
        if slots.acquire(blocking=False):
            threading.Thread(target=handle, args=(client,), daemon=True).start()
        else:
            policy_denied()
            client.close()


# These checks run before reading any start request or prompt.
if os.getpid() != 1 or os.readlink("/proc/self/ns/net") == host_net:
    raise RuntimeError("missing PID or network namespace")
# The actual chroot and checks below are in the same namespace as the provider.
subprocess.run(["/usr/bin/mount", "--bind", root, root], check=True)
mount("/usr", "/usr", "ro,nosuid,nodev")
subprocess.run(["/usr/bin/mount", "-t", "proc", "proc", root + "/audit"], check=True)
proc = os.open(root + "/audit", os.O_RDONLY | os.O_DIRECTORY)
subprocess.run(["/usr/bin/umount", "-l", root + "/audit"], check=True)
for name in ("null", "random", "urandom"):
    mount("/dev/" + name, "/dev/" + name, "ro,nosuid,noexec")
subprocess.run([
    "/usr/bin/mount", "-t", "tmpfs", "-o", "size=512m,nr_inodes=65536,nosuid,nodev,mode=0700",
    "tmpfs", root + "/workspace",
], check=True)
subprocess.run(["/usr/bin/cp", "-a", "--", root + "/source", root + "/workspace/project"], check=True)
subprocess.run(["/usr/bin/mount", "-o", "remount,bind,ro,nosuid,nodev", root], check=True)
os.chroot(root)
os.chdir("/workspace/project")
if (any(not os.statvfs(path).f_flag & os.ST_RDONLY for path in ("/", "/usr", "/broker"))
        or os.statvfs("/workspace").f_flag & os.ST_RDONLY):
    raise RuntimeError("unexpected sandbox mount permissions")
# Deny tracing the privileged namespace bootstrap by the same-uid provider.
if ctypes.CDLL(None).prctl(4, 0, 0, 0, 0) != 0:  # PR_SET_DUMPABLE
    raise RuntimeError("failed to protect sandbox supervisor")

try:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(("192.0.2.1", 9))
except OSError as error:
    if error.errno not in allowed_socket_errors:
        raise
else:
    raise RuntimeError("unexpected route in private network namespace")

drop_caps = [
    "/usr/bin/setpriv", "--no-new-privs", "--bounding-set=-all", "--inh-caps=-all",
    "--ambient-caps=-all", "--",
]
# Verify write policy with the provider's privilege level and actual mounts.
probe_denials = []
probe, done, watcher = spawn(drop_caps + ["/usr/bin/python3", "-I", "-c", """
import errno, os, resource, socket
assert resource.getrlimit(resource.RLIMIT_CORE) == (1, 1)
try:
    socket.socket(socket.AF_UNIX)
except OSError as error:
    if error.errno != errno.EPERM:
        raise
else:
    raise RuntimeError('unfiltered Unix socket')
for path in ('/', '/usr', '/broker'):
    try:
        os.mkdir(path + '/devdeck-write-probe')
    except OSError as error:
        if error.errno != errno.EPERM:
            raise
    else:
        raise RuntimeError('writable path outside snapshot')
assert os.access('/workspace', os.W_OK)
assert not os.path.exists('/proc/self')
with open('/workspace/devdeck-write-probe', 'w') as out:
    out.write('contained')
os.unlink('/workspace/devdeck-write-probe')
"""], os.environ, None, lambda: probe_denials.append(True))
_, status = os.waitpid(probe, 0)
done.set()
watcher.join()
if status != 0 or len(probe_denials) != 4:
    raise RuntimeError("sandbox policy preflight failed")

if network == "proxy":
    # Bring up only private loopback. There are no interfaces to the host network.
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    request = struct.pack("16sH22x", b"lo", 0)
    flags = struct.unpack("16sH22x", fcntl.ioctl(listener, 0x8913, request))[1]
    fcntl.ioctl(listener, 0x8914, struct.pack("16sH22x", b"lo", flags | 1))
    listener.bind(("127.0.0.1", 17831))
    listener.listen(16)
    for variable in ("HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"):
        os.environ[variable] = "http://127.0.0.1:17831"
    os.environ["NODE_USE_ENV_PROXY"] = "1"

os.environ.pop("DEVDECK_HOST_NET")
os.environ.update(HOME="/workspace/home", TMPDIR="/workspace/tmp")
for path in (os.environ["HOME"], os.environ["TMPDIR"]):
    os.makedirs(path)
if os.path.exists("/etc/ca-bundle.crt"):
    os.environ.update(SSL_CERT_FILE="/etc/ca-bundle.crt", NODE_EXTRA_CA_CERTS="/etc/ca-bundle.crt")
os.environ.update(CODEX_HOME=os.environ["HOME"])

print("READY", flush=True)
# Keep the control pipe unbuffered so the watcher observes EOF after the prompt.
control = os.fdopen(sys.stdin.fileno(), "rb", buffering=0, closefd=False)
# A bounded binary frame preserves multiline prompts and credentials.
def frame(limit):
    header = control.read(4)
    if len(header) != 4:
        return None
    length = int.from_bytes(header, "big")
    if length > limit:
        raise RuntimeError("oversized launch frame")
    data = bytearray()
    while len(data) < length:
        packet = control.read(length - len(data))
        if not packet:
            return None
        data.extend(packet)
    return bytes(data)


secret = frame(8192)
prompt = frame(65536) if secret is not None else None
if prompt is None:
    sys.exit(0)
env = os.environ.copy()
if secret:
    env["OPENAI_API_KEY"] = secret.decode("utf-8")

source, sink = os.pipe()
child, done, watcher = spawn(drop_caps + [program, *args], env, source, policy_denied, close=sink)
os.close(source)
os.close(1)  # Only provider descendants own the stream after READY.


def send_prompt():
    with suppress(OSError), os.fdopen(sink, "wb") as pipe:
        pipe.write(prompt)


def watch_control():
    # EOF means cancellation. PID 1 exiting kills and reaps the entire tree.
    control.read(1)
    os._exit(125)


if network == "proxy":
    threading.Thread(target=serve_proxy, args=(listener,), daemon=True).start()
threading.Thread(target=send_prompt, daemon=True).start()
threading.Thread(target=watch_control, daemon=True).start()
_, status = os.waitpid(child, 0)
done.set()
watcher.join()
sys.exit(os.waitstatus_to_exitcode(status))
