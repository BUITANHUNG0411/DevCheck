import tempfile
import unittest
from pathlib import Path

from tools.devdeck_harness import coordinator as h


class SchedulerTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.graph = {
            "TASK-001": h.Task("TASK-001", (), "first", "TODO", ""),
            "TASK-002": h.Task("TASK-002", ("TASK-001",), "second", "TODO", ""),
            "TASK-003": h.Task("TASK-003", (), "independent", "TODO", ""),
        }
        self.db = h.open_journal(self.root / "journal.db")
        self.addCleanup(self.db.close)
        h.seed(self.db, self.graph)

    def test_failed_dependency_does_not_block_independent_work(self):
        self.assertEqual(h.ready(self.db, self.graph), ["TASK-001", "TASK-003"])
        h.transition(self.db, "TASK-001", "BLOCKED", "auth required")
        self.assertEqual(h.ready(self.db, self.graph), ["TASK-003"])

    def test_pending_integration_reconciles_only_exact_head(self):
        before, after = "a" * 40, "b" * 40
        h.transition(self.db, "TASK-001", "IN_REVIEW", "intent", base=before, candidate=after)
        row = h.state(self.db, "TASK-001")
        self.assertEqual(h.integration_position(row, before), "pending")
        self.assertEqual(h.integration_position(row, after), "applied")
        with self.assertRaises(ValueError):
            h.integration_position(row, "c" * 40)
        self.assertNotIn("TASK-002", h.ready(self.db, self.graph))

    def test_crash_during_unverified_work_never_records_done(self):
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "interrupted")
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "IN_PROGRESS")
        self.assertNotIn("TASK-002", h.ready(self.db, self.graph))

    def test_invalid_graphs_and_low_trust_paths_are_rejected(self):
        invalid = dict(self.graph, **{
            "TASK-001": h.Task("TASK-001", ("TASK-002",), "cycle", "TODO", ""),
        })
        with self.assertRaises(ValueError):
            h.validate_graph(invalid)
        for path in ("TASKS.md", "safe/../escape", "safe/.env", "safe/key.pem", "/safe/file"):
            self.assertFalse(h.writable_path(path, ("safe/", "TASKS.md")))
        self.assertTrue(h.writable_path("safe/src/lib.rs", ("safe/",)))

    def test_nonterminal_provider_event_does_not_pass(self):
        self.assertFalse(h.completed_run([{"type": "turn.started"}]))
        self.assertFalse(h.completed_run([{"type": "turn.completed"}, {"type": "error"}]))
        self.assertTrue(h.completed_run([{"type": "thread.started"}, {"type": "turn.completed"}]))


if __name__ == "__main__":
    unittest.main()
