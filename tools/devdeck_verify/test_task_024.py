"""Offline regressions for the TASK-024 native verification tooling. No desktop, display or provider is used."""

from importlib import import_module
from pathlib import Path
from unittest import mock
import os
import subprocess
import tempfile
import time
import unittest

import sys

sys.dont_write_bytecode = True
task = import_module("task-024-native")
Record = task.Record


class SelectionScriptTests(unittest.TestCase):
    def test_synthetic_drag_starts_as_a_single_click(self):
        # xterm ignores a mousedown whose detail is not 1, so the copy check would see no selection.
        self.assertIn("detail: type === 'mousemove' ? 0 : 1", task.SELECT_ALL_JS)


class GateTests(unittest.TestCase):
    def test_item_passes_only_when_every_record_passes(self):
        records = [Record("A3", "a", task.PASS), Record("A3", "b", task.PASS)]
        self.assertEqual(task.gate_status(records, "A3"), task.PASS)

    def test_blocked_or_not_run_never_counts_as_pass(self):
        records = [Record("A2", "a", task.PASS), Record("A2", "workers", task.BLOCKED)]
        self.assertEqual(task.gate_status(records, "A2"), task.BLOCKED)
        records = [Record("A4", "contrast", task.NOT_RUN)]
        self.assertEqual(task.gate_status(records, "A4"), task.BLOCKED)

    def test_failure_beats_blocked(self):
        records = [Record("A1", "a", task.FAIL), Record("A1", "b", task.BLOCKED)]
        self.assertEqual(task.gate_status(records, "A1"), task.FAIL)

    def test_missing_item_is_not_a_pass(self):
        self.assertEqual(task.gate_status([], "A6"), task.BLOCKED)


class DefectTests(unittest.TestCase):
    def test_every_failure_is_a_release_blocking_defect_and_passes_are_not(self):
        records = [Record("A5", "scan", task.FAIL, "hit", "SECURITY", "type marker"),
                   Record("A5", "ok", task.PASS), Record("A4", "x", task.BLOCKED)]
        self.assertEqual([r.check for r in task.defects(records)], ["scan"])

    def test_render_lists_defect_with_repro_and_classification(self):
        records = [Record("A6", "restart", task.FAIL, "still running", "A6", "kill app, restart")]
        text = task.render_results(records, "2026-12-09")
        self.assertIn("### D1: A6 restart", text)
        self.assertIn("release-blocking", text)
        self.assertIn("Reproduction: kill app, restart", text)
        self.assertIn("| A6 | FAIL |", text)

    def test_render_marks_blocked_items_as_not_driven(self):
        text = task.render_results([Record("A2", "workers", task.BLOCKED, "no path")], "2026-12-09")
        self.assertIn("A2 workers: no path", text)
        self.assertIn("None.", text.split("## Defects (A7)")[1].split("## Not driven")[0])


class LeftoverTests(unittest.TestCase):
    def test_only_new_scopes_are_reported(self):
        before = {"devdeck-a.scope"}
        after = {"devdeck-a.scope", "devdeck-b.scope"}
        self.assertEqual(task.leftover_units(before, after), ["devdeck-b.scope"])

    def test_no_leftovers_when_scopes_match_baseline(self):
        self.assertEqual(task.leftover_units({"devdeck-a.scope"}, {"devdeck-a.scope"}), [])

    def test_live_states_flags_sessions_still_running_after_restart(self):
        sessions = [{"id": "1", "state": "running"}, {"id": "2", "state": "exited"},
                    {"id": "3", "state": "starting"}]
        self.assertEqual([s["id"] for s in task.live_states(sessions)], ["1", "3"])


class MarkerScanTests(unittest.TestCase):
    def test_finds_marker_in_plain_and_binary_files_including_nested(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            (base / "nested").mkdir()
            (base / "app.log").write_text("ok\n")
            (base / "nested" / "db.sqlite-wal").write_bytes(b"\x00\x01MARKER-XYZ\x02")
            hits = task.scan_for_markers(base, ["MARKER-XYZ", "ABSENT"])
            self.assertEqual(hits, [("nested/db.sqlite-wal", "MARKER-XYZ")])

    def test_clean_directory_has_no_hits(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "a.txt").write_text("nothing here")
            self.assertEqual(task.scan_for_markers(root, ["TASK024"]), [])


class CargoSummaryTests(unittest.TestCase):
    def test_sums_every_test_result_line(self):
        output = ("test result: ok. 4 passed; 0 failed; 0 ignored\n"
                  "test result: ok. 2 passed; 0 failed; 1 ignored\n")
        self.assertEqual(task.parse_cargo_test(output), (6, 0))

    def test_failures_are_counted(self):
        self.assertEqual(task.parse_cargo_test("test result: FAILED. 3 passed; 1 failed; 0 ignored"), (3, 1))

    def test_no_summary_is_zero_and_fails_the_caller_check(self):
        self.assertEqual(task.parse_cargo_test("error: could not compile"), (0, 0))


class CoverageTests(unittest.TestCase):
    def test_delegated_verifiers_exist(self):
        for _item, *scripts in task.DELEGATED:
            for script in scripts:
                self.assertTrue((task.VERIFY / script).is_file(), script)

    def test_declared_load_matches_the_task_contract(self):
        self.assertEqual(task.TERMINALS, 8)
        self.assertEqual(task.WORKERS, 2)
        self.assertEqual(task.CYCLES, 20)

    def test_all_pages_and_theme_names_match_the_shell(self):
        shell = (task.ROOT / "apps/desktop/src/shell.tsx").read_text()
        for page in task.PAGES:
            self.assertIn(page, (task.ROOT / "apps/desktop/src/main.tsx").read_text())
        for theme in ("System", "Dark", "Light"):
            self.assertIn(f"'{theme}'", shell)


class SharedBuildTests(unittest.TestCase):
    """build_native with DEVDECK_NATIVE_BUILD. Every subprocess call is faked; nothing is built."""

    def fake_build(self, calls):
        def run(args, **_kwargs):
            calls.append(list(args))
            if args[0] == "node":
                assets = Path(args[-1]) / "assets"
                assets.mkdir(parents=True, exist_ok=True)
                (assets / "task-010-native.js").write_text("")
            elif args[0] == "cargo":
                binary = Path(args[args.index("--target-dir") + 1]) / "debug/devdeck-desktop"
                binary.parent.mkdir(parents=True, exist_ok=True)
                binary.write_text("#!/bin/sh\n")
                binary.chmod(0o755)
            return subprocess.CompletedProcess(args, 0)
        return run

    def test_shared_directory_with_binary_and_marker_is_reused_without_building(self):
        native = task.native
        with tempfile.TemporaryDirectory() as root:
            shared = Path(root)
            binary = shared / "cargo/debug/devdeck-desktop"
            binary.parent.mkdir(parents=True)
            binary.write_text("#!/bin/sh\n")
            binary.chmod(0o755)
            (shared / "main-title").write_text("DevDeck")
            (shared / "source").write_text("src-1")
            calls = []
            with mock.patch.dict(os.environ, {native.SHARED_BUILD: str(shared)}), \
                    mock.patch.object(native.subprocess, "run", side_effect=self.fake_build(calls)), \
                    mock.patch.object(native, "source_fingerprint", return_value="src-1"):
                got = native.build_native(Path(tempfile.gettempdir()) / "unused-scratch")
            self.assertEqual(got, (binary, "DevDeck"))
            self.assertEqual(calls, [])

    def test_shared_build_writes_marker_and_second_call_reuses_it(self):
        native = task.native
        with tempfile.TemporaryDirectory() as root:
            shared = Path(root)
            calls = []
            with mock.patch.dict(os.environ, {native.SHARED_BUILD: str(shared)}), \
                    mock.patch.object(native.subprocess, "run", side_effect=self.fake_build(calls)), \
                    mock.patch.object(native, "source_fingerprint", return_value="src-1"):
                first = native.build_native(Path(root) / "scratch-a")
                self.assertEqual((shared / "main-title").read_text(), first[1])
                self.assertEqual((shared / "source").read_text(), "src-1")
                self.assertEqual(sum(c[0] == "cargo" for c in calls), 1)
                calls.clear()
                second = native.build_native(Path(root) / "scratch-b")
            self.assertEqual(second, first)
            self.assertEqual(calls, [])
            self.assertFalse(any((Path(root) / name).exists() for name in ("scratch-a", "scratch-b")))

    def test_marker_without_binary_triggers_a_build_into_the_shared_directory(self):
        native = task.native
        with tempfile.TemporaryDirectory() as root:
            shared = Path(root)
            (shared / "main-title").write_text("stale")
            calls = []
            with mock.patch.dict(os.environ, {native.SHARED_BUILD: str(shared)}), \
                    mock.patch.object(native.subprocess, "run", side_effect=self.fake_build(calls)), \
                    mock.patch.object(native, "source_fingerprint", return_value="src-1"):
                native.build_native(Path(root) / "scratch")
            cargo = next(c for c in calls if c[0] == "cargo")
            self.assertEqual(cargo[cargo.index("--target-dir") + 1], str(shared / "cargo"))
            self.assertEqual((shared / "source").read_text(), "src-1")

    def test_without_the_variable_the_build_stays_in_the_given_directory(self):
        native = task.native
        with tempfile.TemporaryDirectory() as root:
            scratch = Path(root) / "scratch"
            calls = []
            with mock.patch.dict(os.environ, {}, clear=False), \
                    mock.patch.object(native.subprocess, "run", side_effect=self.fake_build(calls)), \
                    mock.patch.object(native, "source_fingerprint", return_value="src-1"):
                os.environ.pop(native.SHARED_BUILD, None)
                native.build_native(scratch)
            node = next(c for c in calls if c[0] == "node")
            cargo = next(c for c in calls if c[0] == "cargo")
            self.assertEqual(node[-1], str(scratch / "dist"))
            self.assertEqual(cargo[cargo.index("--target-dir") + 1], str(scratch / "cargo"))
            self.assertFalse((scratch / "main-title").exists())

    def test_relative_shared_directory_is_rejected(self):
        native = task.native
        with mock.patch.dict(os.environ, {native.SHARED_BUILD: "relative/dir"}), \
                mock.patch.object(native.subprocess, "run") as run, \
                mock.patch.object(native, "source_fingerprint", return_value="src-1"):
            with self.assertRaises(RuntimeError):
                native.build_native(Path(tempfile.gettempdir()))
            run.assert_not_called()

    def test_reuse_is_refused_when_the_source_changed(self):
        native = task.native
        with tempfile.TemporaryDirectory() as root:
            shared = Path(root)
            binary = shared / "cargo/debug/devdeck-desktop"
            binary.parent.mkdir(parents=True)
            binary.write_text("#!/bin/sh\n")
            binary.chmod(0o755)
            (shared / "main-title").write_text("DevDeck")
            (shared / "source").write_text("src-old")
            calls = []
            with mock.patch.dict(os.environ, {native.SHARED_BUILD: str(shared)}), \
                    mock.patch.object(native.subprocess, "run", side_effect=self.fake_build(calls)), \
                    mock.patch.object(native, "source_fingerprint", return_value="src-new"):
                native.build_native(Path(root) / "scratch")
            self.assertEqual(sum(c[0] == "cargo" for c in calls), 1)
            self.assertEqual((shared / "source").read_text(), "src-new")

    def test_preset_variable_is_left_to_its_owner(self):
        calls = []
        with tempfile.TemporaryDirectory() as root, \
                mock.patch.dict(os.environ, {task.native.SHARED_BUILD: root}), \
                mock.patch.object(task.subprocess, "run", side_effect=self.fake_build(calls)) as run:
            with task.shared_build():
                self.assertEqual(os.environ[task.native.SHARED_BUILD], root)
            self.assertEqual(run.call_count, 0)
        self.assertEqual(calls, [])


class SourceFingerprintTests(unittest.TestCase):
    def test_source_fingerprint_changes_with_untracked_and_tracked_edits(self):
        with tempfile.TemporaryDirectory() as root:
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "t@example.invalid"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "t"], cwd=root, check=True)
            (Path(root) / "a.txt").write_text("one")
            subprocess.run(["git", "add", "a.txt"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=root, check=True)
            with mock.patch.object(task.native, "ROOT", Path(root)):
                f1 = task.native.source_fingerprint()
                (Path(root) / "b.txt").write_text("untracked")
                f2 = task.native.source_fingerprint()
                (Path(root) / "a.txt").write_text("two")
                f3 = task.native.source_fingerprint()
            self.assertNotEqual(f2, f1)
            self.assertNotEqual(f3, f2)


class NowPlayingTests(unittest.TestCase):
    def test_shipped_states_resolve(self):
        self.assertEqual(task.now_playing_state("Unavailable\nRequires a desktop media connection."), "Unavailable")
        self.assertEqual(task.now_playing_state("No active player"), "No active player")

    def test_non_empty_title_resolves_when_no_state_is_shown(self):
        self.assertEqual(task.now_playing_state("Song · Artist · Player · playing", " Song "), "Song")

    def test_loading_or_empty_card_does_not_resolve(self):
        self.assertIsNone(task.now_playing_state("Loading playback state…"))
        self.assertIsNone(task.now_playing_state("", "   "))

    def test_fallback_text_alone_never_resolves(self):
        # The old fallback matched the heading text; a card that only says 'Now playing' must fail.
        self.assertIsNone(task.now_playing_state("Now playing"))


class LoadingTextTests(unittest.TestCase):
    def test_shipped_loading_messages_match(self):
        for text in ("Loading focus timer…", "Loading focus statistics and history…", "Loading playback state…"):
            self.assertTrue(task.loading_text(text), text)

    def test_other_text_is_not_a_loading_state(self):
        for text in ("Loading", "Loaded focus timer…", "Start focus", "Loading focus timer... "):
            self.assertFalse(task.loading_text(text), text)


class RunChildTests(unittest.TestCase):
    @staticmethod
    def alive(pid):
        try:
            state = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()[0]
        except (OSError, IndexError):
            return False
        return state != "Z"

    def test_success_and_failure_follow_the_exit_status(self):
        ok, _ = task.run_child([sys.executable, "-c", "print('PASS all')"], cwd=tempfile.gettempdir(), timeout=20)
        self.assertTrue(ok)
        ok, summary = task.run_child([sys.executable, "-c", "import sys; print('FAIL x'); sys.exit(3)"],
                                     cwd=tempfile.gettempdir(), timeout=20)
        self.assertFalse(ok)
        self.assertEqual(summary, "FAIL x")

    def test_timeout_kills_the_whole_group_and_returns_a_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            pid_file = Path(directory) / "grandchild.pid"
            code = ("import subprocess, sys, time\n"
                    "p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)'])\n"
                    f"open({str(pid_file)!r}, 'w').write(str(p.pid))\n"
                    "time.sleep(120)\n")
            ok, summary = task.run_child([sys.executable, "-c", code], cwd=directory, timeout=3)
            self.assertFalse(ok)
            self.assertIn("timed out", summary)
            deadline = time.monotonic() + 5
            grandchild = int(pid_file.read_text())
            while self.alive(grandchild) and time.monotonic() < deadline:
                time.sleep(0.1)
            self.assertFalse(self.alive(grandchild), "grandchild survived the group kill")


if __name__ == "__main__":
    unittest.main()
