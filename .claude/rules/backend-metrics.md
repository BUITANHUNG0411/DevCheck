---
paths:
  - "crates/app-core/src/metrics/**"
  - "crates/app-core/src/git.rs"
  - "crates/persistence/src/machine.rs"
  - "crates/persistence/migrations/0011_*"
  - "apps/desktop/src-tauri/src/main.rs"
---

# Backend: machine metrics and new dashboard commands

Contract: `docs/frontend/ARCHITECTURE.md` §5–§6. The general Rust rules (`rust.md`) and persistence rules (`persistence.md`) also apply.

## Honest values

Every measurement is `Option<T>`. If the platform or sensor can't give it, return `None`. Never return 0, a default, or a value from a different sensor.

```rust
// Do
let cpu_temp_c = components.iter().find(|c| is_cpu_label(c.label())).and_then(|c| c.temperature());
// Don't
let cpu_temp_c = components.iter().map(|c| c.temperature().unwrap_or(0.0)).fold(0.0, f32::max);
```

## Cross-platform and generic

- No OS-specific names in types, field names, error strings or events (`cpu_temp_c`, not a vendor/driver name). Platform code goes behind a trait (`Sampler`, `BatteryReader`) with an "unknown" implementation as the fallback.
- Never require root, `sudo`, setuid helpers or writing system files. Read-only access to user-readable sources only.
- New crates: only `sysinfo` is approved. The battery crate is still pending (OPEN_QUESTIONS Q1). Any other new crate needs the owner.

## Threads, locks, bounds

- `sysinfo` calls block, so they run on the dedicated sampler thread and never on a Tokio worker.
- Shared state is `Arc<Mutex<…>>`. Commands copy data out and release the lock. Never hold a lock across `.await`.

```rust
// Do
let snapshot = { let h = self.history.lock().map_err(poisoned)?; h.query(range) };
// Don't
let h = self.history.lock().unwrap(); some_async().await; h.query(range)
```

- Buffers are fixed-capacity rings (720 raw, 1440 minute). No unbounded `Vec` growth, and responses have ≤ 120 points.
- Shutdown: a stop flag + join with a bounded wait. A test proves it.

## Command boundaries

- Validate inputs at the command boundary: `range` is an enum (unknown → typed error), and `limit` is clamped to `1..=20`. Never panic on input. No `unwrap()`/`expect()` on runtime data.
- Git: reuse `run_git`, the timeouts and output limits. Pass arguments as a vector with no shell, no pager and no hooks. Repository content is untrusted: sanitise and bound every string you return.
- Event payloads are the same struct as the command result. Don't put paths, device names or usernames in payloads.

## Persistence (disk writes)

- Only migration `0011_machine_disk_writes.sql` is allowed. Never edit earlier migrations. Use bound parameters, and do the upsert and prune in one transaction. Test both a fresh DB and an upgrade from 0010.
- Store only `day`, `bytes` and `updated_at`. No device identifiers.

## Tests

- Use `FakeSampler` and an injected clock for all logic tests. Tests that read the real machine are `#[ignore]` and are run manually in the report.
- Serialisation is tested against exact JSON strings, so the TS side can copy them.
