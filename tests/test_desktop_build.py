"""The artifact itself must pass every isolated desktop launch check."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1] / "tools"), *sys.path]):
    import build_desktop


class DesktopBuildTests(unittest.TestCase):
    def test_smoke_runs_the_bundled_executable_for_each_mode(self):
        program = Path("example") / "MoteShift"
        with patch.object(build_desktop, "checked") as run:
            build_desktop.smoke(program)
        self.assertEqual(run.call_args_list, [
            call(program, "--native-test", timeout=45),
            call(program, "--self-test", timeout=60),
            call(program, "--resident-test", timeout=90),
        ])

    def test_both_packagers_check_the_copy_inside_the_artifact(self):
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
            self.assertEqual(smoke.call_args_list, [call(path) for path in targets])
            for target in targets:
                self.assertEqual(target.read_bytes(), original.read_bytes())

    def test_failure_or_timeout_is_not_silently_skipped(self):
        for problem in (subprocess.CalledProcessError(1, "sample"), subprocess.TimeoutExpired("sample", 60)):
            with self.subTest(problem=type(problem)), patch.object(build_desktop, "checked",
                                                                   side_effect=[None, problem]) as run:
                with self.assertRaises(type(problem)):
                    build_desktop.smoke(Path("sample"))
                self.assertEqual(run.call_count, 2)
