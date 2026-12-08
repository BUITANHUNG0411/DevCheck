#!/usr/bin/env python3
"""Verify the TASK-019 Codex-only fallback without launching a provider."""

from contextlib import closing
from pathlib import Path
import sys
from unittest.mock import Mock, patch


ROOT = Path(__file__).resolve().parents[2]


def verify_fallback():
    sys.path.insert(0, str(ROOT))
    from tools.devdeck_harness import coordinator

    task = coordinator.Task("TASK-019", (), "Synthetic fallback dispatch", "TODO", "")
    graph = {task.id: task}
    check = Mock(side_effect=AssertionError("The offline dispatch check cannot run a worker gate"))

    def intercept_attempt(root, directory, db, selected, verify, scopes, provider):
        if (selected != task or provider is not coordinator.dispatch
                or coordinator.ROLE_ALLOWLIST != {"edit": ("codex",), "review": ("codex",)}):
            raise AssertionError("The development scheduler did not dispatch the task to Codex")
        coordinator.transition(db, selected.id, "DONE", "Synthetic dispatch observed")

    with closing(coordinator.open_journal(":memory:")) as db:
        coordinator.seed(db, graph)
        with patch.object(coordinator, "attempt_task", side_effect=intercept_attempt) as attempt:
            outcome = coordinator.drive(ROOT, ROOT, db, graph, check, project=lambda *_: None)
        if outcome != "RELEASE READY" or attempt.call_count != 1:
            raise AssertionError("Expected one completed synthetic dispatch")


if __name__ == "__main__":
    verify_fallback()
    print("TASK-019 PASS")
