import tempfile
import unittest
import shutil
from unittest.mock import Mock
from pathlib import Path

from tools.devdeck_harness import coordinator as h
from tools.devdeck_harness import gates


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

    def test_preflight_failure_records_diagnostic_without_spending_attempt(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        provider = Mock(side_effect=AssertionError("unexpected worker dispatch"))
        outcome = h.drive(self.root, self.root, self.db, graph, Mock(), scope=lambda _: (),
                          provider=provider, project=lambda *_: None,
                          preflight=Mock(side_effect=FileNotFoundError("npm")))
        row = h.state(self.db, "TASK-001")
        self.assertEqual((outcome, row["status"], row["attempts"]), ("BLOCKED", "BLOCKED", 0))
        self.assertIn("npm", row["evidence"])
        provider.assert_not_called()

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

    def test_frontend_gate_keeps_checkout_read_only_without_dependency_directory(self):
        checkout = self.root / "checkout"
        desktop = checkout / "apps/desktop"
        desktop.mkdir(parents=True)
        (desktop / "input.txt").write_text("checked-in\n")
        dependencies = self.root / "dependency-cache"
        dependencies.mkdir()
        (dependencies / "module.txt").write_text("cached\n")
        node = Path(shutil.which("node")).resolve(strict=True).parent.parent
        output = gates.run_check(checkout, ["/bin/sh", "-ec",
            "cat input.txt node_modules/module.txt; printf generated > generated.txt"],
            frontend=(node, dependencies))
        self.assertEqual(output, "checked-in\ncached\n")
        self.assertFalse((desktop / "node_modules").exists())
        self.assertFalse((desktop / "generated.txt").exists())


if __name__ == "__main__":
    unittest.main()
