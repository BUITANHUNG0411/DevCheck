"""Offline regressions for the TASK-027 clean install, upgrade and removal verifier."""

from pathlib import Path
import runpy
import tempfile
import unittest
from unittest import mock


HERE = Path(__file__).resolve().parent
VERIFIER = HERE / "task-027-clean.py"
CONTAINERFILE = HERE / "containers/clean-fedora45.Containerfile"


def load():
    return runpy.run_path(str(VERIFIER), run_name="task027")


class ContainerfileTests(unittest.TestCase):
    def test_base_is_fedora_45_and_has_systemd_user_manager_pam(self):
        lines = [line.strip() for line in CONTAINERFILE.read_text().splitlines()
                 if line.strip() and not line.lstrip().startswith("#")]
        self.assertEqual(lines[0], "FROM registry.fedoraproject.org/fedora:45")
        text = "\n".join(lines)
        for package in ("systemd-pam", "WebKitWebDriver", "xorg-x11-server-Xvfb", "sqlite"):
            self.assertIn(package, text)
        self.assertNotIn("sudo", text)


class FakeRecorder:
    """Stands in for the container Recorder: same working/step interface, no /out writes."""

    def __init__(self):
        self.working = None
        self.steps = []

    def step(self, item, status, evidence):
        self.steps.append({"item": item, "status": status, "evidence": evidence})


class PhaseFailureTests(unittest.TestCase):
    def test_escaped_exception_is_a_fail_record_naming_the_working_item(self):
        module = load()

        def body(rec):
            rec.working = "A3"
            raise ValueError("user data directory changed by removal")

        rec = FakeRecorder()
        self.assertEqual(module["run_phase_body"](rec, body), 1)
        self.assertEqual(rec.steps, [{"item": "A3", "status": "FAIL",
                                      "evidence": "user data directory changed by removal"}])

    def test_subprocess_and_step_errors_are_recorded_not_lost(self):
        module = load()
        for error in (module["StepFailed"]("dnf install rc=1: boom"), OSError("no such file")):
            def body(rec, error=error):
                rec.working = "A2-upgrade"
                raise error

            rec = FakeRecorder()
            self.assertEqual(module["run_phase_body"](rec, body), 1)
            self.assertEqual(rec.steps[-1]["item"], "A2-upgrade")
            self.assertEqual(rec.steps[-1]["status"], "FAIL")
            self.assertEqual(rec.steps[-1]["evidence"], str(error))

    def test_failure_before_any_item_is_named_fail_not_dropped(self):
        step = load()["failure_step"](None, ValueError("early"))
        self.assertEqual(step, {"item": "FAIL", "status": "FAIL", "evidence": "early"})

    def test_blocked_and_success_exit_codes_are_unchanged(self):
        module = load()

        def blocked(rec):
            raise module["Blocked"]("no user manager")

        rec = FakeRecorder()
        self.assertEqual(module["run_phase_body"](rec, blocked), 3)
        self.assertEqual(rec.steps, [{"item": "BLOCKED", "status": "BLOCKED", "evidence": "no user manager"}])
        self.assertEqual(module["run_phase_body"](FakeRecorder(), lambda rec: None), 0)

    def test_fail_record_for_an_item_fails_that_item_in_the_summary(self):
        summarize = load()["summarize"]
        steps = [{"item": "A2-seed", "status": "FAIL", "evidence": "seed"}]
        self.assertEqual(summarize(steps)["A2"], "FAIL")
        self.assertEqual(summarize(steps)["A3"], "NOT RUN")


class GateTests(unittest.TestCase):
    ALL_PASS = {item: "PASS" for item in ("A1", "A2", "A3", "A4", "A5", "A6")}

    def test_all_pass_and_zero_exit_codes_is_the_only_accepted_run(self):
        gate = load()["gate_failures"]
        self.assertEqual(gate({"upgrade": 0, "clean": 0}, self.ALL_PASS, []), [])

    def test_nonzero_container_exit_is_never_accepted(self):
        gate = load()["gate_failures"]
        self.assertTrue(gate({"upgrade": 1, "clean": 0}, self.ALL_PASS, []))
        self.assertTrue(gate({"upgrade": 0, "clean": 3}, self.ALL_PASS, []))

    def test_not_run_or_blocked_item_is_never_accepted(self):
        gate = load()["gate_failures"]
        for status in ("NOT RUN", "BLOCKED", "FAIL"):
            verdict = dict(self.ALL_PASS, A3=status)
            reasons = gate({"upgrade": 0, "clean": 0}, verdict, [])
            self.assertEqual(reasons, [f"A3 is {status}"])

    def test_fail_step_is_never_accepted_even_when_items_pass(self):
        gate = load()["gate_failures"]
        steps = [{"item": "prev-quit", "status": "FAIL", "evidence": "x"}]
        self.assertEqual(gate({"upgrade": 0, "clean": 0}, self.ALL_PASS, steps), ["step prev-quit is FAIL"])


class VerifierTests(unittest.TestCase):
    def test_max_migration_matches_repository_migrations(self):
        module = load()
        names = [path.name for path in (module["ROOT"] / "crates/persistence/migrations").glob("*.sql")]
        self.assertEqual(module["max_migration"](), max(int(name.split("_", 1)[0]) for name in names))

    def test_no_item_is_pass_without_a_pass_record_for_every_required_step(self):
        summarize = load()["summarize"]
        self.assertEqual(summarize([]), {item: "NOT RUN" for item in ("A1", "A2", "A3", "A4", "A5", "A6")})
        partial = [{"item": "A1", "status": "PASS", "evidence": "x"}]
        self.assertEqual(summarize(partial)["A1"], "PASS")
        self.assertEqual(summarize(partial)["A4"], "NOT RUN")

    def test_duplicate_pass_cannot_stand_in_for_a_missing_step(self):
        module = load()
        summarize = module["summarize"]
        required = module["REQUIRED"]
        first, second = required["A4"]
        self.assertNotEqual(first, second)
        steps = [{"item": first, "status": "PASS", "evidence": ""},
                 {"item": first, "status": "PASS", "evidence": ""}]
        self.assertEqual(summarize(steps)["A4"], "NOT RUN")

    def test_duplicate_records_for_one_step_are_not_pass(self):
        module = load()
        summarize = module["summarize"]
        required = module["REQUIRED"]
        steps = []
        for step_id in required["A4"]:
            steps.append({"item": step_id, "status": "PASS", "evidence": ""})
            steps.append({"item": step_id, "status": "PASS", "evidence": ""})
        self.assertEqual(summarize(steps)["A4"], "NOT RUN")

    def test_a_failed_step_fails_its_item_and_never_passes(self):
        summarize = load()["summarize"]
        steps = [{"item": "A4-upgrade", "status": "PASS", "evidence": ""},
                 {"item": "A4-clean", "status": "FAIL", "evidence": "scope left"}]
        self.assertEqual(summarize(steps)["A4"], "FAIL")

    def test_blocked_prerequisite_blocks_items_without_a_pass(self):
        summarize = load()["summarize"]
        steps = [{"item": "A1", "status": "PASS", "evidence": ""},
                 {"item": "BLOCKED", "status": "BLOCKED", "evidence": "no user manager"}]
        verdict = summarize(steps)
        self.assertEqual(verdict["A1"], "PASS")
        self.assertEqual(verdict["A3"], "BLOCKED")
        self.assertNotIn("PASS", [verdict[item] for item in ("A2", "A3", "A4", "A5")])

    def test_removed_pass_record_is_not_pass(self):
        summarize = load()["summarize"]
        steps = [{"item": "A3", "status": "PASS", "evidence": ""}]
        self.assertEqual(summarize(steps)["A3"], "PASS")
        self.assertEqual(summarize([])["A3"], "NOT RUN")

    def test_install_commands_never_disable_repository_signature_checks(self):
        text = VERIFIER.read_text()
        self.assertNotIn("--nogpgcheck", text)
        for line in text.splitlines():
            if '"dnf"' in line and ("install" in line or "upgrade" in line) and "/stage/" in line:
                self.assertIn("--setopt=localpkg_gpgcheck=0", line)

    def test_verify_exits_nonzero_when_any_reason_fails(self):
        verify = load()["verify"]
        with tempfile.TemporaryDirectory(prefix="devdeck-task-027-test-") as directory:
            base = Path(directory)
            state = base / "state"
            stage = base / "stage"
            out = base / "out"
            out.mkdir()
            manifest = {}
            roles = {"previous": {"sha256": "a"}, "current": {"sha256": "b"}}
            patched = {"host_stage": lambda run: (manifest, roles, stage, out),
                       "run_phase": lambda *args, **kwargs: 0,
                       "STATE": state}
            with mock.patch.dict(verify.__globals__, patched):
                with mock.patch.dict(verify.__globals__, {"write_results": lambda *args: ({"A1": "FAIL"}, ["A1 is FAIL"])}):
                    with self.assertRaises(SystemExit) as raised:
                        verify()
                self.assertIn("A1 is FAIL", str(raised.exception))
                with mock.patch.dict(verify.__globals__, {"write_results": lambda *args: ({"A1": "PASS"}, [])}):
                    verify()


class QuitTests(unittest.TestCase):
    """quit_app closes the window and waits for exit before the WebDriver session is deleted."""

    class Driver:
        def __init__(self, calls):
            self.calls = calls

        def close(self):
            self.calls.append("drv.close")

    def run_quit(self, stat_sequence):
        module = load()
        quit_app = module["quit_app"]
        calls = []
        stats = iter(stat_sequence)
        patched = {
            "devdeck_processes": lambda: ["42"],
            "x11_request_close": lambda pid: calls.append(("x11", pid)) or 1,
            "proc_stat": lambda pid: next(stats),
            "time": mock.Mock(monotonic=lambda: 0.0, sleep=lambda seconds: None),
        }
        with mock.patch.dict(quit_app.__globals__, patched):
            return quit_app(self.Driver(calls)), calls

    def test_window_close_happens_before_the_session_is_deleted(self):
        status, calls = self.run_quit([("S", 0), None])
        self.assertEqual(calls, [("x11", 42), "drv.close"])
        self.assertIsNone(status)

    def test_normal_zombie_exit_is_accepted_and_closes_the_session_after_it(self):
        status, calls = self.run_quit([("Z", 0)])
        self.assertEqual(status, 0)
        self.assertEqual(calls, [("x11", 42), "drv.close"])

    def test_non_normal_exit_status_fails_the_quit(self):
        module = load()
        calls = []
        patched = {
            "devdeck_processes": lambda: ["42"],
            "x11_request_close": lambda pid: calls.append(("x11", pid)) or 1,
            "proc_stat": lambda pid: ("Z", 9),
            "time": mock.Mock(monotonic=lambda: 0.0, sleep=lambda seconds: None),
        }
        with mock.patch.dict(module["quit_app"].__globals__, patched):
            with self.assertRaises(module["StepFailed"]) as raised:
                module["quit_app"](self.Driver(calls))
        self.assertIn("wait status 9", str(raised.exception))
        self.assertEqual(calls, [("x11", 42), "drv.close"])

    def test_stat_parser_reads_exit_status_field(self):
        text ="42 (devdeck-desktop) Z " + " ".join(["0"] * 48 + ["256"])
        self.assertEqual(load()["parse_stat"](text), ("Z", 256))


if __name__ == "__main__":
    unittest.main()
