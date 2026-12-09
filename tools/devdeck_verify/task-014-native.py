#!/usr/bin/env python3
"""Verify the Git status action in the Fedora WebView on a disposable repository."""

from importlib import import_module
from pathlib import Path
from shutil import which
import json
import signal
import subprocess
import sys

sys.dont_write_bytecode = True
native = import_module("task-010-native")
projects = import_module("task-013-native")


def exercise(driver, directory, _units, binary, display, main_title, *, deadline_case):
    app_pid, window = native.open_app(driver, directory, binary, display, main_title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    native.until(lambda: not display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window did not close")

    repo = directory / "git-status"
    repo.mkdir()
    subprocess.run(
        ["/usr/bin/git", "init", "--initial-branch=main", "--template="],
        cwd=repo,
        env={"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"},
        check=True,
    )
    (repo / "-untracked\nfile").touch()
    projects.click(driver, projects.PROJECTS)
    native.until(
        lambda: driver.script("return document.body.innerText.includes('No registered projects.');"),
        "Project list did not load",
    )
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-register-heading"] form');
form.elements.namedItem('path').value = arguments[0];
form.requestSubmit();
""", str(repo.resolve()))
    projects.click(driver, "//button[not(@disabled)][@aria-label='Git status for " + str(repo.resolve()) + "']")
    native.until(
        lambda: driver.script("""
const section = document.querySelector('[aria-labelledby="project-git-heading"]');
return section?.innerText.includes('main (unborn branch)')
    && section.innerText.includes('No upstream')
    && section.querySelector('[aria-label="Changed files"] code')?.textContent === arguments[0];
""", '"-untracked\\nfile"'),
        "The WebView did not display the unborn branch and escaped filename",
    )

    display.close(window)
    exit_path = directory / "app.exit"
    native.until(exit_path.is_file, "App did not exit after the native window closed")
    native.require(exit_path.read_text().split()[0] == "0", "App failed to shut down cleanly")


def main():
    for tool in ("cargo", "node", "npm", "/usr/bin/git", "tauri-driver", "WebKitWebDriver", "systemctl", "xprop"):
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
    print("TASK-014 NATIVE PASS")


if __name__ == "__main__":
    def interrupted(_signal, _frame):
        raise RuntimeError("Native scenario interrupted")

    signal.signal(signal.SIGCHLD, signal.SIG_DFL)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-014 NATIVE FAIL: {error}")
