"""Trusted build commands used by the development coordinator."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import uuid

from tools.devdeck_harness.coordinator import git, invoke


def rust_toolchain():
    cargo = shutil.which("cargo")
    if cargo and (Path(cargo).resolve().parent / "rustc").exists():
        tool = Path(cargo).resolve().parent.parent
        cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry"
        if (cache / "src").is_dir() and (tool / "lib/rustlib").is_dir():
            return tool, cache
    for seed in sorted(Path("/tmp").glob("devdeck-tools.*")):
        for tool in (seed / "rustup/toolchains").glob("stable-*"):
            cache = seed / "cargo/registry"
            if (tool / "bin/cargo").is_file() and (cache / "src").is_dir():
                return tool, cache
    raise ValueError("A local Rust toolchain and offline Cargo cache are required")


def run_check(repo, command, *, frontend=None, rust=None):
    mounts = ["--ro-bind", str(repo), "/repo"]
    if frontend:
        node, modules = frontend
        mounts += ["--ro-bind", str(node), "/node", "--ro-bind", str(modules), "/modules"]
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
        *mounts, "--clearenv", "--setenv", "HOME", "/tmp/home",
        "--setenv", "PATH", "/rust/bin:/node/bin:/usr/bin",
        "--setenv", "CARGO_HOME", "/tmp/cargo", "--setenv", "CARGO_TARGET_DIR", "/tmp/target",
        "--setenv", "SHELL", "/bin/sh", "--setenv", "CI", "true", "--setenv", "CARGO_INCREMENTAL", "0",
        "--setenv", "TMPDIR", "/tmp", "--setenv", "npm_config_offline", "true",
        "--setenv", "NODE_OPTIONS", "--disable-wasm-trap-handler --max-old-space-size=512",
        "--chdir", "/repo", "/usr/bin/prlimit",
        "--cpu=1150", "--as=34359738368" if frontend else "--as=4294967296",
        "--nproc=256", "--fsize=268435456", "--nofile=8192", "--", *command,
    ]
    code, stdout, stderr = invoke(args, timeout=1200, unit=f"devdeck-attempt-{uuid.uuid4().hex}")
    result = (stdout + stderr).decode(errors="replace")
    if code:
        lines = [line for line in result.splitlines() if re.search(r"bwrap:|error|fail|No tests|could not", line, re.I)]
        raise ValueError(f"Independent check exit {code}: {' '.join(lines[-5:])[:850]}")
    return result


def verify(integration, repo, key):
    if key in {"TASK-019", "TASK-023", "TASK-026", "TASK-027", "TASK-028", "TASK-029"}:
        return evidence_check(repo, key)
    number = int(key.split("-")[1])
    outcomes = []
    if number in {6, 7, 8, 9, 10, 13, 14, 15, 16, 17, 18, 20, 21, 22, 24, 25}:
        result = run_check(repo, ["/usr/bin/bash", "-ec",
            'mkdir -p /tmp/cargo; cp -a /registry /tmp/cargo/registry; cargo fmt --all -- --check; '
            'cargo clippy --locked --offline --jobs 2 --all-targets -- -D warnings; '
            'cargo test --locked --offline --jobs 2 -- --test-threads=1'], rust=rust_toolchain())
        passed = sum(map(int, re.findall(r"test result: ok\. (\d+) passed", result)))
        if passed < 6:
            raise ValueError("Cargo did not run the six baseline tests")
        outcomes.append(f"cargo fmt/clippy/test passed ({passed} tests)")
    if number in {6, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 21, 22, 24, 25}:
        node = Path(shutil.which("node") or "node").resolve(strict=True).parent.parent
        installed = integration / "apps/desktop/node_modules"
        if not installed.is_dir():
            raise ValueError("A matching approved frontend dependency cache is required")
        if (integration / "apps/desktop/package-lock.json").read_bytes() != (repo / "apps/desktop/package-lock.json").read_bytes():
            raise ValueError("Changed frontend lockfile requires a freshly verified dependency cache")
        result = run_check(repo, ["/usr/bin/bash", "-ec",
            'npm run build -- --configLoader runner --outDir /tmp/devdeck-dist; '
            'npm test -- --output /tmp/devdeck-playwright --reporter=json'],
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


def evidence_check(repo, key):
    path = repo / "tools/devdeck_verify" / f"{key.lower()}.py"
    if not path.is_file():
        raise ValueError(f"Missing executable validation for {key} in the authorized fixture or Fedora runner")
    # The candidate's executable check runs without account credentials or access
    # to the user desktop. A fresh reviewer validates the asserted behavior.
    result = run_check(repo, ["python3", f"/repo/tools/devdeck_verify/{path.name}"])
    if f"{key} PASS" not in result.splitlines():
        raise ValueError(f"Verification did not report the required {key} PASS marker")
    return f"{key} validation exited zero"
