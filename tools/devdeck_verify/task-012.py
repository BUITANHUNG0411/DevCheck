#!/usr/bin/env python3
"""Offline checks for pane selection and the durable rename and history IPC."""

from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
TESTS = (
    "ipc_tests::rename_ipc_returns_sqlite_commit_failure_and_keeps_the_old_name",
    "ipc_tests::history_ipc_returns_fifty_records_then_uses_the_last_record_as_cursor",
)


def main():
    subprocess.run(
        ["node", "--experimental-strip-types", "--input-type=module", "-e", """
import assert from 'node:assert/strict';
import { selectSession } from './apps/desktop/src/terminal-selection.ts';

const empty = [null, null];
const first = selectSession(empty, 0, 'alpha');
assert.deepEqual(first, { paneIds: ['alpha', null], focusedPane: 0 });
assert.deepEqual(empty, [null, null]);
const split = selectSession(first.paneIds, 1, 'beta');
assert.deepEqual(split, { paneIds: ['alpha', 'beta'], focusedPane: 1 });
assert.deepEqual(selectSession(split.paneIds, 1, 'alpha'),
                 { paneIds: ['alpha', 'beta'], focusedPane: 0 });
assert.deepEqual(selectSession(split.paneIds, 0, 'gamma'),
                 { paneIds: ['gamma', 'beta'], focusedPane: 0 });
"""],
        cwd=ROOT, check=True,
    )
    for test in TESTS:
        result = subprocess.run(
            ["cargo", "test", "--offline", "--locked", "-p", "devdeck-desktop",
             test, "--", "--exact"],
            cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True,
        )
        print(result.stdout, end="", flush=True)
        if f"test {test} ... ok" not in result.stdout.splitlines():
            raise RuntimeError(f"Required behavioral test did not run successfully: {test}")
    # The frontend gate separately runs the Vite build and Playwright suite.
    # Native restart is covered by task-012-native.py on the Fedora host.
    print("TASK-012 PASS")


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"TASK-012 FAIL: {error}")
