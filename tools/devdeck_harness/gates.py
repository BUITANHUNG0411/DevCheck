"""Trusted build commands used by the development coordinator."""
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import uuid

from tools.devdeck_harness.coordinator import FormattingFailure, invoke


RUST = {6, 7, 8, 9, 10, 13, 14, 15, 16, 17, 18, 20, 21, 22, 24, 25, 30}  # 30: split from 9 (plan amendment Q)
FRONTEND = {6, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 21, 22, 24, 25}


def rust_toolchain():
    personal_cache = Path.home() / ".cargo/registry"
    cargo = shutil.which("cargo")
    if cargo and (Path(cargo).resolve().parent / "rustc").exists():
        tool = Path(cargo).resolve().parent.parent
        cache = personal_cache if (personal_cache / "src").is_dir() else Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry"
        if (cache / "src").is_dir() and (tool / "lib/rustlib").is_dir():
            return tool, cache
    for seed in sorted(Path("/tmp").glob("devdeck-tools.*")):
        if seed.is_symlink() or seed.stat().st_uid != os.getuid() or seed.stat().st_mode & 0o077:
            continue
        for tool in (seed / "rustup/toolchains").glob("stable-*"):
            cache = personal_cache if (personal_cache / "src").is_dir() else seed / "cargo/registry"
            if (tool / "bin/cargo").is_file() and (cache / "src").is_dir():
                return tool, cache
    raise ValueError("A local Rust toolchain and offline Cargo cache are required")


def frontend_runtime(integration):
    binary = shutil.which("node") or str(Path.home() / ".local/bin/node")
    node = Path(binary).resolve(strict=True).parent.parent
    modules = integration / "apps/desktop/node_modules"
    if not modules.is_dir():
        raise ValueError("Provision the locked apps/desktop/node_modules dependency cache")
    return node, modules


def preflight(root, key):
    manager = subprocess.run(["systemctl", "--user", "show", "--property=Version", "--value"],
                             capture_output=True, text=True, timeout=10)
    if manager.returncode or not manager.stdout.strip():
        raise ValueError("systemctl --user cannot reach the runner's user manager")
    number = int(key.split("-")[1])
    if number in RUST:
        if number >= 7:
            try:
                run_host_check(root, ["/bin/sh", "-ec", "test -r /sys/fs/cgroup/cgroup.controllers && "
                                      "systemctl --user show --property=Version --value"])
            except ValueError as error:
                raise ValueError("PTY acceptance requires a disposable Fedora user manager and "
                                 "delegated cgroup v2 inside the verification environment") from error
        run_check(root, ["/bin/sh", "-ec", "cargo --version && rustc --version"], rust=rust_toolchain())
    if number in FRONTEND:
        command = "node --version && npm --version"
        if number >= 11:
            # Exercise the locked browser and shared libraries inside the actual gate.
            command += """ && node -e "require('playwright').chromium.launch().then(b => b.close())" """
        run_check(root, ["/bin/sh", "-ec", command], frontend=frontend_runtime(root))


def run_host_check(repo, command, *, rust=None, rustfmt_check=False):
    gate_root = Path.home() / ".local/state/devdeck/host-gates"
    gate_root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="devdeck-host-gate-", dir=gate_root) as tmp:
        tmp_path = Path(tmp)
        env = {
            "HOME": str(Path.home()),
            "PATH": f"{Path.home() / '.local/bin'}:/usr/bin",
            "LANG": "C.UTF-8",
            "CI": "true",
            "CARGO_INCREMENTAL": "0",
            "TMPDIR": tmp,
            "npm_config_offline": "true",
        }
        for key in ("XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        if rust:
            tool, registry = rust
            cargo_home = tmp_path / "cargo"
            cargo_home.mkdir()
            shutil.copytree(registry, cargo_home / "registry", symlinks=True)
            env["PATH"] = f"{tool / 'bin'}:{env['PATH']}"
            env["CARGO_HOME"] = str(cargo_home)
            env["CARGO_TARGET_DIR"] = str(tmp_path / "target")
        env_args = [
            "/usr/bin/env", "-C", str(repo), "-i",
            f"HOME={Path.home()}",
            f"PATH={env['PATH']}",
            "LANG=C.UTF-8",
            "CI=true",
            "CARGO_INCREMENTAL=0",
            f"TMPDIR={tmp}",
            "npm_config_offline=true",
        ]
        for key in ("XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "CARGO_HOME", "CARGO_TARGET_DIR"):
            if env.get(key):
                env_args.append(f"{key}={env[key]}")
        code, stdout, stderr = invoke([*env_args, *command], timeout=1200,
                                      unit=f"devdeck-attempt-{uuid.uuid4().hex}", scratch=repo)
        result = (stdout + stderr).decode(errors="replace")
        # The rustfmt check alone, judged on its complete output: exit 1, diffs on stdout,
        # and no error line on either stream (parse failures report `error`).
        formatting = (rustfmt_check and code == 1 and b"Diff in " in stdout
                      and not re.search(rb"(?mi)^\s*error\b", stdout + stderr))
        if code:
            raw = f"$ {' '.join(command)}\nexit {code}\n--- stdout\n".encode() + stdout + b"\n--- stderr\n" + stderr
            streams = stdout.decode(errors="replace").splitlines() + stderr.decode(errors="replace").splitlines()
            # Match diagnostic markers at line start, never words inside source or test text.
            lines = [line for line in streams
                     if re.match(r"\s*(?:(?i:error)(?:\[\w+\])?:|Diff in |test .+ \.\.\. FAILED|thread '.+' panicked|"
                                 r"---- .+ ----|failures:|No tests|.*: (?:command )?not found)", line)]
            message = (f"Independent check exit {code} ({command[-1][:120]}): "
                       f"{' | '.join(lines[-8:])[:850] or 'no diagnostic marker matched; see raw log'}")
            # Name the raw log after the stable message so repeated failures keep an identical note.
            log = gate_root / f"failed-{hashlib.sha256(message.encode()).hexdigest()[:16]}.log"
            try:
                log.write_bytes(raw)
            except OSError:
                pass  # The gate failure stays authoritative; the note must not depend on log I/O.
            if formatting:
                raise FormattingFailure(f"{message} [raw log {log.name}]")
            raise ValueError(f"{message} [raw log {log.name}]")
        return result


def run_check(repo, command, *, frontend=None, rust=None):
    mounts = ["--ro-bind", str(repo), "/repo"]
    if frontend:
        node, modules = frontend
        mounts += ["--ro-bind", str(node), "/node", "--ro-bind", str(modules), "/modules"]
        browsers = Path.home() / ".cache/ms-playwright"
        if browsers.is_dir():
            mounts += ["--ro-bind", str(browsers), "/browsers",
                       "--setenv", "PLAYWRIGHT_BROWSERS_PATH", "/browsers"]
        if Path("/etc/fonts").is_dir():
            mounts += ["--ro-bind", "/etc/fonts", "/etc/fonts"]
        command = [
            "/usr/bin/bash", "-ec", 'set -o pipefail; mkdir /tmp/desktop; '
            'tar -C /repo/apps/desktop --exclude=./node_modules --exclude=./dist -cf - . '
            '| tar -C /tmp/desktop -xf -; cp -a /modules /tmp/desktop/node_modules; '
            'cd /tmp/desktop; exec "$@"', "devdeck-frontend-check", *command,
        ]
    if rust:
        tool, registry = rust
        mounts += ["--ro-bind", str(tool), "/rust", "--ro-bind", str(registry), "/registry"]
    args = [
        "bwrap", "--unshare-all", "--new-session", "--die-with-parent",
        "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
        "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
        "--proc", "/proc", "--remount-ro", "/proc", "--dev", "/dev",
        "--size", "2147483648", "--tmpfs", "/tmp", "--dir", "/tmp/home",
        "--clearenv", *mounts, "--setenv", "HOME", "/tmp/home",
        "--setenv", "PATH", "/rust/bin:/node/bin:/usr/bin",
        "--setenv", "CARGO_HOME", "/tmp/cargo", "--setenv", "CARGO_TARGET_DIR", "/tmp/target",
        "--setenv", "SHELL", "/bin/sh", "--setenv", "CI", "true", "--setenv", "CARGO_INCREMENTAL", "0",
        "--setenv", "TMPDIR", "/tmp", "--setenv", "npm_config_offline", "true",
        "--setenv", "NODE_OPTIONS", "--disable-wasm-trap-handler --max-old-space-size=512",
        "--chdir", "/repo", "/usr/bin/prlimit",
        # Chromium reserves a large sparse address range. The enclosing service caps RAM at 8 GiB.
        "--cpu=1150", "--as=4398046511104" if frontend else "--as=4294967296",
        "--nproc=256", "--fsize=268435456", "--nofile=8192", "--", *command,
    ]
    code, stdout, stderr = invoke(args, timeout=1200, unit=f"devdeck-attempt-{uuid.uuid4().hex}")
    result = (stdout + stderr).decode(errors="replace")
    if code:
        lines = [line for line in result.splitlines() if re.search(r"bwrap:|error|fail|No tests|could not|not found|doesn.t exist", line, re.I)]
        raise ValueError(f"Independent check exit {code}: {' '.join((lines or result.splitlines())[-8:])[:850]}")
    return result


def verify(integration, repo, key):
    if key in {"TASK-019", "TASK-023", "TASK-026", "TASK-027", "TASK-028", "TASK-029"}:
        return evidence_check(repo, key)
    number = int(key.split("-")[1])
    outcomes = []
    if number in RUST:
        if number >= 7:
            # Run the rustfmt check on its own first so a formatting-only failure is
            # identified from that command's complete output. The full gate below is unchanged.
            run_host_check(repo, ["/usr/bin/bash", "-ec", "cargo fmt --all -- --check"],
                           rust=rust_toolchain(), rustfmt_check=True)
            result = run_host_check(repo, ["/usr/bin/bash", "-ec",
                'cargo fmt --all -- --check; '
                'cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings; '
                'cargo test --locked --offline --jobs 2 -- --test-threads=1'], rust=rust_toolchain())
        else:
            result = run_check(repo, ["/usr/bin/bash", "-ec",
                'mkdir -p /tmp/cargo; cp -a /registry /tmp/cargo/registry; cargo fmt --all -- --check; '
                'cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings; '
                'cargo test --locked --offline --jobs 2 -- --test-threads=1'], rust=rust_toolchain())
        passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed", result)))
        if passed < 6:
            raise ValueError("Cargo did not run the six baseline tests")
        outcomes.append(f"cargo fmt/clippy/test passed ({passed} tests)")
    if number in FRONTEND:
        node, installed = frontend_runtime(integration)
        if (integration / "apps/desktop/package-lock.json").read_bytes() != (repo / "apps/desktop/package-lock.json").read_bytes():
            raise ValueError("Changed frontend lockfile requires a freshly verified dependency cache")
        result = run_check(repo, ["/usr/bin/bash", "-ec",
            'npm run build -- --configLoader runner --outDir /tmp/devdeck-dist; '
            'npm test -- --workers=1 --output /tmp/devdeck-playwright --reporter=json'],
            frontend=(node, installed))
        stats = re.findall(r'"expected"\s*:\s*(\d+)', result)
        if not stats or int(stats[-1]) == 0:
            raise ValueError("Playwright did not report any successful tests")
        outcomes.append(f"Vite/Playwright passed ({stats[-1]} tests)")
    if number in {10, 12, 18, 20, 22, 24, 25}:
        pkg = subprocess.run(["pkg-config", "--exists", "gtk+-3.0", "webkit2gtk-4.1",
                              "javascriptcoregtk-4.1", "libsoup-3.0"], check=False)
        if pkg.returncode or not shutil.which("WebKitWebDriver") or not shutil.which("tauri-driver"):
            raise ValueError("Fedora GTK/WebKitGTK development packages and both WebDriver executables are required")
        outcomes.append(evidence_check(repo, key))
    return "; ".join(outcomes)


PATCH_BEGIN, PATCH_END = "--- devdeck rustfmt patch begin ---", "--- devdeck rustfmt patch end ---"


def format_rust(repo):
    """Return the `cargo fmt --all` diff for a candidate checkout.

    rustfmt runs in the offline Bubblewrap sandbox on a private copy of the read-only
    checkout, with the toolchain read-only and no host home or session bus. Only the
    resulting diff leaves the sandbox; the coordinator validates it before applying it.
    """
    output = run_check(repo, ["/usr/bin/bash", "-ec",
        'mkdir -p /tmp/cargo; cp -a /registry /tmp/cargo/registry; cp -a /repo /tmp/work; cd /tmp/work; '
        'cargo fmt --all 1>&2; '
        f'echo "{PATCH_BEGIN}"; git -c safe.directory=/tmp/work diff --binary; echo "{PATCH_END}"'],
        rust=pinned_toolchain(repo))
    match = re.search(re.escape(PATCH_BEGIN) + r"\n(.*?)" + re.escape(PATCH_END), output, re.S)
    if not match:
        raise ValueError("rustfmt normalisation produced no patch markers")
    return match[1].encode()


def pinned_toolchain(repo):
    """The local toolchain, refused unless it is the channel pinned in rust-toolchain.toml."""
    tool, registry = rust_toolchain()
    pinned = re.search(r'^channel\s*=\s*"([^"]+)"', (repo / "rust-toolchain.toml").read_text(), re.M)
    if not pinned or not tool.name.startswith(f"{pinned[1]}-"):
        raise ValueError(f"Toolchain {tool.name} does not match the pinned rust-toolchain.toml channel")
    return tool, registry


def worker_toolchain(repo, key):
    """Prepare the pinned Rust toolchain for a Rust task's edit worker, or return None.

    The toolchain stays read-only. CARGO_HOME (a private copy of the offline registry), the
    target directory and TMPDIR live in the checkout's ignored target/ directory, which the
    coordinator removes when the worker exits.
    """
    if int(key.split("-")[1]) not in RUST:
        return None
    tool, registry = pinned_toolchain(repo)
    target = repo / "target"
    if target.exists() or target.is_symlink():
        raise ValueError("The worker checkout already has a target directory")
    shutil.copytree(registry, target / "cargo-home/registry", symlinks=True)
    (target / "tmp").mkdir()
    return {"tool": tool}


def evidence_check(repo, key):
    path = repo / "tools/devdeck_verify" / f"{key.lower()}.py"
    if not path.is_file():
        raise ValueError(f"Missing executable validation for {key} in the authorized fixture or Fedora runner")
    # Native WebDriver and RPM tasks need host WebKitWebDriver/tauri-driver/rpmbuild and rust toolchain.
    number = int(key.split("-")[1])
    if number in {10, 12, 18, 20, 22, 24, 25, 26, 27}:
        result = run_host_check(repo, ["python3", f"tools/devdeck_verify/{path.name}"], rust=rust_toolchain())
    else:
        # The candidate's executable check runs without account credentials or access
        # to the user desktop. A fresh reviewer validates the asserted behavior.
        result = run_check(repo, ["python3", f"/repo/tools/devdeck_verify/{path.name}"])
    if f"{key} PASS" not in result.splitlines():
        raise ValueError(f"Verification did not report the required {key} PASS marker")
    return f"{key} validation exited zero"
