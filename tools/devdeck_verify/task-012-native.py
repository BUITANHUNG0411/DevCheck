#!/usr/bin/env python3
"""Verify restart through the production Fedora WebView and native IPC."""

from importlib import import_module
from pathlib import Path
from shutil import which
import json
import signal
import subprocess
import sys
from uuid import UUID

# The earlier native verifier owns the isolated app, driver and cleanup lifecycle.
sys.dont_write_bytecode = True
native = import_module("task-010-native")


def click(driver, xpath):
    def element():
        try:
            return driver.request("POST", driver.session + "/element", {"using": "xpath", "value": xpath})
        except RuntimeError as error:
            if "no such element" in str(error):
                return None
            raise

    result = native.until(element, f"Could not find UI control {xpath}")
    # Activate through the DOM: WebKitGTK applies the display's Xft.dpi scale, so
    # WebDriver's coordinate-based element click can land on a different control.
    driver.script("arguments[0].scrollIntoView({block: 'center'}); arguments[0].click();", result)


def native_restart_from_workspace_history(driver, directory, units, binary, display, main_title, *, deadline_case):
    app_pid, window = native.open_app(driver, directory, binary, display, main_title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Could not find the fixture window")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")

    ended = native.launch(driver, directory, units, "Native restart probe")
    native.send(driver, ended, "exit 23\n")
    native.until(
        lambda: any(s["id"] == ended["id"] and s["state"] == "exited" and s["exitCode"] == 23
                    for s in driver.api("historyPage", None)),
        "Original terminal did not exit and commit to history",
    )

    click(driver, "//nav[@aria-label='Workspace']//button[normalize-space(.)='Terminal']")
    click(driver, "//button[normalize-space(.)='Terminal history']")
    click(driver, "//section[@id='terminal-history']//button[span[normalize-space(.)='Native restart probe']]")
    pane = "//section[@aria-label='Terminal pane 1']"
    click(driver, pane + "//button[@aria-label='Restart terminal']")

    def restarted():
        sessions = driver.api("list")
        native.require(any(s["id"] == ended["id"] and s["state"] == "exited" for s in sessions),
                       "Restart replaced the original terminal record")
        return next((s for s in sessions if s["id"] != ended["id"] and s["name"] == ended["name"]
                     and s["state"] == "running"), None)

    session = native.until(restarted, "Restart did not create a new running session ID")
    units.add(f"devdeck-{UUID(session['id'])}.scope")
    native.require(session["launch"] == ended["launch"], "Restart did not preserve the original launch")
    native.send(driver, session, "printf '\\nRESTART_%s\\n' VISIBLE\n")
    native.until(lambda: driver.script("""
const pane = document.querySelector('[aria-label="Terminal pane 1"]');
const output = [...(pane?.querySelectorAll('.xterm-rows > div') ?? [])];
return pane?.querySelector('.status')?.textContent.trim() === 'running'
    && pane?.querySelector('.selected-name')?.textContent === 'Native restart probe'
    && output.some(row => row.textContent.trim() === 'RESTART_VISIBLE');
"""), "The restarted session's output did not appear in the workspace pane")

    display.close(window)
    exit_path = directory / "app.exit"
    native.until(exit_path.is_file, "The app did not exit after the native window close")
    native.require(exit_path.read_text().split()[0] == "0", "The app did not shut down cleanly")
    native.until(lambda: not (native.scopes() & units), "A test scope survived native shutdown")


def main():
    for tool in ("cargo", "node", "npm", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop"):
        native.require(which(tool), f"Missing native prerequisite: {tool}")
    display = native.XWindow()
    native.scopes()  # Requires the Fedora host's user manager.
    subprocess.run(["npm", "run", "build"], cwd=native.DESKTOP, check=True)
    target = json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                       "--format-version", "1"))
    build_root = Path(target["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with native.scratch_directory(dir=build_root) as directory:
        binary, main_title = native.build_native(directory, offline=True)
        native.run_native(binary, display, main_title, deadline_case=False, exercise=native_restart_from_workspace_history)
    print("TASK-012 NATIVE PASS (A6)")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-012 NATIVE FAIL: {error}")
