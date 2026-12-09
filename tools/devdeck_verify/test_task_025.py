"""Offline tests for tools/devdeck_verify/task-025-deps.py (TASK-025 A3)."""

import sys
import unittest
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
deps = import_module("task-025-deps")


class DependencyListTests(unittest.TestCase):
    METADATA = {
        "workspace_members": ["ws 0.1.0"],
        "packages": [
            {"id": "ws 0.1.0", "name": "devdeck-core", "version": "0.1.0", "license": None},
            {"id": "b", "name": "zeta", "version": "1.0.0", "license": "MIT"},
            {"id": "a", "name": "alpha", "version": "2.0.0", "license": None},
        ],
    }
    LOCK = {"packages": {
        "": {"name": "devdeck"},
        "node_modules/react": {"version": "19.0.0", "license": "MIT"},
        "node_modules/vite": {"version": "6.0.0", "license": "MIT", "dev": True},
        "node_modules/odd": {"version": "1.0.0"},
    }}

    def test_workspace_members_are_excluded_and_crates_sorted(self):
        self.assertEqual(deps.rust_packages(self.METADATA),
                         [("alpha", "2.0.0", ""), ("zeta", "1.0.0", "MIT")])

    def test_npm_root_skipped_and_use_recorded(self):
        rows = deps.npm_packages(self.LOCK)
        self.assertEqual([row[0] for row in rows], ["odd", "react", "vite"])
        self.assertIn(("vite", "6.0.0", "MIT", "dev"), rows)

    def test_missing_licences_are_visible_in_the_list(self):
        text = deps.render(deps.rust_packages(self.METADATA), deps.npm_packages(self.LOCK))
        self.assertIn("| alpha | 2.0.0 | MISSING |", text)
        self.assertIn("| odd | 1.0.0 | MISSING | runtime |", text)
        self.assertIn("## Rust crates (2)", text)


if __name__ == "__main__":
    unittest.main()
