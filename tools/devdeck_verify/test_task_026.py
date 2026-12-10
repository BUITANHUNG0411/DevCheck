"""Focused offline regressions for the TASK-026 verifier."""

from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch


VERIFIER = Path(__file__).with_name("task-026.py")
BASE_PAYLOAD = {
    "/usr/bin/devdeck-desktop": "-rwxr-xr-x",
    "/usr/share/doc/devdeck/about.txt": "-rw-r--r--",
    "/usr/share/applications/DevDeck.desktop": "-rw-r--r--",
    "/usr/share/icons/hicolor/64x64/apps/DevDeck.png": "-rw-r--r--",
}
PLUGIN = "/usr/lib/DevDeck/gstreamer-1.0/libgsttauriasset.so"
PLUGIN_PAYLOAD = {
    "/usr/lib/DevDeck": "drwxr-xr-x",
    "/usr/lib/DevDeck/gstreamer-1.0": "drwxr-xr-x",
    PLUGIN: "-rwxr-xr-x",
}


class RpmVerifierTests(unittest.TestCase):
    def verify_fixture(self, listing, elf_type="DYN (Shared object file)"):
        verify_payload = runpy.run_path(str(VERIFIER))["verify_payload"]
        source = VERIFIER.resolve().parents[2] / "apps/desktop/src-tauri"
        with tempfile.TemporaryDirectory() as directory:
            payload = Path(directory) / "payload"
            candidate = Path(directory) / "candidate.rpm"

            def read_output(args, **kwargs):
                if args == ("rpm", "-qlp", candidate):
                    return "\n".join(listing) + "\n"
                if args == ("rpm", "-qp", "--qf", "[%{FILEMODES:perms}\n]", candidate):
                    return "\n".join(listing.values()) + "\n"
                if args == ("readelf", "-hW", payload / PLUGIN.lstrip("/")):
                    if elf_type is None:
                        raise subprocess.CalledProcessError(1, args)
                    return f"ELF Header:\n  Type: {elf_type}\n"
                self.fail(f"unexpected query: {args}")

            def extract(args, **kwargs):
                if args[0] == "cpio":
                    for path, contents in {
                        "/usr/bin/devdeck-desktop": b"binary fixture",
                        "/usr/share/doc/devdeck/about.txt": (source / "rpm/about.txt").read_bytes(),
                        "/usr/share/applications/DevDeck.desktop": (
                            b"[Desktop Entry]\nName=DevDeck\nExec=devdeck-desktop\nIcon=DevDeck\n"
                        ),
                        "/usr/share/icons/hicolor/64x64/apps/DevDeck.png": (
                            source / "icons/icon.png"
                        ).read_bytes(),
                        **({PLUGIN: b"plugin fixture"} if PLUGIN in listing else {}),
                    }.items():
                        destination = payload / path.lstrip("/")
                        destination.parent.mkdir(parents=True, exist_ok=True)
                        destination.write_bytes(contents)
                        destination.chmod(0o755)
                else:
                    self.assertEqual(args[0], "desktop-file-validate")

            with (
                patch("subprocess.check_output", side_effect=read_output) as query,
                patch("subprocess.Popen") as popen,
                patch("subprocess.run", side_effect=extract),
                patch("builtins.print"),
            ):
                popen.return_value.__enter__.return_value.wait.return_value = 0
                verify_payload(candidate, payload)
                self.assertEqual(any(call.args[0][0] == "readelf" for call in query.call_args_list),
                                 PLUGIN in listing)

    def test_payload_accepts_base_files(self):
        self.verify_fixture(BASE_PAYLOAD)

    def test_payload_accepts_tauri_gstreamer_plugin(self):
        self.verify_fixture(BASE_PAYLOAD | PLUGIN_PAYLOAD)

    def test_payload_rejects_unexpected_file_in_plugin_directory(self):
        listing = BASE_PAYLOAD | PLUGIN_PAYLOAD | {
            "/usr/lib/DevDeck/gstreamer-1.0/fixture.txt": "-rw-r--r--",
        }
        with self.assertRaisesRegex(ValueError, "A6 unexpected package content"):
            self.verify_fixture(listing)

    def test_payload_requires_complete_plugin_listing(self):
        with self.assertRaisesRegex(ValueError, "A6 unexpected package content"):
            self.verify_fixture(BASE_PAYLOAD | {PLUGIN: PLUGIN_PAYLOAD[PLUGIN]})

    def test_payload_rejects_incorrect_file_types_in_rpm_header(self):
        for path, mode in (
            ("/usr/bin/devdeck-desktop", "lrwxrwxrwx"),
            ("/usr/lib/DevDeck", "-rwxr-xr-x"),
            ("/usr/lib/DevDeck/gstreamer-1.0", "lrwxrwxrwx"),
            (PLUGIN, "lrwxrwxrwx"),
        ):
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "A6.*file type"):
                self.verify_fixture(BASE_PAYLOAD | PLUGIN_PAYLOAD | {path: mode})

    def test_payload_rejects_elf_executables_as_plugins(self):
        for elf_type in ("EXEC (Executable file)", "DYN (Position-Independent Executable file)"):
            with self.subTest(elf_type=elf_type), self.assertRaisesRegex(ValueError, "A6.*ELF"):
                self.verify_fixture(BASE_PAYLOAD | PLUGIN_PAYLOAD, elf_type=elf_type)

    def test_payload_rejects_non_elf_plugins(self):
        with self.assertRaisesRegex(ValueError, "A6.*ELF"):
            self.verify_fixture(BASE_PAYLOAD | PLUGIN_PAYLOAD, elf_type=None)

    def test_offline_npm_install_uses_distinct_empty_configs_and_existing_cache(self):
        build_candidate = runpy.run_path(str(VERIFIER))["build_candidate"]
        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            candidate = scratch / "target/release/bundle/rpm/devdeck.rpm"
            candidate.parent.mkdir(parents=True)
            candidate.touch()
            cache = str(scratch / "existing-cache")

            with (
                patch.dict("os.environ", npm_config_cache=cache),
                patch("shutil.copy2"),
                patch("shutil.copytree"),
                patch("subprocess.run") as run,
            ):
                self.assertEqual(build_candidate(scratch), candidate)
            install = run.call_args_list[0]
            self.assertEqual(install.args[0], ["npm", "ci", "--offline", "--no-audit", "--no-fund"])
            env = install.kwargs["env"]
            self.assertEqual(env["npm_config_cache"], cache)
            user = Path(env["npm_config_userconfig"])
            global_config = Path(env["npm_config_globalconfig"])
            self.assertNotEqual(user.resolve(), global_config.resolve())
            for config in (user, global_config):
                self.assertEqual(config.parent, scratch)
                self.assertEqual(config.read_bytes(), b"")

    def test_fedora_host_reaches_tool_preflight(self):
        with (
            patch("platform.freedesktop_os_release", return_value={"ID": "fedora", "VERSION_ID": "45"}),
            patch("platform.machine", return_value="x86_64"),
            patch("shutil.which", return_value=None),
        ):
            with self.assertRaisesRegex(SystemExit, r"TASK-026 FAIL: missing prerequisites: npm"):
                runpy.run_path(str(VERIFIER), run_name="__main__")

    def test_rpm_metadata_must_declare_python3(self):
        verify_dependencies = runpy.run_path(str(VERIFIER))["verify_dependencies"]
        namespace = verify_dependencies.__globals__
        requirements = sorted(namespace["RUNTIME_PACKAGES"] - {"python3"})
        read = Mock(return_value="\n".join(requirements) + "\n")
        candidate = Path("candidate.rpm")
        with patch.dict(namespace, read=read), patch("builtins.print"):
            with self.assertRaisesRegex(ValueError, r"A4 missing runtime dependencies: python3$"):
                verify_dependencies(candidate, Path("devdeck-desktop"))
        read.assert_called_once_with("rpm", "-qp", "--requires", candidate)

    def dependency_reader(self, plugin_requires):
        def read(*args):
            if args[:2] == ("rpm", "-qp"):
                return "\n".join(sorted(self.runtime)) + "\n"
            if args[:2] == ("rpm", "-q"):
                return "\n".join(self.library_provides) + "\n"
            if args[:2] == ("rpm", "-qR"):
                return ""
            if args[0] == "/usr/lib/rpm/elfdeps" and str(args[2]) == "/binary":
                return "libgtk-3.so.0()(64bit)\nlibwebkit2gtk-4.1.so.0()(64bit)\n"
            if args[0] == "/usr/lib/rpm/elfdeps" and str(args[2]) == "/plugin":
                return plugin_requires
            self.fail(f"unexpected query: {args}")
        return read

    def check_plugin_dependencies(self, plugin_requires):
        verify_dependencies = runpy.run_path(str(VERIFIER))["verify_dependencies"]
        namespace = verify_dependencies.__globals__
        self.runtime = namespace["RUNTIME_PACKAGES"]
        self.library_provides = ["libgtk-3.so.0()(64bit)", "libwebkit2gtk-4.1.so.0()(64bit)"]
        read = Mock(side_effect=self.dependency_reader(plugin_requires))
        with patch.dict(namespace, read=read), patch("builtins.print"):
            verify_dependencies(Path("candidate.rpm"), Path("/binary"), Path("/plugin"))

    def test_plugin_dependency_outside_declared_packages_fails(self):
        with self.assertRaisesRegex(
            ValueError, r"A4 undeclared ELF dependencies of /usr/lib/DevDeck/gstreamer-1.0/"
                        r"libgsttauriasset\.so: libfixture\.so\.1\(\)\(64bit\)$"):
            self.check_plugin_dependencies("libfixture.so.1()(64bit)\n")

    def test_plugin_dependency_covered_by_declared_packages_passes(self):
        self.check_plugin_dependencies("libgtk-3.so.0()(64bit)\n")

    def run_entry_point(self, publish=None):
        """Run main() with the build and checks stubbed, keeping real publication."""
        namespace = runpy.run_path(str(VERIFIER))
        main = namespace["main"]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            built = root / "built/DevDeck-0.1.0-1.fc45.x86_64.rpm"
            built.parent.mkdir()
            built.write_bytes(b"synthetic rpm payload")
            stubs = {
                "build_candidate": Mock(return_value=built),
                "verify_metadata": Mock(),
                "verify_payload": Mock(),
                "verify_dependencies": Mock(),
            }
            if publish is not None:
                stubs["publish"] = publish
            with (
                patch.dict(main.__globals__, stubs),
                patch.dict("os.environ", CARGO_TARGET_DIR=str(root / "target")),
                patch("platform.freedesktop_os_release", return_value={"ID": "fedora", "VERSION_ID": "45"}),
                patch("platform.machine", return_value="x86_64"),
                patch("shutil.which", return_value="/usr/bin/tool"),
                patch("builtins.print"),
            ):
                main()
            output = root / "target/release/bundle/rpm"
            rpm = output / built.name
            checksum = output / (built.name + ".sha256")
            self.assertEqual(rpm.read_bytes(), built.read_bytes())
            subprocess.run(["sha256sum", "--check", "--strict", checksum.name], cwd=output, check=True,
                           stdout=subprocess.DEVNULL)

    def test_entry_point_publishes_rpm_and_verifiable_checksum(self):
        self.run_entry_point()

    def test_entry_point_fails_when_publication_is_removed(self):
        with self.assertRaisesRegex(ValueError, "A5 RPM and adjacent checksum were not published"):
            self.run_entry_point(publish=Mock())

    def test_publish_interrupted_after_rpm_leaves_no_stale_checksum(self):
        publish = runpy.run_path(str(VERIFIER))["publish"]
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            output.mkdir()
            (output / "x.rpm").write_bytes(b"old")
            (output / "x.rpm.sha256").write_text("olddigest  x.rpm\n", encoding="ascii")
            candidate_dir = Path(directory) / "candidate"
            candidate_dir.mkdir()
            candidate = candidate_dir / "x.rpm"
            candidate.write_bytes(b"new")

            real_replace = Path.replace

            def replace(path, target):
                if path.name.endswith(".rpm"):
                    return real_replace(path, target)
                raise KeyboardInterrupt()

            with patch.object(Path, "replace", autospec=True, side_effect=replace):
                with self.assertRaises(KeyboardInterrupt):
                    publish(candidate, output)
            self.assertEqual((output / "x.rpm").read_bytes(), b"new")
            self.assertFalse((output / "x.rpm.sha256").exists())
