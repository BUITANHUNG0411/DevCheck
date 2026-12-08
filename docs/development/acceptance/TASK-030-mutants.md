# TASK-030 acceptance mutants

Each mutant is a deliberate one-line regression; the named test must fail when it is applied.

| Acceptance | Mutant | Test that kills it |
|---|---|---|
| A1 | Exclude `Failed` rows from the final batch, or skip the acknowledged save after supervisor thread creation fails. | `supervisor_spawn_failure_needs_the_final_shutdown_batch` |
| A2 | Run launch resolution in the caller future instead of an App-owned task. | `dropped_launch_resolves_and_later_shutdown_succeeds` |
| A3 | Skip the post-snapshot deadline check, collect the snapshot on the runtime worker, acquire an entry's snapshot lock while marking timeout degradation, skip publishing timeout degradation, or let an already-ready acknowledgement win at the deadline. | `writer_rechecks_the_deadline_after_collecting_a_snapshot`; `shutdown_deadline_expires_while_snapshot_collector_is_blocked` (runtime, lock, and degradation mutants); `shutdown_deadline_wins_when_late_commit_ack_is_already_ready` |
| A4 | Wait for pending launches before signalling active supervisors. | `shutdown_stops_running_terminal_while_another_launch_waits_on_sqlite` |
| A5 | Release the ownership file when App drops instead of when the actor and admitted supervisors exit. | `close_and_drop_reject_cancelled_launch_before_releasing_lease`; `dropped_app_keeps_ownership_until_its_pending_write_commits`; `lease_stays_held_while_admitted_supervisor_is_before_child_spawn` |
| A6 | Drop a deferred lifecycle slot after one failed retry. | `production_receive_preserves_fifo_before_deferred_lifecycle_update` |
| A6 | Always drain the FIFO before taking a deferred retry. | `deferred_exit_commits_under_continuous_renames_without_a_final_batch` |
| A6 (809) | Treat a full-queue transition during a deferred write like one already covered by its snapshot, so the old acknowledgement releases the slot. | `exit_deferred_during_running_write_is_retried_after_acknowledgement` |
| A7 | Return a scope cleanup error before storing the collected child exit status, or return `true` from the supervisor's `ChildNotCollected` match arm. | `scope_cleanup_failure_preserves_collected_exit_code_and_fails_shutdown`; `child_collection_failure_with_successful_scope_cleanup_fails_shutdown` |
| A8 (812) | Add a direct `libc::kill` call on the saved numeric PID in `crates/terminal-engine/tests/scope.rs`. | `cleanup_fixture_never_signals_a_numeric_pid` |
| A8 | Add a numeric-PID signal via `libc::kill` (with or without whitespace before `(`) or the `kill` executable (bare or absolute path, such as `/usr/bin/kill`) in the app-core cleanup fixtures. | `terminal_cleanup_fixtures_do_not_signal_numeric_pids` |
| A9 | Allow the final batch or a deadline to supersede an acknowledged rename. | `acknowledged_rename_of_a_rejected_launch_survives_the_final_batch`; `in_flight_rename_is_acknowledged_after_shutdown_deadline` |
| REGRESSION | Return `Empty` after the channel is closed and drained, or omit a prefetched request from the count. | `lifecycle_queue_try_recv_reports_disconnected_when_closed_and_drained`; `lifecycle_queue_len_counts_prefetched_update` |
| REGRESSION (811, BL-009) | Omit the scope-cleanup diagnostic from the transition that queues the collected exit. | `scope_cleanup_error_survives_actor_drain_without_a_final_batch` |
| REGRESSION (810) | Use `is_closed()` to report end of stream while a send permit is outstanding. | `lifecycle_queue_drains_outstanding_send_permit_after_close` |
