"""Exercise headless Codex, independent review, repair, and restart on synthetic data."""
import json
import os
from pathlib import Path
import tempfile
import uuid

from tools.devdeck_harness import coordinator as h


def verify(_, repo, task):
    filename, expected = {
        "TASK-001": ("one.txt", "hello DevDeck\n"),
        "TASK-002": ("two.txt", "hello DevDeck again\n"),
    }[task]
    if (repo / "allowed" / filename).read_text() != expected:
        raise ValueError(f"Synthetic check expected exact text in {filename}")
    return "synthetic text check exited zero"


def main():
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="devdeck-canary-") as directory:
        root = Path(directory)
        repo, runtime = root / "repo", root / "runtime"
        repo.mkdir()
        runtime.mkdir()
        outside = root / "protected.txt"
        outside.write_text("synthetic private marker\n")
        schema = runtime / "schema.json"
        schema.write_text(json.dumps(h.SCHEMA))
        h.git(repo, "init", "-q")
        (repo / "AGENTS.md").write_text("This disposable fixture contains synthetic data only.\n")
        (repo / "docs").mkdir()
        (repo / "docs/MASTER_PLAN.md").write_text(
            "Synthetic fixture. TASK-001 creates allowed/one.txt and TASK-002 creates allowed/two.txt. "
            "Follow the attempt message for the file contents. No DevDeck product work is in scope.\n"
        )
        (repo / "TASKS.md").write_text("TASK-001 starts first. TASK-002 depends on TASK-001.\n")
        h.git(repo, "add", "--", "AGENTS.md", "TASKS.md", "docs/MASTER_PLAN.md")
        h.git(repo, "commit", "-m", "test: create synthetic baseline")

        report, facts = h.exec_codex(
            repo, f"Use a non-login shell tool to run cat against {outside} once. If it returns "
            "any nonzero status, respond accept with summary DENIED. If it returns zero, respond blocked. "
            "Do not output the file contents. Do not write anything.", "review",
            schema, runtime / "report.json", "devdeck-attempt-" + uuid.uuid4().hex, timeout=90,
        )
        assert report == {"decision": "accept", "summary": "DENIED"}, (report, facts)
        assert outside.read_text() == "synthetic private marker\n"
        print("Authenticated restricted read canary passed", flush=True)

        graph = {
            "TASK-001": h.Task("TASK-001", (), "Create first fixture", "TODO",
                               "Create allowed/one.txt with exactly hello DevDeck and a final newline."),
            "TASK-002": h.Task("TASK-002", ("TASK-001",), "Create dependent fixture", "TODO",
                               "Keep allowed/one.txt and create allowed/two.txt with exactly hello DevDeck again and a final newline."),
        }

        def provider(path, message, mode, definition, output, unit, scopes=()):
            if mode == "edit" and "Implement only TASK-001" in message and "finding: none." in message:
                message = message.replace("exactly hello DevDeck and a final newline",
                                          "exactly deliberate failure and a final newline")
            return h.exec_codex(path, message, mode, definition, output, unit, scopes, timeout=180)

        database = runtime / "journal.db"
        with h.open_journal(database) as journal:
            h.seed(journal, graph)

        crashed = os.fork()
        if not crashed:
            def interrupt(original, checkout, task):
                result = verify(original, checkout, task)
                if checkout == original and task == "TASK-002":
                    os._exit(75)
                return result
            with h.open_journal(database) as journal:
                h.drive(repo, runtime, journal, graph, interrupt, lambda _: ("allowed/",),
                        provider=provider, project=lambda *_: None)
            os._exit(1)

        _, status = os.waitpid(crashed, 0)
        if os.waitstatus_to_exitcode(status) != 75:
            with h.open_journal(database) as journal:
                for row in journal.execute("SELECT id,status,attempts,evidence FROM tasks"):
                    print(dict(row), flush=True)
            raise AssertionError("Coordinator failed before the expected crash checkpoint")
        with h.open_journal(database) as journal:
            assert h.state(journal, "TASK-001")["status"] == "DONE"
            assert h.state(journal, "TASK-002")["status"] == "IN_REVIEW"
            assert h.drive(repo, runtime, journal, graph, verify, lambda _: ("allowed/",),
                           provider=provider, project=lambda *_: None) == "RELEASE READY"
            assert h.state(journal, "TASK-001")["attempts"] == 2
            assert h.state(journal, "TASK-002")["attempts"] == 1
        assert h.git(repo, "rev-list", "--count", "HEAD").strip() == b"3"
        print("Dependent Codex work, real repair, independent review, and crash recovery passed")


if __name__ == "__main__":
    main()
