#!/usr/bin/env python3
"""Exercise the scheduled task controls in the Fedora WebView."""

from importlib import import_module
from pathlib import Path
from shutil import which
import json
import sqlite3
import subprocess
import sys

sys.dont_write_bytecode = True
headless = import_module("task-020-native")
native = headless.native
click = headless.projects.click


def add_task(driver, name, prerequisite=None):
    driver.script("""
const input = document.querySelector('input[name=taskName]');
Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, arguments[0]);
input.dispatchEvent(new Event('input', { bubbles: true }));
if (arguments[1]) {
    const select = document.querySelector('select[name=prerequisites]');
    [...select.options].find(option => option.textContent.startsWith(arguments[1])).selected = true;
    select.dispatchEvent(new Event('change', { bubbles: true }));
}
""", name, prerequisite)
    click(driver, "//button[not(@disabled)][normalize-space(.)='Add task']")
    row = f"//ul[@aria-label='Scheduled tasks']/li[span[starts-with(., '{name} (#')]]"
    native.until(lambda: driver.script("return document.body.innerText.includes(arguments[0]);", f"{name} (#"),
                 f"Task was not displayed: {name}")
    return row


def exercise(driver, directory, units, binary, display, title, *, deadline_case):
    headless.exercise(driver, directory, units, binary, display, title, deadline_case=deadline_case)
    base = add_task(driver, "Base task")
    child = add_task(driver, "Dependent task", "Base task")
    click(driver, base + "//button[not(@disabled)][normalize-space(.)='Prepare task snapshot']")
    native.until(lambda: driver.script("return !!document.querySelector('textarea[name=prompt]');"),
                 "Task snapshot was not ready for approval")
    driver.script('document.querySelector("textarea[name=prompt]").value = "native synthetic prompt";')
    click(driver, "//button[not(@disabled)][normalize-space(.)='Approve and queue']")
    native.until(lambda: driver.script("return document.body.innerText.includes('Failed');"),
                 "Failed task outcome was not displayed")
    click(driver, child + "//button[not(@disabled)][normalize-space(.)='Cancel task']")
    native.until(lambda: driver.script("return document.body.innerText.includes('Cancelled');"),
                 "Cancellation was not displayed")
    with sqlite3.connect(native.database_path(directory)) as conn:
        tasks = conn.execute("SELECT name, state FROM headless_tasks ORDER BY id").fetchall()
        native.require(tasks == [("Base task", "failed"), ("Dependent task", "cancelled")],
                       f"Unexpected task outcomes: {tasks}")
        dependencies = conn.execute("""
            SELECT task.name, prerequisite.name FROM headless_dependencies link
            JOIN headless_tasks task ON task.id = link.task_id
            JOIN headless_tasks prerequisite ON prerequisite.id = link.prerequisite_id
        """).fetchall()
        native.require(dependencies == [("Dependent task", "Base task")],
                       f"Unexpected task dependencies: {dependencies}")
        attempts = conn.execute("SELECT state FROM headless_attempts WHERE task_id IS NOT NULL").fetchall()
        native.require(attempts == [("denied",)], f"Unexpected scheduled attempts: {attempts}")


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
    print("TASK-021 NATIVE PASS")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        sys.exit(f"TASK-021 NATIVE FAIL: {error}")
