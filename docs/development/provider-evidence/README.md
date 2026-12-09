# Provider evidence

This directory holds live provider smoke evidence for TASK-023. It is kept apart
from the other kinds of evidence, which do not count as live proof:

- **Live evidence** (this directory): a run through a provider's real account on
  the host, with synthetic data and a disposable snapshot. Generated files are written only by
  `tools/devdeck_verify/task-023-live.py`, which the supervisor runs on the host.
- **Development-delegation evidence**: reports from coding or review workers
  (Codex, Haiku, Opus) about candidate diffs. It shows how work was produced, not
  how a provider behaves live.
- **Fixture evidence**: results from fake provider binaries and the headless test
  fixtures. A fixture result is never presented as live evidence.

## Outcomes

Each provider has one file, `TASK-023-<provider>.md`, with the date, the provider
version, the exact command, the outcome, the reason and a redacted excerpt.

- `VERIFIED`: the shipped runtime completed a live headless attempt for the
  provider. Only this status opens its release gate.
- `UNVERIFIED`: the provider could not be verified. Reasons include unavailable,
  unauthenticated, quota exhausted, or a headless path that does not exist by
  design. The provider's release gate stays **BLOCKED**.
- `FAIL`: the harness produced no outcome, which points to a build or harness
  problem rather than a provider result.

A provider that is `UNVERIFIED` keeps its release gate blocked, whatever the
fixture tests show. An attempt that ends in `failed` without a confirmed cause is
recorded as `UNVERIFIED` as well, because the shipped runtime does not expose the
provider's error text.

## Running

On the Fedora host, as the supervisor, from the repository root:

```sh
python3 -I tools/devdeck_verify/task-023-live.py
```

The script exits 0 only when every provider is `VERIFIED`. It writes both files
even when a provider is unverified. It never sends a prompt through the provider
CLIs directly, and it runs `--version` only.

## Redaction

Each file is passed through the redaction patterns in `task-023-live.py` before it
is written. The patterns cover e-mail addresses, bearer and key-like tokens,
key assignments, UUIDs, organisation and account identifiers and the user's home
path. A self-check refuses to write any file where a pattern still matches.
Evidence files must not contain credentials, tokens or account identifiers.

`TASK-023-codex-supervisor-note.md` is hand-written by the supervisor (cause confirmation); reruns of the script never overwrite it.
