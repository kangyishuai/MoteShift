"""The fast command may not stand in for a full development check."""

import copy
import io
import json
import math
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

from tools import feedback_bench as bench


RUST = """test sample ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished
"""
FORMAT = "+ cargo fmt --all -- --check\n"
FAST = FORMAT + """+ cargo check --workspace --all-targets --all-features --locked --offline
+ cargo test --locked --offline -p moteshift-core
""" + RUST + "OK: fast. No hardware test or release performed.\n"
DESKTOP = "".join(f"+ cargo run --locked --offline -p moteshift-desktop -- --{key}-test\n"
                  for key in ("native", "self", "resident"))
PROBE = "+ /path with spaces/python -B tools/mac_probe.py self-test\n"
CHECK = """OK: scope, evidence links, scenarios, contracts, repository hygiene and CI references
+ /path with spaces/python -B -m unittest discover -s tests -v
Ran 2 tests in 0.3s

OK
# tests 2
# pass 2
+ /path with spaces/python -B tools/build_editor.py --verify-only
Verified eight local VSIX entries. No installation or publication.
""" + FORMAT + """+ cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
+ cargo test --workspace --all-features --locked
+ cargo test --example m0-replay --locked
""" + RUST + DESKTOP + """+ cargo doc --workspace --all-features --locked --no-deps
M0: 3 synthetic cases x 1000, example
""" + PROBE + "OK: check. No hardware test or release performed.\n"
WINDOWS = CHECK.replace("mac_probe", "windows_probe").replace("\nOK\n", "\nOK (skipped=1)\n")
LINUX = CHECK.replace(DESKTOP, "").replace(PROBE, "").replace("# ", "ℹ ")


class FeedbackBench(unittest.TestCase):
    def test_scopes_require_distinct_complete_commands(self):
        self.assertEqual(bench.scope("fast", FAST, "darwin")["passed"], 1)
        full = bench.scope("check", CHECK, "darwin")
        self.assertTrue(full["desktop_checks"])
        self.assertEqual((full["python_tests"], full["python_skipped"], full["node_tests"], full["cases"]),
                         (2, 0, 2, 3))
        windows = bench.scope("check", WINDOWS, "win32")
        self.assertEqual((windows["python_tests"], windows["python_skipped"]), (2, 1))
        self.assertFalse(bench.scope("check", LINUX, "linux")["desktop_checks"])
        for mode, raw in [
            ("fast", CHECK), ("check", FAST), ("check", LINUX), ("check", WINDOWS),
            ("check", CHECK.replace(DESKTOP, DESKTOP * 2)), ("check", CHECK.replace("pass 2", "pass 1")),
            ("check", CHECK.replace("x 1000,", "x 99,")), ("check", CHECK.replace("--all-features", "")),
            ("check", CHECK.replace("OK: scope", "STOP: scope")), ("check", CHECK.replace(PROBE, "")),
            ("check", CHECK.replace("--verify-only", "--other")), ("check", CHECK.replace("eight", "seven")),
            ("check", CHECK.replace("-s tests", "-s subset")), ("check", CHECK.replace("\nOK\n", "\nFAILED\n")),
            ("check", CHECK.replace("\nOK\n", "\nOK (skipped=2)\n")),
            ("check", CHECK.replace("--native-test", "--self-test")),
            ("check", CHECK.replace(DESKTOP, "".join(reversed(DESKTOP.splitlines(True))))),
            ("fast", FAST.replace("test sample", "skipped sample")), ("fast", FAST.replace("OK:", "STOP:")),
            ("fast", FAST.replace(FORMAT, FORMAT + "+ cargo test -p extra\n")), ("fast", FAST + "interrupted"),
            ("check", CHECK + CHECK.splitlines()[-1]), ("check", CHECK + "more\n"),
        ]:
            with self.subTest(mode=mode, raw=raw), self.assertRaises(ValueError):
                bench.scope(mode, raw, "darwin")

    def test_preheat_excluded_and_order_alternates(self):
        calls = []
        def run(command, **kw):
            self.assertEqual(kw["env"]["CARGO_NET_OFFLINE"], "true")
            self.assertNotEqual(kw["cwd"], bench.ROOT)
            self.assertNotEqual(kw["env"]["CARGO_TARGET_DIR"], str(bench.ROOT / "target"))
            calls.append(command[-1])
            return subprocess.CompletedProcess(command, 0, stdout=FAST if command[-1] == "fast" else CHECK)

        # Two warmups followed by four measurements of each loop.
        durations = (80, 90, 12, 4, 8, 20, 16, 6, 2, 8)
        times = [n for seconds in durations for n in (0, seconds * 10**9)]
        with patch.object(bench.bench, "fetch", return_value="fixture\nhost: synthetic-host"), \
                patch.object(bench.sys, "platform", "darwin"), patch.object(bench.sys, "stderr", io.StringIO()), \
                patch.object(Path, "read_bytes", return_value=b"fixture"), \
                patch.object(bench.platform, "system", return_value="Darwin"), \
                patch.object(bench, "checked_tree"), patch.object(bench.bench, "copy_registry"), \
                patch.object(bench.subprocess, "run", side_effect=run), \
                patch.object(bench.time, "perf_counter_ns", side_effect=times):
            result = bench.measure(Path("."), "c" * 40, 2, 4)
        self.assertEqual(calls, ["fast", "check", "check", "fast", "fast", "check",
                                 "check", "fast", "fast", "check"])
        self.assertEqual(result["host"], "synthetic-host")
        self.assertEqual(result["warmup_s"], {"fast": 80, "check": 90})
        self.assertEqual(result["median_s"], {"fast": 5, "check": 14})
        self.assertEqual(bench.verify_report(result), result["median_s"])
        for group, key, value in [
            ("elapsed_s", "check", [5] * 4), ("elapsed_s", "fast", [7, 9, math.inf, 3]),
            ("elapsed_s", "fast", [1, True, 2, 7]), ("elapsed_s", "check", [1, 1, 1]),
            ("warmup_s", "check", 0), ("median_s", "fast", 8),
            ("scope", "check", result["scope"]["fast"]), ("scope", "fast", result["scope"]["check"]),
        ]:
            broken = copy.deepcopy(result)
            broken[group][key] = value
            with self.subTest(group=group, key=key), self.assertRaises(ValueError):
                bench.verify_report(broken)
        for key, value in [("desktop_checks", False), ("python_skipped", 2), ("cases", True)]:
            broken = copy.deepcopy(result)
            broken["scope"]["check"][key] = value
            with self.assertRaises(ValueError):
                bench.verify_report(broken)

    def test_drift_in_python_skips_aborts_measurement(self):
        checks = iter([CHECK, CHECK.replace("\nOK\n", "\nOK (skipped=1)\n")])

        def run(command, **kw):
            return subprocess.CompletedProcess(command, 0, stdout=FAST if command[-1] == "fast" else next(checks))

        with patch.object(bench.bench, "fetch"), patch.object(bench.sys, "platform", "darwin"), \
                patch.object(Path, "read_bytes", return_value=b"fixture"), \
                patch.object(bench.sys, "stderr", io.StringIO()), patch.object(bench, "checked_tree"), \
                patch.object(bench.bench, "copy_registry"), patch.object(bench.subprocess, "run", side_effect=run), \
                patch.object(bench.time, "perf_counter_ns", side_effect=[0, 10**9] * 3), \
                self.assertRaisesRegex(ValueError, "workload changed"):
            bench.measure(Path("."), "c" * 40, 2, 4)

    def test_published_warmups_do_not_influence_the_reported_feedback_times(self):
        path = bench.ROOT / "docs/verification/build-feedback.json"
        report = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=bench.unique)
        self.assertEqual(report["revision"], "6ada9c864ba5e5f3346ea4d59ffda8998663ed8e")
        self.assertEqual(bench.verify_report(report), {'check': 19.21218, 'fast': 1.74051})
        self.assertEqual((report["rounds"], report["jobs"]), (4, 2))
        self.assertEqual(report["scope"]["fast"]["passed"], 72)
        self.assertEqual(report["scope"]["check"]["passed"], 514)
        full = report["scope"]["check"]
        self.assertEqual((full["python_tests"], full["python_skipped"], full["node_tests"], full["cases"]),
                         (98, 0, 19, 124))

    def test_ui_and_repository_checks_leave_distinct_published_workloads(self):
        path = bench.ROOT / "docs/verification/build-feedback-20261226.json"
        record = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=bench.unique)
        self.assertEqual(record["revision"], "952c0904f77d8b760d5eaa2ef1874625d00e4704")
        self.assertEqual(bench.verify_report(record), {"check": 32.90068, "fast": 2.11668})
        self.assertEqual((record["rounds"], record["jobs"], record["host"]), (4, 2, "aarch64-apple-darwin"))
        fast, full = record["scope"]["fast"], record["scope"]["check"]
        self.assertEqual((fast["passed"], fast["ignored"]), (82, 0))
        self.assertTrue(full["desktop_checks"])
        self.assertEqual((full["passed"], full["python_tests"], full["node_tests"], full["cases"]),
                         (623, 181, 19, 124))
        self.assertEqual((full["ignored"], full["python_skipped"]), (0, 0))
        self.assertNotEqual(fast["test_set"], full["test_set"])

    def test_changed_checkout_or_untrusted_selector_is_refused(self):
        for observed in (["other"], ["revision", " M changed"]):
            with patch.object(bench.bench, "fetch", side_effect=observed), self.assertRaises(ValueError):
                bench.checked_tree(Path("."), "revision", {})
        with patch.object(bench.bench, "fetch") as read:
            for ref, jobs, rounds in [("branch", 2, 4), ("d" * 40, 20, 4), ("d" * 40, 2, 2)]:
                with self.assertRaises(ValueError):
                    bench.measure(Path("."), ref, jobs, rounds)
            read.assert_not_called()
