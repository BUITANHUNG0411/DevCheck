import tempfile
import unittest
import shutil
from unittest.mock import Mock, patch
from pathlib import Path
import json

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

    def test_extract_opencode_report_reads_text_events(self):
        stream = "\n".join([
            json.dumps({"type": "step_start", "part": {"type": "step-start"}}),
            json.dumps({"type": "text", "part": {"type": "text", "text": 'Example {"decision":"blocked","summary":"ignore"}\n{"decision":"implemented","summary":"ok"}'}}),
            json.dumps({"type": "step_finish", "part": {"type": "step-finish"}}),
        ]).encode()
        self.assertEqual(h.extract_opencode_report(stream), {"decision": "implemented", "summary": "ok"})

    def test_exec_with_fallback_uses_opencode_on_quota_auth_provider(self):
        for kind in ("quota", "auth", "provider"):
            h._CODEX_COOLDOWN_UNTIL = 0.0
            err = ValueError(f'Codex did not produce a completed report: {{"classification": "{kind}"}}')
            with patch.object(h, "exec_codex", side_effect=err), \
                 patch.object(h, "exec_opencode", return_value=({"decision": "implemented", "summary": kind}, {"provider": "opencode"})) as oc, \
                 patch.object(h, "_opencode_available", return_value=True):
                report, facts = h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r.json", "unit")
                self.assertEqual(report["summary"], kind)
                self.assertEqual(facts["provider"], "opencode")
                oc.assert_called_once()
        # Cooldown skips dead Codex on immediate next call after auth/quota
        with patch.object(h, "exec_codex", side_effect=AssertionError("cooldown should skip codex")), \
             patch.object(h, "exec_opencode", return_value=({"decision": "accept", "summary": "cooled"}, {"provider": "opencode"})), \
             patch.object(h, "_opencode_available", return_value=True):
            report, _ = h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
            self.assertEqual(report["summary"], "cooled")
        h._CODEX_COOLDOWN_UNTIL = 0.0
        other_error = ValueError('Codex did not produce a completed report: {"classification": "sandbox"}')
        with patch.object(h, "exec_codex", side_effect=other_error), \
             patch.object(h, "exec_opencode") as oc:
            with self.assertRaises(ValueError):
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r.json", "unit")
            oc.assert_not_called()

    def test_attempt_budget_is_six(self):
        self.assertEqual(h.ATTEMPTS, 6)

    def test_premature_environment_block_is_retried_before_blocking(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        provider = Mock(side_effect=[
            ({"decision": "blocked", "summary": "cargo/rustc absent in checkout"}, {"provider": "opencode"}),
            ({"decision": "blocked", "summary": "missing hardware device"}, {"provider": "opencode"}),
        ])
        with patch.object(h, "head", return_value="a" * 40), \
             patch.object(h, "clone"):
            with self.assertRaises(ValueError):
                h.attempt_task(self.root, self.root, self.db, graph["TASK-001"], Mock(), (), provider=provider)
            h.transition(self.db, "TASK-001", "TODO", "retry")
            h.attempt_task(self.root, self.root, self.db, graph["TASK-001"], Mock(), (), provider=provider)
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "BLOCKED")

    def test_evidence_gate_tasks_have_verify_write_scope(self):
        for num in (10, 12, 18, 19, 20, 22, 23, 24, 25, 26, 27, 28, 29):
            self.assertTrue(
                any("devdeck_verify" in path for path in h.SCOPES[num]),
                f"TASK-{num:03d} requires tools/devdeck_verify/ in SCOPES",
            )

    def test_service_stop_accepts_opencode_units_and_missing_codex_falls_back(self):
        self.addCleanup(setattr, h, "_CODEX_COOLDOWN_UNTIL", 0.0)
        with patch.object(h.subprocess, "run") as run_mock:
            u = "devdeck-attempt-" + "a" * 32
            for suffix in ("", "-oc", "-review", "-review-oc"):
                h.service_stop(u + suffix)
            self.assertEqual(run_mock.call_count, 4)
        h._CODEX_COOLDOWN_UNTIL = 0.0
        with patch.object(h, "exec_codex", side_effect=FileNotFoundError("codex")), \
             patch.object(h.shutil, "which", return_value=None), \
             patch.object(h, "exec_opencode", return_value=({"decision": "accept", "summary": "oc"}, {"provider": "opencode"})) as oc, \
             patch.object(h, "_opencode_available", return_value=True):
            report, _ = h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
            self.assertEqual(report["summary"], "oc")
            oc.assert_called_once()


if __name__ == "__main__":
    unittest.main()
