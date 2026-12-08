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
MODELS = {"edit": ("gpt-6-luna", "medium"), "review": ("gpt-6.2-sol", "medium")}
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


def transition(db, key, status, evidence, *, base=None, candidate=None, patch=None, unit=None, refund=False):
    """Record a status change; refund returns the current attempt in the same transaction."""
    with db:
        db.execute("""
            UPDATE tasks SET status=?, evidence=?, base=?, candidate=?, patch=?, unit=?,
            attempts=MAX(attempts+?,0) WHERE id=?
        """, (status, evidence, base, candidate, patch, unit, int(status == "IN_PROGRESS") - int(refund), key))
        db.execute("INSERT INTO events(task,status,detail) VALUES (?,?,?)", (key, status, evidence))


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
           scopes=None, writable_output=None, atomic_parent_scopes=False):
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


def codex_args(repo, mode, allowed=(), tools=(), *, model=None, effort=None):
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
    fs = "{" + ",".join(f"{json.dumps(path)}={json.dumps(access)}" for path, access in runtime_paths.items()) + "}"
    return [
        str(binary), "exec", "-C", str(repo), "-m", model,
        "-c", f'model_reasoning_effort="{effort}"',
        "--ignore-user-config", "--json", "--color", "never",
        "-c", 'approval_policy="never"', "-c", "allow_login_shell=false",
        "-c", 'shell_environment_policy.inherit="none"', "-c", 'shell_environment_policy.set.PATH="/usr/bin"',
        "-c", 'web_search="disabled"',
        "-c", 'default_permissions="devdeck"',
        "-c", 'permissions.devdeck.extends=":read-only"',
        "-c", f"permissions.devdeck.filesystem={fs}",
        "-c", "permissions.devdeck.network.enabled=false",
    ]


def exec_codex(repo, prompt, mode, schema, output, unit, scopes=(), tools=(), timeout=2700,
               *, model=None, effort=None):
    if mode not in ROLE_ALLOWLIST:
        raise ValueError(f"Unsupported mode: {mode!r}")
    model, effort = model or MODELS[mode][0], effort or MODELS[mode][1]
    output.touch(exist_ok=False)
    command = codex_args(repo, mode, scopes if mode == "edit" else (), tools, model=model, effort=effort)
    command += ["--output-schema", str(schema), "-o", str(output), "-"]
    outer = ["/usr/bin/env", "-i", f"HOME={Path.home()}",
             "PATH=/usr/bin", "LANG=C.UTF-8", *command]
    code, stdout, stderr = invoke(outer, timeout=timeout, unit=unit, input_text=prompt, scratch=repo,
                                  cwd=repo, scopes=scopes if mode == "edit" else (),
                                  writable_output=output, atomic_parent_scopes=mode == "edit")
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


def dispatch(repo, prompt, mode, schema, output, unit, scopes=(), tools=(), timeout=2700):
    """Run the single authorized provider for a mode.

    The runner never switches provider. Quota, auth or a missing binary stops the run with the
    work preserved; the supervisor decides any fallback outside the runner.
    """
    if select_provider(mode) != "codex":
        raise ValueError(f"No runner path for mode {mode!r}")
    try:
        return exec_codex(repo, prompt, mode, schema, output, unit,
                          scopes if mode == "edit" else (), tools, timeout)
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

SCHEMA = {
    "type": "object", "properties": {
        "decision": {"type": "string", "enum": ["implemented", "accept", "repair", "blocked"]},
        "summary": {"type": "string"},
    }, "required": ["decision", "summary"], "additionalProperties": False,
}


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


def task_prompt(task, base, scopes, previous):
    return (
        f"Implement only {task.id} ({task.title}) at revision {base}. Read AGENTS.md, TASKS.md, "
        f"the matching requirements in docs/MASTER_PLAN.md, and existing implementation before editing. "
        f"Observable acceptance: {task.detail} Allowed write scope: {', '.join(scopes)}. "
        f"Previous coordinator finding: {previous[:1800] or 'none'}. "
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


def reviewer_prompt(task, base, checks, diff_paths):
    return (
        f"Independently review the checked-out candidate commit against {base} for {task.id}. "
        f"Observable acceptance: {task.detail} Candidate changes: {', '.join(diff_paths)}. "
        f"The coordinator's fixed commands finished as follows: {checks}. "
        "Inspect the actual git diff and connected code. Look for missing behavior, weak tests, "
        "security regressions, and changes outside the approved scope. The workspace is read-only. "
        "Return accept only when the entire task is evidenced. Return repair with the specific finding "
        "or blocked for a prerequisite the implementer cannot safely obtain."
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


def attempt_task(root, directory, db, task, check, scopes, provider=dispatch):
    row = state(db, task.id)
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
        previous = sorted(directory.glob(f"{task.id.lower()}-*/change.patch"),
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
    prompt = task_prompt(task, base, scopes, row["evidence"])
    prompt += (" Build and test runtimes, dependencies, browsers, and the host user bus are "
               "isolated from the editor. Do NOT return decision blocked merely because cargo, "
               "rustc, npm, playwright, or systemd is unavailable in the editor environment. "
               "Hand completed code and tests to the coordinator with decision implemented and "
               "list unexecuted checks. The independent offline gates run them before review. "
               "Report missing implementation separately.")
    transition(db, task.id, "IN_PROGRESS", "provider attempt started", base=base, unit=unit)
    try:
        report, provider_facts = provider(repo, prompt, "edit", schema, output, unit, scopes)
    except (WorkerStartupFailure, ProviderUnavailable):
        raise
    except (ValueError, TimeoutError, OSError, subprocess.SubprocessError) as error:
        raise ProviderInvocationFailure(str(error)) from error
    detail = bounded_summary(report.get("summary"))
    if report.get("decision") == "blocked":
        if row["attempts"] < 2 and re.search(r"\b(cargo|rustc|npm|node|playwright|toolchain|absent|not found)\b", detail, re.I):
            raise ValueError(f"Worker returned premature environment block; implement code and return implemented: {detail}")
        transition(db, task.id, "BLOCKED", detail)
        return
    if report.get("decision") != "implemented":
        raise ValueError(f"Implementation did not report completion: {detail}")
    transition(db, task.id, "IMPLEMENTED", detail, base=base, unit=unit)
    if head(repo) != base:
        raise ValueError("The worker changed Git history")
    changed = changed_files(repo, scopes)
    if not changed:
        raise ValueError("No allowed change was produced")
    git(repo, "add", "--", *changed)
    git(repo, "diff", "--cached", "--check")
    git(repo, "commit", "-m", f"feat: complete {task.id}",
        "-m", f"{task.title}\n\nDevDeck-Task: {task.id}\nDevDeck-Attempt: {unit}")
    candidate = head(repo)
    patch = attempt / "change.patch"
    patch.write_bytes(git(repo, "diff", "--binary", base, candidate, "--"))
    check_repo = attempt / "verified"
    clone(repo, check_repo, candidate)
    checks = check(root, check_repo, task.id)
    private_write(attempt / "verification.json", json.dumps({
        "checks": checks, "paths": changed, "provider": provider_facts,
    }) + "\n")
    transition(db, task.id, "REVIEW_WAIT", "Candidate verified; independent review pending",
               base=base, candidate=candidate, patch=str(patch), unit=unit)
    finish_review(root, db, task, state(db, task.id), provider)


def finish_review(root, db, task, row, provider):
    base, candidate = row["base"], row["candidate"]
    patch = Path(row["patch"])
    attempt = patch.parent
    check_repo = attempt / "verified"
    if head(root) != base or head(check_repo) != candidate or not clean(check_repo):
        raise ValueError("Pending review candidate or integration base changed")
    verification = json.loads((attempt / "verification.json").read_text())
    schema, output = attempt / "schema.json", attempt / "report.json"
    output.unlink(missing_ok=True)
    try:
        review, reviewer_facts = provider(
            check_repo, reviewer_prompt(task, base, verification["checks"], verification["paths"]),
            "review", schema, output, row["unit"] + "-review",
        )
    except ReviewUnavailable:
        output.unlink(missing_ok=True)
        raise
    except (ValueError, TimeoutError, OSError, subprocess.SubprocessError) as error:
        output.unlink(missing_ok=True)
        raise ReviewUnavailable("Independent review transport failed; candidate retained") from error
    if review.get("decision") == "blocked":
        transition(db, task.id, "BLOCKED", bounded_summary(review.get("summary")),
                   base=base, candidate=candidate, patch=str(patch), unit=row["unit"])
        return
    if review.get("decision") != "accept":
        raise ReviewRepairRequired(f"Independent review requires repair: {bounded_summary(review.get('summary'))}")
    if head(root) != base or not clean(root) or not clean(check_repo):
        raise ValueError("The integration or verification checkout changed during the attempt")
    git(root, "fetch", "--no-tags", "--no-write-fetch-head", str(attempt / "work"), candidate)
    evidence = {
        "checks": verification["checks"], "candidate": candidate, "base": base,
        "paths": verification["paths"], "patch_sha256": artifact_id(patch),
        "provider": verification["provider"], "review": reviewer_facts,
    }
    private_write(attempt / "evidence.json", json.dumps(evidence, indent=2) + "\n")
    transition(db, task.id, "IN_REVIEW", f"Candidate checks and fresh review passed; evidence {attempt.name}",
               base=base, candidate=candidate, patch=str(patch))


def integrate(root, db, row, check):
    candidate = row["candidate"]
    current = head(root)
    if not clean(root):
        raise RuntimeError("Integration branch changed outside its checkpoint")
    if integration_position(row, current) == "pending":
        git(root, "merge", "--ff-only", candidate)
    outcome = check(root, root, row["id"])
    transition(db, row["id"], "DONE", f"{row['evidence']}; integrated {candidate[:12]}; {outcome}")


def drive(root, directory, db, graph, check, scope=task_scope, provider=dispatch, project=write_register, preflight=None):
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
                transition(db, row["id"], "TODO" if row["attempts"] < ATTEMPTS else "BLOCKED",
                           bounded_summary(str(error)))
            except ValueError as error:
                transition(db, row["id"], "BLOCKED", bounded_summary(str(error)))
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
            attempt_task(root, directory, db, task, check, scope(key), provider)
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


def requeue_tasks(db, graph, task_ids):
    if not task_ids:
        raise ValueError("Requeue requires at least one task ID")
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
    except Exception:
        db.rollback()
        raise
    else:
        db.commit()


def main():
    from tools.devdeck_harness.gates import preflight, verify
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["run", "resume", "status", "stop", "requeue"])
    parser.add_argument("task_ids", nargs="*")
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
                    requeue_tasks(db, graph, args.task_ids)
                except ValueError as error:
                    print(error, file=sys.stderr)
                    return 2
                print(f"Requeued {len(args.task_ids)} task(s)")
                return 0
            if args.task_ids:
                parser.error("Task IDs are accepted only for requeue")
            if any(state(db, key)["status"] != "DONE" for key in ("HARNESS-001", "HARNESS-002", "HARNESS-003")):
                raise ValueError("The three bootstrap harness gates must be verified before product execution")
            if state(db, "HARNESS-004")["status"] != "DONE":
                if not re.fullmatch(r"[0-9a-f]{32}", os.environ.get("INVOCATION_ID", "")):
                    raise ValueError("Initial launch must be a managed systemd user service")
                transition(db, "HARNESS-004", "DONE", f"Managed user service started; verified runner SHA-256 {revision}")
            outcome = drive(root, directory, db, graph, verify, preflight=preflight)
            private_write(directory / "status.json", json.dumps({"outcome": outcome, "head": head(root)}) + "\n")
            print(outcome)
            return 0 if outcome in {"RELEASE READY", "STOPPED"} else 2


if __name__ == "__main__":
    sys.exit(main())
