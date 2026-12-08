import tempfile
import unittest
import shutil
from unittest.mock import Mock, patch
from pathlib import Path
import json
import subprocess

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

    def test_premature_environment_block_is_retried_before_blocking(self):
        graph = {"TASK-001": self.graph["TASK-001"]}
        provider = Mock(side_effect=[
            ({"decision": "blocked", "summary": "cargo/rustc absent in checkout"}, {"provider": "codex"}),
            ({"decision": "blocked", "summary": "missing hardware device"}, {"provider": "codex"}),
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

    def test_select_provider_raises_for_unknown_mode(self):
        for bad_mode in ("", "implement", "opencode", "admin", None, 123, []):
            with self.assertRaises(ValueError):
                h.select_provider(bad_mode)
            with self.assertRaises(ValueError):
                h.dispatch(self.root, "p", bad_mode, h.SCHEMA, self.root / "r", "unit")

    def test_undeclared_provider_pair_is_denied(self):
        self.assertEqual(h.ROLE_ALLOWLIST, {"edit": ("codex",), "review": ("codex",)})
        for mode in ("edit", "review"):
            self.assertEqual(h.select_provider(mode), "codex")
            for provider in ("agy", "opencode", "claude", "haiku", ""):
                with self.assertRaises(ValueError):
                    h.select_provider(mode, provider)
        for removed in ("exec_agy", "exec_opencode", "probe_agy", "exec_with_fallback"):
            self.assertFalse(hasattr(h, removed), removed)

    def test_codex_model_routing_per_role(self):
        with patch.object(h.shutil, "which", return_value="/bin/sh"):
            edit = h.codex_args(self.root, "edit", ("safe/",))
            review = h.codex_args(self.root, "review")
        pairs = lambda args: list(zip(args, args[1:]))
        self.assertEqual(edit[edit.index("-m") + 1], "gpt-6-luna")
        self.assertEqual(review[review.index("-m") + 1], "gpt-6.2-sol")
        for args in (edit, review):
            self.assertIn(("-c", 'model_reasoning_effort="medium"'), pairs(args))
        self.assertTrue(any('"write"' in a for a in edit))
        self.assertFalse(any('"write"' in a for a in review))

    def test_dispatch_review_quota_auth_or_missing_binary_is_review_unavailable(self):
        for kind in ("quota", "auth"):
            err = ValueError(f'Codex did not produce a completed report: {{"classification": "{kind}"}}')
            with patch.object(h, "exec_codex", side_effect=err):
                with self.assertRaises(h.ReviewUnavailable):
                    h.dispatch(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")
        with patch.object(h, "exec_codex", side_effect=FileNotFoundError("codex")), \
             patch.object(h.shutil, "which", return_value=None):
            with self.assertRaises(h.ReviewUnavailable):
                h.dispatch(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit")

    def test_dispatch_review_is_read_only(self):
        with patch.object(h, "exec_codex", return_value=({"decision": "accept", "summary": "ok"}, {})) as codex:
            h.dispatch(self.root, "p", "review", h.SCHEMA, self.root / "r.json", "unit", ("crates/",))
        self.assertEqual(codex.call_args.args[6], ())

    def test_dispatch_edit_never_switches_provider(self):
        for kind in ("network", "schema", "provider", "sandbox"):
            err = ValueError(f'Codex did not produce a completed report: {{"classification": "{kind}"}}')
            with patch.object(h, "exec_codex", side_effect=err) as codex:
                with self.assertRaises(ValueError) as caught:
                    h.dispatch(self.root, "p", "edit", h.SCHEMA, self.root / "r.json", "unit", ("safe/",))
                self.assertNotIsInstance(caught.exception, h.ProviderUnavailable)
                codex.assert_called_once()
        err = ValueError('Codex did not produce a completed report: {"classification": "quota"}')
        with patch.object(h, "exec_codex", side_effect=err) as codex:
            with self.assertRaises(h.ProviderUnavailable) as caught:
                h.dispatch(self.root, "p", "edit", h.SCHEMA, self.root / "r.json", "unit", ("safe/",))
            self.assertNotIsInstance(caught.exception, h.ReviewUnavailable)
            codex.assert_called_once()

    def test_codex_edit_quota_stops_runner_and_refunds_attempt(self):
        graph = {"TASK-001": self.graph["TASK-001"], "TASK-003": self.graph["TASK-003"]}
        provider = Mock(side_effect=h.ProviderUnavailable("Codex unavailable for edit: quota"))
        with patch.object(h, "head", return_value="a" * 40), patch.object(h, "clone"), \
             patch.object(h, "preserve_interrupted_edit", return_value=None):
            result = h.drive(self.root, self.root, self.db, graph, Mock(), scope=lambda _: (),
                             provider=provider, project=lambda *_: None)
        self.assertEqual(result, "STOPPED")
        self.assertTrue((self.root / "stop").exists())
        provider.assert_called_once()
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("TODO", 0))
        self.assertEqual(h.state(self.db, "TASK-003")["status"], "TODO")

    def test_codex_quota_words_in_command_output_do_not_classify_failure(self):
        schema = self.root / "schema.json"
        schema.write_text(json.dumps(h.SCHEMA))
        noisy = (b'{"type":"thread.started","thread_id":"t"}\n'
                 b'{"type":"item.completed","item":{"type":"command_execution","aggregated_output":"quota usage limit unauthorized"}}\n'
                 b'{"type":"turn.failed","error":{"message":"stream disconnected: connection reset"}}\n')
        with patch.object(h.shutil, "which", return_value="/bin/sh"), \
             patch.object(h, "invoke", return_value=(1, noisy, b"")):
            with self.assertRaises(ValueError) as caught:
                h.exec_codex(self.root, "p", "edit", schema, self.root / "o.json", "unit", ("safe/",))
        self.assertIn('"classification": "provider"', str(caught.exception))
        final = noisy.replace(b"stream disconnected: connection reset", b"You've hit your usage limit")
        with patch.object(h.shutil, "which", return_value="/bin/sh"), \
             patch.object(h, "invoke", return_value=(1, final, b"")):
            (self.root / "o.json").unlink(missing_ok=True)
            with self.assertRaises(ValueError) as caught:
                h.exec_codex(self.root, "p", "edit", schema, self.root / "o.json", "unit", ("safe/",))
        self.assertIn('"classification": "quota"', str(caught.exception))
        earlier = final.replace(b'{"type":"turn.failed"', b'{"type":"error","message":"usage limit"}\n{"type":"turn.failed"', 1)
        earlier = earlier.replace(b"You've hit your usage limit", b"connection reset")
        with patch.object(h.shutil, "which", return_value="/bin/sh"), \
             patch.object(h, "invoke", return_value=(1, earlier, b"")):
            (self.root / "o.json").unlink(missing_ok=True)
            with self.assertRaises(ValueError) as caught:
                h.exec_codex(self.root, "p", "edit", schema, self.root / "o.json", "unit", ("safe/",))
        self.assertIn('"classification": "provider"', str(caught.exception))

    def test_refunding_transition_is_atomic(self):
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "start")
        self.db.execute("CREATE TRIGGER fail_event BEFORE INSERT ON events WHEN NEW.status='TODO' "
                        "BEGIN SELECT RAISE(ABORT, 'crash'); END")
        with self.assertRaises(Exception):
            h.transition(self.db, "TASK-001", "TODO", "stopped", refund=True)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("IN_PROGRESS", 1))
        self.db.execute("DROP TRIGGER fail_event")
        h.transition(self.db, "TASK-001", "TODO", "stopped", refund=True)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("TODO", 0))

    def test_service_stop_rejects_unknown_unit_names(self):
        with patch.object(h.subprocess, "run") as run:
            for name in ("devdeck-attempt-" + "a" * 32 + "-oc", "other", "devdeck-attempt-x"):
                h.service_stop(name)
            run.assert_not_called()
            h.service_stop("devdeck-attempt-" + "a" * 32 + "-review")
            run.assert_called_once()

    def test_requeue_twice_is_rejected_without_state_change(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "evidence")
        with self.db:
            self.db.execute("UPDATE tasks SET attempts=4 WHERE id='TASK-001'")
        h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        before = [tuple(r) for r in self.db.execute("SELECT * FROM tasks ORDER BY id")]
        events = self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        with self.assertRaises(ValueError):
            h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        self.assertEqual([tuple(r) for r in self.db.execute("SELECT * FROM tasks ORDER BY id")], before)
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0], events)
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 4)

    def test_host_check_failure_keeps_raw_log_and_rustfmt_diff(self):
        out = (b"Diff in /w/crates/persistence/tests/recovery.rs:12:\n"
               b"-    let path = root.path().join(\"write-failure.sqlite\");\n")
        with patch.object(gates, "invoke", return_value=(1, out, b"")), \
             patch.object(gates.Path, "home", return_value=self.root):
            with self.assertRaises(ValueError) as caught:
                gates.run_host_check(self.root, ["/bin/sh", "-ec", "cargo fmt --all -- --check"])
        message = str(caught.exception)
        self.assertIn("exit 1", message)
        self.assertIn("cargo fmt --all -- --check", message)
        self.assertIn("Diff in /w/crates/persistence/tests/recovery.rs", message)
        self.assertNotIn("write-failure.sqlite", message)
        logs = list((self.root / ".local/state/devdeck/host-gates").glob("failed-*.log"))
        self.assertEqual(len(logs), 1)
        with patch.object(gates, "invoke", return_value=(1, out, b"")), \
             patch.object(gates.Path, "home", return_value=self.root):
            with self.assertRaises(ValueError) as again:
                gates.run_host_check(self.root, ["/bin/sh", "-ec", "cargo fmt --all -- --check"])
        self.assertEqual(str(again.exception), message)
        timed = out + b"test result: FAILED. finished in 0.42s\n"
        with patch.object(gates, "invoke", return_value=(1, timed, b"")), \
             patch.object(gates.Path, "home", return_value=self.root):
            with self.assertRaises(ValueError) as timing:
                gates.run_host_check(self.root, ["/bin/sh", "-ec", "cargo fmt --all -- --check"])
        self.assertEqual(str(timing.exception), message)
        for run in (b"Error: boom\nFinished in 1.0s\n", b"Error: boom\nFinished in 2.5s\n"):
            with patch.object(gates, "invoke", return_value=(1, run, b"")), \
                 patch.object(gates.Path, "home", return_value=self.root):
                with self.assertRaises(ValueError) as caught:
                    gates.run_host_check(self.root, ["/bin/sh", "-ec", "npm test"])
            self.assertIn("Error: boom", str(caught.exception))
            self.assertNotIn("Finished", str(caught.exception))
        with patch.object(gates, "invoke", return_value=(1, b"Finished in 3s\n", b"")), \
             patch.object(gates.Path, "home", return_value=self.root), \
             patch.object(gates.Path, "write_bytes", side_effect=OSError(28, "No space")):
            with self.assertRaises(ValueError) as caught:
                gates.run_host_check(self.root, ["/bin/sh", "-ec", "npm test"])
        self.assertIn("no diagnostic marker matched", str(caught.exception))
        with patch.object(gates, "invoke", return_value=(1, b"Finished in 4s\n", b"")), \
             patch.object(gates.Path, "home", return_value=self.root):
            with self.assertRaises(ValueError) as written:
                gates.run_host_check(self.root, ["/bin/sh", "-ec", "npm test"])
        self.assertEqual(str(written.exception), str(caught.exception))
        self.assertIn("write-failure.sqlite", logs[0].read_text())

    def test_requeue_blocked_task_preserves_attempts_and_audits_event(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "retain this evidence")
        before = self.db.execute("SELECT COUNT(*) FROM events WHERE task='TASK-001'").fetchone()[0]
        h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"], row["evidence"]), ("TODO", 0, "retain this evidence"))
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM events WHERE task='TASK-001'").fetchone()[0], before + 1)

    def test_requeue_rejects_duplicate_ids_without_writes(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "evidence")
        before = self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        with self.assertRaises(ValueError):
            h.requeue_tasks(self.db, self.graph, ["TASK-001", "TASK-001"])
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "BLOCKED")
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0], before)

    def test_requeue_rolls_back_if_status_changes_during_transaction(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "evidence")
        self.db.execute("CREATE TRIGGER flip_status BEFORE UPDATE OF status ON tasks "
                        "WHEN NEW.id='TASK-001' BEGIN SELECT RAISE(IGNORE); END")
        before = self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0]
        with self.assertRaises(ValueError):
            h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "BLOCKED")
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM events").fetchone()[0], before)

    def test_requeue_event_retains_candidate_and_patch_across_transition(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "evidence", base="a" * 40,
                     candidate="b" * 40, patch="/attempt/change.patch", unit="attempt")
        h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        detail = self.db.execute("SELECT detail FROM events WHERE task='TASK-001' ORDER BY rowid DESC").fetchone()[0]
        self.assertIn("candidate=" + "b" * 40, detail)
        self.assertIn("patch=/attempt/change.patch", detail)
        h.transition(self.db, "TASK-001", "IN_PROGRESS", "resume")
        self.assertIn("candidate=" + "b" * 40, self.db.execute(
            "SELECT detail FROM events WHERE task='TASK-001' ORDER BY rowid DESC LIMIT 2").fetchall()[1][0])

    def test_requeue_validates_all_tasks_before_writing(self):
        h.transition(self.db, "TASK-001", "BLOCKED", "evidence")
        before = [tuple(row) for row in self.db.execute("SELECT id,status,evidence,attempts FROM tasks ORDER BY id")]
        for ids in (["TASK-001", "UNKNOWN-999"], ["TASK-001", "TASK-002"]):
            with self.assertRaises(ValueError):
                h.requeue_tasks(self.db, self.graph, ids)
            self.assertEqual([tuple(row) for row in self.db.execute("SELECT id,status,evidence,attempts FROM tasks ORDER BY id")], before)
        with self.db:
            self.db.execute("UPDATE tasks SET status='BLOCKED', attempts=? WHERE id='TASK-003'", (h.ATTEMPTS,))
        before = [tuple(row) for row in self.db.execute("SELECT id,status,evidence,attempts FROM tasks ORDER BY id")]
        with self.assertRaises(ValueError):
            h.requeue_tasks(self.db, self.graph, ["TASK-001", "TASK-003"])
        self.assertEqual([tuple(row) for row in self.db.execute("SELECT id,status,evidence,attempts FROM tasks ORDER BY id")], before)

    def test_codex_edit_and_review_are_distinct_invocations(self):
        schema = self.root / "schema.json"
        schema.write_text(json.dumps(h.SCHEMA))
        events = b'{"type":"turn.completed"}\n'
        calls = []
        def fake_invoke(command, **kwargs):
            calls.append(kwargs["unit"])
            kwargs["writable_output"].write_text('{"decision":"implemented","summary":"ok"}')
            return 0, events, b""
        with patch.object(h.shutil, "which", return_value="/bin/sh"), patch.object(h, "invoke", side_effect=fake_invoke):
            for mode, unit in (("edit", "devdeck-attempt-" + "a" * 32), ("review", "devdeck-attempt-" + "a" * 32 + "-review")):
                output = self.root / (mode + ".json")
                output.unlink(missing_ok=True)
                h.exec_codex(self.root, "p", mode, schema, output, unit, ("safe/",))
        self.assertEqual(calls[0], "devdeck-attempt-" + "a" * 32)
        self.assertEqual(calls[1], calls[0] + "-review")

    def test_codex_args_scopes_edit_write_and_keeps_review_read_only(self):
        with patch.object(h.shutil, "which", return_value="/bin/sh"):
            args = h.codex_args(self.root, "edit", allowed=("allowed/", "single/file.txt"))
            fs_arg = next(arg for arg in args if arg.startswith("permissions.devdeck.filesystem="))
            self.assertIn(f'{json.dumps(str(self.root / "allowed"))}="write"', fs_arg)
            self.assertIn(f'{json.dumps(str(self.root / "single"))}="write"', fs_arg)
            self.assertIn('":root"="deny"', fs_arg)
            args = h.codex_args(self.root, "review", allowed=("allowed/", "single/file.txt"))
            fs_arg = next(arg for arg in args if arg.startswith("permissions.devdeck.filesystem="))
            self.assertNotIn('"write"', fs_arg)
            self.assertIn('permissions.devdeck.extends=":read-only"', args)
            self.assertIn('approval_policy="never"', args)
            self.assertIn("permissions.devdeck.network.enabled=false", args)

    def test_exec_codex_passes_scopes_only_for_edit_mode(self):
        schema = self.root / "schema.json"
        schema.write_text(json.dumps(h.SCHEMA))
        events = "\n".join([
            json.dumps({"type": "thread.started", "thread_id": "t1"}),
            json.dumps({"type": "turn.completed"}),
        ]).encode()
        output = self.root / "out.json"

        def fake_invoke(*_, **__):
            __["writable_output"].write_text(json.dumps({"decision": "accept", "summary": "ok"}))
            return 0, events, b""

        with patch.object(h.shutil, "which", return_value="/bin/sh"), \
             patch.object(h, "invoke", side_effect=fake_invoke) as invoke_mock:
            h.exec_codex(self.root, "p", "edit", schema, output, "unit", scopes=("allowed/",))
        self.assertEqual(invoke_mock.call_args.kwargs["scopes"], ("allowed/",))
        self.assertIs(invoke_mock.call_args.kwargs["atomic_parent_scopes"], True)
        review_output = self.root / "review.json"
        with patch.object(h.shutil, "which", return_value="/bin/sh"), \
             patch.object(h, "invoke", side_effect=fake_invoke) as invoke_mock:
            h.exec_codex(self.root, "p", "review", schema, review_output, "unit-review", scopes=("allowed/",))
        self.assertEqual(invoke_mock.call_args.kwargs["scopes"], ())
        self.assertIs(invoke_mock.call_args.kwargs["atomic_parent_scopes"], False)


if __name__ == "__main__":
    unittest.main()
