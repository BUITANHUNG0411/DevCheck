#!/usr/bin/env python3
"""Run the offline TASK-018 behavior checks and require each named test to pass."""

from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
CHECKS = {
    "devdeck-core": (
        "ai_cli::tests::ai_cli_discovery_skips_denied_candidate_and_uses_later_path_entry",
        "ai_cli::tests::ai_cli_discovery_finds_path_and_user_installs_without_execution",
        "ai_cli::tests::ai_cli_pty_passes_native_auth_and_approval_through_without_persisting_io",
        "ai_cli::tests::ai_cli_app_close_retries_owned_scope_after_manager_recovers",
        "ai_cli::tests::ai_cli_app_close_waits_for_sigkill_scope_cleanup_past_three_seconds",
        "ai_cli::tests::ai_cli_stop_and_shutdown_collect_the_child_and_stop_its_scope",
        "tests::shutdown_commits_final_snapshot_after_three_second_shell_supervisor_timeout",
    ),
    "devdeck-terminal": (
        "pty::tests::ai_cli_delayed_first_probe_cannot_start_a_descendant",
        "pty::tests::ai_cli_keeps_scope_identity_when_child_exits_during_the_first_probe",
        "pty::tests::deferred_retry_cannot_signal_a_replacement_scope",
        "pty::tests::project_scope_tools_ignore_empty_and_relative_path_entries",
    ),
    "devdeck-desktop": (
        "ipc_tests::ai_cli_ipc_limits_launch_to_known_providers_and_the_main_window",
    ),
}

for package, tests in CHECKS.items():
    target = ["--bin", package] if package == "devdeck-desktop" else ["--lib"]
    for test in tests:
        result = subprocess.run(
            ["cargo", "test", "--offline", "--locked", "-p", package, *target, test, "--", "--exact"],
            cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True,
        )
        print(result.stdout, end="", flush=True)
        if f"test {test} ... ok" not in result.stdout.splitlines():
            raise SystemExit(f"Expected a passing test: {test}")

print("TASK-018 PASS")
