#!/usr/bin/env python3
"""Verify named builds and cancellation in the production Fedora WebView."""

from importlib import import_module
from pathlib import Path
from shutil import which
from uuid import UUID
import json
import re
import signal
import subprocess
import sys
import time

sys.dont_write_bytecode = True
native = import_module("task-010-native")
click = import_module("task-012-native").click

PROJECTS = "//nav[@aria-label='Workspace']//button[normalize-space(.)='Projects']"


def exercise(driver, directory, units, binary, display, title, *, deadline_case):
    app_pid, window = native.open_app(driver, directory, binary, display, title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")

    project = (directory / "project").resolve()
    work = project / "src"
    work.mkdir(parents=True)
    build = project / "native build=ü"
    build.write_text("""#!/bin/sh
if [ "$1" = cancel ]; then
    trap '' HUP
    /usr/bin/sleep 60 &
    printf 'CHILD=%s\\n' "$!"
    wait
else
    printf 'BUILD_VISIBLE\\n'
    printf '<%s>\\n' "$@"
    printf 'OVERRIDE=<%s>\\n' "${DEVDECK_TASK_015_VALUE-unset}"
    pwd -P
    while [ ! -f release ]; do /usr/bin/sleep .05; done
    exit 23
fi
""")
    build.chmod(0o700)

    click(driver, PROJECTS)
    native.until(lambda: driver.script("return document.body.innerText.includes('No registered projects.');"),
                 "Projects did not finish loading")
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-register-heading"] form');
form.elements.path.value = arguments[0];
form.requestSubmit();
""", str(project))

    def profiles():
        click(driver, "//button[not(@disabled)][@aria-label='Run profiles for " + str(project) + "']")

    def start(name, args, override=None, executable=build):
        profiles()
        native.until(lambda: driver.script("return !!document.querySelector('[aria-label=\"Profile settings\"]');"),
                     "Profile form did not load")
        driver.script("""
const form = document.querySelector('[aria-label="Profile settings"]');
for (const [key, value] of Object.entries(arguments[0])) form.elements[key].value = value;
form.requestSubmit();
""", {"name": name, "executable": str(executable), "args": json.dumps(args), "directory": "src"})
        if override is not None:
            click(driver, "//button[not(@disabled)][normalize-space(.)='Add environment override']")
            driver.script("""
const form = document.querySelector('[aria-label="Run saved profile"]');
form.querySelector('input[name^="key-"]').value = 'DEVDECK_TASK_015_VALUE';
form.querySelector('input[type=password]').value = arguments[0];
""", override)
        click(driver, "//button[not(@disabled)][normalize-space(.)='Run profile']")

        def session():
            for entry in driver.api("list"):
                if entry["name"] == name:
                    units.add(f"devdeck-{UUID(entry['id'])}.scope")
                    return entry
            return None

        return native.until(session, f"Profile {name} did not launch")

    args = ["with space", "\"quoted\"", "", "สวัสดี", "$HOME ${HOME}"]
    first = start("Build probe", args, "synthetic override")
    expected = ("BUILD_VISIBLE\r\n" + "".join(f"<{arg}>\r\n" for arg in args)
                + f"OVERRIDE=<synthetic override>\r\n{work}\r\n").encode()
    native.read_until(driver, first, lambda data: expected in data)
    native.until(lambda: driver.script("""
const pane = document.querySelector('[aria-label="Terminal pane 1"]');
return pane?.querySelector('.status')?.textContent.trim() === 'running' &&
    [...pane.querySelectorAll('.xterm-rows > div')].some(row => row.textContent.includes('BUILD_VISIBLE'));
"""), "Build output did not appear while the profile was running")
    (work / "release").touch()
    native.until(lambda: driver.script("""
return document.querySelector('[aria-label="Terminal pane 1"]')?.textContent.includes('Exit code 23');
"""), "The terminal did not display exit code 23")

    click(driver, PROJECTS)
    second = start("Cancel probe", ["cancel"])
    child = int(native.read_until(driver, second, lambda data: re.search(rb"CHILD=(\d+)\r\n", data))[1])
    owned = [(child, native.process_info(child)[1])]
    unit = f"devdeck-{second['id']}.scope"
    cgroup = Path(f"/proc/{child}/cgroup").read_text()
    native.require(cgroup.rstrip().endswith("/" + unit), "Descendant was outside the run scope")
    click(driver, "//section[@aria-label='Terminal pane 1']//button[@aria-label='Cancel run']")
    began = time.monotonic()
    click(driver, "//dialog//button[normalize-space(.)='Cancel run']")
    native.until(lambda: not native.process_left(owned) and unit not in native.scopes(),
                 "A run descendant or scope survived cancellation", timeout=5)
    native.require(time.monotonic() - began < 5, "Cancellation exceeded the shutdown bound")
    native.until(lambda: any(s["id"] == second["id"] and s["state"] == "terminated" for s in driver.api("list")),
                 "Cancellation was not reported")

    click(driver, PROJECTS)
    text_program = project / "no shebang=ü"
    text_program.write_text("printf 'UNEXPECTED SHELL\\n' > shell-ran\n")
    text_program.chmod(0o700)
    invalid = start("Exec format probe", [], "synthetic override", text_program)
    native.read_until(driver, invalid, lambda data: b"Exec format error" in data)
    native.until(lambda: any(s["id"] == invalid["id"] and s["exitCode"] == 126
                             for s in driver.api("list")), "Exec format failure did not report exit code 126")
    native.require(not (work / "shell-ran").exists(), "An executable text file ran through a shell")

    display.close(window)
    exit_path = directory / "app.exit"
    native.until(exit_path.is_file, "App did not shut down")
    native.require(exit_path.read_text().split()[0] == "0", "App exited with a shutdown error")
    native.require("synthetic override" not in (directory / "app.log").read_text(),
                   "DevDeck logged an override value")


def main():
    for tool in ("cargo", "node", "npm", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop"):
        native.require(which(tool), f"Missing native prerequisite: {tool}")
    display = native.XWindow()
    native.scopes()
    subprocess.run(["npm", "run", "build"], cwd=native.DESKTOP, check=True)
    target = json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                       "--format-version", "1"))
    build_root = Path(target["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with native.scratch_directory(dir=build_root) as directory:
        binary, title = native.build_native(directory, offline=True)
        native.run_native(binary, display, title, deadline_case=False, exercise=exercise)
    print("TASK-015 NATIVE PASS")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-015 NATIVE FAIL: {error}")
