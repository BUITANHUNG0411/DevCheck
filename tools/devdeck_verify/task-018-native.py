#!/usr/bin/env python3
"""Drive synthetic AI CLIs in the Fedora WebView and check real scope cleanup."""

from importlib import import_module
from pathlib import Path
from shutil import which
import json
import re
import shlex
import signal
import sqlite3
import subprocess
import sys
import time

sys.dont_write_bytecode = True
native = import_module("task-010-native")
projects = import_module("task-013-native")
click = projects.click


def executable(path, contents):
    path.write_text(contents)
    path.chmod(0o700)


# Raw-mode prompt fixture (BL-049). It asks xterm for its Primary Device Attributes reply, so
# xterm writes a protocol reply (an ESC sequence) into stdin. The fixture separates those
# replies from the user's keystrokes: only bytes up to the user's Enter (CR) are the answer.
PROMPT_FIXTURE = r'''
import os
import re
import sys
import termios
import tty

PROTOCOL = re.compile(rb"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]")
fd = sys.stdin.fileno()
saved = termios.tcgetattr(fd)
tty.setraw(fd)
try:
    os.write(1, b"\x1b[c\x1b[6n")  # Primary Device Attributes and cursor-position requests; xterm answers on stdin.
    os.write(1, b"Native permission prompt: allow action?\r\n")
    data = b""
    while b"\r" not in PROTOCOL.sub(b"", data):
        chunk = os.read(fd, 64)
        if not chunk:
            sys.exit(42)
        data += chunk
finally:
    termios.tcsetattr(fd, termios.TCSADRAIN, saved)
answer = PROTOCOL.sub(b"", data).split(b"\r", 1)[0].decode("utf-8", "replace")
os.write(1, f"PROTOCOL_BYTES=<{len(data) - len(PROTOCOL.sub(b'', data))}>\r\n".encode())
os.write(1, f"ANSWER=<{answer}> ENV=<{os.environ.get('DEVDECK_TASK_018_FIXTURE', '')}>\r\n".encode())
'''


def exercise(driver, directory, units, binary, display, title, *, deadline_case):
    project = (directory / "project with spaces").resolve()
    project.mkdir()
    bin_dir = directory / "fixture bin"
    bin_dir.mkdir()
    executable(bin_dir / "agy", """#!/bin/sh
[ "$#" -eq 0 ] && [ -t 0 ] && [ -t 1 ] || exit 125
printf 'Authentication required: sign in with Antigravity\n'
exit 41
""")
    executable(bin_dir / "native-prompt.py", PROMPT_FIXTURE)
    executable(bin_dir / "codex", """#!/bin/sh
[ "$#" -eq 0 ] && [ -t 0 ] && [ -t 1 ] || exit 125
pwd -P
trap '' HUP
/usr/bin/setsid /usr/bin/sleep 60 &
printf 'SCOPE_DESCENDANT=%s\n' "$!"
python3 -I "$(dirname "$0")/native-prompt.py" || exit 42
wait
""")
    launcher = directory / "fixture-launcher"
    executable(launcher, f"""#!/bin/sh
export PATH={shlex.quote(str(bin_dir))}:"$PATH"
export DEVDECK_TASK_018_FIXTURE=synthetic-native-environment
exec {shlex.quote(str(binary))} "$@"
""")
    app_pid, window = native.open_app(driver, directory, launcher, display, title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")

    click(driver, projects.PROJECTS)
    native.until(lambda: driver.script("return document.body.innerText.includes('No registered projects.');"),
                 "Projects did not load")
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-register-heading"] form');
form.elements.path.value = arguments[0];
form.requestSubmit();
""", str(project))

    def launch(session_name):
        known = {session["id"] for session in driver.api("list")}
        click(driver, projects.PROJECTS)
        click(driver, f"//button[not(@disabled)][@aria-label='AI CLIs for {project}']")
        click(driver, f"//button[not(@disabled)][normalize-space(.)='Launch {session_name}']")
        session = native.until(
            lambda: next((session for session in driver.api("list")
                          if session["id"] not in known and session["name"] == session_name), None),
            f"{session_name} did not start",
        )
        unit = f"devdeck-{session['id']}.scope"
        units.add(unit)
        native.require(session["launch"]["kind"] == "interactiveAi", "Missing managed AI session")
        native.require(session["launch"]["cwd"] == str(project), "Incorrect project directory")
        return session, unit

    def rendered(message):
        native.until(lambda: driver.script("""
return [...document.querySelectorAll('.xterm-rows > div')].some(
    row => row.getClientRects().length && row.textContent.includes(arguments[0]));
""", message), f"Terminal did not render {message!r}")

    auth, _ = launch("Antigravity")
    rendered("Authentication required: sign in with Antigravity")
    native.until(lambda: any(s["id"] == auth["id"] and s["exitCode"] == 41 for s in driver.api("list")),
                 "Missing auth-required CLI exit status")

    for close_app in (False, True):
        session, unit = launch("Codex")
        child = int(native.read_until(driver, session, lambda data: re.search(rb"SCOPE_DESCENDANT=(\d+)\r\n", data))[1])
        current = next(s for s in driver.api("list") if s["id"] == session["id"])
        owned = [(pid, native.process_info(pid)[1]) for pid in {child, current["pid"]}]
        native.require(Path(f"/proc/{child}/cgroup").read_text().rstrip().endswith("/" + unit),
                       "CLI descendant was outside the DevDeck scope")
        native.read_until(driver, session, lambda data: str(project).encode() + b"\r\n" in data)
        rendered("Native permission prompt: allow action?")
        time.sleep(0.3)
        native.require(b"ANSWER=" not in bytes(driver.api("read", session["id"], 0)["bytes"]),
                       "The CLI was answered before user input")
        if close_app:
            began = time.monotonic()
            display.close(window)
            exit_path = directory / "app.exit"
            native.until(exit_path.is_file, "DevDeck did not exit", timeout=5)
            code, ended = exit_path.read_text().split()
            native.require(code == "0" and float(ended) - began <= 5, "Native shutdown failed its bound")
        else:
            element = driver.request("POST", driver.session + "/element", {
                "using": "css selector", "value": '[aria-label="Integrated terminal"] textarea',
            })
            key = next(iter(element.values()))
            driver.request("POST", driver.session + f"/element/{key}/value", {"text": "deny-native\ue007"})
            rendered("ANSWER=<deny-native> ENV=<synthetic-native-environment>")
            click(driver, "//section[@aria-label='Integrated terminal']//button[@aria-label='Close terminal']")
            began = time.monotonic()
            click(driver, "//dialog//button[normalize-space(.)='Close terminal']")
            native.until(lambda: any(s["id"] == session["id"] and s["state"] == "terminated"
                                     for s in driver.api("list")), "Stop did not terminate the session")
        native.until(lambda: not native.process_left(owned) and unit not in native.scopes(),
                     "The CLI descendant or scope survived", timeout=5)
        native.require(time.monotonic() - began <= 5, "Scope cleanup exceeded the shutdown bound")

    database = native.database_path(directory)
    with sqlite3.connect(database) as conn:
        records = conn.execute("SELECT metadata FROM terminal_sessions").fetchall()
    native.require(len(records) == 3, "The three session records were not durably saved")
    for contents in (json.dumps(records), (directory / "app.log").read_text()):
        for marker in ("deny-native", "synthetic-native-environment", "Native permission prompt", "Authentication required"):
            native.require(marker not in contents, "Terminal content was persisted or logged")


def main():
    for tool in ("cargo", "node", "npm", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop", "/usr/bin/setsid"):
        native.require(which(tool), f"Missing native prerequisite: {tool}")
    display = native.XWindow()
    native.scopes()
    subprocess.run(["npm", "run", "build"], cwd=native.DESKTOP, check=True)
    metadata = json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                         "--format-version", "1"))
    build_root = Path(metadata["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with native.scratch_directory(dir=build_root) as directory:
        binary, title = native.build_native(directory, offline=True)
        native.run_native(binary, display, title, deadline_case=False, exercise=exercise)
    print("TASK-018 NATIVE PASS")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-018 NATIVE FAIL: {error}")
