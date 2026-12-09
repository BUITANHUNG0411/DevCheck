#!/usr/bin/env python3
"""Check approval and attempt display in the Fedora WebView with a fake CLI."""

from importlib import import_module
from pathlib import Path
from shutil import which
import json
import shlex
import sqlite3
import subprocess
import sys

sys.dont_write_bytecode = True
native = import_module("task-010-native")
projects = import_module("task-013-native")


def exercise(driver, directory, units, binary, display, title, *, deadline_case):
    project = directory / "headless-fixture"
    project.mkdir()
    (project / "tracked").write_text("committed")
    subprocess.run(["git", "init", "-q", str(project)], check=True)
    subprocess.run(["git", "-C", str(project), "add", "tracked"], check=True)
    tree = subprocess.check_output(["git", "-C", str(project), "write-tree"], text=True).strip()
    base = subprocess.check_output([
        "git", "-C", str(project), "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "commit-tree", tree, "-m", "Fixture",
    ], text=True).strip()
    subprocess.run(["git", "-C", str(project), "update-ref", "HEAD", base], check=True)
    (project / "tracked").write_text("dirty")

    fixture = directory / "codex"
    fixture.write_text(r"""#!/bin/sh
[ "$(cat tracked)" = committed ] || exit 10
IFS= read -r prompt || [ -n "$prompt" ] || exit 11
[ "$prompt" = 'native synthetic prompt' ] || exit 12
printf '%s\n' '{"type":"thread.started","thread_id":"fixture"}' '{"type":"turn.started"}'
printf '%s\n' '{"type":"item.completed","item":{"id":"fixture","type":"command_execution","command":"touch denied","status":"denied"}}'
printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1}}'
""")
    fixture.chmod(0o700)
    launcher = directory / "launcher"
    launcher.write_text(
        f'#!/bin/sh\nunset OPENAI_API_KEY\nexport PATH={shlex.quote(str(directory))}:"$PATH"\n'
        f'exec {shlex.quote(str(binary))} "$@"\n'
    )
    launcher.chmod(0o700)
    app_pid, _ = native.open_app(driver, directory, launcher, display, title)
    other = native.until(lambda: display.for_pid(app_pid, native.OTHER_TITLE), "Fixture window missing")
    display.close(other)
    projects.click(driver, projects.PROJECTS)
    driver.script("""
const form = document.querySelector('[aria-labelledby="project-register-heading"] form');
form.elements.path.value = arguments[0];
form.requestSubmit();
""", str(project))
    projects.click(driver, f"//button[not(@disabled)][@aria-label='Headless runs for {project}']")
    projects.click(driver, "//button[not(@disabled)][normalize-space(.)='Prepare tracked snapshot']")
    native.until(lambda: driver.script("return document.body.innerText.includes(arguments[0]);", base),
                 "Approval did not identify the snapshot")
    with sqlite3.connect(native.database_path(directory)) as conn:
        native.require(conn.execute("SELECT count(*) FROM headless_attempts").fetchone() == (0,),
                       "The app started an attempt before approval")
    driver.script('document.querySelector("textarea[name=prompt]").value = "native synthetic prompt";')
    projects.click(driver, "//button[not(@disabled)][normalize-space(.)='Approve and run']")
    native.until(lambda: driver.script(
        "return document.body.innerText.includes('Provider or sandbox policy denied an action');"
    ), "The WebView did not surface the synthetic denial")
    with sqlite3.connect(native.database_path(directory)) as conn:
        native.require(conn.execute("SELECT base, state FROM headless_attempts").fetchall() == [(base, "denied")],
                       "Native attempt outcome was not persisted")
    native.require((project / "tracked").read_text() == "dirty", "The run changed the working tree")


def main():
    for tool in ("cargo", "git", "node", "npm", "tauri-driver", "WebKitWebDriver", "xprop"):
        native.require(which(tool), f"Missing native prerequisite: {tool}")
    display = native.XWindow()
    subprocess.run(["npm", "run", "build"], cwd=native.DESKTOP, check=True)
    metadata = json.loads(native.command("cargo", "metadata", "--offline", "--locked", "--no-deps",
                                         "--format-version", "1"))
    build_root = Path(metadata["target_directory"])
    build_root.mkdir(parents=True, exist_ok=True)
    with native.scratch_directory(dir=build_root) as directory:
        binary, title = native.build_native(directory, offline=True)
        native.run_native(binary, display, title, deadline_case=False, exercise=exercise)
    print("TASK-020 NATIVE PASS")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-020 NATIVE FAIL: {error}")
