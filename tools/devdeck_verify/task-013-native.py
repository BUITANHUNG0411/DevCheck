#!/usr/bin/env python3
"""Check project discovery, registration, and terminal cwd in the Fedora WebView."""

from importlib import import_module
from pathlib import Path
from shutil import which
from uuid import UUID
import json
import signal
import subprocess
import sys

sys.dont_write_bytecode = True
native = import_module("task-010-native")
click = import_module("task-012-native").click

PROJECTS = "//nav[@aria-label='Workspace']//button[normalize-space(.)='Projects']"
TERMINAL = "//nav[@aria-label='Workspace']//button[normalize-space(.)='Terminal']"


def terminal_page_shows(driver, session, cwd):
    """BL-032: the Terminal page selects the project session and renders its output in the WebView,
    not only over IPC."""
    click(driver, TERMINAL)
    native.until(
        lambda: driver.script("return document.querySelector('.selected-name')?.textContent === arguments[0];",
                              session["name"]),
        "Terminal page did not select the project session",
    )
    native.until(
        lambda: driver.script(
            "return document.querySelector('.terminal-path')?.textContent === arguments[0]"
            " && (document.querySelector('.terminal-grid')?.innerText || '').includes(arguments[0]);", cwd),
        "Terminal page did not render the session output (pwd)",
    )
    return True


def exercise(driver, directory, units, binary, display, main_title, *, deadline_case):
    app_pid, window = native.open_app(driver, directory, binary, display, main_title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")

    root = directory / "projects"
    project = root / "example"
    project.mkdir(parents=True)
    (root / "outside").symlink_to(directory, target_is_directory=True)
    click(driver, PROJECTS)
    native.until(
        lambda: driver.script("return document.body.innerText.includes('No registered projects.');"),
        "The project list did not reach the empty state",
    )
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-discover-heading"] form');
form.elements.namedItem('path').value = arguments[0];
form.requestSubmit();
""", str(root.resolve()))
    click(driver, "//button[not(@disabled)][@aria-label='Register " + str(project.resolve()) + "']")
    click(driver, "//button[not(@disabled)][@aria-label='Open terminal for " + str(project.resolve()) + "']")

    def session_running():
        for session in driver.api("list"):
            launch = session["launch"]
            if launch["projectId"] is not None:
                units.add(f"devdeck-{UUID(session['id'])}.scope")
                native.require(launch["cwd"] == str(project.resolve()), "Wrong saved project cwd")
                if session["state"] == "running":
                    return session
        return None

    session = native.until(session_running, "Project terminal failed to reach Running")
    native.send(driver, session, "pwd -P\n")
    native.read_until(driver, session, lambda output: str(project.resolve()).encode() + b"\r\n" in output)
    terminal_page_shows(driver, session, str(project.resolve()))
    click(driver, PROJECTS)
    project.rmdir()
    click(driver, "//button[not(@disabled)][normalize-space(.)='Refresh projects']")
    native.until(
        lambda: driver.script("return document.body.innerText.includes('Directory unavailable');"),
        "The missing directory did not appear as unavailable",
    )

    display.close(window)
    exit_path = directory / "app.exit"
    native.until(exit_path.is_file, "App did not exit after the native window closed")
    native.require(exit_path.read_text().split()[0] == "0", "App failed to shut down cleanly")
    native.until(lambda: not (native.scopes() & units), "Project scope survived shutdown")


def main():
    for tool in ("cargo", "node", "npm", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop"):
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
    print("TASK-013 NATIVE PASS")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-013 NATIVE FAIL: {error}")
