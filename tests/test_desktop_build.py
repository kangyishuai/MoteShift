"""The artifact itself must pass every isolated desktop launch check."""

import io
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
            def record(executable, mode, *extra, timeout, cwd, launch_env, **options):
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

    def test_windows_self_test_releases_its_directory_without_relaunch(self):
        with tempfile.TemporaryDirectory() as raw:
            program = Path(raw) / "MoteShift.exe"
            program.write_bytes(b"synthetic")
            calls, roots = [], []
            remove = build_desktop.dev_env.shutil.rmtree
            def release(root):
                if not roots or roots[-1] != root:
                    roots.append(root)
                    raised = PermissionError("shared")
                    raised.winerror = 32
                    raise raised
                remove(root)
            def run(command, cwd, env, **opts):
                exe, mode, *_ = command
                self.assertEqual(exe, program.resolve())
                self.assertFalse(list(cwd.iterdir()))
                scratch = Path(env["TEMP"])
                self.assertEqual(str(scratch), env["TMP"])
                self.assertEqual(str(scratch), env["TMPDIR"])
                self.assertNotEqual(scratch, cwd)
                self.assertEqual(scratch.parent, cwd.parent)
                (scratch / "WebView2").mkdir()
                calls.append(mode)
                if len(calls) == 1:
                    raise subprocess.CalledProcessError(65, "synthetic")
            with patch.object(sys, "platform", "win32"), patch.object(subprocess, "run", side_effect=run), \
                    patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=release), \
                    patch.object(build_desktop.dev_env.time, "sleep") as delay:
                build_desktop.smoke(program, False, None)
            self.assertEqual(calls, ["--native-test", "--native-test", "--self-test", "--resident-test"])
            self.assertEqual(len(roots), 4)
            self.assertTrue(all(not p.exists() for p in roots))
            self.assertEqual(delay.call_count, 4)

    def test_sharing_retry_is_bounded_and_other_errors_are_preserved(self):
        for number in (32, 5):
            error = PermissionError("locked")
            error.winerror = number
            with tempfile.TemporaryDirectory() as raw:
                root = Path(raw) / "empty"
                root.mkdir()
                with patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=error) as remove, \
                        patch.object(build_desktop.dev_env.time, "sleep") as delay, self.assertRaises(PermissionError):
                    build_desktop.dev_env.remove_launch_root(root, root.lstat())
                self.assertEqual(remove.call_count, delay.call_count + 1)
                self.assertEqual(delay.called, number == 32)
                self.assertLessEqual(sum(c.args[0] for c in delay.call_args_list), 5)

    def test_windows_runtime_can_retire_or_replace_its_own_temporary_files(self):
        for number in (2, 3, 145):
            with self.subTest(number=number), tempfile.TemporaryDirectory() as raw:
                root = Path(raw) / "trial"
                runtime = root / "temporary/WebView2"
                runtime.mkdir(parents=True)
                stamp = root.lstat()
                changed = runtime / "rolling.tmp"
                changed.write_bytes(b"synthetic")
                calls = []
                remove = build_desktop.dev_env.shutil.rmtree
                def late_exit(path):
                    calls.append(path)
                    if len(calls) == 1:
                        changed.unlink()
                        if number == 145:
                            (runtime / "new.tmp").touch()
                            error = OSError(39, "not empty", str(runtime))
                        else:
                            error = FileNotFoundError(2, "already removed", str(changed))
                        error.winerror = number
                        raise error
                    return remove(path)
                with patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=late_exit), \
                        patch.object(build_desktop.dev_env.time, "sleep") as wait:
                    build_desktop.dev_env.remove_launch_root(root, stamp)
                self.assertEqual(calls, [root, root])
                wait.assert_called_once()
                self.assertFalse(root.exists())

    def test_windows_webview_network_tmp_can_be_released_after_a_successful_exit(self):
        # WebView2 may still own a temp file after the host has passed its test.
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw) / "trial"
            folder = root / "temporary/moteshift-selftest-1234/WebView2/EBWebView/Default/Network"
            folder.mkdir(parents=True)
            stamp = root.lstat()
            item = folder / "synthetic.tmp"
            item.touch()
            denied = PermissionError(13, "temporarily denied", str(item))
            denied.winerror = 5
            remove = build_desktop.dev_env.shutil.rmtree
            attempts = []

            def transient(path):
                attempts.append(path)
                if len(attempts) == 1:
                    raise denied
                remove(path)

            with patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=transient), \
                    patch.object(build_desktop.dev_env.time, "sleep") as wait:
                build_desktop.dev_env.remove_launch_root(root, stamp)
            self.assertEqual(attempts, [root, root])
            wait.assert_called_once()
            self.assertFalse(root.exists())

    def test_access_denied_is_bounded_and_only_for_this_network_scratch_file(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw) / "trial"
            folder = root / "temporary/moteshift-selftest-1234/WebView2/EBWebView/Default/Network"
            folder.mkdir(parents=True)
            stamp = root.lstat()
            allowed = folder / "synthetic.tmp"
            for item in (allowed, folder, folder / "Cookies", folder / "../synthetic.tmp",
                         folder.parent / "synthetic.tmp", root / "temporary/synthetic.tmp",
                         root / "working/moteshift-selftest-1234/WebView2/EBWebView/Default/Network/synthetic.tmp",
                         root / "temporary/other/WebView2/EBWebView/Default/Network/synthetic.tmp",
                         root.parent / "temporary/moteshift-selftest-1234/WebView2/EBWebView/Default/Network/synthetic.tmp"):
                error = PermissionError(13, "persistent", str(item))
                error.winerror = 5
                with self.subTest(item=item), \
                        patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=error) as remove, \
                        patch.object(build_desktop.dev_env.time, "sleep") as delay, self.assertRaises(PermissionError):
                    build_desktop.dev_env.remove_launch_root(root, stamp)
                self.assertEqual(delay.called, item == allowed)
                self.assertLessEqual(sum(c.args[0] for c in delay.call_args_list), 5)
                self.assertEqual(remove.call_count, delay.call_count + 1)

    def test_waiting_for_network_scratch_rechecks_launch_directory_identity(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw) / "trial"
            root.mkdir()
            stamp = root.lstat()
            file = root / "temporary/moteshift-selftest-1/WebView2/EBWebView/Default/Network/a.tmp"
            denied = PermissionError(13, "in use", str(file))
            denied.winerror = 5

            def replace(_):
                root.rename(root.with_name("previous"))
                root.mkdir()
                (root / "keep").write_bytes(b"new")

            with patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=denied) as remove, \
                    patch.object(build_desktop.dev_env.time, "sleep", side_effect=replace), self.assertRaises(ValueError):
                build_desktop.dev_env.remove_launch_root(root, stamp)
            remove.assert_called_once_with(root)
            self.assertEqual((root / "keep").read_bytes(), b"new")

    def test_missing_unrelated_file_or_missing_working_file_does_not_trigger_retry(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw) / "trial"
            root.mkdir()
            for missing in (root / "working/missing.tmp", root / "temporary/../other.tmp", root.parent / "other.tmp"):
                error = FileNotFoundError(2, "unexpected missing file", str(missing))
                error.winerror = 2
                with self.subTest(missing=missing), \
                        patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=error) as remove, \
                        patch.object(build_desktop.dev_env.time, "sleep") as delay, self.assertRaises(FileNotFoundError):
                    build_desktop.dev_env.remove_launch_root(root, root.lstat())
                remove.assert_called_once()
                delay.assert_not_called()

    def test_changed_launch_root_is_never_removed(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw) / "session"
            root.mkdir()
            stamp = root.lstat()
            root.rename(root.with_name("old"))
            root.mkdir()
            (root / "untouched").write_text("new", encoding="utf-8")
            with self.assertRaises(ValueError):
                build_desktop.dev_env.remove_launch_root(root, stamp)
            self.assertTrue((root / "untouched").exists())

    def test_late_release_does_not_rescue_a_failed_launch(self):
        with tempfile.TemporaryDirectory() as raw:
            program = Path(raw) / "MoteShift.exe"
            program.write_bytes(b"synthetic")
            lock = PermissionError("locked")
            lock.winerror = 32
            remove = build_desktop.dev_env.shutil.rmtree
            first = True
            def release(root):
                nonlocal first
                if first:
                    first = False
                    raise lock
                return remove(root)
            with patch.object(sys, "platform", "win32"), \
                    patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=release), \
                    patch.object(build_desktop.dev_env.time, "sleep"), \
                    patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("synthetic", 45)) as run, \
                    self.assertRaises(subprocess.TimeoutExpired):
                build_desktop.smoke(program, True, None)
            run.assert_called_once()

    def test_launch_and_cleanup_errors_are_both_reported(self):
        for number, primary in ((32, subprocess.TimeoutExpired("synthetic", 45)),
                                (5, subprocess.CalledProcessError(3, "synthetic"))):
            with self.subTest(number=number), tempfile.TemporaryDirectory() as raw:
                directory = Path(raw) / "trial"
                directory.mkdir()
                program = Path(raw) / "MoteShift.exe"
                program.write_bytes(b"synthetic")
                failure = PermissionError("cleanup failure")
                failure.winerror = number
                with patch.object(sys, "platform", "win32"), \
                        patch.object(build_desktop.dev_env.tempfile, "mkdtemp", return_value=str(directory)), \
                        patch.object(build_desktop.dev_env.shutil, "rmtree", side_effect=failure), \
                        patch.object(build_desktop.dev_env.time, "sleep"), \
                        patch.object(subprocess, "run", side_effect=primary) as run, \
                        patch.object(sys, "stderr", io.StringIO()) as stderr, \
                        self.assertRaises(type(primary)) as result:
                    build_desktop.smoke(program, True, None)
                self.assertIs(result.exception, primary)
                self.assertIn("cleanup failure", stderr.getvalue())
                run.assert_called_once()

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

    def test_post_launch_drift_in_the_unpacked_copy_or_zip_stops_delivery(self):
        for file in ("executable", "extra", "archive"):
            self.write()

            def change(program, *_):
                dest = {"executable": program, "extra": program.parent.parent / "note",
                        "archive": self.archive}[file]
                dest.write_bytes(b"edited after launch")

            with self.subTest(file=file), patch.object(build_desktop, "smoke", side_effect=change), \
                    self.assertRaises(ValueError):
                build_desktop.verify_copy(self.archive, self.win, self.original, True)
            self.assertEqual(build_desktop.inventory(self.win), self.original)

    def cycle_rows(self, light: bool, *, single: bool = False):
        name = "light" if light else "regular"
        fixture = Path(__file__).resolve().parents[1] / f"docs/verification/reopen-{name}.jsonl"
        # Reuse the checked-in counter shape, not an actual Windows result.
        raw = fixture.read_bytes().replace(b"physical-footprint", b"private-commit")
        if light or single:
            return raw
        rows = build_desktop.idle_report.decode(raw)
        for row in rows[:-1]:
            live = row["stage"] in {"open", "closed"}
            cycle = row["views_closed"] + (row["stage"] == "open")
            row.update(workspace_run=(1 if cycle <= 30 else 2) if live else 0,
                       workspace_private_bytes=int(live), workspace_resident_bytes=int(live),
                       workspace_cpu_us=0)
        return b"".join(json.dumps(row).encode() + b"\n" for row in rows)

    def test_opt_in_trials_only_launch_the_unpacked_copy_in_an_empty_directory(self):
        self.write()
        observed = []
        def launch(exe, mode, *args, **opts):
            self.assertEqual(exe.name, self.program.name)
            self.assertNotEqual(exe, self.program)
            self.assertEqual(self.program.read_bytes(), exe.read_bytes())
            self.assertFalse(list(opts["cwd"].iterdir()))
            self.assertEqual(opts["stdin"], subprocess.DEVNULL)
            self.assertEqual(opts["stderr"], subprocess.DEVNULL)
            self.assertEqual(opts["stdout"], subprocess.PIPE)
            self.assertEqual(opts["timeout"], 1270)
            self.assertEqual(args, ("10", "--reopen"))
            observed.append((mode, opts["cwd"], exe))
            return Mock(stdout=self.cycle_rows(mode == "--split-cycle-test"))
        with patch.object(build_desktop, "smoke"), patch.object(build_desktop, "checked", side_effect=launch):
            data = build_desktop.verify_copy(self.archive, self.win, self.original, True, reopen_after=10)
        self.assertEqual([item[0] for item in observed], ["--cycle-test", "--split-cycle-test"])
        self.assertNotEqual(observed[0][1], observed[1][1])
        self.assertEqual(observed[0][2], observed[1][2])
        self.assertTrue(all(not cwd.exists() and not exe.exists() for _, cwd, exe in observed))
        self.assertEqual(set(data), {"regular", "light"})
        self.assertEqual(data["regular"][-1]["views_closed"], 31)

    @staticmethod
    def trace(count=3):
        return b"".join(f"Offline IPC step {n}\r\n".encode() for _ in range(31) for n in range(1, count + 1))

    def test_matched_work_alternates_and_refuses_a_different_page_sequence(self):
        self.write()
        for mismatch in (None, "short", "gap", "wrong-mode", "empty"):
            order = []
            def run(exe, mode, *args, **opts):
                self.assertEqual(opts["stderr"], subprocess.PIPE)
                self.assertEqual(opts["stdin"], subprocess.DEVNULL)
                self.assertNotEqual(exe, self.program)
                self.assertTrue(mode in {"--single-cycle-test", "--cycle-test"})
                self.assertEqual(args, ("10", "--reopen"))
                order.append(mode)
                corrupt = mismatch if len(order) == 2 else None
                err = self.trace(2 if corrupt == "short" else 3)
                if corrupt == "gap":
                    err = err.replace(b"step 2", b"step 1", 1)
                if corrupt == "empty":
                    err = b""
                data = self.cycle_rows(False, single=mode == "--single-cycle-test" or corrupt == "wrong-mode")
                return Mock(stdout=data, stderr=err)
            with self.subTest(mismatch=mismatch), patch("builtins.print"), patch.object(build_desktop, "smoke"), \
                    patch.object(build_desktop, "checked", side_effect=run):
                def verify():
                    return build_desktop.verify_copy(self.archive, self.win, self.original, True,
                                                     reopen_after=10, ordinary_pairs=2)
                if mismatch:
                    self.assertRaises(ValueError, verify)
                    self.assertEqual(len(order), 2)
                else:
                    trials = verify()
                    self.assertEqual(order, ["--single-cycle-test", "--cycle-test",
                                             "--cycle-test", "--single-cycle-test"])
                    report = build_desktop.ordinary_report
                    self.assertEqual(report.compare(trials, 2, 10)["metric"], "private-commit")
                    self.assertRaises(ValueError, report.compare, trials, 1, 10)
                    trials["01-regular"] = trials["01-single"]
                    self.assertRaises(ValueError, report.compare, trials, 2, 10)
        for count in (0, -1, True, 17, 1.5):
            self.assertRaises(ValueError, build_desktop.ordinary_report.schedule, count)

    def test_missing_private_or_wrong_platform_rows_reject_the_pair(self):
        self.write()
        good = self.cycle_rows(False)
        second = self.cycle_rows(True)
        duplicate = second.replace(b'{"cpu_us"', b'{"cpu_us":2,"cpu_us"', 1)
        self.assertNotEqual(duplicate, second)
        legacy = (Path(__file__).resolve().parents[1] / "docs/verification/reopen-regular.jsonl").read_bytes()
        for first, last, total in [
            (legacy.replace(b"physical-footprint", b"private-commit"), second, 1),
            (b"", second, 1), (b"random", second, 1), (second, good, 1),
            (good.replace(b"private-commit", b"physical-footprint"), second, 1),
            (good, duplicate, 2), (good, second.replace(b'{"cpu_us"', b'{"detail":"extra","cpu_us"', 1), 2),
            (good, second[:50], 2), (good, b"\xff", 2), (good, b" " * (128 * 1024 + 1) + second, 2),
        ]:
            with patch.object(build_desktop, "smoke"), patch.object(
                    build_desktop, "checked", side_effect=[Mock(stdout=first), Mock(stdout=last)]) as run, \
                    self.assertRaises(ValueError):
                build_desktop.verify_copy(self.archive, self.win, self.original, True, reopen_after=10)
            self.assertEqual(run.call_count, total)
            self.assertFalse((self.root / "reopen").exists())

    def test_machine_change_during_a_trial_prevents_the_next_launch(self):
        self.write()
        def change(program, *_args, **_opts):
            program.write_bytes(b"changed")
            return Mock(stdout=self.cycle_rows(False))

        with patch.object(build_desktop, "smoke"), patch.object(
                build_desktop, "checked", side_effect=change) as run, self.assertRaises(ValueError):
            build_desktop.verify_copy(self.archive, self.win, self.original, True, reopen_after=10)
        self.assertEqual(run.call_count, 1)
        self.assertFalse(run.call_args.args[0].exists())

    def test_timeout_or_nonzero_exit_during_reopen_discards_both_results(self):
        self.write()
        for error in (subprocess.TimeoutExpired("cycle", 1), subprocess.CalledProcessError(1, "cycle")):
            with patch.object(build_desktop, "smoke"), patch.object(
                    build_desktop, "checked", side_effect=[Mock(stdout=self.cycle_rows(False)), error]) as run, \
                    self.assertRaises(type(error)):
                build_desktop.verify_copy(self.archive, self.win, self.original, True, reopen_after=10)
            self.assertEqual(run.call_count, 2)
            self.assertFalse(run.call_args.args[0].exists())
            self.assertFalse((self.root / "reopen").exists())

    def test_invalid_wait_fails_before_any_build_or_execution(self):
        for value in (0, 4, 86401, "60", True, 6.5):
            with patch.object(build_desktop, "smoke") as launch, self.assertRaises(ValueError):
                build_desktop.package(self.win, self.archive, True, reopen_after=value)
            launch.assert_not_called()
            self.assertFalse(self.archive.exists())
        with patch.object(sys, "argv", ["build", "--reopen-after", "4"]), \
                patch.object(build_desktop, "checked") as call_tool, self.assertRaises(ValueError):
            build_desktop.main()
        call_tool.assert_not_called()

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

    def retained(self, before, after, cycles=False, before_delivery=None, pairs=None):
        expected = before or "local-" + "d" * 12
        def simulate(*cmd, **kwargs):
            if cmd == ("rustc", "-vV"):
                return Mock(stdout="host: x86_64-pc-windows-msvc\n")
            if cycles and cmd[1] in ("--cycle-test", "--split-cycle-test", "--single-cycle-test"):
                return Mock(stdout=self.cycle_rows(cmd[1] == "--split-cycle-test", single=cmd[1] == "--single-cycle-test"),
                            stderr=self.trace())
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

        def commits():
            yield before
            if before_delivery:
                before_delivery()
            yield after

        args = ["build_desktop.py", "--debug"]
        if cycles:
            args.extend(("--reopen-after", "10"))
        if pairs is not None:
            args.extend(("--ordinary-pairs", str(pairs)))
        with patch.object(build_desktop, "ROOT", self.root), patch.object(sys, "platform", "win32"), \
                patch.object(sys, "argv", args), patch.object(build_desktop, "checkout", side_effect=commits()), \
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

    def test_retained_cycle_files_are_outside_the_archive_and_recomputed(self):
        with patch("builtins.print"):
            self.retained("a" * 40, "a" * 40, cycles=True)
        folder = next((self.root / "outputs/builds/windows-x64").iterdir())
        archive = next(folder.glob("*.zip"))
        build_desktop.check_contents(archive, build_desktop.inventory(folder / "MoteShift"))
        logs = folder / "reopen"
        self.assertEqual({f.name for f in logs.iterdir()}, {"regular.jsonl", "light.jsonl"})
        r = build_desktop.idle_report
        summary = r.compare_reopens(r.load(logs / "regular.jsonl"), r.load(logs / "light.jsonl"), 10)
        self.assertEqual(summary["light"]["reopen"]["total_closes"], 31)

    def test_matched_reports_recompute_and_reject_additional_data(self):
        with patch("builtins.print"):
            self.retained("a" * 40, "a" * 40, cycles=True, pairs=2)
        folder = next((self.root / "outputs/builds/windows-x64").iterdir())
        logs = folder / "reopen"
        report = build_desktop.ordinary_report
        values = report.load(logs, 10, 2)
        self.assertRaises(ValueError, report.load, logs, 10, 3)
        self.assertEqual(list(values["trials"]), ["01-single", "01-regular", "02-regular", "02-single"])
        self.assertEqual(values["medians"]["regular"], values["trials"]["02-regular"])
        self.assertRaises(ValueError, report.load, logs, 30)
        (logs / "other").write_bytes(b"unrelated")
        self.assertRaises(ValueError, report.load, logs, 10)

    def test_retained_reopen_does_not_collide_with_the_same_build(self):
        saved = self.program.read_bytes()
        with patch("builtins.print"):
            self.retained("a" * 40, "a" * 40)
            self.program.write_bytes(saved)
            self.retained("a" * 40, "a" * 40, cycles=True)
            self.program.write_bytes(saved)
            self.retained("a" * 40, "a" * 40, cycles=True)
        folders = list((self.root / "outputs/builds/windows-x64").iterdir())
        self.assertEqual(len(folders), 3)
        self.assertEqual(sum((d / "reopen").is_dir() for d in folders), 2)

    def test_changed_zip_or_app_while_reporting_is_never_retained(self):
        binary = self.program.read_bytes()
        base = self.root / "outputs/builds/windows-x64"
        for kind in ("zip", "app", "report", "checksum", "extra"):
            def alter():
                archive = next(base.rglob("*.zip"))
                name = {"zip": archive.name, "app": "MoteShift/MoteShift.exe", "checksum": "SHA256SUMS",
                        "report": "reopen/light.jsonl", "extra": "note"}[kind]
                (archive.parent / name).write_bytes(b"not verified")

            self.program.write_bytes(binary)
            with self.subTest(kind=kind), patch("builtins.print") as status, self.assertRaises(ValueError):
                self.retained("a" * 40, "a" * 40, cycles=True, before_delivery=alter)
            status.assert_not_called()
            self.assertEqual(list(base.iterdir()), [])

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
            if cmd[1] in ("--cycle-test", "--split-cycle-test"):
                self.assertTrue(extra)
                return Mock(stdout=self.cycle_rows(cmd[1] == "--split-cycle-test"))
            self.assertEqual(cmd[:2], ("cargo", "build"))
            self.assertIn("--offline", cmd)
            self.assertIn("--locked", cmd)
            self.assertIsNone(kwargs["build_source"])
            record = {"executable": str(self.program), "target": {"name": "moteshift-desktop"}}
            return Mock(stdout=json.dumps(record).encode())

        def license_file(out, _host):
            out.write_bytes(b"notice")

        for fail, extra in ((False, []), (True, []), (False, ["--reopen-after", "10"])):
            paths = []
            def run(path, debug, source):
                self.assertTrue(debug)
                self.assertIsNone(source)
                paths.append(path)
                if fail and len(paths) == 2:
                    raise subprocess.TimeoutExpired("fixture", 12)
            with patch.object(build_desktop, "ROOT", self.root), patch.object(sys, "platform", "win32"), \
                    patch.object(sys, "argv", ["build_desktop.py", "--debug", "--verify-only", *extra]), \
                    patch.object(build_desktop, "notices", side_effect=license_file), \
                    patch.object(build_desktop.icon, "windows", return_value=b"icon"), \
                    patch.object(build_desktop, "checked", side_effect=simulate), \
                    patch.object(build_desktop, "smoke", side_effect=run), patch("builtins.print") as status:
                if fail:
                    with self.assertRaises(subprocess.TimeoutExpired):
                        build_desktop.main()
                else:
                    self.assertEqual(build_desktop.main(), 0)
                    summaries = [c for c in status.call_args_list if c.args[0] == "Hidden host cycles only:"]
                    self.assertEqual(len(summaries), int(bool(extra)))
            self.assertEqual(len(paths), 2)
            self.assertFalse(any(path.exists() for path in paths))
            self.assertFalse((self.root / "outputs").exists())
            self.assertTrue(self.program.exists())
