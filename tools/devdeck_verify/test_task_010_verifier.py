"""Offline regression for the TASK-010 standalone verifier PASS line (BL-021)."""

from pathlib import Path
import runpy
import unittest


VERIFIER = Path(__file__).with_name("task-010.py")


class Task010PassLineTests(unittest.TestCase):
    def test_pass_line_states_the_frontend_split(self):
        # Without this statement a reader would take the PASS line as full frontend coverage.
        line = runpy.run_path(str(VERIFIER))["pass_line"]()
        self.assertTrue(line.startswith("TASK-010 PASS"), line)
        self.assertIn("frontend build and Playwright tests not run here", line)
        self.assertIn("runner frontend gate", line)


if __name__ == "__main__":
    unittest.main()
