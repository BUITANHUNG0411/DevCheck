#!/usr/bin/env python3
"""Build and verify the offline Fedora 45 DevDeck RPM candidate."""

import configparser
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
DESKTOP = Path("apps/desktop")
BINARY = "/usr/bin/devdeck-desktop"
ABOUT = "/usr/share/doc/devdeck/about.txt"
PLUGIN_DIR = "/usr/lib/DevDeck/gstreamer-1.0"
PLUGIN = f"{PLUGIN_DIR}/libgsttauriasset.so"
PLUGIN_DIRECTORIES = {"/usr/lib/DevDeck", PLUGIN_DIR}
ELFDEPS = "/usr/lib/rpm/elfdeps"
LIBRARY_PACKAGES = ("gtk3", "webkit2gtk4.1", "glibc", "glib2", "libgcc", "dbus-libs")
RUNTIME_PACKAGES = {*LIBRARY_PACKAGES, "bash", "git-core", "systemd", "coreutils",
                    "util-linux", "util-linux-core", "python3"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(*args):
    return subprocess.check_output(args, text=True)


def build_candidate(scratch):
    # Install from the npm lockfile in scratch so npm ci cannot replace a local
    # node_modules tree and the bundler cannot reuse an old dist, binary or RPM.
    workspace = scratch / "source"
    workspace.mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copy2(ROOT / name, workspace)
    shutil.copytree(ROOT / "crates", workspace / "crates")
    shutil.copytree(ROOT / DESKTOP, workspace / DESKTOP,
                    ignore=shutil.ignore_patterns("node_modules", "dist", "gen", "target", "tests"))

    target = scratch / "target"
    # npm requires different paths for these configs. Inherit HOME and any
    # npm_config_cache override so the offline install can use the existing cache.
    user_config = scratch / "user.npmrc"
    global_config = scratch / "global.npmrc"
    user_config.write_bytes(b"")
    global_config.write_bytes(b"")
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_NET_OFFLINE="true",
               npm_config_offline="true", npm_config_audit="false", npm_config_fund="false",
               npm_config_userconfig=str(user_config), npm_config_globalconfig=str(global_config))
    subprocess.run(["npm", "ci", "--offline", "--no-audit", "--no-fund"],
                   cwd=workspace / DESKTOP, env=env, check=True)
    subprocess.run(["npm", "run", "tauri", "--", "build", "--bundles", "rpm", "--", "--locked"],
                   cwd=workspace / DESKTOP, env=env, check=True)
    candidates = list(target.glob("release/bundle/rpm/*.rpm"))
    require(len(candidates) == 1, f"A1 expected one freshly built RPM, found {len(candidates)}")
    return candidates[0]


def verify_metadata(candidate):
    print(read("rpm", "-qip", candidate), end="")
    fields = read("rpm", "-qp", "--qf",
                  "%{NAME}\n%{VERSION}\n%{RELEASE}\n%{SUMMARY}\n%{LICENSE}\n%{URL}\n%{ARCH}\n",
                  candidate).splitlines()
    require(len(fields) == 7 and fields[0] in {"DevDeck", "devdeck", "dev-deck"},
            "A2 unexpected DevDeck RPM name")
    require(fields[1:] == ["0.1.0", "1.fc45", "Local-first developer command center for Fedora",
                           "MIT", "https://github.com/BUITANHUNG0411/DevCheck", "x86_64"],
            "A2 unexpected RPM version, release, summary, licence, URL or architecture")


def verify_payload(candidate, payload):
    listing = read("rpm", "-qlp", candidate)
    print(listing, end="")
    paths = listing.splitlines()
    desktops = [path for path in paths if re.fullmatch(
        r"/usr/share/applications/[A-Za-z0-9_.-]+\.desktop", path)]
    icons = [path for path in paths if re.fullmatch(
        r"/usr/share/icons/hicolor/64x64/apps/[A-Za-z0-9_.-]+\.png", path)]
    require(len(desktops) == len(icons) == 1, "A3 expected one desktop entry and one 64x64 icon")
    expected = {BINARY, ABOUT, *desktops, *icons}
    with_plugin = expected | PLUGIN_DIRECTORIES | {PLUGIN}
    require(len(paths) == len(set(paths)) and set(paths) in (expected, with_plugin),
            "A6 unexpected package content")
    modes = read("rpm", "-qp", "--qf", "[%{FILEMODES:perms}\n]", candidate).splitlines()
    require(len(modes) == len(paths), "A6 missing or excess package file modes")
    for path, mode in zip(paths, modes):
        require(mode.startswith("d" if path in PLUGIN_DIRECTORIES else "-"),
                f"A6 unexpected package file type for {path}")

    payload.mkdir()
    with subprocess.Popen(["rpm2cpio", candidate], stdout=subprocess.PIPE) as archive:
        subprocess.run(["cpio", "-id", "--quiet", "--no-absolute-filenames"],
                       stdin=archive.stdout, cwd=payload, check=True)
        require(archive.wait() == 0, "RPM payload extraction failed")

    if PLUGIN in paths:
        plugin = payload / PLUGIN.lstrip("/")
        message = "A6 packaged Tauri GStreamer plugin must be an ELF shared object"
        require(plugin.is_file() and not plugin.is_symlink(), message)
        try:
            header = subprocess.check_output(("readelf", "-hW", plugin), text=True,
                                             env=dict(os.environ, LC_ALL="C"))
        except subprocess.CalledProcessError as error:
            raise ValueError(message) from error
        require(header.startswith("ELF Header:\n") and re.search(
            r"^ +Type: +DYN \(Shared object file\)$", header, re.MULTILINE), message)

    desktop = payload / desktops[0].lstrip("/")
    icon = payload / icons[0].lstrip("/")
    subprocess.run(["desktop-file-validate", desktop], check=True)
    config = configparser.ConfigParser(interpolation=None)
    config.read_string(desktop.read_text(encoding="utf-8"))
    entry = config["Desktop Entry"]
    executable, *arguments = shlex.split(entry["Exec"])
    require(entry["Name"] == "DevDeck" and executable in (BINARY, Path(BINARY).name)
            and all(arg in ("%f", "%F", "%u", "%U") for arg in arguments),
            "A3 desktop entry does not launch DevDeck")
    require(entry["Icon"] == icon.stem, "A3 desktop entry does not reference the packaged icon")
    source = ROOT / DESKTOP / "src-tauri"
    require(icon.read_bytes() == (source / "icons/icon.png").read_bytes(),
            "A3 packaged icon does not match the DevDeck icon")
    require((payload / ABOUT.lstrip("/")).read_bytes() == (source / "rpm/about.txt").read_bytes(),
            "A2 local RPM URL does not resolve to the packaged product information")
    require(os.access(payload / BINARY.lstrip("/"), os.X_OK), "A3 packaged binary is not executable")


def verify_dependencies(candidate, binary, plugin=None):
    requirements = read("rpm", "-qp", "--requires", candidate)
    print(requirements, end="")
    declared = {line.split()[0] for line in requirements.splitlines() if line.strip()}
    require(RUNTIME_PACKAGES <= declared,
            f"A4 missing runtime dependencies: {', '.join(sorted(RUNTIME_PACKAGES - declared))}")

    # Fedora's RPM ELF generator reports SONAMEs and symbol versions without
    # executing the packaged binary. Only use capabilities of declared library
    # packages and their hard requirements, not arbitrary installed packages.
    linked = set(read(ELFDEPS, "--requires", binary).splitlines())
    require({"libgtk-3.so.0()(64bit)", "libwebkit2gtk-4.1.so.0()(64bit)"} <= linked,
            "A4 packaged binary is missing the expected GTK and WebKit ELF requirements")
    provides = read("rpm", "-q", "--provides", *LIBRARY_PACKAGES)
    transitive = read("rpm", "-qR", *LIBRARY_PACKAGES)
    covered = declared | {line.split()[0] for line in (provides + transitive).splitlines() if line.strip()}
    require(linked <= covered, f"A4 undeclared ELF dependencies: {', '.join(sorted(linked - covered))}")
    if plugin is not None:
        plugin_linked = set(read(ELFDEPS, "--requires", plugin).splitlines())
        require(plugin_linked <= covered,
                f"A4 undeclared ELF dependencies of {PLUGIN}: "
                f"{', '.join(sorted(plugin_linked - covered))}")


def publish(candidate, output):
    output.mkdir(parents=True, exist_ok=True)
    rpm = output / candidate.name
    checksum = output / (rpm.name + ".sha256")
    # Publish the checksum last. Build and validate the pair in scratch first.
    digest = read("sha256sum", candidate).split()[0]
    manifest = f"{digest}  {rpm.name}\n"
    with tempfile.TemporaryDirectory(dir=output) as directory:
        staged_rpm = Path(directory) / rpm.name
        staged_checksum = Path(directory) / checksum.name
        shutil.copy2(candidate, staged_rpm)
        staged_checksum.write_text(manifest, encoding="ascii")
        subprocess.run(["sha256sum", "--check", staged_checksum.name], cwd=directory, check=True)
        checksum.unlink(missing_ok=True)
        staged_rpm.replace(rpm)
        staged_checksum.replace(checksum)
    subprocess.run(["sha256sum", "--check", checksum.name], cwd=output, check=True)
    print(f"A5 verified {checksum}")


def verify_published(candidate, output):
    """A5 post-condition, independent of publish(): the pair exists and matches the build."""
    rpm = output / candidate.name
    checksum = output / (rpm.name + ".sha256")
    require(rpm.is_file() and checksum.is_file(), "A5 RPM and adjacent checksum were not published")
    subprocess.run(["sha256sum", "--check", "--strict", checksum.name], cwd=output, check=True)
    require(read("sha256sum", rpm).split()[0] == read("sha256sum", candidate).split()[0],
            "A5 published RPM differs from the verified build")


def main():
    host = platform.freedesktop_os_release()
    require(host.get("ID") == "fedora" and host.get("VERSION_ID") == "45"
            and platform.machine() == "x86_64", "A1 Fedora 45 x86_64 is required")
    tools = ("npm", "node", "cargo", "rustc", "rpm", "rpm2cpio", "cpio",
             "desktop-file-validate", "readelf", "sha256sum", ELFDEPS)
    missing = [tool for tool in tools if shutil.which(tool) is None]
    require(not missing, f"missing prerequisites: {', '.join(missing)}")
    output = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "release/bundle/rpm"
    with tempfile.TemporaryDirectory(prefix="devdeck-task-026-") as directory:
        scratch = Path(directory)
        candidate = build_candidate(scratch)
        verify_metadata(candidate)
        verify_payload(candidate, scratch / "payload")
        payload = scratch / "payload"
        plugin = payload / PLUGIN.lstrip("/")
        verify_dependencies(candidate, payload / BINARY.lstrip("/"),
                            plugin if plugin.is_file() else None)
        publish(candidate, output)
        verify_published(candidate, output)
    print("TASK-026 PASS")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, configparser.Error, subprocess.CalledProcessError) as error:
        raise SystemExit(f"TASK-026 FAIL: {error}")
