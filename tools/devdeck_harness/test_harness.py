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
        h._CODEX_COOLDOWN_UNTIL = 0.0
        h._AGY_COOLDOWN_UNTIL = 0.0
        h._AGY_COOLDOWN_REASON = None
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

    def test_worker_sandbox_startup_failure_does_not_spend_attempt(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        with patch.object(h, "head", return_value="a" * 40), patch.object(h, "clone"):
            outcome = h.drive(self.root, self.root, self.db, graph, Mock(),
                              scope=lambda _: (),
                              provider=Mock(side_effect=h.WorkerStartupFailure("sandbox initialization")),
                              project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((outcome, row["status"], row["attempts"]), ("BLOCKED", "BLOCKED", 0))
        self.assertIn("sandbox initialization", row["evidence"])

    def test_provider_transport_failure_preserves_work_and_budget(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        with patch.object(h, "head", return_value="a" * 40), patch.object(h, "clone"):
            outcome = h.drive(self.root, self.root, self.db, graph, Mock(),
                              scope=lambda _: (),
                              provider=Mock(side_effect=TimeoutError("provider transport")),
                              project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((outcome, row["status"], row["attempts"]), ("BLOCKED", "BLOCKED", 0))
        self.assertIn("provider transport", row["evidence"])

    def test_no_progress_deadline_blocks_unchanged_implementation(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        with self.db:
            self.db.execute("INSERT INTO events(at,task,status,detail) VALUES (?,?,?,?)",
                            ("2020-01-01 00:00:00", "TASK-001", "TODO", "old [progress:none]"))
        with patch.dict("os.environ", {"DEVDECK_NO_PROGRESS_SECONDS": "60"}), \
             patch.object(h, "head", return_value="a" * 40), \
             patch.object(h, "clone"), patch.object(h, "changed_files", return_value=[]), \
             patch.object(h, "preserve_interrupted_edit", return_value=None):
            outcome = h.drive(self.root, self.root, self.db, graph, Mock(), scope=lambda _: (),
                              provider=Mock(return_value=({"decision": "implemented", "summary": "done"}, {})),
                              project=lambda *_: None)
        self.assertEqual(outcome, "BLOCKED")
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 1)
        self.assertIn("No progress deadline", h.state(self.db, "TASK-001")["evidence"])

    def test_pending_integration_reconciles_only_exact_head(self):
        before, after = "a" * 40, "b" * 40
        h.transition(self.db, "TASK-001", "IN_REVIEW", "intent", base=before, candidate=after)
        row = h.state(self.db, "TASK-001")
        self.assertEqual(h.integration_position(row, before), "pending")
        self.assertEqual(h.integration_position(row, after), "applied")
        with self.assertRaises(ValueError):
            h.integration_position(row, "c" * 40)
        self.assertNotIn("TASK-002", h.ready(self.db, self.graph))

    def test_unavailable_review_preserves_candidate_without_new_attempt(self):
        repo = self.root / "source"
        repo.mkdir()
        h.git(repo, "init", "-q")
        (repo / "AGENTS.md").write_text("Synthetic fixture.\n")
        (repo / "TASKS.md").write_text("| TASK-001 | first | — | TODO | Codex | pending |\n")
        h.git(repo, "add", "--", "AGENTS.md", "TASKS.md")
        h.git(repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "fixture")
        graph = {"TASK-001": self.graph["TASK-001"]}

        def unavailable_provider(checkout, _, mode, *__):
            if mode == "edit":
                allowed = checkout / "allowed"
                allowed.mkdir(exist_ok=True)
                (allowed / "result.txt").write_text("verified\n")
                return {"decision": "implemented", "summary": "done"}, {"provider": "fixture"}
            raise ValueError("review transport failed")

        def recovered_provider(checkout, _, mode, *__):
            self.assertEqual(mode, "review")
            self.assertEqual((checkout / "allowed/result.txt").read_text(), "verified\n")
            return {"decision": "accept", "summary": "reviewed"}, {"provider": "fixture"}

        with patch.dict("os.environ", {"GIT_AUTHOR_NAME": "Test", "GIT_AUTHOR_EMAIL": "test@example.invalid",
                                     "GIT_COMMITTER_NAME": "Test", "GIT_COMMITTER_EMAIL": "test@example.invalid"}):
            base = h.head(repo)
            outcome = h.drive(repo, self.root, self.db, graph, lambda *_: "verified",
                              scope=lambda _: ("allowed/",), provider=unavailable_provider)
            waiting = h.state(self.db, "TASK-001")
            self.assertEqual((outcome, waiting["status"], waiting["attempts"]),
                             ("STOPPED", "REVIEW_WAIT", 1))
            self.assertEqual(h.head(repo), base)
            self.assertTrue(Path(waiting["patch"]).is_file())
            (self.root / "stop").unlink()
            outcome = h.drive(repo, self.root, self.db, graph, lambda *_: "verified",
                              scope=lambda _: ("allowed/",), provider=recovered_provider)
        self.assertEqual(outcome, "RELEASE READY")
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 1)
        self.assertEqual((repo / "allowed/result.txt").read_text(), "verified\n")

    def test_crash_during_unverified_work_never_records_done(self):
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "interrupted")
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "IN_PROGRESS")
        self.assertNotIn("TASK-002", h.ready(self.db, self.graph))

    def test_interrupted_edit_preserves_patch_without_spending_attempt(self):
        repo = self.root / "source"
        repo.mkdir()
        h.git(repo, "init", "-q")
        (repo / "allowed").mkdir()
        (repo / "allowed/value.txt").write_text("old\n")
        h.git(repo, "add", "--", "allowed/value.txt")
        h.git(repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "fixture")
        unit = "devdeck-attempt-" + "a" * 32
        attempt = self.root / "task-001-1-aaaaaaaa"
        work = attempt / "work"
        attempt.mkdir()
        h.clone(repo, work, h.head(repo))
        (work / "allowed/value.txt").write_text("new\n")
        (work / "allowed/new.txt").write_text("added\n")
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "started", base=h.head(repo), unit=unit)
        (self.root / "stop").touch()
        with patch.object(h, "service_stop"):
            result = h.drive(repo, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                             Mock(), scope=lambda _: ("allowed/",), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((result, row["status"], row["attempts"]), ("STOPPED", "TODO", 0))
        patch_file = attempt / "change.patch"
        self.assertTrue(patch_file.is_file())
        self.assertIn(b"allowed/new.txt", patch_file.read_bytes())
        self.assertEqual((work / "allowed/value.txt").read_text(), "new\n")

    def test_failed_gate_retains_committed_candidate_patch(self):
        repo = self.root / "source"
        repo.mkdir()
        h.git(repo, "init", "-q")
        (repo / "allowed").mkdir()
        (repo / "allowed/value.txt").write_text("old\n")
        h.git(repo, "add", "--", "allowed/value.txt")
        h.git(repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "fixture")
        base = h.head(repo)
        unit = "devdeck-attempt-" + "b" * 32
        attempt = self.root / "task-001-1-bbbbbbbb"
        attempt.mkdir()
        work = attempt / "work"
        h.clone(repo, work, base)
        (work / "allowed/value.txt").write_text("new\n")
        h.git(work, "add", "--", "allowed/value.txt")
        h.git(work, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "candidate")
        patch_file = attempt / "change.patch"
        patch_file.write_bytes(h.git(work, "diff", "--binary", base, h.head(work), "--"))
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "started", base=base, unit=unit)
        recovered = h.preserve_interrupted_edit(repo, self.root, h.state(self.db, "TASK-001"), ("allowed/",))
        self.assertEqual(recovered, patch_file)
        h.transition(self.db, "TASK-001", "IMPLEMENTED", "worker completed", base=base, unit=unit)
        (self.root / "stop").touch()
        with patch.object(h, "service_stop"):
            result = h.drive(repo, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                             Mock(), scope=lambda _: ("allowed/",), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((result, row["status"], row["attempts"]), ("STOPPED", "TODO", 1))
        self.assertEqual(patch_file.read_bytes(), recovered.read_bytes())

    def test_recovery_patch_io_error_records_blocker_and_continues(self):
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "started", unit="devdeck-attempt-" + "c" * 32)
        (self.root / "stop").touch()
        with patch.object(h, "service_stop"), \
             patch.object(h, "preserve_interrupted_edit", side_effect=OSError("disk unavailable")):
            result = h.drive(self.root, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                             Mock(), scope=lambda _: (), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((result, row["status"], row["attempts"]), ("STOPPED", "BLOCKED", 0))
        self.assertIn("disk unavailable", row["evidence"])

    def test_completed_sixth_attempt_is_not_dispatched_again_after_interruption(self):
        unit = "devdeck-attempt-" + "d" * 32
        for _ in range(h.ATTEMPTS):
            h.transition(self.db, "TASK-001", "IN_PROGRESS", "started", unit=unit)
        h.transition(self.db, "TASK-001", "IMPLEMENTED", "worker completed", unit=unit)
        (self.root / "stop").touch()
        with patch.object(h, "service_stop"), patch.object(h, "preserve_interrupted_edit", return_value=None):
            h.drive(self.root, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                    Mock(), scope=lambda _: (), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", h.ATTEMPTS))

    def test_completed_attempt_with_missing_checkout_requires_inspection(self):
        unit = "devdeck-attempt-" + "e" * 32
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "started", unit=unit)
        h.transition(self.db, "TASK-001", "IMPLEMENTED", "worker completed", unit=unit)
        (self.root / "stop").touch()
        with patch.object(h, "service_stop"):
            h.drive(self.root, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                    Mock(), scope=lambda _: (), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 1))
        self.assertIn("needs inspection", row["evidence"])

    def test_clone_failure_does_not_spend_attempt(self):
        with patch.object(h, "head", return_value="a" * 40), \
             patch.object(h, "clone", side_effect=OSError("clone disk error")):
            result = h.drive(self.root, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                             Mock(), scope=lambda _: (), project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((result, row["status"], row["attempts"]), ("BLOCKED", "BLOCKED", 0))

    def test_uninspectable_candidate_blocks_without_redispatch(self):
        with patch.object(h, "head", return_value="a" * 40), patch.object(h, "clone"), \
             patch.object(h, "changed_files", side_effect=ValueError("invalid change")), \
             patch.object(h, "preserve_interrupted_edit", side_effect=OSError("cannot read checkout")):
            result = h.drive(self.root, self.root, self.db, {"TASK-001": self.graph["TASK-001"]},
                             Mock(), scope=lambda _: (),
                             provider=Mock(return_value=({"decision": "implemented", "summary": "done"}, {})),
                             project=lambda *_: None)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((result, row["status"], row["attempts"]), ("BLOCKED", "BLOCKED", 1))
        self.assertIn("checkout needs inspection", row["evidence"])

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

    def test_reviewer_uses_opencode_on_codex_quota_or_auth(self):
        for kind in ("quota", "auth"):
            h._CODEX_COOLDOWN_UNTIL = 0.0
            err = ValueError(f'Codex did not produce a completed report: {{"classification": "{kind}"}}')
            with patch.object(h, "exec_codex", side_effect=err), \
                 patch.object(h, "_agy_available", return_value=False), \
                 patch.object(h, "exec_opencode", return_value=({"decision": "accept", "summary": kind}, {"provider": "opencode"})) as oc, \
                 patch.object(h, "_opencode_available", return_value=True):
                report, facts = h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
                self.assertEqual(report["summary"], kind)
                self.assertEqual(facts["provider"], "opencode")
                oc.assert_called_once()
        # Cooldown skips dead Codex on immediate next call after auth/quota
        with patch.object(h, "exec_codex", side_effect=AssertionError("cooldown should skip codex")), \
             patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "exec_opencode", return_value=({"decision": "accept", "summary": "cooled"}, {"provider": "opencode"})), \
             patch.object(h, "_opencode_available", return_value=True):
            report, _ = h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
            self.assertEqual(report["summary"], "cooled")
        h._CODEX_COOLDOWN_UNTIL = 0.0
        other_error = ValueError('Codex did not produce a completed report: {"classification": "sandbox"}')
        with patch.object(h, "exec_codex", side_effect=other_error), \
             patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "exec_opencode") as oc:
            with self.assertRaises(ValueError):
                h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
            oc.assert_not_called()

    def test_denied_headless_tool_pauses_before_another_dispatch(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        envelope = json.dumps({"status": "SUCCESS", "response": "", "denied_actions": [{"action": "command"}]})
        with patch.object(h, "head", return_value="a" * 40), patch.object(h, "clone"), \
             patch.object(h.shutil, "which", return_value="/agy"), \
             patch.object(h, "invoke", return_value=(0, envelope.encode(), b"")) as invoke:
            result = h.drive(self.root, self.root, self.db, graph, Mock(), scope=lambda _: (),
                             provider=h.exec_agy, project=lambda *_: None)
        self.assertEqual(result, "STOPPED")
        self.assertTrue((self.root / "stop").exists())
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "INTERRUPTED")
        invoke.assert_called_once()

    def test_codex_reviewer_model(self):
        with patch.object(h.shutil, "which", return_value="/bin/sh"):
            args = h.codex_args(self.root, "review")
        self.assertEqual(args[args.index("-m") + 1], "gpt-6-sol")
        self.assertIn(('-c', 'model_reasoning_effort="xhigh"'), list(zip(args, args[1:])))

    def test_attempt_budget_and_terminal_scope(self):
        self.assertEqual(h.ATTEMPTS, 6)
        self.assertIn("apps/desktop/tests/", h.task_scope("TASK-008"))
        self.assertIn("apps/desktop/src-tauri/src/main.rs", h.task_scope("TASK-008"))
        self.assertIn("apps/desktop/src/terminal-api.ts", h.task_scope("TASK-008"))

    def test_saved_patch_survives_retry_counter_reset(self):
        repo = self.root / "source"
        repo.mkdir()
        h.git(repo, "init", "-q")
        allowed = repo / "allowed"
        allowed.mkdir()
        value = allowed / "value.txt"
        value.write_text("old\n")
        h.git(repo, "add", "--", "allowed/value.txt")
        h.git(repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "fixture")
        value.write_text("repaired\n")
        saved = self.root / "task-001-17-prior" / "change.patch"
        saved.parent.mkdir()
        saved.write_bytes(h.git(repo, "diff", "--binary", "--", "allowed/value.txt"))
        h.git(repo, "restore", "--", "allowed/value.txt")
        seen = []

        def provider(checkout, *_):
            seen.append((checkout / "allowed/value.txt").read_text())
            raise ValueError("observed saved patch")

        with self.assertRaisesRegex(ValueError, "observed saved patch"):
            h.attempt_task(repo, self.root, self.db, self.graph["TASK-001"],
                           Mock(), ("allowed/",), provider)
        self.assertEqual(seen, ["repaired\n"])

    def test_exec_agy_uses_headless_sandbox_and_validates_report(self):
        schema = self.root / "schema.json"
        schema.write_text(json.dumps(h.SCHEMA))
        with patch.object(h.shutil, "which", return_value="/agy"), \
             patch.object(h, "invoke", return_value=(0, json.dumps({"status": "SUCCESS", "response": '{"decision":"implemented","summary":"ok"}'}).encode(), b"")) as invoke:
            report, facts = h.exec_agy(self.root, "do work", "edit", schema, self.root / "out", "unit", ("safe/",))
        cmd = invoke.call_args.args[0]
        self.assertIn("--sandbox", cmd)
        self.assertIn("--model", cmd)
        self.assertIn("gemini-4-hydrogen-xhigh", cmd)
        self.assertNotIn("--effort", cmd)
        self.assertIn("--dangerously-skip-permissions", cmd)
        self.assertEqual(cmd[-2], "-p")
        self.assertIn("Do not invoke Bash", cmd[-1])
        self.assertTrue(cmd[-1].endswith("do work"))
        self.assertEqual(invoke.call_args.kwargs["cwd"], self.root)
        self.assertEqual(invoke.call_args.kwargs["scopes"], ("safe/",))
        self.assertEqual(report["decision"], "implemented")
        self.assertEqual(facts["provider"], "agy")

    def test_agy_quota_falls_back_then_probe_controls_next_worker(self):
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy", side_effect=ValueError('AGY failed {"classification": "quota"}')), \
             patch.object(h, "exec_opencode", return_value=({"decision":"implemented","summary":"done"}, {"provider":"opencode"})) as oc, \
             patch.object(h, "probe_agy", return_value=True) as probe:
            report, facts = h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            self.assertEqual(report["decision"], "implemented")
            self.assertEqual(facts["fallback_from"], "agy")
            probe.assert_called_once()
            with patch.object(h, "exec_agy", return_value=({"decision":"implemented","summary":"agy"}, {"provider":"agy"})) as agy:
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
                agy.assert_called_once()
        h._AGY_COOLDOWN_UNTIL = 0.0

    def test_double_quota_uses_codex_luna_only_for_edit(self):
        quota = ValueError('Provider failed: {"classification": "quota"}')
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy", side_effect=quota), \
             patch.object(h, "exec_opencode", side_effect=quota), \
             patch.object(h, "exec_codex", return_value=({"decision": "implemented", "summary": "done"}, {"provider": "codex"})) as codex, \
             patch.object(h, "probe_agy", return_value=False):
            report, facts = h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA,
                                                 self.root / "r", "unit", ("safe/",))
        self.assertEqual(report["decision"], "implemented")
        self.assertEqual(facts["fallback_from"], "agy,opencode")
        self.assertEqual(codex.call_args.args[2], "edit")
        self.assertEqual(codex.call_args.args[6], ("safe/",))
        self.assertEqual(codex.call_args.kwargs, {"model": "gpt-6-luna", "effort": "medium"})
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy") as agy, \
             patch.object(h, "exec_opencode", side_effect=quota), \
             patch.object(h, "probe_agy", return_value=False), \
             patch.object(h, "exec_codex", return_value=({"decision": "implemented", "summary": "again"}, {"provider": "codex"})) as codex:
            h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            agy.assert_not_called()
            self.assertEqual(codex.call_args.kwargs["model"], "gpt-6-luna")

    def test_generic_opencode_failure_does_not_use_codex_luna(self):
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy", side_effect=ValueError('AGY failed {"classification": "quota"}')), \
             patch.object(h, "exec_opencode", side_effect=ValueError('OpenCode failed {"classification": "provider"}')), \
             patch.object(h, "exec_codex") as codex:
            with self.assertRaisesRegex(ValueError, "provider"):
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            codex.assert_not_called()

    def test_confirmed_opencode_quota_skips_unstartable_worker(self):
        with patch.dict("os.environ", {"DEVDECK_OPENCODE_QUOTA_CONFIRMED": "1"}), \
             patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy", side_effect=ValueError('AGY failed {"classification": "quota"}')), \
             patch.object(h, "exec_opencode") as opencode, \
             patch.object(h, "exec_codex", return_value=({"decision": "implemented", "summary": "done"}, {"provider": "codex"})) as codex, \
             patch.object(h, "probe_agy", return_value=False):
            _, facts = h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA,
                                            self.root / "r", "unit", ("safe/",))
        opencode.assert_not_called()
        self.assertEqual(facts["fallback_from"], "agy,opencode-confirmed-quota")
        self.assertEqual(codex.call_args.kwargs, {"model": "gpt-6-luna", "effort": "medium"})

    def test_opencode_balance_error_is_classified_before_truncation(self):
        provider = json.dumps({"code": "insufficient_balance", "message": "x" * 400})
        event = json.dumps({"type": "error", "error": {"data": {"message": provider}}}).encode()
        with patch.object(h, "invoke", return_value=(1, event, b"")) as invoke:
            with self.assertRaisesRegex(ValueError, '"classification": "quota"'):
                h.exec_opencode(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
        command = invoke.call_args.args[0]
        self.assertIn("/usr/bin/taskset", command)
        self.assertLessEqual(len(command[command.index("-c") + 1].split(",")), 4)

    def test_generic_opencode_output_cannot_claim_quota(self):
        event = json.dumps({"type": "text", "part": {"text": "A tool mentioned quota then failed"}}).encode()
        with patch.object(h, "invoke", return_value=(1, event, b"")):
            with self.assertRaises(ValueError) as failure:
                h.exec_opencode(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
        self.assertNotIn('"classification": "quota"', str(failure.exception))

    def test_both_coding_providers_unavailable_is_reported(self):
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=False), \
             patch.object(h, "exec_agy", side_effect=ValueError('AGY failed {"classification": "network"}')):
            with self.assertRaisesRegex(ValueError, "Both coding providers unavailable"):
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")

    def test_missing_workers_do_not_dispatch_unqualified_codex_edit(self):
        with patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "_opencode_available", return_value=False), \
             patch.object(h, "exec_codex") as codex:
            with self.assertRaisesRegex(ValueError, "No authorized coding provider"):
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            codex.assert_not_called()

    def test_direct_codex_requires_both_confirmed_quotas(self):
        with patch.dict("os.environ", {"DEVDECK_IMPLEMENTER": "codex",
                                     "DEVDECK_AGY_QUOTA_CONFIRMED": "1",
                                     "DEVDECK_OPENCODE_QUOTA_CONFIRMED": "1"}), \
             patch.object(h, "exec_codex", return_value=({"decision": "implemented", "summary": "ok"}, {})) as codex:
            h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            self.assertEqual(codex.call_args.kwargs, {"model": "gpt-6-luna", "effort": "medium"})
        with patch.dict("os.environ", {"DEVDECK_IMPLEMENTER": "codex",
                                     "DEVDECK_AGY_QUOTA_CONFIRMED": "1",
                                     "DEVDECK_OPENCODE_QUOTA_CONFIRMED": "0"}), \
             patch.object(h, "exec_codex") as codex:
            with self.assertRaisesRegex(ValueError, "both confirmed quotas"):
                h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r", "unit")
            codex.assert_not_called()

    def test_agy_cannot_replace_independent_reviewer(self):
        with self.assertRaisesRegex(ValueError, "reserved for implementation"):
            h.exec_agy(self.root, "review", "review", h.SCHEMA, self.root / "r", "unit")

    def test_reviewer_quota_uses_fresh_read_only_opencode_invocation(self):
        err = ValueError('Codex did not produce a completed report: {"classification": "auth"}')
        with patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_codex", side_effect=err), \
             patch.object(h, "exec_opencode", return_value=({"decision":"accept","summary":"reviewed"}, {"provider":"opencode"})) as oc:
            report, facts = h.exec_with_fallback(self.root, "read only", "review", h.SCHEMA,
                                                 self.root / "r", "unit")
        self.assertEqual(report["decision"], "accept")
        self.assertEqual(facts["provider"], "opencode")
        self.assertEqual(oc.call_args.args[2], "review")

    def test_both_reviewers_quota_preserves_candidate(self):
        quota = ValueError('Provider failed: {"classification": "quota"}')
        with patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_codex", side_effect=quota), \
             patch.object(h, "exec_opencode", side_effect=quota):
            with self.assertRaises(h.ReviewUnavailable):
                h.exec_with_fallback(self.root, "review", "review", h.SCHEMA,
                                     self.root / "r", "unit")

    def test_generic_codex_review_error_does_not_fallback(self):
        err = ValueError('Codex did not produce a completed report: {"classification": "provider"}')
        with patch.object(h, "_agy_available", return_value=False), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_codex", side_effect=err), \
             patch.object(h, "exec_opencode") as oc:
            with self.assertRaises(ValueError):
                h.exec_with_fallback(self.root, "read only", "review", h.SCHEMA,
                                     self.root / "r", "unit")
            oc.assert_not_called()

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

    def test_terminal_ui_change_has_frontend_gate(self):
        self.assertIn(8, gates.FRONTEND)

    def test_service_stop_accepts_opencode_units_and_missing_codex_falls_back(self):
        self.addCleanup(setattr, h, "_CODEX_COOLDOWN_UNTIL", 0.0)
        with patch.object(h.subprocess, "run") as run_mock:
            u = "devdeck-attempt-" + "a" * 32
            for suffix in ("", "-oc", "-review", "-review-oc"):
                h.service_stop(u + suffix)
            self.assertEqual(run_mock.call_count, 4)
        h._CODEX_COOLDOWN_UNTIL = 0.0
        with patch.object(h, "exec_codex", side_effect=FileNotFoundError("codex")), \
             patch.object(h, "_agy_available", return_value=False), \
             patch.object(h.shutil, "which", return_value=None), \
             patch.object(h, "exec_opencode", return_value=({"decision": "accept", "summary": "oc"}, {"provider": "opencode"})) as oc, \
             patch.object(h, "_opencode_available", return_value=True):
            report, _ = h.exec_with_fallback(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
            self.assertEqual(report["summary"], "oc")
            oc.assert_called_once()


    def test_agy_permission_denied_falls_back_to_opencode(self):
        self.addCleanup(setattr, h, "_AGY_COOLDOWN_UNTIL", 0.0)
        h._AGY_COOLDOWN_UNTIL = 0.0
        with patch.object(h, "_agy_available", return_value=True), \
             patch.object(h, "_opencode_available", return_value=True), \
             patch.object(h, "exec_agy", side_effect=h.WorkerPermissionDenied("denied")), \
             patch.object(h, "exec_opencode", return_value=({"decision": "implemented", "summary": "oc"}, {"provider": "opencode"})) as oc:
            report, facts = h.exec_with_fallback(self.root, "p", "edit", h.SCHEMA, self.root / "r.json", "unit")
            self.assertEqual(report["summary"], "oc")
            self.assertEqual(facts["fallback_from"], "agy")
            oc.assert_called_once()


if __name__ == "__main__":
    unittest.main()
