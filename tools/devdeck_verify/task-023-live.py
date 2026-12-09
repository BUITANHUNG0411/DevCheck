#!/usr/bin/env python3
"""Host-only live provider smoke for TASK-023 (supervisor-run, not part of the offline gate).

Writes docs/development/provider-evidence/TASK-023-codex.md and TASK-023-agy.md.
Exit status is 0 only when every provider is VERIFIED; any UNVERIFIED or FAIL
provider keeps its release gate blocked and exits 1. Missing tools fail closed:
the provider is recorded UNVERIFIED and no provider prompt is sent.

Only `--version` is ever run against the provider CLIs directly. The Codex
prompt is sent through the shipped headless runtime by the ignored Rust test
`headless::tests::headless_live_codex_smoke`, on a synthetic repository.
"""

from datetime import date
from pathlib import Path
from shutil import which
import os
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parents[2]
EVIDENCE = ROOT / "docs/development/provider-evidence"
CARGO_TEST = [
    "cargo", "test", "--locked", "-p", "devdeck-core",
    "headless::tests::headless_live_codex_smoke", "--", "--ignored", "--exact", "--nocapture",
]
OUTCOME = re.compile(r"DEVDECK_LIVE_SMOKE provider=codex state=(\S+)")
VERIFIED_STATES = {"succeeded"}
MAX_EXCERPT_LINES = 40
MAX_EXCERPT_CHARS = 300

# (name, pattern, replacement). Applied in order; keep home-path replacement last so
# named patterns see the raw text first.
REDACTIONS = [
    ("email", re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"), "[REDACTED:email]"),
    ("bearer", re.compile(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]+"), "Bearer [REDACTED:token]"),
    ("assignment", re.compile(
        r"(?i)\b(token|secret|password|passwd|api[_-]?key|authorization|credential)s?(\s*[=:]\s*)(?!\[REDACTED)\S+"),
     r"\1\2[REDACTED]"),
    ("provider-token", re.compile(r"\b(sk|pk|rk|ghp|gho|ghu|ghs|github_pat|xox[abp])[-_][A-Za-z0-9_-]{8,}"),
     "[REDACTED:token]"),
    ("jwt", re.compile(r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}"), "[REDACTED:token]"),
    ("session-token", re.compile(r"\bsess-[A-Za-z0-9_-]{8,}"), "[REDACTED:token]"),
    ("hex", re.compile(r"\b[0-9a-fA-F]{32,}\b"), "[REDACTED:hex]"),
    ("uuid", re.compile(
        r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"),
     "[REDACTED:id]"),
    ("account-id", re.compile(r"\b(org|acct|account|org_id|account_id)[-_][A-Za-z0-9]{6,}"),
     "[REDACTED:account]"),
    ("home-path", re.compile(r"/home/[^/\s'\"]+"), "~"),
]


def redact(text):
    for _name, pattern, replacement in REDACTIONS:
        text = pattern.sub(replacement, text)
    return text


def remaining_patterns(text):
    """Names of redaction patterns that still match. Empty means the self-check passes."""
    return [name for name, pattern, _ in REDACTIONS if pattern.search(text)]


def excerpt(output):
    """Redacted tail of the test run, starting at the libtest banner, bounded in size."""
    build_noise = ("Compiling ", "Finished ", "Running ", "Blocking ", "Fresh ", "Downloaded ")
    lines = [line for line in output.splitlines() if not line.lstrip().startswith(build_noise)]
    start = next((i for i, line in enumerate(lines) if line.lstrip().startswith("running ")), 0)
    selected = [line[:MAX_EXCERPT_CHARS] for line in lines[start:]][-MAX_EXCERPT_LINES:]
    return redact("\n".join(selected))


def classify_codex(state):
    if state in VERIFIED_STATES:
        return "VERIFIED", f"headless attempt reached state '{state}' through the shipped runtime"
    return ("UNVERIFIED",
            f"headless attempt ended in state '{state}'. The shipped runtime does not expose provider "
            "error text, so quota or authentication cannot be confirmed from this run; the provider "
            "console or the supervisor must confirm the cause")


def run_version(binary):
    """`--version` is the only direct invocation of a provider CLI this script performs."""
    try:
        done = subprocess.run([binary, "--version"], capture_output=True, text=True,
                              timeout=20, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return "unavailable"
    text = (done.stdout or done.stderr).strip().splitlines()
    return redact(text[0][:200]) if text else "unknown"


def run_codex_smoke(repo):
    env = dict(os.environ, DEVDECK_LIVE_SMOKE="1", DEVDECK_LIVE_SMOKE_REPO=str(repo))
    done = subprocess.run(CARGO_TEST, cwd=ROOT, env=env, capture_output=True, text=True,
                          timeout=900, check=False)
    output = done.stdout + done.stderr
    match = OUTCOME.search(output)
    return done.returncode, (match.group(1) if match else None), output


def synthetic_repo(directory):
    """A disposable git repository holding one tracked, obviously synthetic text file."""
    repo = directory / "synthetic-project"
    repo.mkdir()
    (repo / "README.txt").write_text("Synthetic TASK-023 fixture. Contains no project data.\n")
    git = ["/usr/bin/git", "-C", str(repo)]
    identity = ["-c", "user.name=Synthetic", "-c", "user.email=synthetic@example.invalid"]
    subprocess.run(git + ["init", "-q"], check=True)
    subprocess.run(git + ["add", "README.txt"], check=True)
    subprocess.run(git + identity + ["commit", "-q", "-m", "synthetic"], check=True)
    return repo


def codex_record(directory):
    binary = which("codex")
    command = "cargo test --locked -p devdeck-core headless::tests::headless_live_codex_smoke -- --ignored --exact --nocapture"
    if binary is None:
        return {"provider": "Codex", "status": "UNVERIFIED", "version": "unavailable",
                "command": command, "reason": "codex is not installed or not on PATH; no prompt was sent",
                "excerpt": ""}
    version = run_version(binary)
    if not which("cargo"):
        return {"provider": "Codex", "status": "UNVERIFIED", "version": version, "command": command,
                "reason": "cargo is not available; the shipped runtime could not be driven", "excerpt": ""}
    returncode, state, output = run_codex_smoke(synthetic_repo(directory))
    if state is None:
        return {"provider": "Codex", "status": "FAIL", "version": version, "command": command,
                "reason": f"the live test produced no outcome line (cargo exit {returncode}); "
                          "this is a harness or build problem, not a provider result",
                "excerpt": excerpt(output)}
    status, reason = classify_codex(state)
    return {"provider": "Codex", "status": status, "version": version, "command": command,
            "reason": reason, "excerpt": excerpt(output)}


def agy_record():
    binary = which("agy")
    version = run_version(binary) if binary else "unavailable"
    return {
        "provider": "AGY",
        "status": "UNVERIFIED",
        "version": version,
        "command": "agy --version (only); headless: none; interactive PTY smoke: not automated",
        "reason": ("headless AGY is unavailable by design (installed_provider rejects it: no private "
                   "prompt input is configured), so no headless live run exists. The interactive PTY "
                   "launch needs the Fedora WebView harness (tools/devdeck_verify/task-018-native.py) "
                   "and was not run; release gate stays blocked"),
        "excerpt": "",
    }


def render(record, day):
    gate = "PASS (live evidence)" if record["status"] == "VERIFIED" else "BLOCKED"
    body = (
        f"# TASK-023 live provider evidence: {record['provider']}\n\n"
        "Live evidence from the host. Kept separate from development-delegation evidence and "
        "fixture runs, which never count here.\n\n"
        f"- Date: {day}\n"
        f"- Provider version: {record['version']}\n"
        f"- Command: `{record['command']}`\n"
        f"- Outcome: {record['status']}\n"
        f"- Reason: {record['reason']}\n"
        f"- Release gate: {gate}\n\n"
        "## Redacted excerpt\n\n"
        "```text\n"
        f"{record['excerpt'] or '(none: no provider output is exposed by this path)'}\n"
        "```\n"
    )
    return redact(body)


def write_evidence(record, day=None, directory=EVIDENCE):
    """Write one provider file. Refuses to write if any redaction pattern would remain."""
    day = day or date.today().isoformat()
    text = render(record, day)
    leftover = remaining_patterns(text)
    if leftover:
        raise RuntimeError(f"Redaction self-check failed: {', '.join(leftover)}")
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"TASK-023-{record['provider'].lower()}.md"
    path.write_text(text)
    return path


def main():
    with tempfile.TemporaryDirectory(prefix="task023-") as scratch:
        records = [codex_record(Path(scratch)), agy_record()]
    for record in records:
        write_evidence(record)
        print(f"{record['provider']}: {record['status']}")
    return 0 if all(record["status"] == "VERIFIED" for record in records) else 1


if __name__ == "__main__":
    raise SystemExit(main())
