#!/usr/bin/env python3
"""Exercise the shipped headless runner offline with synthetic providers."""

from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
CASES = (
    "approved_snapshot_isolated_from_tree_and_host_network",
    "cancellation_reaps_session_detached_descendants",
    "soft_denial_is_durable_without_retry",
    "stream_rejects_malformed_truncated_and_oversized_events",
    "restart_interrupts_in_flight_metadata_and_requires_new_approval",
    "missing_runtime_containment_reports_unavailable_without_provider_launch",
    "snapshot_rejects_unsafe_paths",
    "proxy_denies_unapproved_authorities",
    "policy_denials_from_descendants_override_provider_success",
    "cancel_during_setup_reaps_namespace_before_recording",
    "cancel_during_teardown_forces_and_reaps_pid_namespace",
    "aggregate_stream_limit_rejects_individually_valid_lines",
    "private_prompt_and_sensitive_values_never_enter_argv_or_sqlite",
    "provider_cannot_read_parent_session_key",
    "provider_crash_has_no_core_dump",
    "provider_cannot_change_core_limit",
    "kernel_xattr_removal_denial_overrides_codex_success",
    "production_relay_reaches_synthetic_broker_upstream",
    "production_relay_surfaces_broker_policy_denial",
    "discarded_approval_cannot_launch_provider",
)

if __name__ == "__main__":
    result = subprocess.run(
        ["cargo", "test", "--offline", "--locked", "-p", "devdeck-core", "--lib",
         "headless::tests::", "--", "--format=pretty"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True, timeout=240, check=False,
    )
    print(result.stdout, end="")
    result.check_returncode()
    for case in CASES:
        if f"test headless::tests::headless_{case} ... ok" not in result.stdout:
            raise SystemExit(f"TASK-020 missing passing behavioral check: {case}")
    print("TASK-020 PASS")
