import tempfile
import unittest
import shutil
from unittest.mock import Mock, patch
from pathlib import Path
import hashlib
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
        # The scheduler fixture is not a Git checkout and has no frozen acceptance file.
        no_acceptance = patch.object(h, "acceptance_at", return_value=None)
        no_acceptance.start()
        self.addCleanup(no_acceptance.stop)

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
            return {"decision": "accept", "summary": "reviewed", "findings": []}, {"provider": "fixture"}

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
        self.assertEqual(edit[edit.index("-m") + 1], "gpt-6.2-sol")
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


GIT_ENV = {"GIT_AUTHOR_NAME": "Test", "GIT_AUTHOR_EMAIL": "test@example.invalid",
           "GIT_COMMITTER_NAME": "Test", "GIT_COMMITTER_EMAIL": "test@example.invalid"}


def finding(kind, text="x", owner=""):
    return {"class": kind, "severity": "Medium", "summary": text, "owner": owner}


class SupervisorFixture(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name) / "state"
        self.state.mkdir()
        self.repo = Path(temp.name) / "source"
        self.repo.mkdir()
        h.git(self.repo, "init", "-q")
        (self.repo / "allowed").mkdir()
        (self.repo / "allowed/value.txt").write_text("old\n")
        (self.repo / "other.txt").write_text("keep\n")
        (self.repo / ".gitignore").write_text("/allowed/ignored/\n")
        h.git(self.repo, "add", "--", "allowed/value.txt", "other.txt", ".gitignore")
        h.git(self.repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-m", "fixture")
        self.graph = {"TASK-001": h.Task("TASK-001", (), "first", "TODO", "value becomes new")}
        self.db = h.open_journal(self.state / "journal.db")
        self.addCleanup(self.db.close)
        h.seed(self.db, self.graph)
        env = patch.dict("os.environ", GIT_ENV)
        env.start()
        self.addCleanup(env.stop)

    def make_patch(self, name, edits):
        work = self.state.parent / f"make-{name}"
        h.clone(self.repo, work, h.head(self.repo))
        for path, text in edits.items():
            (work / path).parent.mkdir(parents=True, exist_ok=True)
            (work / path).write_text(text)
        h.git(work, "add", "-f", "-N", "--", *edits)
        out = self.state.parent / f"{name}.patch"
        out.write_bytes(h.git(work, "diff", "--binary", "HEAD", "--"))
        shutil.rmtree(work)
        return out

    def queue(self, patch_file):
        h.transition(self.db, "TASK-001", "BLOCKED", "earlier failure")
        candidate = h.validate_candidate(self.repo, self.state, "TASK-001", patch_file, ("allowed/",))
        h.requeue_tasks(self.db, self.graph, ["TASK-001"], candidate=candidate)
        return candidate

    def run_drive(self, provider, check=lambda *_: "verified", formatter=None, worker_tools=None):
        return h.drive(self.repo, self.state, self.db, self.graph, check, scope=lambda _: ("allowed/",),
                       provider=provider, project=lambda *_: None, formatter=formatter,
                       worker_tools=worker_tools)

    def events(self):
        return [r[0] for r in self.db.execute("SELECT detail FROM events WHERE task='TASK-001' ORDER BY number")]


class SupervisorCandidateTest(SupervisorFixture):
    def test_candidate_outside_scope_is_rejected(self):
        bad = self.make_patch("outside", {"other.txt": "changed\n"})
        with self.assertRaisesRegex(ValueError, "approved write scope"):
            h.validate_candidate(self.repo, self.state, "TASK-001", bad, ("allowed/",))
        self.assertEqual(list(self.state.glob("candidate-check-*")), [])
        self.assertEqual(list((self.state / "supervisor-candidates").iterdir()), [])

    def test_candidate_with_ignored_addition_is_rejected(self):
        bad = self.make_patch("ignored", {"allowed/value.txt": "new\n", "allowed/ignored/secret.txt": "x\n"})
        with self.assertRaisesRegex(ValueError, "ignored or unchecked"):
            h.validate_candidate(self.repo, self.state, "TASK-001", bad, ("allowed/",))

    def test_candidate_that_does_not_apply_is_rejected(self):
        good = self.make_patch("stale", {"allowed/value.txt": "new\n"})
        (self.repo / "allowed/value.txt").write_text("moved on\n")
        h.git(self.repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
              "commit", "-q", "-am", "advance")
        with self.assertRaisesRegex(ValueError, "does not apply"):
            h.validate_candidate(self.repo, self.state, "TASK-001", good, ("allowed/",))

    def test_candidate_requires_absolute_regular_file(self):
        with self.assertRaisesRegex(ValueError, "absolute"):
            h.validate_candidate(self.repo, self.state, "TASK-001", Path("relative.patch"), ("allowed/",))
        good = self.make_patch("good", {"allowed/value.txt": "new\n"})
        link = self.state.parent / "link.patch"
        link.symlink_to(good)
        with self.assertRaises(OSError):
            h.validate_candidate(self.repo, self.state, "TASK-001", link, ("allowed/",))

    def test_requeue_snapshots_patch_and_records_origin_and_sha256(self):
        good = self.make_patch("good", {"allowed/value.txt": "new\n", "allowed/added.txt": "x\n"})
        snapshot, digest, paths = self.queue(good)
        self.assertTrue(snapshot.is_relative_to(self.state))
        self.assertEqual(snapshot.read_bytes(), good.read_bytes())
        self.assertIn("origin=supervisor", self.events()[-1])
        self.assertIn(f"sha256={digest}", self.events()[-1])
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 0)
        # Later changes to the source file do not reach the attempt.
        good.write_text("garbage\n")
        provider = Mock(return_value=({"decision": "accept", "summary": "ok", "findings": []}, {}))
        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        with self.assertRaises(ValueError):
            h.requeue_tasks(self.db, self.graph, ["TASK-001", "TASK-001"], candidate=(good, digest, []))

    def test_accepted_candidate_charges_one_attempt_and_never_runs_codex_edit(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        modes = []

        def provider(checkout, prompt, mode, *_):
            modes.append(mode)
            self.assertEqual((checkout / "allowed/value.txt").read_text(), "new\n")
            return {"decision": "accept", "summary": "ok", "findings": [
                finding("FOLLOW-UP", "polish later", "TASK-010")]}, {"provider": "fixture"}

        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"], modes), ("DONE", 1, ["review"]))
        self.assertEqual((self.repo / "allowed/value.txt").read_text(), "new\n")
        self.assertIsNone(h.supervisor_candidate(self.db, "TASK-001"))
        self.assertIn("DevDeck-Origin: supervisor", h.git(self.repo, "log", "-1", "--format=%B").decode())
        self.assertTrue(any("FOLLOW-UP" in e and "owner TASK-010] polish later" in e for e in self.events()))

    def test_review_repair_blocks_candidate_and_plain_requeue_never_replays_it(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        modes = []

        def provider(checkout, prompt, mode, *_):
            modes.append(mode)
            if mode == "edit":
                # A later plain requeue starts Codex from the base, without the rejected patch.
                if modes.count("edit") == 1:
                    self.assertEqual((checkout / "allowed/value.txt").read_text(), "old\n")
                (checkout / "allowed/value.txt").write_text("codex\n")
                return {"decision": "implemented", "summary": "done"}, {}
            return {"decision": "repair", "summary": "broken", "findings": [
                finding("BLOCKING", "value is wrong"), finding("FOLLOW-UP", "later polish", "TASK-010"),
            ]}, {"provider": "fixture"}

        self.assertEqual(self.run_drive(provider), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"], modes), ("BLOCKED", 1, ["review"]))
        self.assertTrue(row["evidence"].startswith(h.REJECTED))
        self.assertIn("value is wrong", row["evidence"])
        self.assertTrue(any("later polish" in e for e in self.events()), "follow-up lost on repair")
        self.assertIsNone(h.supervisor_candidate(self.db, "TASK-001"))
        self.assertEqual((self.repo / "allowed/value.txt").read_text(), "old\n")
        self.assertEqual(self.run_drive(provider), "BLOCKED")
        self.assertEqual(modes, ["review"])
        h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        self.run_drive(provider)
        self.assertEqual(modes[:2], ["review", "edit"])

    def test_resumed_review_repair_blocks_supervisor_candidate(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))

        def unavailable(checkout, prompt, mode, *_):
            self.assertEqual(mode, "review")
            raise ValueError("transport down")

        self.assertEqual(self.run_drive(unavailable), "STOPPED")
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "REVIEW_WAIT")
        (self.state / "stop").unlink()

        def repair(checkout, prompt, mode, *_):
            self.assertEqual(mode, "review")
            return {"decision": "repair", "summary": "x", "findings": [finding("BLOCKING", "wrong")]}, {}

        self.assertEqual(self.run_drive(repair), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 1))
        self.assertTrue(row["evidence"].startswith(h.REJECTED))

    def test_inconsistent_review_keeps_candidate_waiting_without_charge(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        provider = Mock(return_value=({"decision": "repair", "summary": "x", "findings": []}, {}))
        self.assertEqual(self.run_drive(provider), "STOPPED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("REVIEW_WAIT", 1))

    def test_gate_failure_blocks_candidate(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))

        def failing(*_):
            raise ValueError("Independent check exit 101 (cargo test): test x ... FAILED")

        provider = Mock(side_effect=AssertionError("no provider call expected"))
        self.assertEqual(self.run_drive(provider, check=failing), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 1))
        self.assertIn(h.REJECTED + "Independent check exit 101", row["evidence"])
        provider.assert_not_called()

    def test_gate_infrastructure_failure_refunds_and_keeps_candidate(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))

        def timed_out(*_):
            raise TimeoutError("Process did not finish inside its deadline")

        self.assertEqual(self.run_drive(Mock(), check=timed_out), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 0))
        self.assertIsNotNone(h.supervisor_candidate(self.db, "TASK-001"))
        h.requeue_tasks(self.db, self.graph, ["TASK-001"])
        provider = Mock(return_value=({"decision": "accept", "summary": "ok", "findings": []}, {}))
        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 1)

    def test_interrupted_supervisor_attempt_is_refunded_and_retried_at_last_slot(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        with self.db:
            self.db.execute("UPDATE tasks SET attempts=? WHERE id='TASK-001'", (h.ATTEMPTS - 1,))

        def crash(*_):
            raise KeyboardInterrupt

        with self.assertRaises(KeyboardInterrupt):
            self.run_drive(Mock(), check=crash)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("IN_PROGRESS", h.ATTEMPTS))
        provider = Mock(return_value=({"decision": "accept", "summary": "ok", "findings": []}, {}))
        with patch.object(h, "service_stop"):
            self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], h.ATTEMPTS)
        self.assertEqual([c.args[2] for c in provider.call_args_list], ["review"])

    def test_tampered_snapshot_is_rejected_without_charge(self):
        snapshot, _, _ = self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        snapshot.write_bytes(snapshot.read_bytes() + b"\n")
        provider = Mock(side_effect=AssertionError("no provider call expected"))
        self.assertEqual(self.run_drive(provider), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 0))
        self.assertIn("changed since requeue", row["evidence"])

    def fmt_provider(self, review_seen):
        def provider(checkout, prompt, mode, *_):
            if mode == "edit":
                (checkout / "allowed/value.txt").write_text("new( )\n")
                return {"decision": "implemented", "summary": "done"}, {"provider": "fixture"}
            review_seen.append((checkout / "allowed/value.txt").read_text())
            return {"decision": "accept", "summary": "ok", "findings": []}, {"provider": "fixture"}
        return provider

    def formatter(self, checkout, edits=None):
        work = self.state.parent / "fmt-copy"
        shutil.rmtree(work, ignore_errors=True)
        h.clone(checkout, work, h.head(checkout))
        for path, text in (edits or {"allowed/value.txt": "new\n"}).items():
            (work / path).write_text(text)
        return h.git(work, "diff", "--binary")

    def test_formatting_only_failure_is_normalised_and_gates_rerun(self):
        calls, reviewed = [], []

        def check(_, checkout, __):
            calls.append((checkout / "allowed/value.txt").read_text())
            if calls[-1] != "new\n":
                raise h.FormattingFailure("Independent check exit 1 (cargo fmt --all -- --check): Diff in a.rs:1:")
            return "cargo fmt/clippy/test passed (6 tests)"

        self.assertEqual(self.run_drive(self.fmt_provider(reviewed), check=check, formatter=self.formatter),
                         "RELEASE READY")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("DONE", 1))
        self.assertEqual((calls[:2], reviewed), (["new( )\n", "new\n"], ["new\n"]))
        self.assertEqual((self.repo / "allowed/value.txt").read_text(), "new\n")
        self.assertTrue(any(e.startswith("Formatting-only gate failure normalised") for e in self.events()))

    def test_foreign_formatting_failure_class_is_recognised(self):
        # `python3 -m` loads a second copy of the coordinator; matching is by attribute.
        foreign = type("FormattingFailure", (ValueError,), {"formatting_only": True})
        self.assertTrue(h.is_formatting_failure(foreign("x")))
        self.assertFalse(h.is_formatting_failure(ValueError("Diff in x")))

    def test_formatter_output_outside_scope_is_rejected(self):
        def check(*_):
            raise h.FormattingFailure("Independent check exit 1 (cargo fmt --all -- --check): Diff in a.rs:1:")

        reviewed = []
        self.run_drive(self.fmt_provider(reviewed), check=check,
                       formatter=lambda checkout: self.formatter(checkout, {"other.txt": "reformatted\n"}))
        self.assertEqual(reviewed, [])
        self.assertIn("Rejected status or path", h.state(self.db, "TASK-001")["evidence"])

    def test_second_formatting_failure_is_not_normalised_again(self):
        def check(*_):
            raise h.FormattingFailure("Independent check exit 1 (cargo fmt --all -- --check): Diff in a.rs:1:")

        formatter = Mock(side_effect=self.formatter)
        with self.db:
            self.db.execute("UPDATE tasks SET attempts=? WHERE id='TASK-001'", (h.ATTEMPTS - 1,))
        self.run_drive(self.fmt_provider([]), check=check, formatter=formatter)
        self.assertEqual(formatter.call_count, 1)
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", h.ATTEMPTS))

    def test_worker_toolchain_failure_blocks_before_charge(self):
        def tools(checkout, key):
            (checkout / "target/partial").mkdir(parents=True)
            raise ValueError("Toolchain stable-x does not match the pinned rust-toolchain.toml channel")

        provider = Mock(side_effect=AssertionError("no provider call expected"))
        self.assertEqual(self.run_drive(provider, worker_tools=tools), "BLOCKED")
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 0))
        self.assertIn("toolchain setup failed", row["evidence"])
        self.assertFalse(any(self.state.glob("task-001-*/work/target")))


class GateClassificationTest(unittest.TestCase):
    def run_host(self, code, stdout, stderr=b"", **kwargs):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        with patch.object(gates, "invoke", return_value=(code, stdout, stderr)), \
             patch.object(gates.Path, "home", return_value=Path(temp.name)):
            return gates.run_host_check(Path(temp.name), ["/bin/sh", "-ec", "cargo fmt --all -- --check"], **kwargs)

    def test_only_a_clean_rustfmt_diff_is_formatting_only(self):
        diffs = b"".join(b"Diff in /w/f%d.rs:1:\n" % n for n in range(12))
        with self.assertRaises(ValueError) as caught:
            self.run_host(1, diffs, rustfmt_check=True)
        self.assertTrue(h.is_formatting_failure(caught.exception))
        for args in ((1, b"error: expected item\n" + diffs), (1, diffs, b"error[E0001]: parse\n"),
                     (101, diffs), (1, b"no diff\n")):
            with self.assertRaises(ValueError) as caught:
                self.run_host(*args, rustfmt_check=True)
            self.assertFalse(h.is_formatting_failure(caught.exception), args)
        with self.assertRaises(ValueError) as caught:
            self.run_host(1, diffs)
        self.assertFalse(h.is_formatting_failure(caught.exception))

    def test_rust_gate_runs_rustfmt_check_alone_first_and_keeps_full_gate(self):
        calls = []

        def fake(repo, command, **kwargs):
            calls.append((command[-1], kwargs.get("rustfmt_check", False)))
            return "test result: ok. 6 passed"

        with patch.object(gates, "run_host_check", side_effect=fake), \
             patch.object(gates, "rust_toolchain", return_value=None):
            gates.verify(Path("/nonexistent"), Path("/nonexistent"), "TASK-009")
        self.assertEqual(calls[0], ("cargo fmt --all -- --check", True))
        self.assertTrue(calls[1][0].startswith("cargo fmt --all -- --check; cargo clippy"))
        self.assertFalse(calls[1][1])

    def test_pinned_toolchain_rejects_other_channels(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp)
            (repo / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.100.1"\n')
            with patch.object(gates, "rust_toolchain", return_value=(Path("/t/stable-x86_64"), Path("/r"))):
                with self.assertRaisesRegex(ValueError, "pinned"):
                    gates.pinned_toolchain(repo)
            tool = Path("/t/1.100.1-x86_64-unknown-linux-gnu")
            with patch.object(gates, "rust_toolchain", return_value=(tool, Path("/r"))):
                self.assertEqual(gates.pinned_toolchain(repo), (tool, Path("/r")))


class ReviewClassificationTest(unittest.TestCase):
    def test_classification(self):
        b, f = finding("BLOCKING", "bug"), finding("FOLLOW-UP", "later", "TASK-010")
        self.assertEqual(h.classify_review({"decision": "repair", "findings": [b, f]}), ("repair", [b], [f]))
        self.assertEqual(h.classify_review({"decision": "accept", "findings": [b]}), ("repair", [b], []))
        self.assertEqual(h.classify_review({"decision": "repair", "findings": [f]}), ("accept", [], [f]))
        self.assertEqual(h.classify_review({"decision": "accept", "findings": []}), ("accept", [], []))
        self.assertEqual(h.classify_review({"decision": "blocked", "findings": [f]}), ("blocked", [], [f]))
        for bad in ({"decision": "repair", "findings": []},
                    {"decision": "repair"},
                    {"decision": "accept", "findings": [{"class": "NIT", "summary": "x"}]},
                    {"decision": "accept", "findings": [{"class": ["BLOCKING"], "severity": "", "summary": "x",
                                                         "owner": ""}]},
                    {"decision": "accept", "findings": [{"class": "BLOCKING", "summary": "x"}]},
                    {"decision": "accept", "findings": [finding("BLOCKING", " ")]},
                    {"decision": "accept", "findings": "none"},
                    {"decision": "implemented", "findings": []}, []):
            with self.assertRaises(ValueError):
                h.classify_review(bad)

    def test_reviewer_prompt_includes_acceptance_ledger_and_rules(self):
        task = h.Task("TASK-009", (), "t", "TODO", "Sessions survive restart.")
        prompt = h.reviewer_prompt(task, "a" * 40, "passed", ["x.rs"], "| F1 | rename race | fixed |")
        for text in ("Sessions survive restart.", "| F1 | rename race | fixed |", "BLOCKING", "FOLLOW-UP",
                     "Return repair only when at least one finding is BLOCKING"):
            self.assertIn(text, prompt)
        self.assertNotIn("LEDGER", h.reviewer_prompt(task, "a" * 40, "passed", ["x.rs"]))
        self.assertIn("findings", h.REVIEW_SCHEMA["required"])
        self.assertEqual(set(h.FINDING["required"]), set(h.FINDING["properties"]))


ACCEPTANCE = """# TASK-001 acceptance
| ID | Situation |
|---|---|
| **A1** | Value becomes new. |
| **A2** | Other file is kept. |
"""


def based(kind, text, basis, owner=""):
    return {**finding(kind, text, owner), "basis": basis}


class AcceptanceBasisTest(unittest.TestCase):
    items = frozenset({"A1", "A2"})

    def test_valid_bases_keep_blocking(self):
        for basis in ("A1", "A1, A2", "A1; A2", "A1 and A2", "A2: fails", "A2 (fails)", "SECURITY",
                      "REGRESSION: rename worked on base", "REGRESSION - list showed 51 rows"):
            self.assertIsNone(h.basis_downgrade(based("BLOCKING", "x", basis), self.items), basis)

    def test_invalid_bases_downgrade(self):
        for basis in ("NONE", "", "invariant I4", "A3", "A1, A9", "A1; A9", "A1 A9", "REGRESSION",
                      "REGRESSION:  ", "REGRESSION: -", "REGRESSION: x", "a1"):
            self.assertIsNotNone(h.basis_downgrade(based("BLOCKING", "x", basis), self.items), basis)

    def test_apply_acceptance_downgrades_only_invalid_blocking(self):
        good, bad = based("BLOCKING", "real", "A1"), based("BLOCKING", "new race", "NONE")
        later = based("FOLLOW-UP", "ipc", "NONE", "TASK-010")
        review, downgrades = h.apply_acceptance({"decision": "repair", "findings": [good, bad, later]}, self.items)
        self.assertEqual([d[0] for d in downgrades], [bad])
        self.assertEqual(review["findings"][1]["class"], "FOLLOW-UP")
        self.assertEqual(review["findings"][1]["owner"], "BACKLOG")
        self.assertEqual(h.classify_review(review, h.FINDING_WITH_BASIS)[0], "repair")
        only_bad, _ = h.apply_acceptance({"decision": "repair", "findings": [bad, later]}, self.items)
        self.assertEqual(h.classify_review(only_bad, h.FINDING_WITH_BASIS), ("accept", [], only_bad["findings"]))

    def test_items_come_only_from_table_rows_outside_fences(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp)
            h.git(repo, "init", "-q")
            h.git(repo, "-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q",
                  "--allow-empty", "-m", "empty")
            base = h.head(repo)
            self.assertIsNone(h.acceptance_at(repo, "TASK-001", base))
            path = repo / h.ACCEPTANCE_DIR / "TASK-001.md"
            path.parent.mkdir(parents=True)

            def commit(data, mode=0o644):
                path.write_bytes(data)
                path.chmod(mode)
                h.git(repo, "add", "--", str(path.relative_to(repo)))
                h.git(repo, "-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "a")
                return h.head(repo)

            text = ACCEPTANCE + "```\n| A9 | example only |\n```\n"
            found = h.acceptance_at(repo, "TASK-001", commit(text.encode(), 0o755))
            self.assertEqual(found[2], frozenset({"A1", "A2"}))
            self.assertEqual(found[1], hashlib.sha256(text.encode()).hexdigest())
            with self.assertRaisesRegex(h.AcceptanceUnusable, "no A<n>"):
                h.acceptance_at(repo, "TASK-001", commit(b"- **A1** list item\n"))
            bad = b"| **A1** | \xff |\n"
            with self.assertRaisesRegex(h.AcceptanceUnusable, hashlib.sha256(bad).hexdigest()):
                h.acceptance_at(repo, "TASK-001", commit(bad))
            self.assertIn(hashlib.sha256(bad).hexdigest(), h.acceptance_note(repo, "TASK-001", h.head(repo)))
            with self.assertRaises(subprocess.CalledProcessError):
                h.acceptance_at(repo, "TASK-001", "0" * 40)
            self.assertIn("lookup failed", h.acceptance_note(repo, "TASK-001", "0" * 40))

    def test_basis_is_required_with_acceptance_and_rejected_without(self):
        with self.assertRaises(ValueError):
            h.classify_review({"decision": "accept", "findings": [finding("FOLLOW-UP")]}, h.FINDING_WITH_BASIS)
        with self.assertRaises(ValueError):
            h.classify_review({"decision": "accept", "findings": [based("FOLLOW-UP", "x", "NONE")]})
        self.assertEqual(set(h.FINDING_WITH_BASIS["required"]), set(h.FINDING_WITH_BASIS["properties"]))

    def test_prompt_includes_acceptance_verbatim(self):
        task = h.Task("TASK-001", (), "t", "TODO", "Value.")
        prompt = h.reviewer_prompt(task, "a" * 40, "passed", ["x"], None, ACCEPTANCE)
        self.assertIn(ACCEPTANCE, prompt)
        self.assertIn("basis", prompt)
        self.assertNotIn("an AGENTS.md or approved-plan invariant", prompt)
        self.assertNotIn("ACCEPTANCE", h.reviewer_prompt(task, "a" * 40, "passed", ["x"]))


class AcceptanceDriveTest(SupervisorFixture):
    def commit_acceptance(self, text=ACCEPTANCE):
        path = self.repo / h.ACCEPTANCE_DIR / "TASK-001.md"
        path.parent.mkdir(parents=True)
        path.write_text(text)
        h.git(self.repo, "add", "--", str(path.relative_to(self.repo)))
        h.git(self.repo, "commit", "-q", "-m", "acceptance")
        return hashlib.sha256(text.encode()).hexdigest()

    def test_downgraded_findings_accept_and_are_journaled_with_digest(self):
        digest = self.commit_acceptance()
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        seen = {}

        def provider(checkout, prompt, mode, schema, *_):
            seen["prompt"], seen["schema"] = prompt, json.loads(Path(schema).read_text())
            return {"decision": "repair", "summary": "races", "findings": [
                based("BLOCKING", "deeper race", "NONE"), based("BLOCKING", "unknown item", "A7"),
                based("BLOCKING", "vague regression", "REGRESSION")]}, {}

        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertIn(ACCEPTANCE, seen["prompt"])
        self.assertIn("basis", seen["schema"]["properties"]["findings"]["items"]["required"])
        events = self.events()
        self.assertTrue(any("attempt started" in e and f"sha256={digest}" in e for e in events))
        self.assertEqual(sum("downgraded BLOCKING -> FOLLOW-UP" in e and digest in e for e in events), 3)
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "DONE")

    def test_valid_basis_still_blocks(self):
        self.commit_acceptance()
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        provider = Mock(return_value=({"decision": "repair", "summary": "bad", "findings": [
            based("BLOCKING", "value wrong", "A1")]}, {}))
        self.assertEqual(self.run_drive(provider), "BLOCKED")
        self.assertIn("basis A1] value wrong", h.state(self.db, "TASK-001")["evidence"])

    def test_malformed_report_is_not_repaired_by_downgrade(self):
        self.commit_acceptance()
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        bad = {**based("BLOCKING", "race", "NONE"), "owner": None}
        provider = Mock(return_value=({"decision": "repair", "summary": "x", "findings": [bad]}, {}))
        self.assertEqual(self.run_drive(provider), "STOPPED")
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "REVIEW_WAIT")

    def test_git_failure_or_oversized_prompt_keeps_review_wait(self):
        self.commit_acceptance()
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        provider = Mock(return_value=({"decision": "accept", "summary": "ok", "findings": []}, {}))
        error = subprocess.CalledProcessError(128, ["git"])
        with patch.object(h, "acceptance_at", side_effect=error):
            self.assertEqual(self.run_drive(provider), "STOPPED")
        (self.state / "stop").unlink()
        with patch.object(h, "reviewer_prompt", return_value="x" * (h.PROMPT_LIMIT + 1)):
            self.assertEqual(self.run_drive(provider), "STOPPED")
        provider.assert_not_called()
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("REVIEW_WAIT", 1))
        (self.state / "stop").unlink()
        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertEqual(h.state(self.db, "TASK-001")["attempts"], 1)

    def test_resumed_review_applies_acceptance_without_charging_again(self):
        digest = self.commit_acceptance()
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        down = Mock(side_effect=ValueError("transport down"))
        self.assertEqual(self.run_drive(down), "STOPPED")
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "REVIEW_WAIT")
        (self.state / "stop").unlink()
        seen = {}

        def provider(checkout, prompt, mode, schema, *_):
            seen["prompt"], seen["schema"] = prompt, json.loads(Path(schema).read_text())
            return {"decision": "repair", "summary": "race", "findings": [based("BLOCKING", "race", "NONE")]}, {}

        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertIn(ACCEPTANCE, seen["prompt"])
        self.assertIn("basis", seen["schema"]["properties"]["findings"]["items"]["required"])
        self.assertTrue(any("downgraded" in e and digest in e for e in self.events()))
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("DONE", 1))

    def test_without_acceptance_file_schema_and_rules_unchanged(self):
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        seen = {}

        def provider(checkout, prompt, mode, schema, *_):
            seen["schema"] = json.loads(Path(schema).read_text())
            return {"decision": "repair", "summary": "bad", "findings": [finding("BLOCKING", "value wrong")]}, {}

        self.assertEqual(self.run_drive(provider), "BLOCKED")
        self.assertEqual(seen["schema"], h.REVIEW_SCHEMA)
        self.assertFalse(any("acceptance" in e for e in self.events()))

    def test_acceptance_without_items_keeps_candidate_in_review_wait(self):
        self.commit_acceptance("# empty\n")
        self.queue(self.make_patch("good", {"allowed/value.txt": "new\n"}))
        provider = Mock(return_value=({"decision": "accept", "summary": "ok", "findings": []}, {}))
        self.assertEqual(self.run_drive(provider), "STOPPED")
        provider.assert_not_called()
        self.assertEqual(h.state(self.db, "TASK-001")["status"], "REVIEW_WAIT")


class PlanAmendmentQTest(unittest.TestCase):
    def test_amended_plan_and_register_load(self):
        graph, digest = h.load_graph(Path(__file__).resolve().parents[2])
        plan = (Path(__file__).resolve().parents[2] / "docs/MASTER_PLAN.md").read_bytes()
        self.assertEqual(digest, hashlib.sha256(plan).hexdigest())
        self.assertEqual(graph["TASK-030"].deps, ("TASK-009",))
        self.assertIn("TASK-030", graph["TASK-024"].deps)
        self.assertEqual(graph["TASK-010"].deps, ("TASK-006", "TASK-009"))
        self.assertIn("Shutdown ordering", graph["TASK-009"].detail)

    def test_task_030_reuses_task_009_scope_and_rust_gates(self):
        self.assertEqual(h.task_scope("TASK-030"), h.task_scope("TASK-009"))
        self.assertIn(30, gates.RUST)
        self.assertNotIn(30, gates.FRONTEND)
        calls = []
        with patch.object(gates, "run_host_check", side_effect=lambda *a, **k: calls.append(a[1][-1])
                          or "test result: ok. 6 passed"), patch.object(gates, "rust_toolchain", return_value=None):
            self.assertIn("cargo fmt/clippy/test passed", gates.verify(Path("/x"), Path("/x"), "TASK-030"))
        self.assertTrue(any("cargo clippy" in c for c in calls))

    def test_worker_prompt_includes_acceptance_only_when_given(self):
        task = h.Task("TASK-030", (), "t", "TODO", "Shutdown.")
        plain = h.task_prompt(task, "a" * 40, ("crates/",), "")
        self.assertNotIn("ACCEPTANCE", plain)
        frozen = h.task_prompt(task, "a" * 40, ("crates/",), "", ACCEPTANCE)
        self.assertIn(ACCEPTANCE, frozen)
        self.assertEqual(frozen.replace(frozen[frozen.index("Frozen acceptance"):frozen.index("ACCEPTANCE>>> ") + 14], ""),
                         plain)


class WorkerAcceptanceDriveTest(SupervisorFixture):
    def test_edit_worker_receives_committed_acceptance(self):
        path = self.repo / h.ACCEPTANCE_DIR / "TASK-001.md"
        path.parent.mkdir(parents=True)
        path.write_text(ACCEPTANCE)
        h.git(self.repo, "add", "--", str(path.relative_to(self.repo)))
        h.git(self.repo, "commit", "-q", "-m", "acceptance")
        seen = {}

        def provider(checkout, prompt, mode, *_ , **__):
            if mode == "edit":
                seen["prompt"] = prompt
                (checkout / "allowed/value.txt").write_text("new\n")
                return {"decision": "implemented", "summary": "done"}, {}
            return {"decision": "accept", "summary": "ok", "findings": []}, {}

        self.assertEqual(self.run_drive(provider), "RELEASE READY")
        self.assertIn(ACCEPTANCE, seen["prompt"])

    def test_unusable_acceptance_blocks_worker_startup_without_charge(self):
        path = self.repo / h.ACCEPTANCE_DIR / "TASK-001.md"
        path.parent.mkdir(parents=True)
        path.write_text("# no items\n")
        h.git(self.repo, "add", "--", str(path.relative_to(self.repo)))
        h.git(self.repo, "commit", "-q", "-m", "acceptance")
        provider = Mock(side_effect=AssertionError("no worker without its frozen list"))
        self.run_drive(provider)
        provider.assert_not_called()
        row = h.state(self.db, "TASK-001")
        self.assertEqual((row["status"], row["attempts"]), ("BLOCKED", 0))
        self.assertIn("Acceptance file unusable", row["evidence"])


class WorkerToolchainTest(unittest.TestCase):
    def test_edit_sandbox_gets_read_only_toolchain_and_private_build_dirs(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(h.shutil, "which", return_value="/usr/bin/true"):
            repo = Path(temp) / "work"
            repo.mkdir()
            tool = Path(temp) / "toolchain"
            args = h.codex_args(repo, "edit", ("crates/",), toolchain={"tool": tool})
            joined = " ".join(args)
            fs = next(a for a in args if a.startswith("permissions.devdeck.filesystem="))
            self.assertIn(f'"{tool}"="read"', fs)
            self.assertIn(f'"{repo / "target"}"="write"', fs)
            self.assertIn(f'shell_environment_policy.set.PATH="{tool / "bin"}:/usr/bin"', joined)
            self.assertIn(f'shell_environment_policy.set.CARGO_HOME="{repo / "target/cargo-home"}"', joined)
            self.assertIn('shell_environment_policy.set.CARGO_NET_OFFLINE="true"', joined)
            self.assertIn("permissions.devdeck.network.enabled=false", joined)
            review = " ".join(h.codex_args(repo, "review", toolchain={"tool": tool}))
            self.assertNotIn(str(tool), review)
            self.assertNotIn("CARGO_HOME", review)
            self.assertIn('shell_environment_policy.set.PATH="/usr/bin"', review)

    def test_invoke_only_mounts_the_checkout_target_directory(self):
        with tempfile.TemporaryDirectory() as temp:
            cwd = Path(temp) / "run/attempt/work"
            (cwd / "target").mkdir(parents=True)
            (cwd / "other").mkdir()
            with self.assertRaisesRegex(ValueError, "build directory"):
                h.invoke(["true"], timeout=5, unit="devdeck-attempt-" + "d" * 32, cwd=cwd, scopes=(),
                         extra_writable=(cwd / "other",))

    def test_worker_toolchain_skips_non_rust_tasks_and_refuses_existing_target(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp)
            self.assertIsNone(gates.worker_toolchain(repo, "TASK-019"))
            (repo / "target").mkdir()
            with patch.object(gates, "pinned_toolchain", return_value=(repo, repo)):
                with self.assertRaisesRegex(ValueError, "target directory"):
                    gates.worker_toolchain(repo, "TASK-009")

    def test_attempt_passes_toolchain_and_cleans_target(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        state, repo = Path(temp.name) / "state", Path(temp.name) / "source"
        state.mkdir()
        repo.mkdir()
        h.git(repo, "init", "-q")
        (repo / "allowed").mkdir()
        (repo / "allowed/value.txt").write_text("old\n")
        h.git(repo, "add", "--", "allowed/value.txt")
        h.git(repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-q", "-m", "f")
        graph = {"TASK-001": h.Task("TASK-001", (), "first", "TODO", "")}
        db = h.open_journal(state / "journal.db")
        self.addCleanup(db.close)
        h.seed(db, graph)
        seen = {}

        def tools(checkout, key):
            (checkout / "target/tmp").mkdir(parents=True)
            return {"tool": Path("/opt/toolchain")}

        def provider(checkout, prompt, mode, *_, **kwargs):
            if mode == "edit":
                seen["toolchain"] = kwargs.get("toolchain")
                seen["prompt"] = prompt
                (checkout / "allowed/value.txt").write_text("new\n")
                return {"decision": "implemented", "summary": "done"}, {}
            self.assertFalse((checkout / "target").exists())
            return {"decision": "accept", "summary": "ok", "findings": []}, {}

        with patch.dict("os.environ", GIT_ENV):
            outcome = h.drive(repo, state, db, graph, lambda *_: "ok", scope=lambda _: ("allowed/",),
                              provider=provider, project=lambda *_: None, worker_tools=tools)
        self.assertEqual(outcome, "RELEASE READY")
        self.assertEqual(seen["toolchain"], {"tool": Path("/opt/toolchain")})
        self.assertIn("cargo fmt --all", seen["prompt"])
        self.assertFalse(any(state.glob("task-001-*/work/target")))
