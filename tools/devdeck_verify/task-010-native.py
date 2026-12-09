#!/usr/bin/env python3
"""Run the TASK-010 Fedora WebView scenario using the W3C WebDriver HTTP API."""

import ctypes as x11
from contextlib import closing, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener
from uuid import UUID

ROOT = Path(__file__).resolve().parents[2]
DESKTOP = ROOT / "apps/desktop"
FINISHED = {"terminated", "exited"}  # The two successful stop outcomes.
OTHER_TITLE = "DevDeck TASK-010 untrusted window"
PROBE_MODULE = "/assets/task-010-native.js"
SHARED_BUILD = "DEVDECK_NATIVE_BUILD"  # Shared build directory; see build_native().


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def command(*args, cwd=ROOT, env=None):
    result = subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True, timeout=10)
    require(result.returncode == 0, f"{' '.join(map(str, args))} failed: {result.stderr.strip()}")
    return result.stdout


def until(check, error, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise RuntimeError(error)


def scopes():
    output = command("systemctl", "--user", "list-units", "--all", "--plain",
                     "--no-pager", "--no-legend", "devdeck-*.scope")
    return {line.split()[0] for line in output.splitlines() if line.strip()}


class XWindow:
    """Send the window manager's normal close request to the test app's X11 window."""

    class CloseEvent(x11.Structure):
        _fields_ = [
            ("type", x11.c_int), ("serial", x11.c_ulong), ("send_event", x11.c_int),
            ("display", x11.c_void_p), ("window", x11.c_ulong), ("message_type", x11.c_ulong),
            ("format", x11.c_int), ("data", x11.c_long * 5),
        ]

    class Event(x11.Union):
        _fields_ = [("storage", x11.c_long * 24)]

    def __init__(self):
        require(os.environ.get("DISPLAY"), "Missing X11 or XWayland display (DISPLAY)")
        supported = command("xprop", "-root", "_NET_SUPPORTED")
        require("_NET_CLOSE_WINDOW" in supported, "Display has no EWMH window manager close action")

    def for_pid(self, pid, title):
        clients = command("xprop", "-root", "_NET_CLIENT_LIST")
        def prop(window, name):
            # A listed client can vanish or be unqueryable (BadWindow); skip it.
            result = subprocess.run(["xprop", "-id", window, name], capture_output=True,
                                    text=True, timeout=10)
            return result.stdout.strip() if result.returncode == 0 else ""

        for window in re.findall(r"0x[\da-fA-F]+", clients):
            if (prop(window, "_NET_WM_PID").endswith(f"= {pid}")
                    and prop(window, "_NET_WM_NAME").endswith(f'= "{title}"')):
                return int(window, 16)
        return None

    def close(self, window):
        lib = x11.CDLL("libX11.so.6")
        lib.XOpenDisplay.argtypes = [x11.c_char_p]
        lib.XOpenDisplay.restype = x11.c_void_p
        lib.XDefaultRootWindow.argtypes = [x11.c_void_p]
        lib.XDefaultRootWindow.restype = x11.c_ulong
        lib.XInternAtom.argtypes = [x11.c_void_p, x11.c_char_p, x11.c_int]
        lib.XInternAtom.restype = x11.c_ulong
        lib.XSendEvent.argtypes = [x11.c_void_p, x11.c_ulong, x11.c_int, x11.c_long,
                                   x11.POINTER(self.Event)]
        lib.XCloseDisplay.argtypes = [x11.c_void_p]
        display = lib.XOpenDisplay(None)
        require(display, "Could not open the X11 display")
        try:
            root = lib.XDefaultRootWindow(display)
            atom = lib.XInternAtom(display, b"_NET_CLOSE_WINDOW", 0)
            # ClientMessage, CurrentTime, normal window-manager source indication.
            close = self.CloseEvent(33, 0, 1, display, window, atom, 32, (0, 2, 0, 0, 0))
            event = self.Event()
            x11.memmove(x11.byref(event), x11.byref(close), x11.sizeof(close))
            require(lib.XSendEvent(display, root, 0, (1 << 19) | (1 << 20), x11.byref(event)),
                    "Failed to send the native window close request")
        finally:
            lib.XCloseDisplay(display)


class WebDriver:
    def __init__(self, port):
        self.url = f"http://127.0.0.1:{port}"
        self.session = None
        self.opener = build_opener(ProxyHandler({}))

    def request(self, method, path, body=None, timeout=15):
        data = None if body is None else json.dumps(body).encode()
        request = Request(self.url + path, data, {"Content-Type": "application/json"}, method=method)
        try:
            with self.opener.open(request, timeout=timeout) as response:
                return json.load(response)["value"]
        except HTTPError as error:
            reply = json.load(error)["value"]
            raise RuntimeError(f"WebDriver {method} {path}: {reply['error']}: {reply['message']}") from error

    def create(self, launcher):
        capabilities = {"alwaysMatch": {"tauri:options": {"application": str(launcher)}}}
        result = self.request("POST", "/session", {"capabilities": capabilities})
        self.session = "/session/" + result["sessionId"]
        self.request("POST", self.session + "/timeouts", {"script": 8000})

    def script(self, script, *arguments, async_=False):
        endpoint = "/execute/async" if async_ else "/execute/sync"
        return self.request("POST", self.session + endpoint, {"script": script, "args": arguments})

    def api(self, method, *args, rejected=None):
        reply = self.script("""
const [modulePath, method, args, done] = arguments;
(async () => {
    const {terminalApi, invoke} = await import(modulePath);
    if (method === 'pluginVisibility') return invoke('plugin:window|is_visible');
    if (method === 'startCreate') {
        void terminalApi.create(...args).catch(() => {});
        return null;
    }
    if (method === 'startRename') {
        window.renameProbe = 'pending';
        void terminalApi.rename(...args).then(() => window.renameProbe = 'done',
                                             error => window.renameProbe = String(error));
        return null;
    }
    if (method === 'input') args[1] = Uint8Array.from(args[1]);
    const result = await terminalApi[method](...args);
    if (method === 'read') {
        return {...result, bytes: Array.from(result.bytes)};
    }
    return result ?? null;
})().then(result => done({result}), error => done({error: String(error)}));
""", PROBE_MODULE, method, args, async_=True)
        if rejected is not None:
            require(rejected in reply.get("error", ""), f"Expected rejection from {method}: {reply}")
            return
        require("result" in reply, f"IPC {method} failed: {reply.get('error')}")
        return reply["result"]

    def select_window(self, label):
        handles = self.request("GET", self.session + "/window/handles")
        for handle in handles:
            self.request("POST", self.session + "/window", {"handle": handle})
            if self.script("return window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label;") == label:
                return True
        return False


def process_info(pid):
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
    except (FileNotFoundError, ProcessLookupError):
        return None
    return int(fields[1]), fields[19]


def descendants(pid):
    parents = {}
    for entry in Path("/proc").iterdir():
        if entry.name.isdecimal():
            info = process_info(entry.name)
            if info:
                parent, started = info
                parents.setdefault(parent, []).append((int(entry.name), started))
    children = []
    pending = [pid]
    while pending:
        found = parents.get(pending.pop(), [])
        children.extend(found)
        pending.extend(child for child, _ in found)
    return children


@contextmanager
def closing_pidfd(pid):
    fd = os.pidfd_open(pid)
    try:
        yield fd
    finally:
        os.close(fd)


def process_left(children):
    return [pid for pid, started in children if (info := process_info(pid)) and info[1] == started]


def send(driver, session, data):
    driver.api("input", session["id"], list(data.encode()))


def read_until(driver, session, predicate):
    offset = 0
    received = b""

    def read():
        nonlocal offset, received
        frame = driver.api("read", session["id"], offset)
        begin = frame["offset"]
        require(begin == offset, f"Unexpected output offset {begin} (expected {offset})")
        require(type(frame["finished"]) is bool, "Invalid terminal output frame")
        payload = bytes(frame["bytes"])
        received += payload
        offset = begin + len(payload)
        result = predicate(received)
        require(result or not frame["finished"], "Terminal finished before producing expected output")
        return result

    try:
        return until(read, "Expected terminal stream output did not arrive")
    except RuntimeError as error:
        raise RuntimeError(f"{error}; last output {received[-300:]!r}") from error


def launch(driver, directory, units, name):
    session = driver.api("create", name, str(directory))
    id_ = str(UUID(session["id"]))
    units.add(f"devdeck-{id_}.scope")

    def running():
        listed = next((s for s in driver.api("list") if s["id"] == id_), None)
        require(listed, "Created terminal is missing from terminal_list")
        require(listed["state"] in {"starting", "running"}, f"Terminal launch failed: {listed}")
        return listed if listed["state"] == "running" else None

    return until(running, "Terminal never reached running state")


def database_record(conn, id_):
    row = conn.execute("SELECT metadata FROM terminal_sessions WHERE id = ?", (id_,)).fetchone()
    return json.loads(row[0]) if row else {}


def database_path(directory):
    return directory / "data/dev.devdeck.desktop/devdeck.sqlite"


def workspace_ipc(driver, directory, units):
    require(driver.api("list") == [], "Expected an empty isolated workspace")
    first = launch(driver, directory, units, "native smoke")
    first_info = process_info(first["pid"])
    require(first_info, "First terminal had no process")
    send(driver, first, "printf '%s%s\\n' devdeck-native- output\n")
    read_until(driver, first, lambda output: b"devdeck-native-output\r\n" in output)  # the echoed command has a space
    driver.api("rename", first["id"], "native renamed")
    driver.api("stop", first["id"])
    page = until(lambda: driver.api("historyPage", None),
                 "Stopped terminal never appeared on the history page")
    require(len(page) == 1 and page[0]["id"] == first["id"] and
            page[0]["name"] == "native renamed" and page[0]["state"] in FINISHED,
            "History did not contain the renamed and stopped terminal")
    require(driver.api("historyPage", page[-1]) == [], "History cursor repeated a record")
    final_frame = driver.api("read", first["id"], 0)
    require(final_frame["finished"] is True, "Stopped terminal stream did not finish")
    driver.api("pluginVisibility", rejected="not allowed")
    return first["pid"], first_info[1]


def sqlite_write_is_blocked(db):
    with closing(sqlite3.connect(db, timeout=0)) as contender:
        try:
            contender.execute("BEGIN IMMEDIATE")
        except sqlite3.OperationalError as error:
            if error.sqlite_errorcode == sqlite3.SQLITE_BUSY:
                return True
            raise
        return False


def sqlite_worker_waiting(pid):
    # SQLite releases its read locks before sleeping in the busy handler.
    # SQLx's SQLite workers wait on a channel (futex) when idle. A worker in
    # nanosleep while we own the WAL write lock is retrying inside SQLite.
    try:
        for thread in Path(f"/proc/{pid}/task").iterdir():
            try:
                if ((thread / "comm").read_text().strip() == "sqlx-sqlite-wor"
                        and "nanosleep" in (thread / "wchan").read_text()):
                    return True
            except FileNotFoundError:
                continue
    except FileNotFoundError:
        pass
    return False


@contextmanager
def sqlite_write_lock(conn):
    conn.execute("BEGIN IMMEDIATE")
    with cleanup_steps() as cleanup:
        try:
            yield
        finally:
            cleanup("release SQLite write lock", conn.rollback)


def deadline_close(driver, conn, db, app_pid, window, display, directory, session, processes):
    exit_path = directory / "app.exit"
    log_path = directory / "app.log"
    with sqlite_write_lock(conn):
        require(sqlite_write_is_blocked(db), "Could not verify SQLite's write lock")
        require(not sqlite_worker_waiting(app_pid), "SQLite was already busy before the blocked INSERT")
        # The first blocked INSERT uses up its own busy timeout. The FIFO takes
        # the rename next, giving that write a fresh timeout across shutdown.
        blocker = "blocked launch before rename"
        driver.api("startCreate", blocker, str(directory))
        until(lambda: sqlite_worker_waiting(app_pid), "Initial INSERT did not reach SQLite", timeout=2)
        blocked = next((s for s in driver.api("list") if s["name"] == blocker), None)
        require(blocked and blocked["state"] == "creating", "Expected a blocked initial INSERT")
        require(not database_record(conn, blocked["id"]), "The initial INSERT unexpectedly committed")
        driver.api("rename", session["id"], "committed after deadline",
                   rejected="timed out acknowledging the rename")

        display.close(window)
        until(lambda: not process_left(processes),
              "Terminal processes did not stop while persistence was blocked", timeout=2)

        def shutdown_returned():
            require(not exit_path.exists(), "DevDeck exited with the SQLite write lock held")
            return any("DevDeck bounded shutdown returned" in line and "shutdown deadline expired" in line
                       for line in log_path.read_text(errors="replace").splitlines())

        def rename_waiting_in_sqlite():
            # The failed INSERT precedes the rename, and shutdown writes follow it.
            earlier_insert_failed = any(
                "Save terminal metadata" in line and blocked["id"] in line and "database is locked" in line
                for line in log_path.read_text(errors="replace").splitlines()
            )
            return earlier_insert_failed and sqlite_worker_waiting(app_pid)

        until(rename_waiting_in_sqlite, "SQLite did not take the rename after the earlier INSERT timed out",
              timeout=4)
        require(not shutdown_returned(), "The rename was not observed before bounded shutdown returned")
        until(shutdown_returned, "Bounded shutdown did not report the expected deadline error", timeout=6)
        # Leave the lock in place after shutdown returns. Removing App::close
        # lets native exit proceed during this interval.
        time.sleep(0.5)
        require("Finish DevDeck shutdown" not in log_path.read_text(errors="replace")
                and not exit_path.exists() and process_info(app_pid),
                "DevDeck exited before reconciling the submitted rename")
        until(lambda: sqlite_worker_waiting(app_pid),
              "The rename was not in flight in SQLite after shutdown", timeout=0.5)
        require(sqlite_write_is_blocked(db), "SQLite's write lock was lost before reconciliation")
        record = database_record(conn, session["id"])
        require(record.get("name") == session["name"] and record.get("state") == "running",
                "The locked database unexpectedly contains the rename or final state")
    until(exit_path.exists, "DevDeck did not exit after the SQLite write lock was released")
    code, _ = exit_path.read_text().split()
    require(code == "1", f"Expected a nonzero native exit after the shutdown deadline, got {code}")
    record = database_record(conn, session["id"])
    require(record.get("name") == "committed after deadline" and record.get("state") in FINISHED,
            "DevDeck exited without committing the submitted rename and final terminal state")


def open_app(driver, directory, binary, display, main_title):
    pid_path = directory / "app.pid"
    exit_path = directory / "app.exit"
    launcher = directory / "launch-devdeck"
    # WebKit starts the launcher. It records the actual app's PID and wait status
    # without racing a process-name search or attributing driver exit to DevDeck.
    launcher.write_text(f"""#!{sys.executable}
import subprocess, sys
from pathlib import Path
from time import monotonic
with Path({str(directory / "app.log")!r}).open("w") as logs:
    app = subprocess.Popen([{str(binary)!r}, *sys.argv[1:]], stdout=logs, stderr=subprocess.STDOUT)
started = Path(f"/proc/{{app.pid}}/stat").read_text().rsplit(") ", 1)[1].split()[19]
Path({str(pid_path)!r}).write_text(f"{{app.pid}} {{started}}")
code = app.wait()
status = Path({str(exit_path)!r})
status.with_suffix(".tmp").write_text(f"{{code}} {{monotonic()}}")
status.with_suffix(".tmp").replace(status)
sys.exit(code)
""")
    launcher.chmod(0o700)
    driver.create(launcher)
    until(lambda: driver.select_window("main"), "Could not select the main WebView")
    until(lambda: driver.script("""
return location.protocol === 'tauri:' && !!window.__TAURI_INTERNALS__?.invoke
    && document.readyState === 'complete' && !!document.getElementById('root')?.childElementCount;
"""), "Embedded DevDeck frontend did not load")
    app_pid = int(pid_path.read_text().split()[0])
    window = until(lambda: display.for_pid(app_pid, main_title), "Could not find the main native window")
    return app_pid, window


def scenario(driver, directory, units, binary, display, main_title, *, deadline_case):
    app_pid, window = open_app(driver, directory, binary, display, main_title)
    exit_path = directory / "app.exit"
    other = until(lambda: display.for_pid(app_pid, OTHER_TITLE), "Could not find the non-main native window")
    terminal_processes = []
    if not deadline_case:
        terminal_processes.append(workspace_ipc(driver, directory, units))
        until(lambda: driver.select_window("other"), "Could not select the non-main WebView")
        driver.api("list", rejected="terminal_list not allowed")
        until(lambda: driver.select_window("main"), "Could not return to the main WebView")
    display.close(other)
    until(lambda: not display.for_pid(app_pid, OTHER_TITLE), "Non-main window did not close")

    live = launch(driver, directory, units, "live on close")
    send(driver, live, """sleep 120 & printf '\\nSMOKE_CHILD=%s\\n' "$!"\n""")
    child = int(read_until(driver, live, lambda output: re.search(rb"\r\nSMOKE_CHILD=(\d+)\r\n", output))[1])
    for pid in {live["pid"], child}:
        info = process_info(pid)
        require(info, "Live terminal process exited before the native close")
        terminal_processes.append((pid, info[1]))
    require(f"devdeck-{live['id']}.scope" in scopes(), "Live terminal has no user scope")

    children = descendants(app_pid) + terminal_processes
    db = database_path(directory)
    require(db.is_file(), "Could not locate the isolated DevDeck database")
    with closing(sqlite3.connect(db, timeout=1)) as conn:
        until(lambda: database_record(conn, live["id"]).get("state") == "running",
              "Running state was not committed before the close probe")
        if deadline_case:
            deadline_close(driver, conn, db, app_pid, window, display, directory, live, terminal_processes)
        else:
            with sqlite_write_lock(conn):
                driver.api("startRename", live["id"], "committed on close")
                require(driver.script("return window.renameProbe;") == "pending",
                        "Expected the rename to be blocked on the SQLite write lock")
                start = time.monotonic()
                display.close(window)
                until(lambda: not process_left(terminal_processes),
                      "Terminal processes did not stop while persistence was blocked", timeout=2)
                require(not exit_path.exists(), "DevDeck exited while the SQLite write was locked")
            remaining = 5 - (time.monotonic() - start)
            until(exit_path.exists, "DevDeck did not exit within five seconds of native close", timeout=remaining)
            code, exited = exit_path.read_text().split()
            require(code == "0", f"DevDeck exit status was {code}")
            require(float(exited) - start <= 5, "DevDeck exceeded the five-second native close bound")
            record = database_record(conn, live["id"])
            require(record.get("name") == "committed on close" and record.get("state") in FINISHED,
                    "Native close did not reconcile the in-flight rename and final terminal state")
    until(lambda: not (scopes() & units), "A test terminal scope remained after native close", timeout=2)
    until(lambda: not process_left(children), "A child process remained after native close", timeout=2)


def available_ports():
    with socket.socket() as outer, socket.socket() as inner:
        for sock in (outer, inner):
            sock.bind(("127.0.0.1", 0))
        return outer.getsockname()[1], inner.getsockname()[1]


def report_cleanup(failures):
    """Print every failed cleanup step once, in order, as one summary (BL-024)."""
    if failures:
        lines = [f"Native cleanup: {len(failures)} step(s) failed"]
        lines += [f"  {label}: {error}" for label, error, _ in failures]
        print("\n".join(lines), file=sys.stderr)


@contextmanager
def cleanup_steps():
    """Run cleanup steps, collecting every failure instead of stopping at the first.

    A scenario failure raised inside the block is never replaced: the cleanup summary is
    printed and the original exception propagates. Without a scenario failure, the block
    raises one RuntimeError that names every fatal step."""
    failures = []

    def attempt(label, operation, *, fatal=True):
        try:
            return operation()
        except Exception as error:
            failures.append((label, error, fatal))
            return None

    try:
        yield attempt
    except BaseException:
        report_cleanup(failures)
        raise
    report_cleanup(failures)
    fatal = [label for label, _, is_fatal in failures if is_fatal]
    if fatal:
        raise RuntimeError(f"Native cleanup failed: {', '.join(fatal)}")


@contextmanager
def scratch_directory(**kwargs):
    directory = tempfile.TemporaryDirectory(prefix="devdeck-task-010-", **kwargs)
    with cleanup_steps() as cleanup:
        try:
            yield Path(directory.name)
        finally:
            cleanup("temporary directory", directory.cleanup)


def owned_unreaped(process):
    """True while `process` is this script's child and has not been reaped."""
    if process.returncode is not None:
        return False
    try:
        os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
    except ChildProcessError:
        return False
    return True


def exited_unreaped(process):
    """True if the unreaped child has exited (a zombie), without reaping it."""
    try:
        return os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None
    except ChildProcessError:
        return True


def cleanup_native(cleanup, driver, process, directory, units):
    if driver.session:
        # WebKit may already have discarded the session after native exit.
        cleanup("delete WebDriver session",
                lambda: driver.request("DELETE", driver.session, timeout=2), fatal=False)

    # The group ID equals the leader's PID. It stays reserved only while the leader is
    # unreaped (alive or a zombie), so never reap it before the last group signal, and
    # never signal the group once it has been reaped (the ID could have been reused).
    def signal_driver_group(sig):
        # Signal the group only while waitid() proves the leader is still this script's
        # unreaped child, so its PID (the group ID) cannot have been reused.
        if not owned_unreaped(process):
            return
        try:
            os.killpg(process.pid, sig)
        except ProcessLookupError:
            pass

    def wait_for_termination():
        deadline = time.monotonic() + 2
        while process.returncode is None and time.monotonic() < deadline:
            # WNOWAIT observes the exit without reaping the leader.
            if not owned_unreaped(process) or exited_unreaped(process):
                return
            time.sleep(0.05)

    cleanup("terminate driver group", lambda: signal_driver_group(signal.SIGTERM))
    cleanup("wait for driver termination", wait_for_termination)
    cleanup("kill driver group", lambda: signal_driver_group(signal.SIGKILL))
    cleanup("reap driver", lambda: process.wait(timeout=2))

    def kill_app():
        pid_file = directory / "app.pid"
        if pid_file.is_file():
            pid, started = pid_file.read_text().split()
            try:
                with closing_pidfd(int(pid)) as fd:
                    if process_left([(int(pid), started)]):
                        signal.pidfd_send_signal(fd, signal.SIGKILL)
            except ProcessLookupError:
                pass

    def find_owned_scopes():
        db = database_path(directory)
        if db.is_file():
            with closing(sqlite3.connect(db, timeout=1)) as conn:
                for (id_,) in conn.execute("SELECT id FROM terminal_sessions"):
                    units.add(f"devdeck-{UUID(id_)}.scope")

    cleanup("terminate app", kill_app)
    cleanup("read owned scopes from SQLite", find_owned_scopes)
    listed = cleanup("list remaining scopes", scopes)
    for unit in sorted(units if listed is None else listed & units):
        cleanup(f"stop {unit}", lambda: command("systemctl", "--user", "stop", unit))


def run_native(binary, display, main_title, *, deadline_case, exercise=scenario):
    with scratch_directory() as directory:
        env = os.environ.copy()
        for variable, folder in (("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"),
                                 ("XDG_CACHE_HOME", "cache"), ("XDG_STATE_HOME", "state")):
            env[variable] = str(directory / folder)
            Path(env[variable]).mkdir()
        if "XAUTHORITY" not in env and (authority := Path.home() / ".Xauthority").is_file():
            env["XAUTHORITY"] = str(authority)
        home = directory / "home"
        home.mkdir()
        env.update(GDK_BACKEND="x11", SHELL="/bin/sh", HOME=str(home),
                   RUST_LOG="warn,devdeck_desktop=debug", NO_COLOR="1")
        env.pop("ENV", None)
        env.pop("BASH_ENV", None)
        port, native_port = available_ports()
        driver = WebDriver(port)
        units = set()
        with (directory / "webdriver.log").open("w+") as logs, cleanup_steps() as cleanup:
            process = subprocess.Popen(
                ["tauri-driver", "--port", str(port), "--native-port", str(native_port)],
                env=env, cwd=directory, stdout=logs, stderr=subprocess.STDOUT, start_new_session=True,
            )
            try:
                def ready():
                    # Observe without reaping: the driver's group ID must stay reserved.
                    require(not exited_unreaped(process), "tauri-driver exited before it was ready")
                    try:
                        return driver.request("GET", "/status", timeout=1)["ready"]
                    except OSError:  # URLError, timeouts and resets while the native driver starts
                        return False

                until(ready, "tauri-driver or WebKitWebDriver did not become ready")
                exercise(driver, directory, units, binary, display, main_title, deadline_case=deadline_case)
            except Exception:
                def show_diagnostics():
                    logs.seek(0)
                    if diagnostic := logs.read().strip():
                        print(diagnostic, file=sys.stderr)
                    if (app_log := directory / "app.log").is_file():
                        if diagnostic := app_log.read_text(errors="replace").strip():
                            print(diagnostic, file=sys.stderr)

                cleanup("read driver diagnostics", show_diagnostics)
                raise
            finally:
                cleanup("native session", lambda: cleanup_native(cleanup, driver, process, directory, units))


def source_fingerprint():
    """Identity of the source being verified: HEAD plus uncommitted tracked and untracked changes."""
    root = ROOT
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
    diff = subprocess.check_output(["git", "diff", "HEAD", "--binary"], cwd=root)
    digest = hashlib.sha256(diff)
    names = subprocess.check_output(["git", "ls-files", "--others", "--exclude-standard", "-z"], cwd=root)
    for name in sorted(names.split(b"\0")):
        path = root / os.fsdecode(name)
        if name and path.is_file():
            digest.update(name + b"\0")
            digest.update(path.read_bytes())
    return f"{head} {digest.hexdigest()}"


def build_native(directory, *, offline=False):
    """Build the native test binary, or reuse one built earlier in a shared directory.

    DEVDECK_NATIVE_BUILD (absolute directory, set by the supervising script) makes every
    caller share one build: a finished build leaves `main-title` next to `cargo/`, and a later
    call with an executable binary and that marker returns it without building. Every caller
    passes the same overlay and probe, so one binary serves all of them. Without the variable
    the build goes into `directory`, as before."""
    shared = os.environ.get(SHARED_BUILD)
    fingerprint = None
    if shared:
        directory = Path(shared)
        require(directory.is_absolute(), f"{SHARED_BUILD} must be an absolute directory")
        binary = directory / "cargo/debug/devdeck-desktop"
        marker = directory / "main-title"
        source = directory / "source"
        fingerprint = source_fingerprint()
        if (os.access(binary, os.X_OK) and marker.is_file()
                and source.is_file() and source.read_text() == fingerprint):
            return binary, marker.read_text()
    assets = directory / "dist"
    subprocess.run(["node", "--input-type=module", "-e", """
import { build } from 'vite';
await build({
    build: {
        outDir: process.argv[1],
        rollupOptions: {
            preserveEntrySignatures: 'strict',
            input: { app: 'index.html', 'task-010-native': 'tests/task-010-native.ts' },
            output: {
                entryFileNames: chunk => chunk.name === 'task-010-native'
                    ? 'assets/task-010-native.js' : 'assets/[name]-[hash].js',
            },
        },
    },
});
""", str(assets)], cwd=DESKTOP, check=True)
    require((assets / PROBE_MODULE.lstrip("/")).is_file(), "Vite did not emit the native test entry")

    config = json.loads((DESKTOP / "src-tauri/tauri.conf.json").read_text())
    windows = config["app"]["windows"]
    main_title = next(window["title"] for window in windows if window["label"] == "main")
    # Tauri merges this build-time overlay with the real config, including its
    # original ACL. The additional window uses those same capabilities.
    overlay = {
        "build": {"frontendDist": str(assets)},
        "app": {"windows": [*windows, {"label": "other", "title": OTHER_TITLE}]},
    }
    target = directory / "cargo"
    cargo_options = ["--offline"] if offline else []
    subprocess.run(["cargo", "build", "--locked", *cargo_options, "-p", "devdeck-desktop",
                    "--features", "custom-protocol", "--target-dir", str(target)], cwd=ROOT,
                   env={**os.environ, "TAURI_CONFIG": json.dumps(overlay)}, check=True)
    binary = target / "debug/devdeck-desktop"
    require(os.access(binary, os.X_OK), f"Desktop binary was not built: {binary}")
    if shared:
        marker.write_text(main_title)
        (directory / "source").write_text(fingerprint)
    return binary, main_title


def main():
    display = XWindow()
    scopes()  # Fail before building if the systemd user manager is unreachable.
    subprocess.run(["npm", "run", "build"], cwd=DESKTOP, check=True)
    target = json.loads(command("cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"))
    build_root = Path(target["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with scratch_directory(dir=build_root) as directory:
        binary, main_title = build_native(directory)
        run_native(binary, display, main_title, deadline_case=False)
        run_native(binary, display, main_title, deadline_case=True)
    print("TASK-010 NATIVE PASS (A1, A3, A4)")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    # An inherited SIG_IGN would let the kernel auto-reap children and free their IDs.
    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-010 NATIVE FAIL: {error}")
