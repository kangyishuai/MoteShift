"""The artifact itself must pass every isolated desktop launch check."""

import json
import os
import plistlib
import stat
import subprocess
import warnings
import zipfile
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch, Mock

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1] / "tools"), *sys.path]):
    import build_desktop


class DesktopBuildTests(unittest.TestCase):
    def test_smoke_runs_the_bundled_executable_for_each_mode(self):
        seen = []
        with tempfile.TemporaryDirectory() as raw:
            program = Path(raw).resolve() / "MoteShift"
            program.write_bytes(b"synthetic")
            def record(executable, mode, *extra, timeout, cwd, **options):
                negative = not seen
                if mode == "--native-test":
                    self.assertEqual(len(extra), 1)
                    self.assertEqual(json.loads(extra[0]), {"platform": "macos", "arch": "aarch64",
                                                            "profile": "release",
                                                            "source": None if negative else "b" * 40})
                else:
                    self.assertFalse(extra)
                self.assertEqual(executable, program)
                self.assertFalse(list(cwd.iterdir()))
                self.assertNotEqual(cwd, build_desktop.ROOT)
                self.assertNotEqual(cwd, program.parent)
                seen.append((mode, timeout, cwd))
                if negative:
                    self.assertEqual(options, {"stderr": subprocess.PIPE})
                    raise subprocess.CalledProcessError(65, "fixture")
            with patch.object(build_desktop, "checked", side_effect=record):
                build_desktop.smoke(program, False, "b" * 40)
        self.assertEqual([s[:2] for s in seen],
                         [("--native-test", 45), ("--native-test", 45), ("--self-test", 60), ("--resident-test", 90)])
        self.assertEqual(len({s[2] for s in seen}), 4)
        self.assertFalse(any(s[2].exists() for s in seen))

    def test_both_packagers_prepare_the_copy_without_premature_launch(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            original = root / "binary"
            original.write_bytes(b"fixture")
            with patch.object(build_desktop, "checked"), patch.object(build_desktop, "notices"), \
                    patch.object(build_desktop.icon, "mac", return_value=root / "icons"), \
                    patch.object(build_desktop.icon, "windows", return_value=b"icon"), \
                    patch.object(build_desktop, "smoke") as smoke:
                mac = build_desktop.mac(root, original, "test")
                win = build_desktop.windows(root, original, "test")
            targets = [mac / "Contents/MacOS/MoteShift", win / "MoteShift.exe"]
            smoke.assert_not_called()
            for target in targets:
                self.assertEqual(target.read_bytes(), original.read_bytes())

    def test_stamp_rejects_uncertain_or_edited_sources(self):
        with tempfile.TemporaryDirectory() as raw, patch.object(build_desktop, "ROOT", Path(raw)):
            with patch.object(build_desktop, "checked") as git:
                self.assertIsNone(build_desktop.checkout())
                git.assert_not_called()
            (Path(raw) / ".git").mkdir()
            for prefix, status in [(b"nested/\n", b""), (b"\n", b" M app"), (b"\n", b"M  app"), (b"", b"?? file")]:
                with patch.object(build_desktop, "checked", side_effect=[Mock(stdout=prefix), Mock(stdout=status)]):
                    self.assertIsNone(build_desktop.checkout())
            for oid in [b"a" * 40, b"1" * 64, b"b" * 12, b"x" * 40, b"C" * 40, b"a" * 40 + b"\nother"]:
                results = [Mock(stdout=b""), Mock(stdout=b""), Mock(stdout=oid + b"\n")]
                with patch.object(build_desktop, "checked", side_effect=results):
                    if oid in (b"a" * 40, b"1" * 64):
                        self.assertEqual(build_desktop.checkout(), oid.decode())
                    else:
                        with self.assertRaises(ValueError):
                            build_desktop.checkout()

    def test_build_environment_never_inherits_a_commit(self):
        key = "MOTESHIFT_BUILD_SOURCE"
        with patch.object(build_desktop.dev, "environment", side_effect=lambda: {key: "a" * 40}), \
                patch.object(subprocess, "run") as run:
            build_desktop.checked("cargo", "build")
            self.assertNotIn(key, run.call_args.kwargs["env"])
            build_desktop.checked("cargo", "build", build_source="b" * 40)
            self.assertEqual(run.call_args.kwargs["env"][key], "b" * 40)
            with self.assertRaises(ValueError):
                build_desktop.checked("cargo", "build", build_source="path")
            self.assertEqual(run.call_count, 2)

    def test_windows_stamps_do_not_depend_on_console_output(self):
        with patch.object(build_desktop, "checked", side_effect=[
                subprocess.CalledProcessError(65, "fixture"), None, None, None]) as run:
            build_desktop.smoke(Path(__file__), True, None)
            self.assertEqual(json.loads(run.call_args_list[0].args[2])["source"], "0" * 40)
            self.assertEqual(json.loads(run.call_args_list[1].args[2]), {
                "platform": "windows", "arch": "x86_64", "profile": "debug", "source": None})

    def test_old_hosts_ignoring_the_build_stamp_and_generic_errors_are_rejected(self):
        for result, failure in [(None, ValueError), (subprocess.CalledProcessError(1, "fixture"), subprocess.CalledProcessError),
                                (subprocess.TimeoutExpired("fixture", 3), subprocess.TimeoutExpired)]:
            with patch.object(build_desktop, "checked", side_effect=[result]) as run:
                with self.assertRaises(failure):
                    build_desktop.smoke(Path(__file__), True, "a" * 40)
                self.assertEqual(run.call_count, 1)

    def test_failure_or_timeout_is_not_silently_skipped(self):
        for problem in (subprocess.CalledProcessError(1, "sample"), subprocess.TimeoutExpired("sample", 60)):
            with self.subTest(problem=type(problem)), patch.object(build_desktop, "checked",
                                                                   side_effect=[subprocess.CalledProcessError(65, "fixture"), problem]) as run:
                with self.assertRaises(type(problem)):
                    build_desktop.smoke(Path(__file__), True, None)
                self.assertEqual(run.call_count, 2)


class PackageIntegrityTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / "package"
        self.win = self.root / build_desktop.WIN
        self.win.mkdir(parents=True)
        self.archive = self.root / "dev.zip"
        self.program = self.win / "MoteShift.exe"
        # Only the fields our packaging check uses. No runnable code.
        coff = b"PE\x00\x00\x64\x86" + (1).to_bytes(2, "little") + bytes(12) + (112).to_bytes(2, "little") + bytes(2)
        optional = b"\x0b\x02" + bytes(66) + (3).to_bytes(2, "little") + bytes(42)
        self.program.write_bytes(b"MZ" + bytes(58) + (64).to_bytes(4, "little") + coff + optional + bytes(40))
        (self.win / "MoteShift.ico").write_bytes(b"icon")
        (self.win / "ThirdPartyNotices.txt").write_bytes(b"test notice")
        self.original = build_desktop.inventory(self.win)

    def write(self, change=None, extra=None, skip=None):
        with zipfile.ZipFile(self.archive, "w", compression=zipfile.ZIP_DEFLATED) as z:
            for name in sorted(self.original):
                if name != skip:
                    data = (self.root / name).read_bytes()
                    z.writestr(name, change.get(name, data) if change else data)
            if extra:
                z.writestr(extra, b"icon")

    def test_verified_archive_checks_both_copies_and_cleans_up(self):
        found = []
        def inspect(program, debug, source):
            self.assertTrue(debug)
            self.assertEqual(source, "e" * 40)
            if not found:
                self.assertEqual(program, self.program)
                found.append(program)
                return
            self.assertNotEqual(program, self.program)
            self.assertEqual(program.read_bytes(), self.program.read_bytes())
            self.assertIn(" ", program.parent.parent.name)
            found.append(program)
        with patch.object(build_desktop, "smoke", side_effect=inspect):
            build_desktop.package(self.win, self.archive, True, "e" * 40)
        self.assertEqual(len(found), 2)
        self.assertFalse(found[1].parent.parent.exists())
        self.assertEqual(build_desktop.inventory(self.win), self.original)
        self.assertTrue(self.archive.is_file())

    def test_no_launch_on_zip_drift_even_if_crc_is_valid(self):
        name = "MoteShift/MoteShift.ico"
        link = zipfile.ZipInfo(name)
        link.create_system = 3
        link.compress_type = zipfile.ZIP_DEFLATED
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        attacks = [dict(skip=name), dict(extra=name), dict(skip=name, extra=link),
                   dict(extra="MoteShift/../other"), dict(extra="MoteShift/NOTE"),
                   dict(skip=name, extra=name.lower()), dict(change={name: b"edit"}),
                   dict(change={name: b"edited more"})]
        for i, attack in enumerate(attacks):
            with self.subTest(case=i), patch.object(build_desktop, "smoke") as run, warnings.catch_warnings():
                warnings.filterwarnings("ignore", message="Duplicate name:")
                self.write(**attack)
                with self.assertRaises(ValueError):
                    build_desktop.verify_copy(self.archive, self.win, self.original, True)
                run.assert_not_called()
        self.assertFalse((self.root / "other").exists())

    def test_browser_cache_in_the_portable_directory_is_never_packaged(self):
        def run(_, *unused):
            (self.win / "MoteShift.exe.WebView2").mkdir()
        with patch.object(build_desktop, "smoke", side_effect=run):
            with self.assertRaisesRegex(ValueError, "WebView2"):
                build_desktop.package(self.win, self.archive, True)
        self.assertFalse(self.archive.exists())

    def test_missing_replaced_and_extra_bundle_files_are_rejected(self):
        file = self.win / "MoteShift.ico"
        file.unlink()
        with self.assertRaises(ValueError):
            build_desktop.inventory(self.win)
        file.touch()
        with self.assertRaises(ValueError):
            build_desktop.inventory(self.win)
        file.write_bytes(b"icon")
        (self.win / "unrelated").write_bytes(b"no")
        with self.assertRaises(ValueError):
            build_desktop.inventory(self.win)
        (self.win / "unrelated").unlink()
        if os.name != "nt":
            file.unlink()
            file.symlink_to(self.program)
            with self.assertRaises(ValueError):
                build_desktop.inventory(self.win)

    def test_wrong_arch_and_invalid_offset_stop_before_launch(self):
        good = self.program.read_bytes()
        build_desktop.check_binary(self.win, True)
        with self.assertRaises(ValueError):
            build_desktop.check_binary(self.win, False)
        gui = good[:156] + b"\x02" + good[157:]
        self.program.write_bytes(gui)
        build_desktop.check_binary(self.win, False)
        for data in [b"short", good[:70], good[:-1], good[:68] + b"\xaa\xaa" + good[70:],
                     good[:60] + b"\xff" * 10, gui, good[:88] + b"\x0b\x01" + good[90:]]:
            with self.subTest(size=len(data)), patch.object(build_desktop, "smoke") as run:
                self.program.write_bytes(data)
                with self.assertRaises(ValueError):
                    build_desktop.package(self.win, self.archive, True)
                run.assert_not_called()

    @unittest.skipIf(os.name == "nt", "Windows has no Unix executable bits")
    def test_mac_signature_architecture_permissions_and_minimum(self):
        app = self.root / build_desktop.MAC
        executable = app / build_desktop.PROGRAMS[app.name]
        executable.parent.mkdir(parents=True)
        executable.write_bytes(b"fixture")
        with (app / "Contents/Info.plist").open("wb") as out:
            plistlib.dump({"CFBundleExecutable": executable.name, "LSMinimumSystemVersion": "14.0",
                           "CFBundleIdentifier": "io.github.kangyishuai.MoteShift"}, out)
        executable.chmod(0o644)
        with self.assertRaises(ValueError):
            build_desktop.check_binary(app, False)
        executable.chmod(0o755)
        for arch, minimum in [("arm64", "13.0"), ("x86_64", "14.0")]:
            with patch.object(build_desktop, "checked",
                              side_effect=[Mock(stdout=arch), Mock(stdout=" minos " + minimum)]):
                with self.assertRaises(ValueError):
                    build_desktop.check_binary(app, False)
        with patch.object(build_desktop, "checked",
                          side_effect=[Mock(stdout="arm64"), Mock(stdout=" minos 14.0\n"), None]) as runner:
            build_desktop.check_binary(app, False)
            self.assertEqual(runner.call_args_list[-1], call("codesign", "--verify", "--strict", app))

    def test_timeout_discards_extracted_copy_and_preserves_original(self):
        self.write()
        with patch.object(build_desktop, "smoke", side_effect=subprocess.TimeoutExpired("synthetic", 1)) as run:
            with self.assertRaises(subprocess.TimeoutExpired):
                build_desktop.verify_copy(self.archive, self.win, self.original, True)
        self.assertFalse(run.call_args.args[0].parent.parent.exists())
        self.assertEqual(build_desktop.inventory(self.win), self.original)

    def test_ci_build_is_offline_temporary_and_follows_the_full_check(self):
        workflow = (build_desktop.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        step = "python -B tools/build_desktop.py --debug --verify-only"
        self.assertLess(workflow.index("python -B tools/dev.py check"), workflow.index(step))
        self.assertIn("if: runner.os == 'macOS' || runner.os == 'Windows'", workflow)
        self.assertNotIn("upload-artifact", workflow)
        self.assertNotIn("continue-on-error", workflow)
        with patch.object(build_desktop.dev, "environment", return_value={}), \
                patch.object(build_desktop.sys, "platform", "darwin"), patch.object(subprocess, "run") as run:
            build_desktop.checked("cargo", "metadata")
            env = run.call_args.kwargs["env"]
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
        self.assertEqual(env["MACOSX_DEPLOYMENT_TARGET"], "14.0")

    def test_changed_program_during_smoke_keeps_archive_closed(self):
        with patch.object(build_desktop, "smoke", side_effect=lambda p, *_: p.write_bytes(b"changed")) as run:
            with self.assertRaises(ValueError):
                build_desktop.package(self.win, self.archive, True)
        self.assertEqual(run.call_count, 1)
        self.assertFalse(self.archive.exists())

    def retained(self, before, after):
        expected = before or "local-" + "d" * 12
        def simulate(*cmd, **kwargs):
            if cmd == ("rustc", "-vV"):
                return Mock(stdout="host: x86_64-pc-windows-msvc\n")
            self.assertEqual(cmd[:2], ("cargo", "build"))
            self.assertEqual(kwargs["build_source"], expected)
            record = {"executable": str(self.program), "target": {"name": "moteshift-desktop"}}
            return Mock(stdout=json.dumps(record).encode())

        def smoke(path, debug, source):
            self.assertEqual(source, expected)
            self.assertTrue(debug)
            self.assertNotEqual(path, self.program)
            # A concurrent build replaces the shared Cargo artifact after copying.
            self.program.write_bytes(b"unrelated")

        with patch.object(build_desktop, "ROOT", self.root), patch.object(sys, "platform", "win32"), \
                patch.object(sys, "argv", ["build_desktop.py", "--debug"]), \
                patch.object(build_desktop, "checkout", side_effect=[before, after]), \
                patch.object(build_desktop.secrets, "token_hex", return_value="d" * 12), \
                patch.object(build_desktop, "notices", side_effect=lambda p, _: p.write_bytes(b"notice")), \
                patch.object(build_desktop.icon, "windows", return_value=b"icon"), \
                patch.object(build_desktop, "checked", side_effect=simulate), \
                patch.object(build_desktop, "smoke", side_effect=smoke):
            self.assertEqual(build_desktop.main(), 0)

    def test_retained_package_uses_the_sealed_copy_for_its_directory_digest(self):
        expected = build_desktop.file_hash(self.program)[:10]
        self.retained("c" * 40, "c" * 40)
        directory = next((self.root / "outputs/builds/windows-x64").iterdir())
        self.assertEqual(directory.name, "c" * 12 + "-debug-" + expected)
        self.assertEqual(build_desktop.file_hash(directory / "MoteShift/MoteShift.exe")[:10], expected)
        self.assertNotEqual(build_desktop.file_hash(self.program)[:10], expected)

    def test_retained_edited_source_is_tagged_local_instead_of_a_commit(self):
        self.retained(None, None)
        directory = next((self.root / "outputs/builds/windows-x64").iterdir())
        self.assertTrue(directory.name.startswith("local-" + "d" * 12 + "-debug-"))
        self.assertTrue((directory / ("MoteShift-windows-x64-local-" + "d" * 12 + ".zip")).is_file())

    def test_change_of_revision_during_build_discards_the_stamped_copy(self):
        with self.assertRaisesRegex(ValueError, "checkout changed"):
            self.retained("a" * 40, "b" * 40)
        self.assertFalse(list((self.root / "outputs").rglob("*.zip")))

    def test_temporary_command_never_persists_or_invokes_git(self):
        def simulate(*cmd, **kwargs):
            if cmd == ("rustc", "-vV"):
                return Mock(stdout="host: x86_64-pc-windows-msvc\n")
            self.assertEqual(cmd[:2], ("cargo", "build"))
            self.assertIn("--offline", cmd)
            self.assertIn("--locked", cmd)
            self.assertIsNone(kwargs["build_source"])
            record = {"executable": str(self.program), "target": {"name": "moteshift-desktop"}}
            return Mock(stdout=json.dumps(record).encode())

        def license_file(out, _host):
            out.write_bytes(b"notice")

        for fail in (False, True):
            paths = []
            def run(path, debug, source):
                self.assertTrue(debug)
                self.assertIsNone(source)
                paths.append(path)
                if fail and len(paths) == 2:
                    raise subprocess.TimeoutExpired("fixture", 12)
            with patch.object(build_desktop, "ROOT", self.root), patch.object(sys, "platform", "win32"), \
                    patch.object(sys, "argv", ["build_desktop.py", "--debug", "--verify-only"]), \
                    patch.object(build_desktop, "notices", side_effect=license_file), \
                    patch.object(build_desktop.icon, "windows", return_value=b"icon"), \
                    patch.object(build_desktop, "checked", side_effect=simulate), \
                    patch.object(build_desktop, "smoke", side_effect=run):
                if fail:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        build_desktop.main()
                else:
                    self.assertEqual(build_desktop.main(), 0)
            self.assertEqual(len(paths), 2)
            self.assertFalse(any(path.exists() for path in paths))
            self.assertFalse((self.root / "outputs").exists())
            self.assertTrue(self.program.exists())
