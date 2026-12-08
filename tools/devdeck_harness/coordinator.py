"""Run the approved development graph on a local Fedora checkout."""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import fcntl
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import selectors
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import time
import uuid

TASK_ID = r"(?:TASK|HARNESS)-\d{3}"
ROW = re.compile(rf"^\| ({TASK_ID}) \| ([^|]+) \| ([^|]+) \| ([^|]+) \| ([^|]+) \| ([^|]+) \|$", re.M)
TERMINAL = {"DONE", "BLOCKED"}
ATTEMPTS = 6
ROLE_ALLOWLIST = {"edit": ("codex",), "review": ("codex",)}
# (model, reasoning effort) per role; raise effort only with evidence it is needed.
MODELS = {"edit": ("gpt-6.2-sol", "medium"), "review": ("gpt-6.2-sol", "medium")}
LOG_LIMIT = 10 * 1024 * 1024
TOOLS = Path(__file__).resolve().parent


@dataclass(frozen=True)
class Task:
    id: str
    deps: tuple[str, ...]
    title: str
    status: str
    detail: str


def validate_graph(graph):
    visiting = set()
    visited = set()

    def visit(key):
        if key in visited:
            return
        if key in visiting or key not in graph:
            raise ValueError(f"Cycle or unknown dependency at {key}")
        visiting.add(key)
        for dep in graph[key].deps:
            visit(dep)
        visiting.remove(key)
        visited.add(key)

    for key in graph:
        visit(key)


def load_graph(root):
    register = (root / "TASKS.md").read_text()
    expected = re.search(r"Approved plan path and SHA-256: .*?\x60([a-f0-9]{64})\x60", register)
    plan = (root / "docs/MASTER_PLAN.md").read_bytes()
    if not expected or hashlib.sha256(plan).hexdigest() != expected[1]:
        raise ValueError("The approved plan and the recorded SHA-256 differ")
    rows = ROW.findall(register)
    details = {
        key: (tuple(dep if "-" in dep else f"TASK-{dep}" for dep in deps.split(", ")), detail)
        for key, deps, detail in re.findall(
            rf"^\| \*\*({TASK_ID})\*\* \| ([^|]+) \| ([^|]+) \|$", plan.decode(), re.M
        )
    }
    graph = {}
    for key, title, deps, status, _, note in rows:
        parents = tuple(re.findall(TASK_ID, deps))
        if key in graph or (key in details and parents != details[key][0]):
            raise ValueError(f"Duplicate task or changed approved dependencies: {key}")
        graph[key] = Task(key, parents, title, status, details.get(key, ((), note))[1])
    if not details or set(graph) != set(details) | {"TASK-001", "TASK-002", "TASK-003", "TASK-004"}:
        raise ValueError("The register must contain every approved task exactly once")
    validate_graph(graph)
    return graph, expected[1]


def open_journal(path):
    db = sqlite3.connect(path)
    db.row_factory = sqlite3.Row
    db.executescript("""
        PRAGMA journal_mode=WAL;
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS tasks (
            id TEXT PRIMARY KEY, status TEXT NOT NULL, evidence TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0, base TEXT, candidate TEXT, patch TEXT, unit TEXT
        );
        CREATE TABLE IF NOT EXISTS events (
            number INTEGER PRIMARY KEY, at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            task TEXT NOT NULL, status TEXT NOT NULL, detail TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS run (key TEXT PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS supervisor_candidates (
            task TEXT PRIMARY KEY, patch TEXT NOT NULL, sha256 TEXT NOT NULL, paths TEXT NOT NULL
        );
    """)
    return db


def seed(db, graph):
    with db:
        db.executemany(
            "INSERT OR IGNORE INTO tasks (id,status,evidence) VALUES (?,?,?)",
            [(t.id, "DONE" if t.status.startswith("DONE") else "TODO", "") for t in graph.values()],
        )


def state(db, key):
    return db.execute("SELECT * FROM tasks WHERE id=?", (key,)).fetchone()


def transition(db, key, status, evidence, *, base=None, candidate=None, patch=None, unit=None, refund=False,
               clear_candidate=False):
    """Record a status change; refund returns the current attempt in the same transaction.

    clear_candidate resolves a pending supervisor candidate in the same transaction.
    """
    with db:
        db.execute("""
            UPDATE tasks SET status=?, evidence=?, base=?, candidate=?, patch=?, unit=?,
            attempts=MAX(attempts+?,0) WHERE id=?
        """, (status, evidence, base, candidate, patch, unit, int(status == "IN_PROGRESS") - int(refund), key))
        db.execute("INSERT INTO events(task,status,detail) VALUES (?,?,?)", (key, status, evidence))
        if clear_candidate:
            db.execute("DELETE FROM supervisor_candidates WHERE task=?", (key,))


def note(db, key, detail):
    """Append an audit event without changing the task row."""
    with db:
        db.execute("INSERT INTO events(task,status,detail) SELECT id,status,? FROM tasks WHERE id=?", (detail, key))


def supervisor_candidate(db, key):
    return db.execute("SELECT * FROM supervisor_candidates WHERE task=?", (key,)).fetchone()


def ready(db, graph):
    return [key for key in graph if state(db, key)["status"] == "TODO"
            and all(state(db, dep)["status"] == "DONE" for dep in graph[key].deps)]


def integration_position(row, current):
    if row["candidate"] == current:
        return "applied"
    if row["base"] == current:
        return "pending"
    raise ValueError(f"Integration branch changed outside the checkpoint for {row['id']}")


def writable_path(raw, scopes):
    path = PurePosixPath(raw)
    if raw != path.as_posix() or path.is_absolute() or ".." in path.parts:
        return False
    if any(part.startswith((".git", ".env")) and part not in {".github", ".gitignore"}
           or part in {".agents", ".codex", ".aws", "__pycache__"}
           or part.endswith((".pem", ".p12", ".key")) for part in path.parts):
        return False
    if raw in {"AGENTS.md", "TASKS.md", "docs/MASTER_PLAN.md"} or raw.startswith("tools/devdeck_harness/"):
        return False
    return any(raw == scope or scope.endswith("/") and raw.startswith(scope) for scope in scopes)


def completed_run(events):
    kinds = {event.get("type") for event in events}
    return "turn.completed" in kinds and not kinds.intersection({"error", "turn.failed"})


def git(root, *args):
    return subprocess.check_output(
        ["git", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", "-C", str(root), *args],
        env={**os.environ, "GIT_OPTIONAL_LOCKS": "0", "GIT_LITERAL_PATHSPECS": "1", "GIT_CONFIG_NOSYSTEM": "1"},
        stderr=subprocess.DEVNULL, timeout=90,
    )


def head(root):
    return git(root, "rev-parse", "HEAD").decode().strip()


def clean(root):
    return not git(root, "status", "--porcelain=v1", "-z", "--untracked-files=all")


def changed_files(repo, scopes):
    records = git(repo, "status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames").split(b"\0")
    changed = []
    for record in records[:-1]:
        kind, raw = record[:2], record[3:].decode("utf-8", "strict")
        path = repo / raw
        if kind not in {b" M", b"??", b" A"} or not writable_path(raw, scopes):
            raise ValueError(f"Rejected status or path for {raw!r}")
        if not path.is_file() or path.is_symlink() or not path.resolve().is_relative_to(repo):
            raise ValueError(f"Rejected non-regular file {raw!r}")
        data = path.read_bytes()
        if len(data) > 2 * 1024 * 1024 or b"\0" in data:
            raise ValueError(f"Rejected binary or oversized file {raw!r}")
        if re.search(rb"BEGIN (?:OPENSSH |RSA |EC |DSA )?PRIVATE KEY|sk-proj-[A-Za-z0-9_-]{20,}|ghp_[A-Za-z0-9]{30,}", data):
            raise ValueError(f"Potential secret in {raw!r}")
        changed.append(raw)
    return changed


def private_write(path, content):
    temp = path.with_name(path.name + ".new")
    with temp.open("w") as stream:
        stream.write(content)
        stream.flush()
        os.fsync(stream.fileno())
    temp.replace(path)
    fd = os.open(path.parent, os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


@contextmanager
def run_lock(directory):
    with (directory / "coordinator.lock").open("a") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def service_stop(name):
    if name and re.fullmatch(r"devdeck-attempt-[0-9a-f]{32}(?:-review)?", name):
        subprocess.run(["systemctl", "--user", "stop", name], timeout=20,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def invoke(command, *, timeout, unit=None, input_text=None, env=None, scratch=None, cwd=None,
           scopes=None, writable_output=None, atomic_parent_scopes=False, extra_writable=()):
    mounts = []
    if scopes is not None:
        if not unit or cwd is None:
            raise ValueError("Scoped workers require a managed checkout")
        # Production checkouts are <run>/<attempt>/work (or verified).
        mounts = ["-p", f"ReadOnlyPaths={cwd.parent.parent}",
                  "-p", f"ReadOnlyPaths={TOOLS.parents[1]}"]
        for scope in scopes:
            path = cwd / scope
            if path.resolve() != path or not path.is_relative_to(cwd):
                raise ValueError("Invalid worker mount")
            if scope.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            mount = path.parent if atomic_parent_scopes and not scope.endswith("/") else path
            if mount.exists():
                mounts.extend(["-p", f"ReadWritePaths={mount}"])
        if writable_output is not None:
            if writable_output.is_symlink() or not writable_output.is_file():
                raise ValueError("Invalid worker report path")
            mounts.extend(["-p", f"ReadWritePaths={writable_output}"])
        for path in extra_writable:
            # Only the ignored build directory inside the checkout may be added.
            if path != cwd / "target" or path.is_symlink() or not path.is_dir():
                raise ValueError("Invalid worker build directory")
            mounts.extend(["-p", f"ReadWritePaths={path}"])
    if unit:
        command = [
            "systemd-run", "--user", "--wait", "--pipe", "--quiet", "--collect", f"--unit={unit}",
            *([f"--working-directory={cwd}"] if cwd else []),
            "-p", "CPUQuota=400%", "-p", "MemoryMax=8G", "-p", "TasksMax=256",
            "-p", f"RuntimeMaxSec={timeout}", "-p", "TimeoutStopSec=5s",
            "-p", "LimitFSIZE=2147483648", "-p", "KillMode=control-group", *mounts, *command,
        ]
    with subprocess.Popen(command, start_new_session=True, env=env, cwd=cwd,
                          stdin=subprocess.PIPE if input_text is not None else subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        try:
            if input_text is not None:
                assert len(input_text.encode()) < 65536
                proc.stdin.write(input_text.encode())
                proc.stdin.close()
            buffers = {proc.stdout: bytearray(), proc.stderr: bytearray()}
            with selectors.DefaultSelector() as selector:
                for pipe in buffers:
                    selector.register(pipe, selectors.EVENT_READ)
                deadline = time.monotonic() + timeout + 5
                while selector.get_map():
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError("Process did not finish inside its deadline")
                    if scratch:
                        du = subprocess.run(["du", "-sb", "--", str(scratch)],
                                            capture_output=True, text=True, timeout=10, check=False)
                        if du.returncode == 0 and du.stdout.split():
                            if int(du.stdout.split()[0]) > 15 * 1024 ** 3:
                                raise ValueError("Worker scratch exceeded 15 GiB")
                    for key, _ in selector.select(min(remaining, 5)):
                        data = os.read(key.fd, 65536)
                        if not data:
                            selector.unregister(key.fileobj)
                            continue
                        target = buffers[key.fileobj]
                        target.extend(data)
                        if sum(map(len, buffers.values())) > LOG_LIMIT:
                            raise ValueError("Process output exceeded 10 MiB")
            return proc.wait(timeout=5), bytes(buffers[proc.stdout]), bytes(buffers[proc.stderr])
        except BaseException:
            service_stop(unit)
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGKILL)
            raise


def codex_args(repo, mode, allowed=(), tools=(), *, model=None, effort=None, toolchain=None):
    if mode not in ROLE_ALLOWLIST:
        raise ValueError(f"Unsupported mode: {mode!r}")
    model, effort = model or MODELS[mode][0], effort or MODELS[mode][1]
    binary = Path(shutil.which("codex") or "codex").resolve(strict=True)
    runtime_paths = {
        ":root": "deny", ":minimal": "read",
        str(repo): "read",
        str(binary.parent): "read",
        str(repo / ".git"): "read",
    }
    for tool in tools:
        runtime_paths[str(tool)] = "read"
    if mode == "edit":
        for item in allowed:
            path = repo / item
            if item.endswith("/"):
                path.mkdir(parents=True, exist_ok=True)
            else:
                path = path.parent
                path.mkdir(parents=True, exist_ok=True)
            runtime_paths[str(path)] = "write"
    env_path = "/usr/bin"
    toolchain_env = []
    if toolchain and mode == "edit":
        # Read-only pinned toolchain; writable per-attempt CARGO_HOME and target inside the
        # checkout's ignored target/ directory. Network stays disabled; cargo runs offline.
        target = repo / "target"
        runtime_paths[str(toolchain["tool"])] = "read"
        runtime_paths[str(target)] = "write"
        env_path = f"{toolchain['tool'] / 'bin'}:/usr/bin"
        for key, value in (("CARGO_HOME", target / "cargo-home"), ("CARGO_TARGET_DIR", target / "build"),
                           ("TMPDIR", target / "tmp"), ("CARGO_NET_OFFLINE", "true"), ("CARGO_INCREMENTAL", "0")):
            toolchain_env += ["-c", f"shell_environment_policy.set.{key}={json.dumps(str(value))}"]
    fs = "{" + ",".join(f"{json.dumps(path)}={json.dumps(access)}" for path, access in runtime_paths.items()) + "}"
    return [
        str(binary), "exec", "-C", str(repo), "-m", model,
        "-c", f'model_reasoning_effort="{effort}"',
        "--ignore-user-config", "--json", "--color", "never",
        "-c", 'approval_policy="never"', "-c", "allow_login_shell=false",
        "-c", 'shell_environment_policy.inherit="none"', "-c", f"shell_environment_policy.set.PATH={json.dumps(env_path)}",
        *toolchain_env,
        "-c", 'web_search="disabled"',
        "-c", 'default_permissions="devdeck"',
        "-c", 'permissions.devdeck.extends=":read-only"',
        "-c", f"permissions.devdeck.filesystem={fs}",
        "-c", "permissions.devdeck.network.enabled=false",
    ]


def exec_codex(repo, prompt, mode, schema, output, unit, scopes=(), tools=(), timeout=2700,
               *, model=None, effort=None, toolchain=None):
    if mode not in ROLE_ALLOWLIST:
        raise ValueError(f"Unsupported mode: {mode!r}")
    model, effort = model or MODELS[mode][0], effort or MODELS[mode][1]
    output.touch(exist_ok=False)
    toolchain = toolchain if mode == "edit" else None
    command = codex_args(repo, mode, scopes if mode == "edit" else (), tools, model=model, effort=effort,
                         toolchain=toolchain)
    command += ["--output-schema", str(schema), "-o", str(output), "-"]
    outer = ["/usr/bin/env", "-i", f"HOME={Path.home()}",
             "PATH=/usr/bin", "LANG=C.UTF-8", *command]
    code, stdout, stderr = invoke(outer, timeout=timeout, unit=unit, input_text=prompt, scratch=repo,
                                  cwd=repo, scopes=scopes if mode == "edit" else (),
                                  writable_output=output, atomic_parent_scopes=mode == "edit",
                                  extra_writable=(repo / "target",) if toolchain else ())
    events = []
    for line in stdout.splitlines():
        try:
            events.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    thread = next((event.get("thread_id") for event in events if event.get("type") == "thread.started"), None)
    facts = {"exit": code, "provider": "codex", "model": model, "event_count": len(events), "thread": thread,
             "stdout_sha256": hashlib.sha256(stdout).hexdigest(),
             "stderr_sha256": hashlib.sha256(stderr).hexdigest()}
    # Classify from the terminal error event only (stderr when no event exists), never command output.
    final_errors = [event for event in events if event.get("type") in {"error", "turn.failed"}]
    failure_text = (json.dumps(final_errors[-1].get("message") or final_errors[-1].get("error") or "").encode()
                    if final_errors else stderr).lower()
    if code or not completed_run(events) or not output.is_file():
        facts["classification"] = next(
            (category for category, needles in {
                "auth": (b"unauthorized", b"authentication required", b"login required"),
                "quota": (b"usage limit", b"quota"),
                "sandbox": (b"bwrap:", b"landlock", b"sandbox policy"),
                "schema": (b"schema",),
            }.items() if any(needle in failure_text for needle in needles)), "provider"
        )
        failure = f"Codex did not produce a completed report: {json.dumps(facts)}"
        if not events and facts["classification"] == "sandbox":
            raise WorkerStartupFailure(failure)
        raise ValueError(failure)
    try:
        report = json.loads(output.read_text())
    finally:
        output.unlink(missing_ok=True)
    return report, facts


class ProviderUnavailable(RuntimeError):
    """Codex cannot run (quota, auth or missing binary); retain work and stop for the supervisor."""


class ReviewUnavailable(ProviderUnavailable):
    """Independent review cannot complete; retain the verified candidate."""


class ReviewRepairRequired(ValueError):
    """A completed review found work that needs another implementation attempt."""


class FormattingFailure(ValueError):
    """Only `cargo fmt --all -- --check` failed, judged from that command's complete output.

    Matching uses the `formatting_only` attribute, not the class, because `python3 -m`
    runs this module as `__main__` while gates.py imports the package module.
    """
    formatting_only = True


def is_formatting_failure(error):
    return getattr(error, "formatting_only", False) is True


class WorkerStartupFailure(ValueError):
    """The managed worker failed before its first provider event."""


class ProviderInvocationFailure(ValueError):
    """No completed implementation report; provider availability is not code quality."""


def select_provider(mode, provider=None):
    if not isinstance(mode, str) or mode not in ROLE_ALLOWLIST:
        raise ValueError(f"Unsupported mode: {mode!r}")
    allowed = ROLE_ALLOWLIST[mode]
    selected = allowed[0] if provider is None else provider
    if selected not in allowed:
        raise ValueError(f"Provider {selected!r} is not authorized for mode {mode!r}")
    return selected


def dispatch(repo, prompt, mode, schema, output, unit, scopes=(), tools=(), timeout=2700, *, toolchain=None):
    """Run the single authorized provider for a mode.

    The runner never switches provider. Quota, auth or a missing binary stops the run with the
    work preserved; the supervisor decides any fallback outside the runner.
    """
    if select_provider(mode) != "codex":
        raise ValueError(f"No runner path for mode {mode!r}")
    try:
        extra = {"toolchain": toolchain} if toolchain and mode == "edit" else {}
        return exec_codex(repo, prompt, mode, schema, output, unit,
                          scopes if mode == "edit" else (), tools, timeout, **extra)
    except (ValueError, FileNotFoundError) as error:
        message = str(error)
        missing = isinstance(error, FileNotFoundError) and shutil.which("codex") is None
        if missing or any(f'"classification": "{kind}"' in message for kind in ("quota", "auth")):
            unavailable = ReviewUnavailable if mode == "review" else ProviderUnavailable
            raise unavailable(f"Codex unavailable for {mode}: {message[:600]}") from error
        raise

BUILD = ("apps/desktop/", "crates/", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".github/workflows/", "docs/development/", "tools/devdeck_verify/")
DESKTOP = ("apps/desktop/", "docs/development/")
CORE = ("crates/app-core/", "crates/terminal-engine/", "crates/persistence/", "docs/development/")
NATIVE = ("apps/desktop/src-tauri/", "apps/desktop/src/terminal-api.ts", "apps/desktop/tests/", "docs/development/", "tools/devdeck_verify/")
PRODUCT = CORE + DESKTOP + ("Cargo.toml", "Cargo.lock", "tools/devdeck_verify/")
SCOPES = dict(zip(range(6, 30), (
    BUILD, CORE + ("Cargo.toml", "Cargo.lock"), CORE + ("apps/desktop/src/TerminalView.tsx", "apps/desktop/src/terminal-api.ts", "apps/desktop/src-tauri/src/main.rs", "apps/desktop/tests/"),
    CORE + ("apps/desktop/src/terminal-api.ts",), NATIVE, DESKTOP,
    DESKTOP + ("tools/devdeck_verify/",), PRODUCT, PRODUCT, PRODUCT, PRODUCT, PRODUCT, PRODUCT,
    ("docs/development/", "tools/devdeck_verify/"), PRODUCT, PRODUCT, PRODUCT, ("docs/development/", "tools/devdeck_verify/", "apps/desktop/tests/"),
    PRODUCT + (".github/workflows/",), PRODUCT, NATIVE + ("tools/devdeck_verify/",), ("docs/development/", "tools/devdeck_verify/"),
    ("docs/", "README.md", "tools/devdeck_verify/"), ("docs/release/", "tools/devdeck_verify/"),
)))
SCOPES[30] = SCOPES[9]  # TASK-030 split from TASK-009 (plan amendment Q)

SCHEMA = {
    "type": "object", "properties": {
        "decision": {"type": "string", "enum": ["implemented", "accept", "repair", "blocked"]},
        "summary": {"type": "string"},
    }, "required": ["decision", "summary"], "additionalProperties": False,
}


FINDING = {
    "type": "object", "properties": {
        "class": {"type": "string", "enum": ["BLOCKING", "FOLLOW-UP"]},
        "severity": {"type": "string"},
        "summary": {"type": "string"},
        "owner": {"type": "string"},
    }, "required": ["class", "severity", "summary", "owner"], "additionalProperties": False,
}
REVIEW_SCHEMA = {
    "type": "object", "properties": {
        "decision": {"type": "string", "enum": ["accept", "repair", "blocked"]},
        "summary": {"type": "string"},
        "findings": {"type": "array", "items": FINDING},
    }, "required": ["decision", "summary", "findings"], "additionalProperties": False,
}
LEDGER_LIMIT = 12000
# H1: a frozen acceptance list closes the set of reasons a finding may block.
FINDING_WITH_BASIS = {
    "type": "object", "properties": {**FINDING["properties"], "basis": {"type": "string"}},
    "required": FINDING["required"] + ["basis"], "additionalProperties": False,
}
REVIEW_SCHEMA_WITH_BASIS = {**REVIEW_SCHEMA, "properties": {
    **REVIEW_SCHEMA["properties"], "findings": {"type": "array", "items": FINDING_WITH_BASIS}}}
ACCEPTANCE_DIR = "docs/development/acceptance"
ACCEPTANCE_LIMIT = 32 * 1024
PROMPT_LIMIT = 65535  # invoke() writes the whole prompt to stdin in one bounded write.
ITEM_ROW = re.compile(r"^\|\s*(?:\*\*)?(A\d+)(?:\*\*)?\s*\|", re.M)
CITATION = re.compile(r"A\d+(?:\s*(?:[,;/+&]|\band\b)\s*A\d+)*")


class AcceptanceUnusable(ValueError):
    """A frozen acceptance file exists at the base but cannot be used; carries its digest."""


def acceptance_at(root, task_id, base):
    """Return (text, sha256, item ids) of the task's frozen acceptance file at base, or None.

    Absence is established by a successful tree lookup with no entry; any Git failure
    raises subprocess.CalledProcessError. Items are the A<n> IDs in the first cell of
    Markdown table rows (`| **A1** | ...` or `| A1 | ...`) outside fenced code blocks.
    A present file that is not a regular blob, too large, not UTF-8 or lists no item
    raises AcceptanceUnusable, whose message includes the committed bytes' SHA-256.
    """
    path = f"{ACCEPTANCE_DIR}/{task_id}.md"
    listing = git(root, "ls-tree", "-z", base, "--", path).decode()
    if not listing:
        return None
    meta = listing.split("\t", 1)[0].split()
    if len(meta) != 3 or meta[1] != "blob" or meta[0] not in {"100644", "100755"}:
        raise AcceptanceUnusable(f"{path} at {base[:12]} is not a regular file")
    data = git(root, "cat-file", "blob", meta[2])
    digest = hashlib.sha256(data).hexdigest()
    if len(data) > ACCEPTANCE_LIMIT:
        raise AcceptanceUnusable(f"{path} sha256={digest} exceeds {ACCEPTANCE_LIMIT} bytes")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise AcceptanceUnusable(f"{path} sha256={digest} is not UTF-8") from error
    unfenced = re.sub(r"^(```|~~~).*?^\1[^\n]*$", "", text, flags=re.M | re.S)
    items = frozenset(ITEM_ROW.findall(unfenced))
    if not items:
        raise AcceptanceUnusable(f"{path} sha256={digest} lists no A<n> table rows")
    return text, digest, items


def basis_downgrade(item, items):
    """Return why a BLOCKING finding has no valid basis under the acceptance file, or None."""
    basis = item["basis"].strip()
    citation = CITATION.match(basis)
    if citation:
        rest = basis[citation.end():]
        if rest and not re.match(r"\s*[:\-\u2013\u2014(]", rest):
            return "criterion citation is malformed"
        unknown = sorted(set(re.findall(r"A\d+", citation[0])) - items)
        return f"cites {', '.join(unknown)} absent from the acceptance list" if unknown else None
    kind = re.match(r"(REGRESSION|SECURITY|NONE)\b\s*[:\-\u2013\u2014]?\s*", basis)
    if not kind or kind[1] == "NONE":
        return "basis is NONE or unrecognised"
    if kind[1] == "REGRESSION" and len(re.findall(r"[A-Za-z][A-Za-z0-9_`'.()-]*", basis[kind.end():])) < 2:
        return "REGRESSION without the base behaviour named"
    return None


def apply_acceptance(review, items):
    """Downgrade BLOCKING findings without a valid basis to FOLLOW-UP owned by BACKLOG.

    The report must already have passed classify_review(review, FINDING_WITH_BASIS).
    Returns (review, downgrades) where downgrades lists (finding, reason).
    """
    updated, downgrades = [], []
    for item in review["findings"]:
        if item["class"] == "BLOCKING":
            reason = basis_downgrade(item, items)
            if reason:
                downgrades.append((item, reason))
                item = {**item, "class": "FOLLOW-UP", "owner": "BACKLOG"}
        updated.append(item)
    return {**review, "findings": updated}, downgrades


def classify_review(review, finding=FINDING):
    """Validate a review report and return (decision, blocking, follow_ups).

    The report must carry a findings list whose entries match FINDING. repair requires at
    least one BLOCKING finding: an accept that lists one is a repair, and a repair that
    lists only FOLLOW-UP findings is an accept. blocked stays blocked. Anything else
    raises ValueError so the candidate stays in review wait.
    """
    if not isinstance(review, dict) or review.get("decision") not in {"accept", "repair", "blocked"}:
        raise ValueError("Review decision is missing or unknown")
    findings = review.get("findings")
    if not isinstance(findings, list):
        raise ValueError("Review report has no findings list")
    for item in findings:
        if (not isinstance(item, dict) or set(item) != set(finding["properties"])
                or not all(isinstance(item[key], str) for key in finding["properties"])
                or item["class"] not in {"BLOCKING", "FOLLOW-UP"} or not item["summary"].strip()):
            raise ValueError("Review findings are malformed")
    blocking = [item for item in findings if item["class"] == "BLOCKING"]
    follow_ups = [item for item in findings if item["class"] == "FOLLOW-UP"]
    decision = review["decision"]
    if decision == "blocked":
        return decision, blocking, follow_ups
    if blocking:
        return "repair", blocking, follow_ups
    if decision == "accept" or follow_ups:
        return "accept", blocking, follow_ups
    raise ValueError("Review requested repair without any finding")


def finding_text(items):
    return " | ".join(
        f"[{item['class']}{'/' + str(item.get('severity')) if item.get('severity') else ''}"
        f"{' owner ' + str(item.get('owner')) if item.get('owner') else ''}"
        f"{' basis ' + str(item.get('basis')) if item.get('basis') else ''}] {item.get('summary', '')}"
        for item in items
    )


def task_scope(key):
    return SCOPES[int(key.split("-")[1])]


def write_register(root, db):
    path = root / "TASKS.md"
    committed = git(root, "show", "HEAD:TASKS.md").decode()
    before = path.read_text()

    def row(match):
        key, title, deps, _, owner, note = match.groups()
        item = state(db, key)
        if not item["evidence"]:
            return match[0]
        evidence = item["evidence"].replace("|", "/").replace("\n", " ")[:330]
        return f"| {key} | {title} | {deps} | {item['status']} | {owner} | {evidence} |"

    after = ROW.sub(row, committed)
    changes = git(root, "status", "--porcelain=v1", "-z", "--untracked-files=all")
    if changes not in {b"", b" M TASKS.md\0"} or before not in {committed, after}:
        raise ValueError("User worktree changes detected. Integration is paused.")
    if before != after:
        private_write(path, after)
    if not clean(root):
        git(root, "add", "--", "TASKS.md")
        git(root, "commit", "-m", "docs: checkpoint DevDeck task outcomes")


def task_prompt(task, base, scopes, previous, acceptance=None):
    frozen = (f"Frozen acceptance list for {task.id} (verbatim; the independent review blocks only on "
              f"these items, a named regression or security): <<<ACCEPTANCE\n{acceptance}\nACCEPTANCE>>> "
              if acceptance else "")
    return (
        f"Implement only {task.id} ({task.title}) at revision {base}. Read AGENTS.md, TASKS.md, "
        f"the matching requirements in docs/MASTER_PLAN.md, and existing implementation before editing. "
        f"Observable acceptance: {task.detail} Allowed write scope: {', '.join(scopes)}. "
        f"Previous coordinator finding: {previous[:1800] or 'none'}. "
        + frozen +
        "Make the smallest complete change. Add meaningful regression tests where behavior changes. "
        "Never weaken tests or gate checks. Do not stage, commit, push, use credentials, contact servers, "
        "or change the host. Leave the completed diff in this checkout, including new files. "
        + ("Existing Rust source changes may address formatting and build diagnostics only. "
           "Include at least one meaningful Playwright-run test that requires no installed browser. "
           if task.id == "TASK-006" else "")
        + ("Create a targeted executable Python verifier at tools/devdeck_verify/"
           f"{task.id.lower()}.py when the task needs external evidence. It must assert the actual behavior "
           f"before emitting {task.id} PASS. An unavailable prerequisite must fail the check. "
           if task.id in {"TASK-010", "TASK-012", "TASK-018", "TASK-019", "TASK-020", "TASK-022",
                          "TASK-023", "TASK-024", "TASK-025", "TASK-026", "TASK-027", "TASK-028", "TASK-029"}
           else "")
        +
        "If genuinely blocked, return decision blocked and state exactly what is missing."
    )


def reviewer_prompt(task, base, checks, diff_paths, ledger=None, acceptance=None):
    prior = ""
    if ledger:
        prior = (
            "Prior-findings ledger from earlier reviews (supervisor claims about each finding's status; "
            "verify every claim against the code, do not trust it): <<<LEDGER\n"
            f"{ledger[:LEDGER_LIMIT]}\nLEDGER>>> "
        )
    if acceptance:
        rules = (
            f"Frozen acceptance list for {task.id} (verbatim; it closes the set of blocking reasons): "
            f"<<<ACCEPTANCE\n{acceptance}\nACCEPTANCE>>> "
            "List every finding in findings and set basis on each one. A finding may be BLOCKING only "
            "with basis A<n> (the candidate fails that listed item), REGRESSION: <behaviour that works "
            "on the base commit and fails with this diff>, or SECURITY (sandbox, IPC validation, "
            "secrets, or signalling a process DevDeck does not own). Every other finding is FOLLOW-UP "
            "with basis NONE and an owner task or BACKLOG; the coordinator downgrades a BLOCKING "
            "finding without a valid basis. Return repair only when at least one finding is BLOCKING; "
            "FOLLOW-UP findings alone never justify repair and are recorded as evidence. Return accept "
            "only when the entire task is evidenced, or blocked for a prerequisite the implementer "
            "cannot safely obtain."
        )
    else:
        rules = (
            "List every finding in findings and classify each one. BLOCKING: it violates the observable "
            "acceptance, an AGENTS.md or approved-plan invariant, or security, or it is a regression this "
            "diff introduces. FOLLOW-UP: it is pre-existing on the base or owned by a named later task; put "
            "that task ID in owner. Return repair only when at least one finding is BLOCKING; FOLLOW-UP "
            "findings alone never justify repair and are recorded as evidence. Return accept only when the "
            "entire task is evidenced, or blocked for a prerequisite the implementer cannot safely obtain."
        )
    return (
        f"Independently review the checked-out candidate commit against {base} for {task.id}. "
        f"Observable acceptance: {task.detail} Candidate changes: {', '.join(diff_paths)}. "
        f"The coordinator's fixed commands finished as follows: {checks}. {prior}"
        "Inspect the actual git diff and connected code. Look for missing behavior, weak tests, "
        "security regressions, and changes outside the approved scope. The workspace is read-only. "
        + rules
    )


def clone(root, target, base):
    git(root, "clone", "--quiet", "--no-local", "--no-checkout", "--", str(root), str(target))
    git(target, "checkout", "--quiet", "--detach", base)
    git(target, "remote", "remove", "origin")


def preserve_interrupted_edit(root, directory, row, scopes):
    """Keep an interrupted checkout and a reusable patch without accepting it."""
    if not row["unit"]:
        return None
    matches = list(directory.glob(f"{row['id'].lower()}-*-{row['unit'][-8:]}"))
    if len(matches) != 1 or not (matches[0] / "work/.git").exists():
        raise ValueError("Interrupted checkout missing or ambiguous")
    attempt = matches[0]
    work = attempt / "work"
    if head(work) != row["base"]:
        patch = attempt / "change.patch"
        if not patch.is_file() or patch.read_bytes() != git(work, "diff", "--binary", row["base"], head(work), "--"):
            raise ValueError("Interrupted checkout base changed without a matching candidate patch")
        return patch
    changed = changed_files(work, scopes)
    if not changed:
        return None
    untracked = git(work, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0")
    if untracked[-1:] == [b""]:
        untracked.pop()
    if untracked:
        git(work, "add", "-N", "--", *(path.decode("utf-8", "strict") for path in untracked))
    patch = attempt / "change.patch"
    patch.write_bytes(git(work, "diff", "--binary", "HEAD", "--", *changed))
    if not patch.stat().st_size:
        raise ValueError("Interrupted checkout changed but produced an empty patch")
    if head(root) == row["base"]:
        git(root, "apply", "--check", str(patch))
    return patch


def artifact_id(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def bounded_summary(value):
    if not isinstance(value, str):
        return "invalid report summary"
    value = re.sub(r"[^\x20-\x7e]", " ", value)
    return re.sub(r"(?:sk-[\w-]{12,}|gh[pousr]_[\w-]{12,}|ya29\.[\w-]+|(?i:bearer) +\S+)",
                  "[redacted]", value)[:1500]


REJECTED = "supervisor candidate rejected: "


def attempt_task(root, directory, db, task, check, scopes, provider=dispatch, formatter=None, worker_tools=None):
    row = state(db, task.id)
    supervisor = supervisor_candidate(db, task.id)
    base = head(root)
    unit = f"devdeck-attempt-{uuid.uuid4().hex}"
    attempt = directory / f"{task.id.lower()}-{row['attempts'] + 1}-{unit[-8:]}"
    attempt.mkdir()
    repo = attempt / "work"
    schema = attempt / "schema.json"
    schema.write_text(json.dumps(SCHEMA))
    output = attempt / "report.json"
    try:
        clone(root, repo, base)
    except (OSError, subprocess.SubprocessError) as error:
        raise WorkerStartupFailure(f"Checkout preparation failed: {error}") from error
    if supervisor:
        # A supervisor candidate replaces the edit worker. Codex never edits it.
        (attempt / "origin").write_text("supervisor\n")
        try:
            data = read_patch(Path(supervisor["patch"]))
            if hashlib.sha256(data).hexdigest() != supervisor["sha256"]:
                raise ValueError("patch bytes changed since requeue")
            (attempt / "supervisor.patch").write_bytes(data)
            git(repo, "apply", "--check", str(attempt / "supervisor.patch"))
            git(repo, "apply", str(attempt / "supervisor.patch"))
            check_patch_paths(repo, attempt / "supervisor.patch", scopes)
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            transition(db, task.id, "BLOCKED", f"{REJECTED}does not apply at {base[:12]}: {bounded_summary(str(error))}",
                       clear_candidate=True)
            return
        # Stays IN_PROGRESS until review wait, so an interrupted attempt is refunded
        # and retried with the same patch.
        transition(db, task.id, "IN_PROGRESS",
                   f"supervisor candidate attempt started; origin=supervisor sha256={supervisor['sha256']}"
                   + acceptance_note(root, task.id, base), base=base, unit=unit)
        provider_facts = {"provider": "supervisor", "sha256": supervisor["sha256"], "patch": supervisor["patch"]}
        try:
            verify_candidate(root, db, task, check, scopes, base, unit, attempt, provider_facts, formatter,
                             origin="supervisor")
        except (TimeoutError, OSError, subprocess.SubprocessError) as error:
            # Infrastructure, not a verdict on the patch: refund and keep the candidate queued.
            transition(db, task.id, "BLOCKED", f"Supervisor candidate attempt interrupted by infrastructure "
                       f"failure; candidate retained: {bounded_summary(str(error))}", refund=True)
            return
        except ValueError as error:
            transition(db, task.id, "BLOCKED", REJECTED + bounded_summary(str(error)), clear_candidate=True)
            return
        try:
            finish_review(root, db, task, state(db, task.id), provider)
        except ReviewRepairRequired as error:
            transition(db, task.id, "BLOCKED", REJECTED + bounded_summary(str(error)), clear_candidate=True)
        except ValueError as error:
            current = state(db, task.id)
            transition(db, task.id, "BLOCKED", REJECTED + bounded_summary(str(error)),
                       base=current["base"], candidate=current["candidate"], patch=current["patch"],
                       unit=current["unit"], clear_candidate=True)
        return
    try:
        # Supervisor patches are never handed to an edit worker.
        previous = sorted((path for path in directory.glob(f"{task.id.lower()}-*/change.patch")
                           if not supervisor_origin(path.parent)),
                          key=lambda path: path.stat().st_mtime, reverse=True)
        for patch in previous:
            try:
                git(repo, "apply", "--check", str(patch))
            except subprocess.CalledProcessError:
                continue
            git(repo, "apply", str(patch))
            break
    except (OSError, subprocess.SubprocessError) as error:
        raise WorkerStartupFailure(f"Checkout preparation failed: {error}") from error
    try:
        acceptance = acceptance_at(root, task.id, base)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        # Never dispatch a worker without its frozen list when one is committed.
        raise WorkerStartupFailure(f"Acceptance file unusable: {error}") from error
    prompt = task_prompt(task, base, scopes, row["evidence"], acceptance[0] if acceptance else None)
    toolchain = None
    if worker_tools:
        try:
            toolchain = worker_tools(repo, task.id)
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            shutil.rmtree(repo / "target", ignore_errors=True)
            raise WorkerStartupFailure(f"Worker toolchain setup failed: {error}") from error
    if toolchain:
        prompt += (" The pinned Rust toolchain is on PATH with an offline registry (network disabled; "
                   "build output goes to the ignored target/ directory). Before reporting, run "
                   "`cargo fmt --all` and the task's targeted tests with `cargo test --offline "
                   "--locked -p <affected crate>`, fix what fails, and report the commands and results. "
                   "npm, playwright and the host user bus remain unavailable; do NOT return decision "
                   "blocked for them. The independent offline gates rerun every check before review.")
    else:
        prompt += (" Build and test runtimes, dependencies, browsers, and the host user bus are "
                   "isolated from the editor. Do NOT return decision blocked merely because cargo, "
                   "rustc, npm, playwright, or systemd is unavailable in the editor environment. "
                   "Hand completed code and tests to the coordinator with decision implemented and "
                   "list unexecuted checks. The independent offline gates run them before review. "
                   "Report missing implementation separately.")
    transition(db, task.id, "IN_PROGRESS", "provider attempt started" + acceptance_note(root, task.id, base),
               base=base, unit=unit)
    try:
        extra = {"toolchain": toolchain} if toolchain else {}
        report, provider_facts = provider(repo, prompt, "edit", schema, output, unit, scopes, **extra)
    except (WorkerStartupFailure, ProviderUnavailable):
        raise
    except (ValueError, TimeoutError, OSError, subprocess.SubprocessError) as error:
        raise ProviderInvocationFailure(str(error)) from error
    finally:
        if toolchain:
            shutil.rmtree(repo / "target", ignore_errors=True)
    detail = bounded_summary(report.get("summary"))
    if report.get("decision") == "blocked":
        if row["attempts"] < 2 and re.search(r"\b(cargo|rustc|npm|node|playwright|toolchain|absent|not found)\b", detail, re.I):
            raise ValueError(f"Worker returned premature environment block; implement code and return implemented: {detail}")
        transition(db, task.id, "BLOCKED", detail)
        return
    if report.get("decision") != "implemented":
        raise ValueError(f"Implementation did not report completion: {detail}")
    transition(db, task.id, "IMPLEMENTED", detail, base=base, unit=unit)
    verify_candidate(root, db, task, check, scopes, base, unit, attempt, provider_facts, formatter)
    finish_review(root, db, task, state(db, task.id), provider)


def acceptance_note(root, task_id, base):
    """Journal suffix naming the frozen acceptance input; never raises.

    A lookup failure here does not bypass H1: finish_review reads the file again and keeps
    the candidate in review wait if it still cannot.
    """
    try:
        found = acceptance_at(root, task_id, base)
    except AcceptanceUnusable as error:
        return f"; acceptance file unusable: {bounded_summary(str(error))}"
    except (OSError, subprocess.SubprocessError) as error:
        return f"; acceptance lookup failed: {bounded_summary(str(error))}"
    return f"; acceptance {ACCEPTANCE_DIR}/{task_id}.md sha256={found[1]}" if found else ""


def verify_candidate(root, db, task, check, scopes, base, unit, attempt, provider_facts, formatter, origin="codex"):
    """Commit the attempt's change, run the fixed gates and leave the candidate in REVIEW_WAIT."""
    repo = attempt / "work"
    if head(repo) != base:
        raise ValueError("The worker changed Git history")
    changed = changed_files(repo, scopes)
    if not changed:
        raise ValueError("No allowed change was produced")
    git(repo, "add", "--", *changed)
    git(repo, "diff", "--cached", "--check")
    git(repo, "commit", "-m", f"feat: complete {task.id}",
        "-m", f"{task.title}\n\nDevDeck-Task: {task.id}\nDevDeck-Attempt: {unit}\nDevDeck-Origin: {origin}")
    patch = attempt / "change.patch"
    patch.write_bytes(git(repo, "diff", "--binary", base, head(repo), "--"))
    check_repo = attempt / "verified"
    clone(repo, check_repo, head(repo))
    try:
        checks = check(root, check_repo, task.id)
    except ValueError as error:
        if formatter is None or not is_formatting_failure(error):
            raise
        # Formatting alone never costs the attempt: normalise once inside the same attempt and
        # rerun every gate, including `cargo fmt --all -- --check`, on the normalised candidate.
        # rustfmt runs in the offline sandbox on a copy; only its diff is applied here.
        formatting = attempt / "rustfmt.patch"
        formatting.write_bytes(formatter(check_repo))
        shutil.rmtree(check_repo)
        if not formatting.stat().st_size:
            raise ValueError(f"Formatting normalisation changed nothing after: {error}") from error
        git(repo, "apply", "--check", str(formatting))
        git(repo, "apply", str(formatting))
        check_patch_paths(repo, formatting, scopes)
        formatted = changed_files(repo, scopes)
        if not formatted:
            raise ValueError(f"Formatting normalisation changed nothing after: {error}") from error
        git(repo, "add", "--", *formatted)
        git(repo, "commit", "-m", f"style: normalise {task.id} formatting",
            "-m", f"DevDeck-Task: {task.id}\nDevDeck-Attempt: {unit}\nDevDeck-Origin: coordinator-rustfmt")
        changed = sorted(set(changed) | set(formatted))
        patch.write_bytes(git(repo, "diff", "--binary", base, head(repo), "--"))
        note(db, task.id, f"Formatting-only gate failure normalised with cargo fmt --all ({', '.join(formatted)}); "
                          f"full gates rerun once; formatting is not charged as an implementation failure: "
                          f"{bounded_summary(str(error))[:600]}")
        clone(repo, check_repo, head(repo))
        checks = check(root, check_repo, task.id)
    candidate = head(repo)
    private_write(attempt / "verification.json", json.dumps({
        "checks": checks, "paths": changed, "provider": provider_facts,
    }) + "\n")
    transition(db, task.id, "REVIEW_WAIT", "Candidate verified; independent review pending",
               base=base, candidate=candidate, patch=str(patch), unit=unit)


def finish_review(root, db, task, row, provider):
    base, candidate = row["base"], row["candidate"]
    patch = Path(row["patch"])
    attempt = patch.parent
    check_repo = attempt / "verified"
    if head(root) != base or head(check_repo) != candidate or not clean(check_repo):
        raise ValueError("Pending review candidate or integration base changed")
    verification = json.loads((attempt / "verification.json").read_text())
    try:
        acceptance = acceptance_at(root, task.id, base)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        # A present but unusable or unreadable frozen list must never fall back to open-ended review.
        raise ReviewUnavailable(f"Acceptance file unusable; candidate retained: {error}") from error
    schema, output = attempt / "review-schema.json", attempt / "report.json"
    schema.write_text(json.dumps(REVIEW_SCHEMA_WITH_BASIS if acceptance else REVIEW_SCHEMA))
    output.unlink(missing_ok=True)
    ledger_path = attempt.parent / f"{task.id.lower()}-findings.md"
    ledger = ledger_path.read_text(errors="replace") if ledger_path.is_file() and not ledger_path.is_symlink() else None
    prompt = reviewer_prompt(task, base, verification["checks"], verification["paths"], ledger,
                             acceptance[0] if acceptance else None)
    if len(prompt.encode()) > PROMPT_LIMIT:
        raise ReviewUnavailable(f"Reviewer prompt exceeds {PROMPT_LIMIT} bytes; candidate retained")
    try:
        review, reviewer_facts = provider(check_repo, prompt, "review", schema, output, row["unit"] + "-review")
    except ReviewUnavailable:
        output.unlink(missing_ok=True)
        raise
    except (ValueError, TimeoutError, OSError, subprocess.SubprocessError) as error:
        output.unlink(missing_ok=True)
        raise ReviewUnavailable("Independent review transport failed; candidate retained") from error
    downgrades = []
    try:
        if acceptance:
            classify_review(review, FINDING_WITH_BASIS)  # validate the report as returned
            review, downgrades = apply_acceptance(review, acceptance[2])
            decision, blocking, follow_ups = classify_review(review, FINDING_WITH_BASIS)
        else:
            decision, blocking, follow_ups = classify_review(review)
    except ValueError as error:
        raise ReviewUnavailable(f"Independent review report is inconsistent; candidate retained: {error}") from error
    for item, reason in downgrades:
        note(db, task.id, f"Review finding downgraded BLOCKING -> FOLLOW-UP (owner BACKLOG; acceptance "
                          f"sha256={acceptance[1]}): {reason}: {bounded_summary(item.get('summary'))}")
    summary = bounded_summary(review.get("summary"))
    for item in blocking + follow_ups:
        note(db, task.id, f"Review finding: {bounded_summary(finding_text([item]))}")
    if decision == "blocked":
        transition(db, task.id, "BLOCKED", summary,
                   base=base, candidate=candidate, patch=str(patch), unit=row["unit"], clear_candidate=True)
        return
    if decision != "accept":
        listed = bounded_summary(finding_text(blocking)) if blocking else summary
        raise ReviewRepairRequired(f"Independent review requires repair: {listed}")
    if head(root) != base or not clean(root) or not clean(check_repo):
        raise ValueError("The integration or verification checkout changed during the attempt")
    git(root, "fetch", "--no-tags", "--no-write-fetch-head", str(attempt / "work"), candidate)
    evidence = {
        "checks": verification["checks"], "candidate": candidate, "base": base,
        "paths": verification["paths"], "patch_sha256": artifact_id(patch),
        "provider": verification["provider"], "review": reviewer_facts,
        "follow_ups": [{key: bounded_summary(value) for key, value in item.items()} for item in follow_ups],
    }
    private_write(attempt / "evidence.json", json.dumps(evidence, indent=2) + "\n")
    transition(db, task.id, "IN_REVIEW", f"Candidate checks and fresh review passed; evidence {attempt.name}"
               + (f"; {len(follow_ups)} follow-up(s) recorded" if follow_ups else ""),
               base=base, candidate=candidate, patch=str(patch), clear_candidate=True)


def integrate(root, db, row, check):
    candidate = row["candidate"]
    current = head(root)
    if not clean(root):
        raise RuntimeError("Integration branch changed outside its checkpoint")
    if integration_position(row, current) == "pending":
        git(root, "merge", "--ff-only", candidate)
    outcome = check(root, root, row["id"])
    transition(db, row["id"], "DONE", f"{row['evidence']}; integrated {candidate[:12]}; {outcome}")


def drive(root, directory, db, graph, check, scope=task_scope, provider=dispatch, project=write_register, preflight=None,
          formatter=None, worker_tools=None):
    for row in db.execute("SELECT * FROM tasks WHERE status NOT IN ('DONE','TODO','BLOCKED')").fetchall():
        if row["status"] == "IN_REVIEW":
            integrate(root, db, row, check)
        elif row["status"] == "REVIEW_WAIT":
            try:
                finish_review(root, db, graph[row["id"]], row, provider)
            except ReviewUnavailable:
                (directory / "stop").touch()
                return "STOPPED"
            except ReviewRepairRequired as error:
                if supervisor_candidate(db, row["id"]):
                    # A rejected supervisor candidate is never handed to an edit worker.
                    transition(db, row["id"], "BLOCKED", REJECTED + bounded_summary(str(error)), clear_candidate=True)
                else:
                    transition(db, row["id"], "TODO" if row["attempts"] < ATTEMPTS else "BLOCKED",
                               bounded_summary(str(error)))
            except ValueError as error:
                supervisor = bool(supervisor_candidate(db, row["id"]))
                transition(db, row["id"], "BLOCKED", (REJECTED if supervisor else "") + bounded_summary(str(error)),
                           clear_candidate=supervisor)
            else:
                updated = state(db, row["id"])
                if updated["status"] == "IN_REVIEW":
                    integrate(root, db, updated, check)
        else:
            service_stop(row["unit"])
            if row["unit"]:
                service_stop(row["unit"] + "-review")
            refund = row["status"] in {"IN_PROGRESS", "INTERRUPTED"}
            try:
                patch = preserve_interrupted_edit(root, directory, row, scope(row["id"]))
                note = "Recovered interrupted attempt without accepting its changes"
                if patch:
                    note += f"; preserved {patch.name} in {patch.parent.name}"
                charged = row["status"] == "IMPLEMENTED"
                exhausted = charged and row["attempts"] >= ATTEMPTS
                if exhausted:
                    note += "; implementation budget exhausted"
                transition(db, row["id"], "BLOCKED" if exhausted else "TODO", note, refund=refund)
            except (ValueError, OSError, subprocess.SubprocessError) as error:
                transition(db, row["id"], "BLOCKED",
                           f"Interrupted checkout needs inspection: {bounded_summary(str(error))}", refund=refund)
    project(root, db)
    while True:
        if (directory / "stop").exists():
            return "STOPPED"
        available = ready(db, graph)
        if not available:
            return "RELEASE READY" if all(state(db, key)["status"] == "DONE" for key in graph) else "BLOCKED"
        key = available[0]
        task = graph[key]
        if preflight:
            try:
                preflight(root, key)
            except (ValueError, OSError, subprocess.SubprocessError, TimeoutError) as error:
                transition(db, key, "BLOCKED", f"Environment preflight: {bounded_summary(str(error))}")
                project(root, db)
                continue
        try:
            attempt_task(root, directory, db, task, check, scope(key), provider, formatter, worker_tools)
        except ReviewUnavailable:
            (directory / "stop").touch()
            return "STOPPED"
        except ProviderUnavailable as error:
            row = state(db, key)
            try:
                patch = preserve_interrupted_edit(root, directory, row, scope(key))
                saved = f"; partial patch {patch.parent.name}" if patch else ""
            except (ValueError, OSError, subprocess.SubprocessError) as preserve_error:
                saved = f"; checkout needs inspection: {bounded_summary(str(preserve_error))}"
            transition(db, key, "TODO", f"Stopped for supervisor: {bounded_summary(str(error))}{saved}",
                       refund=True)
            (directory / "stop").touch()
            return "STOPPED"
        except WorkerStartupFailure as error:
            charged = state(db, key)["status"] == "IN_PROGRESS"
            transition(db, key, "BLOCKED", f"Worker startup failed before provider work: {bounded_summary(str(error))}",
                       refund=charged)
        except ProviderInvocationFailure as error:
            row = state(db, key)
            try:
                patch = preserve_interrupted_edit(root, directory, row, scope(key))
                saved = f"; partial patch {patch.parent.name}" if patch else ""
            except (ValueError, OSError, subprocess.SubprocessError) as preserve_error:
                saved = f"; checkout needs inspection: {bounded_summary(str(preserve_error))}"
            transition(db, key, "BLOCKED",
                       f"Provider unavailable before completed report: {bounded_summary(str(error))}{saved}",
                       refund=True)
        except (ValueError, TimeoutError, OSError, subprocess.SubprocessError) as error:
            row = state(db, key)
            try:
                patch = preserve_interrupted_edit(root, directory, row, scope(key))
                progress = hashlib.sha256(patch.read_bytes()).hexdigest()[:16] if patch else "none"
            except (ValueError, OSError, subprocess.SubprocessError) as preserve_error:
                progress = "uninspectable"
                error = ValueError(f"{error}; checkout needs inspection: {preserve_error}")
            marker = f"[progress:{progress}]"
            note = f"{bounded_summary(str(error))} {marker}"
            repeated = sum(1 for event in db.execute(
                "SELECT 1 FROM events WHERE task=? AND detail=?", (key, note)
            ))
            first = db.execute(
                "SELECT MIN(at) FROM events WHERE task=? AND status IN ('TODO','BLOCKED') AND detail LIKE ?",
                (key, f"%{marker}%"),
            ).fetchone()[0]
            deadline = max(0, int(os.environ.get("DEVDECK_NO_PROGRESS_SECONDS", "3600")))
            age = db.execute("SELECT (julianday('now')-julianday(?))*86400", (first,)).fetchone()[0] if first else 0
            stalled = bool(deadline and first and age >= deadline)
            attempts_left = ATTEMPTS is None or row["attempts"] < ATTEMPTS
            if stalled:
                note = f"No progress deadline ({deadline}s) reached; materially different recovery required: {note}"
            if attempts_left and not stalled and progress != "uninspectable" and repeated < 2:
                transition(db, key, "TODO", note)
            else:
                transition(db, key, "BLOCKED", note)
        row = state(db, key)
        if row["status"] == "IN_REVIEW":
            try:
                integrate(root, db, row, check)
            except ValueError as error:
                transition(db, key, "BLOCKED", f"Post-integration check failed; commit preserved: {bounded_summary(str(error))}")
        project(root, db)


def config_run(db, digest, revision):
    identity = {"plan": digest, "coordinator": revision}
    with db:
        for key, value in identity.items():
            row = db.execute("SELECT value FROM run WHERE key=?", (key,)).fetchone()
            if row and row["value"] != value:
                raise ValueError(f"The {key} changed since the run was created (registered {row['value']}, observed {value}). Inspect the revision before registering an upgrade.")
            db.execute("INSERT OR IGNORE INTO run(key,value) VALUES (?,?)", (key, value))


PATCH_LIMIT = 16 * 1024 * 1024


def read_patch(path):
    """Read a bounded regular file without following a final symlink."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_size > PATCH_LIMIT:
            raise ValueError(f"Candidate patch is not a regular file of at most 16 MiB: {path}")
        with os.fdopen(fd, "rb") as stream:
            fd = None
            data = stream.read(PATCH_LIMIT + 1)
    finally:
        if fd is not None:
            os.close(fd)
    if not data or len(data) > PATCH_LIMIT:
        raise ValueError("Candidate patch is empty or larger than 16 MiB")
    return data


def patch_paths(repo, patch):
    """Every path a patch touches, including ones Git status would hide as ignored."""
    records = git(repo, "apply", "--numstat", "-z", str(patch)).split(b"\0")
    paths = []
    for record in records:
        if not record:
            continue
        fields = record.split(b"\t", 2)
        if len(fields) != 3 or not fields[2]:
            raise ValueError("Candidate patch renames or copies a path")
        paths.append(fields[2].decode("utf-8", "strict"))
    summary = git(repo, "apply", "--summary", str(patch)).decode(errors="replace")
    if re.search(r"^ (?:delete|rename|copy|mode change)", summary, re.M):
        raise ValueError("Candidate patch deletes, renames or changes the mode of a path")
    return paths


def check_patch_paths(repo, patch, scopes):
    """The applied patch must be visible to the scope, size and secret checks in full."""
    touched = set(patch_paths(repo, patch))
    visible = set(changed_files(repo, scopes))
    hidden = sorted(touched - visible)
    if hidden:
        raise ValueError(f"Patch touches ignored or unchecked paths: {', '.join(hidden)[:300]}")


def supervisor_origin(attempt):
    marker = attempt / "origin"
    return "-supervisor-" in attempt.name or (marker.is_file() and marker.read_text().strip() == "supervisor")


def validate_candidate(root, directory, key, path, scopes):
    """Check a supervisor patch against the integration HEAD and the task's write scope.

    The patch is read once into a private snapshot; the SHA-256, the trial apply and all
    later attempts use that snapshot. Returns (snapshot path, sha256, changed paths).
    """
    if not isinstance(path, Path) or not path.is_absolute():
        raise ValueError("--candidate requires an absolute patch path")
    data = read_patch(path)
    digest = hashlib.sha256(data).hexdigest()
    if not clean(root):
        raise ValueError("The integration checkout has uncommitted changes")
    store = directory / "supervisor-candidates"
    store.mkdir(mode=0o700, exist_ok=True)
    snapshot = store / f"{digest}.patch"
    snapshot.write_bytes(data)
    trial = directory / f"candidate-check-{uuid.uuid4().hex[:8]}"
    try:
        clone(root, trial, head(root))
        try:
            git(trial, "apply", "--check", str(snapshot))
        except subprocess.CalledProcessError as error:
            raise ValueError(f"Candidate patch does not apply to integration HEAD {head(root)[:12]}") from error
        git(trial, "apply", str(snapshot))
        try:
            changed = changed_files(trial, scopes)
            check_patch_paths(trial, snapshot, scopes)
        except ValueError as error:
            raise ValueError(f"Candidate patch leaves the approved write scope of {key}: {error}") from error
        if not changed:
            raise ValueError("Candidate patch changes nothing")
    except BaseException:
        snapshot.unlink(missing_ok=True)
        raise
    finally:
        shutil.rmtree(trial, ignore_errors=True)
    return snapshot, digest, changed


def requeue_tasks(db, graph, task_ids, *, candidate=None):
    """Move BLOCKED tasks to TODO. candidate=(path, sha256, paths) records a validated supervisor patch."""
    if not task_ids:
        raise ValueError("Requeue requires at least one task ID")
    if candidate and len(task_ids) != 1:
        raise ValueError("A supervisor candidate requeues exactly one task")
    if len(set(task_ids)) != len(task_ids):
        raise ValueError("Duplicate task IDs are not allowed")
    for key in task_ids:
        if not isinstance(key, str) or not re.fullmatch(TASK_ID, key):
            raise ValueError(f"Invalid task ID: {key!r}")
        if key not in graph:
            raise ValueError(f"Unknown task ID: {key}")
    db.execute("BEGIN IMMEDIATE")
    try:
        rows = []
        for key in task_ids:
            row = state(db, key)
            if row is None:
                raise ValueError(f"Task is not initialized: {key}")
            if row["status"] != "BLOCKED":
                raise ValueError(f"Task {key} is {row['status']}, not BLOCKED")
            if row["attempts"] >= ATTEMPTS:
                raise ValueError(f"Task {key} reached the attempt limit")
            rows.append((key, row))
        for key, row in rows:
            cursor = db.execute("UPDATE tasks SET status='TODO' WHERE id=? AND status='BLOCKED'", (key,))
            if cursor.rowcount != 1:
                raise ValueError(f"Task {key} is no longer BLOCKED")
            retained = f"; retained candidate={row['candidate']} patch={row['patch']}"
            db.execute("INSERT INTO events(task,status,detail) VALUES (?,?,?)",
                       (key, "TODO", f"Requeued from BLOCKED; preserved evidence: {row['evidence']}{retained}"))
            if candidate:
                path, digest, paths = candidate
                db.execute("INSERT OR REPLACE INTO supervisor_candidates(task,patch,sha256,paths) VALUES (?,?,?,?)",
                           (key, str(path), digest, json.dumps(paths)))
                db.execute("INSERT INTO events(task,status,detail) VALUES (?,?,?)", (
                    key, "TODO", f"Supervisor candidate queued; origin=supervisor sha256={digest} "
                                 f"patch={path} paths={','.join(paths)}"))
    except Exception:
        db.rollback()
        raise
    else:
        db.commit()


def main():
    from tools.devdeck_harness.gates import format_rust, preflight, verify, worker_toolchain
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["run", "resume", "status", "stop", "requeue"])
    parser.add_argument("task_ids", nargs="*")
    parser.add_argument("--candidate", type=Path,
                        help="requeue only: absolute path of a host-verified supervisor patch")
    parser.add_argument("--repo", required=True, type=Path)
    parser.add_argument("--state", required=True, type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    root, directory = args.repo.resolve(strict=True), args.state.resolve()
    if directory.is_relative_to(root) or directory == Path.home():
        parser.error("Use a private run directory outside the repository")
    directory.mkdir(mode=0o700, exist_ok=True, parents=True)
    if directory.stat().st_mode & 0o077:
        parser.error("Run directory must be private")
    if args.action == "stop":
        (directory / "stop").touch()
        return 0
    with open_journal(directory / "journal.db") as db:
        if args.action == "status":
            for item in db.execute("SELECT id,status,attempts,evidence FROM tasks ORDER BY rowid"):
                print(json.dumps(dict(item)))
            return 0
        with run_lock(directory):
            if args.action == "resume":
                (directory / "stop").unlink(missing_ok=True)
            graph, digest = load_graph(root)
            revision = hashlib.sha256(b"".join(path.read_bytes() for path in sorted(TOOLS.glob("*.py")))).hexdigest()
            try:
                config_run(db, digest, revision)
            except ValueError as error:
                print(error, file=sys.stderr)
                return 2  # Stable configuration failure; automatic restart cannot repair it.
            seed(db, graph)
            if args.action == "requeue":
                try:
                    candidate = None
                    if args.candidate is not None:
                        if len(args.task_ids) != 1 or args.task_ids[0] not in graph:
                            raise ValueError("A supervisor candidate requeues exactly one known task")
                        key = args.task_ids[0]
                        candidate = validate_candidate(root, directory, key, args.candidate, task_scope(key))
                    requeue_tasks(db, graph, args.task_ids, candidate=candidate)
                except ValueError as error:
                    print(error, file=sys.stderr)
                    return 2
                print(f"Requeued {len(args.task_ids)} task(s)")
                return 0
            if args.task_ids or args.candidate is not None:
                parser.error("Task IDs and --candidate are accepted only for requeue")
            if any(state(db, key)["status"] != "DONE" for key in ("HARNESS-001", "HARNESS-002", "HARNESS-003")):
                raise ValueError("The three bootstrap harness gates must be verified before product execution")
            if state(db, "HARNESS-004")["status"] != "DONE":
                if not re.fullmatch(r"[0-9a-f]{32}", os.environ.get("INVOCATION_ID", "")):
                    raise ValueError("Initial launch must be a managed systemd user service")
                transition(db, "HARNESS-004", "DONE", f"Managed user service started; verified runner SHA-256 {revision}")
            outcome = drive(root, directory, db, graph, verify, preflight=preflight, formatter=format_rust,
                            worker_tools=worker_toolchain)
            private_write(directory / "status.json", json.dumps({"outcome": outcome, "head": head(root)}) + "\n")
            print(outcome)
            return 0 if outcome in {"RELEASE READY", "STOPPED"} else 2


if __name__ == "__main__":
    # Run the package module so classes shared with gates.py have one identity.
    from tools.devdeck_harness import coordinator
    sys.exit(coordinator.main())
