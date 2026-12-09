#!/usr/bin/env python3
"""TASK-027 host driver: build the previous and current RPMs, then verify install, upgrade,
removal and process cleanup inside a disposable rootless Fedora 45 container.

Sub-commands:
  build   build the previous (b485cad, version 0.0.9) and current RPMs once; reuse them when
          already present in the private output directory; record SHA-256 (A5)
  verify  run the container scenario against the recorded RPMs and write the results file
  all     build, then verify

Never runs sudo. Containers are rootless podman and are removed after each run.
"""

import ctypes
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time


# Inside the container this file is mounted alone, so the repository root may not exist there.
ROOT = Path(__file__).resolve().parents[2] if len(Path(__file__).resolve().parents) > 2 else Path("/")
PREVIOUS_COMMIT = "b485cad"
PREVIOUS_VERSION = "0.0.9"
CURRENT_VERSION = "0.1.0"
STATE = Path(os.environ.get("DEVDECK_TASK027_STATE",
                            Path.home() / ".local/state/devdeck/claude-wp/t027"))
OUTPUT = STATE / "rpms"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", STATE / "target"))
CONTAINERFILE = ROOT / "tools/devdeck_verify/containers/clean-fedora45.Containerfile"
IMAGE = "localhost/devdeck-task-027-fedora45:latest"
RESULTS = ROOT / "docs/development/verification/TASK-027-results.md"
DESKTOP = Path("apps/desktop")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(*args, **kwargs):
    return subprocess.check_output(args, text=True, **kwargs)


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def build_env(scratch):
    # Same offline npm and cargo settings as task-026.py. The npm cache is inherited.
    user_config = scratch / "user.npmrc"
    global_config = scratch / "global.npmrc"
    user_config.write_bytes(b"")
    global_config.write_bytes(b"")
    return dict(os.environ, CARGO_TARGET_DIR=str(TARGET), CARGO_NET_OFFLINE="true",
                npm_config_offline="true", npm_config_audit="false", npm_config_fund="false",
                npm_config_userconfig=str(user_config), npm_config_globalconfig=str(global_config))


def build_previous(scratch):
    """Build b485cad from a git archive (no checkout, no change to the repository).

    The version is overridden through the Tauri config overlay so the upgrade is a real RPM
    version increase (0.0.9 -> 0.1.0). The tracked files of the old tree are not edited."""
    source = scratch / "previous"
    source.mkdir()
    archive = subprocess.run(["git", "-C", str(ROOT), "archive", "--format=tar", PREVIOUS_COMMIT],
                             check=True, capture_output=True).stdout
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        tar.extractall(source, filter="data")
    env = build_env(scratch)
    subprocess.run(["npm", "ci", "--offline", "--no-audit", "--no-fund"],
                   cwd=source / DESKTOP, env=env, check=True)
    overlay = json.dumps({"version": PREVIOUS_VERSION})
    subprocess.run(["npm", "run", "tauri", "--", "build", "--config", overlay,
                    "--bundles", "rpm", "--", "--locked"],
                   cwd=source / DESKTOP, env=env, check=True)
    previous = scratch / "previous.rpm"
    shutil.copy2(rpm_with_version(PREVIOUS_VERSION), previous)
    return previous


def rpm_field(path, fmt):
    return read("rpm", "-qp", "--qf", fmt, path).strip()


def rpm_with_version(version):
    """Return the one RPM in the shared bundle directory whose version matches."""
    found = [path for path in TARGET.glob("release/bundle/rpm/*.rpm")
             if rpm_field(path, "%{VERSION}") == version]
    require(len(found) == 1, f"expected one {version} RPM in the bundle directory, found {len(found)}")
    return found[0]


def build_current():
    """Run the TASK-026 candidate pipeline once and return its published RPM."""
    done = subprocess.run([sys.executable, str(ROOT / "tools/devdeck_verify/task-026.py")],
                          env=dict(os.environ, CARGO_TARGET_DIR=str(TARGET)),
                          capture_output=True, text=True)
    require(done.returncode == 0, f"task-026.py failed: {done.stdout[-800:]}{done.stderr[-800:]}")
    return rpm_with_version(CURRENT_VERSION)


def existing_rpm(version):
    """A bundle RPM of this version from an earlier build in this state directory, or None."""
    found = [path for path in TARGET.glob("release/bundle/rpm/*.rpm")
             if rpm_field(path, "%{VERSION}") == version]
    return found[0] if len(found) == 1 else None


def build(scratch_root=None):
    """Build each RPM once. A RPM already in the bundle directory is reused, not rebuilt."""
    OUTPUT.mkdir(parents=True, exist_ok=True)
    manifest_path = OUTPUT / "manifest.json"
    if manifest_path.is_file():
        manifest = json.loads(manifest_path.read_text())
        if all((OUTPUT / entry["file"]).is_file() and sha256(OUTPUT / entry["file"]) == entry["sha256"]
               for entry in manifest["rpms"]):
            print("TASK-027 build reuse: RPMs already built and checksums match")
            return manifest
    started = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="devdeck-task-027-", dir=scratch_root) as directory:
        scratch = Path(directory)
        previous = existing_rpm(PREVIOUS_VERSION)
        if previous is None:
            previous = build_previous(scratch)
        current = existing_rpm(CURRENT_VERSION) or build_current()
        entries = []
        for role, path in (("previous", previous), ("current", current)):
            target = OUTPUT / path.name
            shutil.copy2(path, target)
            entries.append({"role": role, "file": target.name, "sha256": sha256(target),
                            "name": rpm_field(target, "%{NAME}"),
                            "version": rpm_field(target, "%{VERSION}"),
                            "release": rpm_field(target, "%{RELEASE}")})
        require(entries[0]["version"] == PREVIOUS_VERSION and entries[1]["version"] == CURRENT_VERSION,
                "built RPM versions do not match the upgrade plan")
        require(entries[0]["name"] == entries[1]["name"], "previous and current package names differ")
    manifest = {"rpms": entries, "previous_commit": PREVIOUS_COMMIT,
                "build_seconds": round(time.monotonic() - started)}
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"TASK-027 build PASS: {json.dumps(entries, indent=2)}")
    return manifest


# ---------------------------------------------------------------------------
# Container stage. The host starts one rootless systemd container per run and
# executes the `inside` phases in it with podman exec. The same file is mounted
# read-only inside the container.
# ---------------------------------------------------------------------------

class Blocked(Exception):
    """A prerequisite is missing; the gate is recorded BLOCKED, never PASS."""


class StepFailed(Exception):
    pass


APP = "/usr/bin/devdeck-desktop"
TESTER = "tester"
HOME = Path("/home/tester")
DATA_DIRS = [HOME / ".local/share/dev.devdeck.desktop", HOME / ".config/dev.devdeck.desktop"]
SEED_PROJECT = HOME / "seed-project"
WEBDRIVER_PORT = 4444


def max_migration():
    if os.environ.get("CURRENT_MAX"):
        return int(os.environ["CURRENT_MAX"])
    names = [path.name for path in (ROOT / "crates/persistence/migrations").glob("*.sql")]
    return max(int(name.split("_", 1)[0]) for name in names)


def host_stage(run):
    manifest = json.loads((OUTPUT / "manifest.json").read_text())
    stage = run / "stage"
    out = run / "out"
    stage.mkdir(parents=True)
    out.mkdir()
    roles = {}
    for entry in manifest["rpms"]:
        source = OUTPUT / entry["file"]
        require(sha256(source) == entry["sha256"], f"{entry['file']} changed since it was built (A5)")
        shutil.copy2(source, stage / f"{entry['role']}.rpm")
        roles[entry["role"]] = entry
    for role in roles:
        require(sha256(stage / f"{role}.rpm") == roles[role]["sha256"], "staged RPM checksum differs (A5)")
    return manifest, roles, stage, out


def run_phase(label, phase, roles, stage, out, env_extra, timeout):
    """Start a disposable systemd container and run one inside phase; always remove it."""
    name = f"t027-{label}-{os.getpid()}"
    tauri = Path(os.path.realpath(Path.home() / ".local/bin/tauri-driver"))
    require(tauri.is_file(), "tauri-driver missing at ~/.local/bin/tauri-driver")
    start = ["podman", "run", "-d", "--name", name, "--systemd=always",
             "--entrypoint", '["/usr/lib/systemd/systemd"]',
             "-v", f"{stage}:/stage:ro,z", "-v", f"{out}:/out:rw,z",
             "-v", f"{Path(__file__).resolve()}:/verifier/task-027-clean.py:ro,z",
             "-v", f"{tauri}:/usr/local/bin/tauri-driver:ro,z",
             IMAGE]
    try:
        subprocess.run(start, check=True, capture_output=True, text=True, timeout=120)
        ready = False
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline and not ready:
            state = subprocess.run(["podman", "exec", name, "systemctl", "is-system-running"],
                                   capture_output=True, text=True, timeout=30).stdout.strip()
            ready = state in {"running", "degraded"}
            if not ready:
                time.sleep(2)
        if not ready:
            raise Blocked(f"systemd PID 1 in the rootless container did not reach running (last: {state})")
        env_args = []
        for key, value in {**env_extra, "PKG_NAME": roles["current"]["name"],
                           "CURRENT_MAX": str(max_migration())}.items():
            env_args += ["-e", f"{key}={value}"]
        done = subprocess.run(["podman", "exec", *env_args, name,
                               "python3", "-I", "/verifier/task-027-clean.py", "inside", phase],
                              capture_output=True, text=True, timeout=timeout)
        print(done.stdout[-3000:])
        if done.returncode != 0:
            print(done.stderr[-3000:], file=sys.stderr)
        return done.returncode
    finally:
        subprocess.run(["podman", "rm", "-f", name], capture_output=True, text=True, timeout=120)
        leftover = subprocess.run(["podman", "ps", "-a", "--filter", f"name={name}", "-q"],
                                  capture_output=True, text=True, timeout=60).stdout.strip()
        require(not leftover, f"container {name} was not removed")


def verify():
    manifest, roles, stage, out = host_stage(STATE / "runs" / time.strftime("%Y%m%dT%H%M%S"))
    sha = {role: roles[role]["sha256"] for role in roles}
    env = {"SHA_PREVIOUS": sha["previous"], "SHA_CURRENT": sha["current"],
           "PREV_VERSION": PREVIOUS_VERSION, "CUR_VERSION": CURRENT_VERSION}
    codes = {}
    codes["upgrade"] = run_phase("upgrade", "upgrade", roles, stage, out, env, timeout=2400)
    codes["clean"] = run_phase("clean", "clean", roles, stage, out, env, timeout=1200)
    (out / "exit-codes.json").write_text(json.dumps(codes) + "\n")
    print(f"TASK-027 container exit codes: {codes}")
    verdict, reasons = write_results(out, manifest, codes)
    print(f"TASK-027 results written to {RESULTS}")
    if reasons:
        # Never exit 0 unless every container phase passed and every A1..A6 item is PASS.
        raise SystemExit("TASK-027 FAIL: not accepted: " + "; ".join(reasons))
    print(f"TASK-027 verify PASS: {verdict}")
    return out


# ----- inside the container -----

class Recorder:
    def __init__(self, phase):
        self.phase = phase
        self.path = Path("/out") / f"{phase}.json"
        self.steps = []
        # The item being worked on. An exception that escapes a phase is recorded under this name.
        self.working = None

    def step(self, item, status, evidence):
        self.steps.append({"item": item, "status": status, "evidence": evidence})
        self.path.write_text(json.dumps(self.steps, indent=2) + "\n")
        print(f"[{item}] {status}: {evidence}", flush=True)


def sh(args, *, user=None, env=None, check=True, timeout=900):
    cmd = list(args)
    if user:
        cmd = ["runuser", "-u", user, "--", "env", *[f"{k}={v}" for k, v in env.items()], *cmd]
    done = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    if check and done.returncode != 0:
        raise StepFailed(f"{' '.join(args[:4])} rc={done.returncode}: {(done.stderr or done.stdout)[-500:]}")
    return done.stdout


def wait_for(check, timeout, error):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.5)
    raise StepFailed(error)


def user_env():
    uid = int(subprocess.check_output(["id", "-u", TESTER], text=True))
    return {"HOME": str(HOME), "USER": TESTER, "LOGNAME": TESTER, "LANG": "C.UTF-8",
            "PATH": "/usr/local/bin:/usr/bin:/bin", "DISPLAY": ":99",
            "XDG_RUNTIME_DIR": f"/run/user/{uid}",
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{uid}/bus"}


def setup_user():
    if subprocess.run(["id", TESTER], capture_output=True).returncode != 0:
        sh(["useradd", "-m", TESTER])
    uid = int(subprocess.check_output(["id", "-u", TESTER], text=True))
    sh(["loginctl", "enable-linger", TESTER], check=False)
    sh(["systemctl", "start", f"user@{uid}.service"], check=False)
    wait_for(lambda: Path(f"/run/user/{uid}/bus").exists(), 60,
             "user systemd manager did not create /run/user/UID/bus")
    state = sh(["systemctl", "--user", "is-system-running"], user=TESTER, env=user_env(),
               check=False).strip()
    if state not in {"running", "degraded"}:
        raise Blocked(f"user systemd manager for {TESTER} is not usable (state: {state or 'none'})")
    # DevDeck launches terminals with systemd-run --user; prove the scope path works here.
    sh(["systemd-run", "--user", "--wait", "--quiet", "true"], user=TESTER, env=user_env())
    return state


def start_xvfb():
    xvfb = subprocess.Popen(["Xvfb", ":99", "-ac", "-screen", "0", "1280x1024x24", "-nolisten", "tcp"],
                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    wait_for(lambda: Path("/tmp/.X11-unix/X99").exists(), 30, "Xvfb did not start")
    return xvfb


def start_driver():
    env = user_env()
    driver = subprocess.Popen(["runuser", "-u", TESTER, "--", "env", *[f"{k}={v}" for k, v in env.items()],
                               "/usr/local/bin/tauri-driver", "--port", str(WEBDRIVER_PORT),
                               "--native-port", "4445"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def ready():
        if driver.poll() is not None:
            raise StepFailed("tauri-driver exited before it was ready")
        try:
            return WebDriver().request("GET", "/status") is not None
        except OSError:
            return False

    wait_for(ready, 60, "tauri-driver did not become ready")
    return driver


class WebDriver:
    def __init__(self):
        from urllib.request import ProxyHandler, build_opener
        self.url = f"http://127.0.0.1:{WEBDRIVER_PORT}"
        self.session = None
        self.opener = build_opener(ProxyHandler({}))

    def request(self, method, path, body=None, timeout=60):
        from urllib.error import HTTPError
        from urllib.request import Request
        data = None if body is None else json.dumps(body).encode()
        request = Request(self.url + path, data, {"Content-Type": "application/json"}, method=method)
        try:
            with self.opener.open(request, timeout=timeout) as response:
                return json.load(response)["value"]
        except HTTPError as error:
            reply = json.load(error)["value"]
            raise StepFailed(f"WebDriver {method} {path}: {reply.get('message', reply)}") from error

    def create(self):
        capabilities = {"alwaysMatch": {"tauri:options": {"application": APP}}}
        value = self.request("POST", "/session", {"capabilities": capabilities}, timeout=180)
        self.session = "/session/" + value["sessionId"]
        self.request("POST", self.session + "/timeouts", {"script": 8000})

    def script(self, script, *arguments):
        return self.request("POST", self.session + "/execute/sync", {"script": script, "args": list(arguments)})

    def ipc(self, command, args=None):
        reply = self.request("POST", self.session + "/execute/async", {"script": """
const [command, args, done] = arguments;
window.__TAURI_INTERNALS__.invoke(command, args ?? {})
    .then(result => done({result: result ?? null}), error => done({error: String(error)}));
""", "args": [command, args or {}]})
        if "error" in reply:
            raise StepFailed(f"IPC {command} failed: {reply['error']}")
        return reply["result"]

    def heading(self):
        return self.script("return document.querySelector('#page-heading')?.textContent ?? null;")

    def close(self):
        if self.session:
            try:
                self.request("DELETE", self.session, timeout=60)
            except (OSError, StepFailed):
                pass
            self.session = None


def parse_stat(text):
    """(state, exit status) from /proc/PID/stat. Field 52 is the waitpid-style exit status, which the
    kernel keeps only while the process is a zombie (state Z)."""
    fields = text.rsplit(")", 1)[1].split()
    return fields[0], int(fields[49])


def proc_stat(pid):
    try:
        return parse_stat(Path(f"/proc/{pid}/stat").read_text())
    except (OSError, IndexError, ValueError):
        return None


def devdeck_processes():
    """Live devdeck-desktop processes. A zombie has already exited, so it is not reported here."""
    found = []
    for entry in Path("/proc").iterdir():
        if entry.name.isdecimal():
            try:
                if (entry / "comm").read_text().strip() == "devdeck-desktop":
                    stat = proc_stat(entry.name)
                    if stat is not None and stat[0] != "Z":
                        found.append(entry.name)
            except OSError:
                pass
    return found


def launch_overview():
    drv = WebDriver()
    drv.create()
    wait_for(lambda: drv.heading() == "Overview", 90, "app did not show the Overview heading")
    return drv


def package_installed(name):
    return subprocess.run(["rpm", "-q", name], capture_output=True).returncode == 0


class _X11CloseEvent(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p), ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
        ("format", ctypes.c_int), ("data", ctypes.c_long * 5),
    ]


class _X11Event(ctypes.Union):
    _fields_ = [("storage", ctypes.c_long * 24)]


def x11_request_close(pid):
    """Send ICCCM WM_DELETE_WINDOW to each top-level X11 window of PID, which is what a window manager
    sends when the user closes a window. The container's Xvfb runs no window manager, so the message goes
    straight to the window. DevDeck's winit handler turns it into a normal close request. Returns the count."""
    lib = ctypes.CDLL("libX11.so.6")
    vp, ul, ci, cl = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long
    ptr, byref = ctypes.POINTER, ctypes.byref
    lib.XOpenDisplay.argtypes = [ctypes.c_char_p]
    lib.XOpenDisplay.restype = vp
    lib.XDefaultRootWindow.argtypes = [vp]
    lib.XDefaultRootWindow.restype = ul
    lib.XInternAtom.argtypes = [vp, ctypes.c_char_p, ci]
    lib.XInternAtom.restype = ul
    lib.XQueryTree.argtypes = [vp, ul, ptr(ul), ptr(ul), ptr(ptr(ul)), ptr(ctypes.c_uint)]
    lib.XQueryTree.restype = ci
    lib.XGetWindowProperty.argtypes = [vp, ul, ul, cl, cl, ci, ul, ptr(ul), ptr(ci), ptr(ul), ptr(ul),
                                       ptr(ptr(ctypes.c_ubyte))]
    lib.XGetWindowProperty.restype = ci
    lib.XFree.argtypes = [vp]
    lib.XSendEvent.argtypes = [vp, ul, ci, cl, ptr(_X11Event)]
    lib.XSendEvent.restype = ci
    lib.XFlush.argtypes = [vp]
    lib.XCloseDisplay.argtypes = [vp]
    display = lib.XOpenDisplay(b":99")
    require(display, "could not open X11 display :99 to close DevDeck's window")
    try:
        root = lib.XDefaultRootWindow(display)
        atoms = {name: lib.XInternAtom(display, name, 0)
                 for name in (b"_NET_WM_PID", b"WM_PROTOCOLS", b"WM_DELETE_WINDOW")}

        def values(window, name):
            kind, fmt, count, after = ul(), ci(), ul(), ul()
            data = ptr(ctypes.c_ubyte)()
            status = lib.XGetWindowProperty(display, window, atoms[name], 0, 1024, 0, 0,
                                            byref(kind), byref(fmt), byref(count), byref(after), byref(data))
            if status != 0 or not data or fmt.value != 32:
                return []
            items = ctypes.cast(data, ptr(ul))[:count.value]
            lib.XFree(ctypes.cast(data, vp))
            return items

        children, count = ptr(ul)(), ctypes.c_uint()
        returned_root, parent = ul(), ul()
        require(lib.XQueryTree(display, root, byref(returned_root), byref(parent),
                               byref(children), byref(count)), "XQueryTree failed on the root window")
        windows = list(children[:count.value])
        if children:
            lib.XFree(ctypes.cast(children, vp))
        targets = [window for window in windows
                   if pid in values(window, b"_NET_WM_PID") and atoms[b"WM_DELETE_WINDOW"] in values(window, b"WM_PROTOCOLS")]
        for window in targets:
            close = _X11CloseEvent(33, 0, 1, display, window, atoms[b"WM_PROTOCOLS"], 32,
                                   (atoms[b"WM_DELETE_WINDOW"], 0, 0, 0, 0))
            event = _X11Event()
            ctypes.memmove(byref(event), byref(close), ctypes.sizeof(close))
            require(lib.XSendEvent(display, window, 0, 0, byref(event)), "XSendEvent failed")
        lib.XFlush(display)
        return len(targets)
    finally:
        lib.XCloseDisplay(display)


def quit_app(drv):
    """Quit DevDeck the way a user does: close its window and let DevDeck run its normal exit path (bounded
    shutdown, scope cleanup). Only after the process has exited is the WebDriver session deleted. Deleting the
    session first makes tauri-driver kill the process, which skips that exit path. Returns the observed exit
    status, or None when the process was reaped before the verifier could read it."""
    pids = devdeck_processes()
    if len(pids) != 1:
        raise StepFailed(f"expected exactly one devdeck-desktop process before quit, found {pids}")
    pid = int(pids[0])
    windows = x11_request_close(pid)
    if windows == 0:
        raise StepFailed(f"no X11 window owned by devdeck-desktop pid {pid} accepted a close request")
    deadline = time.monotonic() + 60
    status = None
    while True:
        stat = proc_stat(pid)
        if stat is None:
            break
        if stat[0] == "Z":
            status = stat[1]
            break
        if time.monotonic() >= deadline:
            raise StepFailed(f"devdeck-desktop pid {pid} still running 60s after its window close request")
        time.sleep(0.2)
    drv.close()
    if status not in (None, 0):
        raise StepFailed(f"devdeck-desktop exited with wait status {status} after the window close, expected 0")
    print(f"quit: closed {windows} DevDeck window(s) via WM_DELETE_WINDOW; exit status "
          f"{'0' if status == 0 else 'not observed (reaped)'}")
    return status


def devdeck_scopes():
    output = sh(["systemctl", "--user", "list-units", "--all", "--plain", "--no-legend", "devdeck-*"],
                user=TESTER, env=user_env(), check=True)
    return [line.split()[0] for line in output.splitlines() if line.strip()]


def owned_sleep_pids():
    output = sh(["pgrep", "-u", TESTER, "-f", "sleep 600"], check=False)
    return [line for line in output.split() if line]


def hup_immune_pids():
    output = sh(["pgrep", "-u", TESTER, "-f", "sleep 601"], check=False)
    return [line for line in output.split() if line]


def start_owned_terminal(drv):
    """Start a `sleep 601` child detached with nohup plus `sleep 600` in a DevDeck terminal and wait until it is
    visible as a devdeck-* scope, as a TESTER process and as a `sleep 601` process inside that scope. Returns the
    scope list, so the A4 check cannot pass vacuously."""
    session = drv.ipc("terminal_create", {"name": "A4-owned-terminal", "cwd": str(HOME)})
    drv.ipc("terminal_input",
            {"id": session["id"], "bytes": list(b"nohup sleep 601 >/dev/null 2>&1 & sleep 600\n")})
    def active():
        scopes = devdeck_scopes()
        pids = hup_immune_pids()
        if not (scopes and owned_sleep_pids() and pids):
            return None
        for pid in pids:
            try:
                cgroup = Path(f"/proc/{pid}/cgroup").read_text()
            except FileNotFoundError:
                return None
            if "devdeck-" not in cgroup or ".scope" not in cgroup:
                return None
        return scopes
    return wait_for(active, 30, "terminal running `sleep 600` plus a nohup `sleep 601` never appeared as a "
                                 "devdeck-* scope and TESTER processes with the HUP-immune child in the scope")


def require_clean_after_quit():
    def clean():
        return not devdeck_processes() and not devdeck_scopes() and not owned_sleep_pids() \
            and not hup_immune_pids()
    try:
        wait_for(clean, 30, "")
    except StepFailed:
        raise StepFailed(f"leftover processes {devdeck_processes()}, scopes {devdeck_scopes()}, "
                         f"sleep 600 pids {owned_sleep_pids()}, sleep 601 pids {hup_immune_pids()}")


def tree_hashes(roots):
    digests = {}
    for root in roots:
        if not root.exists():
            continue
        for path in sorted(root.rglob("*")):
            if path.is_file() and not path.is_symlink():
                digests[str(path)] = sha256(path)
    return digests


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def database_file():
    """The DevDeck SQLite database. WebKit's own *.sqlite files in the same directory are ignored."""
    candidates = [root / "devdeck.sqlite" for root in DATA_DIRS if (root / "devdeck.sqlite").is_file()]
    require(len(candidates) == 1, f"expected one devdeck.sqlite, found {candidates}")
    return candidates[0]


def schema_version(database):
    return int(sh(["sqlite3", "-readonly", str(database),
                   "select max(version) from _sqlx_migrations;"]).strip())


def seed(drv):
    SEED_PROJECT.mkdir(parents=True, exist_ok=True)
    (SEED_PROJECT / "README.md").write_text("TASK-027 synthetic seed project\n")
    sh(["chown", "-R", f"{TESTER}:{TESTER}", str(SEED_PROJECT)])
    project = drv.ipc("project_register", {"path": str(SEED_PROJECT)})
    profile = {"name": "seed-profile", "executable": "/usr/bin/true", "args": [], "directory": ""}
    drv.ipc("run_profile_save", {"project": project["id"], "profile": profile})
    session = drv.ipc("terminal_create", {"name": "seed-terminal", "cwd": str(HOME)})
    drv.ipc("terminal_input", {"id": session["id"], "bytes": list(b"exit\n")})
    wait_for(lambda: not any(item["id"] == session["id"] and "running" in json.dumps(item["state"]).lower()
                             for item in drv.ipc("terminal_list") or []), 30,
             "seed terminal did not exit")
    focus = drv.ipc("focus_start", {"minutes": 25, "project": project["id"]})
    timer = focus["timer"]["id"]
    drv.ipc("focus_change", {"id": timer, "action": "finish"})
    return project["id"]


def snapshot(drv, project_id):
    return {
        "projects": drv.ipc("project_list"),
        "profiles": drv.ipc("run_profile_list", {"project": project_id}),
        "sessions": drv.ipc("terminal_list"),
        "focus_history": drv.ipc("focus_history", {"before": None}),
        "focus_statistics": drv.ipc("focus_statistics"),
    }


def inside_upgrade(rec):
    rec.working = "A6"
    setup_user()
    rec.step("A6", "PASS", "rootless podman container with systemd PID 1 and a working user systemd "
             "manager (systemd-run --user) is available; A6 gate not triggered")
    xvfb = start_xvfb()
    driver = start_driver()
    snap_before = None
    try:
        rec.working = "prev-install"
        sh(["dnf", "-y", "--setopt=localpkg_gpgcheck=0", "install", "/stage/previous.rpm"], timeout=1800)
        require(sh(["rpm", "-q", "--qf", "%{VERSION}", PKG_NAME()]) == PREVIOUS_VERSION, "previous version not installed")
        rec.step("prev-install", "PASS", f"installed previous RPM {PREVIOUS_VERSION} (sha {os.environ['SHA_PREVIOUS'][:12]})")

        rec.working = "prev-launch"
        drv = launch_overview()
        rec.step("prev-launch", "PASS", "previous build launched and showed the Overview heading")
        rec.working = "A2-seed"
        project_id = seed(drv)
        snap_before = snapshot(drv, project_id)
        empty = [key for key in ("projects", "profiles", "sessions", "focus_history") if not snap_before.get(key)]
        require(not empty, f"seed data not visible over IPC: empty {', '.join(empty)}")
        rec.step("A2-seed", "PASS", f"seeded project, run profile, terminal run+exit, focus session; "
                 f"projects={len(snap_before['projects'])} profiles={len(snap_before['profiles'])} "
                 f"sessions={len(snap_before['sessions'])} focus={len(snap_before['focus_history'])}")
        rec.working = "prev-quit"
        quit_app(drv)
        rec.step("prev-quit", "PASS", "previous build quit; no devdeck-desktop process")
        rec.working = "A2-schema-before"
        database = database_file()
        before_version = schema_version(database)
        (Path("/out") / "before.json").write_text(json.dumps(snap_before, indent=2))
        rec.step("A2-schema-before", "PASS" if before_version >= 1 else "FAIL",
                 f"previous schema max migration = {before_version}")

        rec.working = "A2-upgrade"
        sh(["dnf", "-y", "--setopt=localpkg_gpgcheck=0", "upgrade", "/stage/current.rpm"], timeout=1800)
        version = sh(["rpm", "-q", "--qf", "%{VERSION}", PKG_NAME()]).strip()
        require(version == CUR_VERSION(), f"upgrade left version {version}")
        rec.step("A2-upgrade", "PASS", f"dnf upgrade to RPM {CUR_VERSION()} succeeded")

        rec.working = "A1-upgrade-launch"
        drv = launch_overview()
        rec.step("A1-upgrade-launch", "PASS", "upgraded build launched and showed the Overview heading")
        rec.working = "A2"
        project_id = snap_before["projects"][0]["id"]
        after = snapshot(drv, project_id)
        rec.working = "A4-upgrade"
        owned_scopes = start_owned_terminal(drv)
        quit_app(drv)
        rec.working = "A2"
        keys = {"projects": "id", "profiles": "name", "focus_history": "id", "sessions": "id"}
        lost = []
        for key, field in keys.items():
            present = {item[field] for item in after[key]}
            lost += [f"{key}:{item[field]}" for item in snap_before[key] if item[field] not in present]
        (Path("/out") / "after.json").write_text(json.dumps(after, indent=2))
        require(not lost, f"data lost after upgrade: {lost}")
        after_version = schema_version(database_file())
        require(after_version > before_version and after_version == max_migration(),
                f"schema {before_version} -> {after_version}, expected {max_migration()}")
        rec.step("A2", "PASS", f"seeded projects, profiles and focus history all present after upgrade; "
                 f"schema migrated {before_version} -> {after_version} (current max {max_migration()})")

        rec.working = "A4-upgrade"
        require_clean_after_quit()
        rec.step("A4-upgrade", "PASS", f"after the upgraded 0.1.0 build launched and was used, a terminal running "
                 f"`sleep 600` in scope {', '.join(owned_scopes)} was active before quit and is gone after quit, "
                 f"plus a SIGHUP-immune `sleep 601` child in the same scope; "
                 f"no devdeck-desktop process, devdeck-* scope or sleep 600/601 process remains")

        rec.working = "A5"
        digest = sh(["sha256sum", "/stage/current.rpm"]).split()[0]
        require(digest == os.environ["SHA_CURRENT"], "installed RPM checksum differs from the recorded one")
        rec.step("A5", "PASS", f"installed /stage/current.rpm sha256 {digest} equals the recorded build checksum")

        # The baseline is taken after the upgraded app has run, so the upgrade's own migration and
        # first-run writes are not counted as removal changes.
        rec.working = "A3"
        before_hashes = tree_hashes([*DATA_DIRS, SEED_PROJECT])
        require(before_hashes, "no user data found to compare before removal")
        sh(["dnf", "-y", "remove", PKG_NAME()], timeout=1800)
        after_remove = tree_hashes([*DATA_DIRS, SEED_PROJECT])
        require(not Path(APP).exists() and not package_installed(PKG_NAME()),
                "package still installed after removal")
        require(after_remove == before_hashes, "user data directory changed by removal")
        rec.step("A3", "PASS", f"dnf remove removed {APP}; {len(before_hashes)} user files hashed before and "
                 f"after removal are identical")
    finally:
        driver.terminate()
        xvfb.terminate()


def inside_clean(rec):
    rec.working = "A1-install"
    setup_user()
    xvfb = start_xvfb()
    driver = start_driver()
    try:
        sh(["dnf", "-y", "--setopt=localpkg_gpgcheck=0", "install", "/stage/current.rpm"], timeout=1800)
        require(sh(["rpm", "-q", "--qf", "%{VERSION}", PKG_NAME()]) == CUR_VERSION(), "clean install version mismatch")
        rec.step("A1-install", "PASS", f"clean install of RPM {CUR_VERSION()} succeeded")
        rec.working = "A1"
        drv = launch_overview()
        projects = drv.ipc("project_list")
        rec.step("A1", "PASS", f"clean install launched and showed the Overview heading; project_list={len(projects)}")
        rec.working = "A4-clean"
        owned_scopes = start_owned_terminal(drv)
        quit_app(drv)
        require_clean_after_quit()
        rec.step("A4-clean", "PASS", f"after clean launch, a terminal running `sleep 600` in scope "
                 f"{', '.join(owned_scopes)} was active before quit and is gone after quit, "
                 f"plus a SIGHUP-immune `sleep 601` child in the same scope; no devdeck-desktop "
                 f"process, devdeck-* scope or sleep 600/601 process remains")
    finally:
        driver.terminate()
        xvfb.terminate()


def PKG_NAME():
    return os.environ["PKG_NAME"]


def CUR_VERSION():
    return os.environ.get("CUR_VERSION", CURRENT_VERSION)


def failure_step(working, error):
    """The FAIL record for an exception that escaped a phase. It names the item being worked on,
    so a failure is never filed as an anonymous FAIL item."""
    return {"item": working or "FAIL", "status": "FAIL", "evidence": str(error) or type(error).__name__}


def run_phase_body(rec, body):
    """Run one container phase. Blocked exits 3. Any other exception (StepFailed, require(),
    subprocess or OS errors) becomes a FAIL record for rec.working and exits 1."""
    try:
        body(rec)
    except Blocked as error:
        rec.step("BLOCKED", "BLOCKED", str(error))
        return 3
    except Exception as error:
        step = failure_step(rec.working, error)
        rec.step(step["item"], step["status"], step["evidence"])
        return 1
    return 0


def inside(phase):
    rec = Recorder(phase)
    bodies = {"upgrade": inside_upgrade, "clean": inside_clean}
    if phase not in bodies:
        raise ValueError(f"unknown phase {phase}")
    return run_phase_body(rec, bodies[phase])


REQUIRED = {
    "A1": ("A1",),
    "A2": ("A2",),
    "A3": ("A3",),
    "A4": ("A4-upgrade", "A4-clean"),
    "A5": ("A5",),
    "A6": ("A6",),
}


def summarize(steps):
    """Map step records to A1-A6. PASS needs exactly one PASS record for every required step id.
    A FAIL record for a required id makes the item FAIL. A BLOCKED record blocks every item
    that is not already PASS. A missing record is NOT RUN; nothing is ever PASS by default."""
    by_id = {}
    for step in steps:
        by_id.setdefault(step["item"], []).append(step["status"])
    blocked = any("BLOCKED" in statuses for statuses in by_id.values())
    result = {}
    for item, ids in REQUIRED.items():
        failed = any(step["status"] == "FAIL" and belongs(step["item"], ids) for step in steps)
        if all(by_id.get(step_id) == ["PASS"] for step_id in ids):
            result[item] = "PASS"
        elif failed:
            result[item] = "FAIL"
        elif blocked:
            result[item] = "BLOCKED"
        else:
            result[item] = "NOT RUN"
    return result


def belongs(step_item, ids):
    """A FAIL record names the working item, such as A2-seed or A1-install. It counts toward every
    requirement id it extends, so a failure inside an item is FAIL for that item."""
    return any(step_item == step_id or step_item.startswith(step_id + "-") for step_id in ids)


def gate_failures(codes, verdict, steps):
    """Reasons the run cannot be accepted. An empty list is the only PASS: every container phase
    exited 0, every A1..A6 is PASS and no step recorded FAIL. NOT RUN and BLOCKED never pass."""
    reasons = [f"container {phase} exited {code}" for phase, code in codes.items() if code != 0]
    reasons += [f"{item} is {status}" for item, status in verdict.items() if status != "PASS"]
    reasons += [f"step {step['item']} is FAIL" for step in steps if step["status"] == "FAIL"]
    return reasons


def write_results(out, manifest, codes):
    """Write docs/development/verification/TASK-027-results.md from the container evidence."""
    results = {}
    for phase in ("upgrade", "clean"):
        path = out / f"{phase}.json"
        results[phase] = json.loads(path.read_text()) if path.is_file() else []
    all_steps = results["upgrade"] + results["clean"]
    verdict = summarize(all_steps)
    reasons = gate_failures(codes, verdict, all_steps)
    overall = "PASS" if not reasons else "FAIL (" + "; ".join(reasons) + ")"
    lines = ["# TASK-027 clean install, upgrade and removal results", "",
             "Host-run verifier: `tools/devdeck_verify/task-027-clean.py verify`. Evidence is from",
             "disposable rootless Fedora 45 containers, one for the upgrade scenario and one for the",
             "clean install. Containers were removed after each run. Synthetic seed data only.", "",
             "## Outcome", "", f"- Overall: {overall}"]
    lines += [f"- {item}: {status}" for item, status in verdict.items()]
    lines += ["", "## RPM checksums (A5)", "", "| Role | File | Version | SHA-256 |", "| --- | --- | --- | --- |"]
    lines += [f"| {e['role']} | {e['file']} | {e['version']} | `{e['sha256']}` |" for e in manifest["rpms"]]
    lines += ["", "## Steps", "", "| Phase | Item | Status | Evidence |", "| --- | --- | --- | --- |"]
    for phase in ("upgrade", "clean"):
        for step in results[phase]:
            evidence = step["evidence"].replace("|", "/").replace("\n", " ")
            lines.append(f"| {phase} | {step['item']} | {step['status']} | {evidence} |")
    lines += ["", f"Container exit codes: `{json.dumps(codes)}`", "",
              "## Commands", "",
              "```sh",
              "PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-027-clean.py build",
              "PYTHONDONTWRITEBYTECODE=1 python3 -B tools/devdeck_verify/task-027-clean.py verify",
              "PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s tools/devdeck_verify -p 'test_task_027.py'",
              "```", ""]
    RESULTS.parent.mkdir(parents=True, exist_ok=True)
    RESULTS.write_text("\n".join(lines) + "\n")
    return verdict, gate_failures(codes, verdict, all_steps)


def main(argv):
    command = argv[1] if len(argv) > 1 else "build"
    if command == "inside":
        raise SystemExit(inside(argv[2]))
    require(command in {"build", "verify", "all"}, f"unknown sub-command {command}")
    if command in {"build", "all"}:
        build()
    if command in {"verify", "all"}:
        host = platform.freedesktop_os_release()
        require(host.get("ID") == "fedora" and host.get("VERSION_ID") == "45", "Fedora 45 host required")
        verify()


if __name__ == "__main__":
    try:
        main(sys.argv)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError, StepFailed) as error:
        raise SystemExit(f"TASK-027 FAIL: {error}")
