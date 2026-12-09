"""Offline regressions for the TASK-010 native verifier cleanup summary (BL-024)."""

import contextlib
import io
from pathlib import Path
import runpy
import unittest


VERIFIER = Path(__file__).with_name("task-010-native.py")
MODULE = runpy.run_path(str(VERIFIER))


class CleanupStepsTests(unittest.TestCase):
    def run_block(self, body):
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            try:
                with MODULE["cleanup_steps"]() as cleanup:
                    body(cleanup)
            except BaseException as error:  # noqa: BLE001 - the test inspects it
                return error, stderr.getvalue()
        return None, stderr.getvalue()

    def test_scenario_failure_is_preserved_and_all_cleanup_errors_reported(self):
        def fail():
            raise OSError("cleanup one")

        def body(cleanup):
            cleanup("first", fail)
            cleanup("second", lambda: (_ for _ in ()).throw(OSError("cleanup two")))
            raise ValueError("scenario broke")

        error, report = self.run_block(body)
        self.assertIsInstance(error, ValueError)
        self.assertEqual(str(error), "scenario broke")
        self.assertIn("2 step(s) failed", report)
        self.assertIn("first: cleanup one", report)
        self.assertIn("second: cleanup two", report)

    def test_all_fatal_cleanup_errors_are_named_in_one_failure(self):
        def body(cleanup):
            cleanup("first", lambda: 1 / 0)
            cleanup("second", lambda: 1 / 0)

        error, report = self.run_block(body)
        self.assertIsInstance(error, RuntimeError)
        self.assertEqual(str(error), "Native cleanup failed: first, second")
        self.assertIn("first: division by zero", report)
        self.assertIn("second: division by zero", report)

    def test_non_fatal_cleanup_error_is_reported_but_does_not_fail(self):
        def body(cleanup):
            cleanup("optional", lambda: 1 / 0, fatal=False)

        error, report = self.run_block(body)
        self.assertIsNone(error)
        self.assertIn("optional: division by zero", report)

    def test_clean_run_prints_nothing(self):
        error, report = self.run_block(lambda cleanup: cleanup("ok", lambda: 1))
        self.assertIsNone(error)
        self.assertEqual(report, "")


if __name__ == "__main__":
    unittest.main()
