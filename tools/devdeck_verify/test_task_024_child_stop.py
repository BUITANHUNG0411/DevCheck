"""Offline regressions for the TASK-024 child timeout (BL-074): SIGTERM, grace, then SIGKILL."""

from importlib import import_module
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True
task = import_module("task-024-native")


class ChildStopTests(unittest.TestCase):
    def test_sigterm_lets_child_cleanup_run_before_any_sigkill(self):
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory) / "cleanup.txt"
            script = (
                "import signal, sys, time\n"
                "def on_term(_s, _f):\n"
                f"    open({str(marker)!r}, 'w').write('cleaned')\n"
                "    sys.exit(3)\n"
                "signal.signal(signal.SIGTERM, on_term)\n"
                "print('ready', flush=True)\n"
                "time.sleep(300)\n"
            )
            ok, summary = task.run_child([sys.executable, "-c", script], cwd=directory,
                                         timeout=2, grace=10)
            self.assertFalse(ok)
            self.assertEqual(marker.read_text(), "cleaned", "SIGTERM cleanup did not run")
            self.assertIn("SIGTERM, exited within 10 s grace", summary)

    def test_child_ignoring_sigterm_is_sigkilled_after_grace(self):
        with tempfile.TemporaryDirectory() as directory:
            script = ("import signal, time\n"
                      "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                      "time.sleep(300)\n")
            started = time.monotonic()
            ok, summary = task.run_child([sys.executable, "-c", script], cwd=directory,
                                         timeout=1, grace=1)
            self.assertFalse(ok)
            self.assertIn("SIGKILL after 1 s grace", summary)
            self.assertLess(time.monotonic() - started, 30)

    def test_stop_child_group_reports_no_kill_when_leader_exits_on_term(self):
        process = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(300)"],
                                   start_new_session=True, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE, text=True)
        _, _, killed = task.stop_child_group(process, grace=10)
        self.assertFalse(killed)
        self.assertEqual(process.returncode, -signal.SIGTERM)


if __name__ == "__main__":
    unittest.main()
