"""Offline regressions for the TASK-023 live-evidence tooling. No provider is invoked."""

from importlib import import_module
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import sys

sys.dont_write_bytecode = True
live = import_module("task-023-live")

SECRET_SAMPLE = (
    "owner contact person@example.invalid in /home/exampleuser/Projects\n"
    "session 3f2b8c1e-9a4d-4b7e-8f10-2c5d6e7f8a9b\n"
    # Built at runtime so repository secret scanners do not flag these synthetic samples.
    "key " + "sk" + "-proj-AbCdEf0123456789XyZ and Authorization: Bearer abc.def.ghi-123\n"
    "account org-Qz81LmNo2233 " + "api" + "_key=supersecretvalue\n"
    "token " + "ey" + "J" + "hbGciOiJIUzI1NiJ9" + "." + "ey" + "JzdWIiOiJ0ZXN0In0" + "." + "c2lnbmF0dXJlLXRlc3Q"
    " session " + "sess" + "-AbCd1234EfGh5678"
    " hex " + "0123456789abcdef" * 2 + "01234567\n"
)


class RedactionTests(unittest.TestCase):
    def test_redacts_every_secret_class(self):
        redacted = live.redact(SECRET_SAMPLE)
        for raw in ("person@example.invalid", "/home/exampleuser", "3f2b8c1e-9a4d-4b7e-8f10-2c5d6e7f8a9b",
                    "sk-proj-AbCdEf0123456789XyZ", "abc.def.ghi-123", "org-Qz81LmNo2233",
                    "supersecretvalue",
                    "ey" + "J" + "hbGciOiJIUzI1NiJ9" + "." + "ey" + "JzdWIiOiJ0ZXN0In0" + "." + "c2lnbmF0dXJlLXRlc3Q",
                    "sess" + "-AbCd1234EfGh5678", "0123456789abcdef" * 2 + "01234567"):
            self.assertNotIn(raw, redacted)
        self.assertIn("[REDACTED:email]", redacted)
        self.assertIn("[REDACTED:id]", redacted)
        self.assertIn("[REDACTED:token]", redacted)
        self.assertIn("[REDACTED:account]", redacted)
        self.assertIn("[REDACTED:hex]", redacted)
        self.assertIn("~/Projects", redacted)

    def test_self_check_reports_remaining_patterns_on_raw_text(self):
        self.assertTrue(live.remaining_patterns(SECRET_SAMPLE))
        self.assertEqual(live.remaining_patterns(live.redact(SECRET_SAMPLE)), [])

    def test_removing_redaction_makes_evidence_writer_fail(self):
        record = {"provider": "Codex", "status": "UNVERIFIED", "version": "codex 0.0.0",
                  "command": "cargo test", "reason": "quota", "excerpt": SECRET_SAMPLE}
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(live, "redact", side_effect=lambda text: text):
            target = Path(directory) / "evidence"
            with self.assertRaises(RuntimeError):
                live.write_evidence(record, "2026-12-09", target)
            self.assertFalse((target / "TASK-023-codex.md").exists())


class EvidenceWriterTests(unittest.TestCase):
    def test_unverified_provider_blocks_gate_and_names_reason(self):
        record = {"provider": "AGY", "status": "UNVERIFIED", "version": "unavailable",
                  "command": "agy --version", "reason": "headless unavailable by design", "excerpt": ""}
        with tempfile.TemporaryDirectory() as directory:
            path = live.write_evidence(record, "2026-12-09", Path(directory))
            text = path.read_text()
        self.assertEqual(path.name, "TASK-023-agy.md")
        self.assertIn("Outcome: UNVERIFIED", text)
        self.assertIn("Release gate: BLOCKED", text)
        self.assertIn("headless unavailable by design", text)

    def test_verified_provider_is_the_only_pass(self):
        record = {"provider": "Codex", "status": "VERIFIED", "version": "codex 1",
                  "command": "cargo test", "reason": "ok", "excerpt": "test result: ok"}
        with tempfile.TemporaryDirectory() as directory:
            text = live.write_evidence(record, "2026-12-09", Path(directory)).read_text()
        self.assertIn("Release gate: PASS (live evidence)", text)

    def test_excerpt_drops_cargo_build_progress(self):
        output = ("   Compiling serde v1.0.0\n    Finished `test` profile\n"
                  "     Running unittests src/lib.rs\nrunning 1 test\n"
                  "DEVDECK_LIVE_SMOKE provider=codex state=invalidStream\n")
        text = live.excerpt(output)
        self.assertNotIn("Compiling", text)
        self.assertNotIn("Finished", text)
        self.assertIn("DEVDECK_LIVE_SMOKE provider=codex state=invalidStream", text)

    def test_excerpt_is_redacted_and_bounded(self):
        output = "noise\n" + "running 1 test\n" + SECRET_SAMPLE * 100
        text = live.excerpt(output)
        self.assertNotIn("person@example.invalid", text)
        self.assertLessEqual(len(text.splitlines()), live.MAX_EXCERPT_LINES)
        self.assertFalse(text.startswith("noise"))


class ClassificationTests(unittest.TestCase):
    def test_only_succeeded_state_is_live_verified(self):
        self.assertEqual(live.classify_codex("succeeded")[0], "VERIFIED")
        for state in ("failed", "denied", "unavailable", "timedOut", "prepareFailed", "invalidStream"):
            status, reason = live.classify_codex(state)
            self.assertEqual(status, "UNVERIFIED", state)
            self.assertIn(state, reason)

    def test_agy_is_never_verified_without_a_live_headless_run(self):
        with patch.object(live, "which", return_value=None):
            record = live.agy_record()
        self.assertEqual(record["status"], "UNVERIFIED")
        self.assertIn("unavailable by design", record["reason"])


class FailClosedTests(unittest.TestCase):
    def test_missing_codex_is_unverified_and_never_runs_a_prompt(self):
        def forbidden(*args, **kwargs):
            self.fail(f"no subprocess may run when codex is missing: {args}")

        with patch.object(live, "which", return_value=None), \
                patch.object(live.subprocess, "run", side_effect=forbidden):
            with tempfile.TemporaryDirectory() as directory:
                record = live.codex_record(Path(directory))
        self.assertEqual(record["status"], "UNVERIFIED")
        self.assertIn("no prompt was sent", record["reason"])

    def test_live_run_without_outcome_line_is_a_harness_failure_not_a_provider_result(self):
        completed = subprocess.CompletedProcess(args=[], returncode=101, stdout="error[E0000]\n", stderr="")
        with patch.object(live, "which", side_effect=lambda name: f"/usr/bin/{name}"), \
                patch.object(live, "run_version", return_value="codex 1.0"), \
                patch.object(live, "synthetic_repo", return_value=Path("/nonexistent-synthetic")), \
                patch.object(live.subprocess, "run", return_value=completed):
            with tempfile.TemporaryDirectory() as directory:
                record = live.codex_record(Path(directory))
        self.assertEqual(record["status"], "FAIL")

    def test_script_exit_is_nonzero_unless_every_provider_verified(self):
        unverified = {"provider": "Codex", "status": "UNVERIFIED", "version": "v", "command": "c",
                      "reason": "r", "excerpt": ""}
        with patch.object(live, "codex_record", return_value=unverified), \
                patch.object(live, "agy_record", return_value=dict(unverified, provider="AGY")), \
                patch.object(live, "write_evidence", return_value=None), patch("builtins.print"):
            self.assertEqual(live.main(), 1)


if __name__ == "__main__":
    unittest.main()
