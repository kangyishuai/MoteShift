"""Reject misleading performance comparisons. Never time the production checkout."""

import copy
import math
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools import build_bench as bench, build_report as report

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1] / "tools"), *sys.path]):
    import dev


MEMBERS = ["moteshift", "moteshift-core", "moteshift-platform", "moteshift-desktop"]


def row(mode, index, seconds):
    sample = {name: "same" for name in report.CONDITIONS}
    sample.update(schema=1, variant=mode, round=index, registry="preloaded-offline",
                  binary_bytes=1, jobs=2, steps={})
    for stage in report.STEPS:
        built = stage in ("clean", "edit_core", "edit_desktop")
        step = dict(seconds=seconds, compiled=4 if built else 0, workspace=MEMBERS if built else [])
        if stage in report.TESTS:
            step.update(passed=42, ignored=0)
        sample["steps"][stage] = step
    return sample


class Benchmarks(unittest.TestCase):
    def setUp(self):
        self.records = [row(mode, i, value) for mode, values in [("stock", [10, 12, 14, 80]),
                                                                   ("deps", [6, 7, 8, 99])]
                        for i, value in enumerate(values, 1)]

    def compare(self, rows):
        return report.compare(rows, ("stock", "deps"), 4)

    def test_pairing_and_even_medians_are_order_independent(self):
        got = self.compare(list(reversed(self.records)))["steps"]["clean"]
        self.assertEqual(got["stock"]["median_s"], 13)
        self.assertEqual(got["deps"]["median_s"], 7.5)
        self.assertEqual(got["deps"]["reduction_pct"], 42.31)
        with self.assertRaises(ValueError):
            report.unique([("same", 10), ("same", 11)])

    def test_rejects_noise_masquerading_as_optimization(self):
        for broken in [self.records[:-1], [*self.records[1:], self.records[1]]]:
            with self.assertRaises(ValueError):
                self.compare(broken)
        for key in report.CONDITIONS:
            bad = copy.deepcopy(self.records)
            bad[-1][key] = "changed"
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.compare(bad)
        for stage, k, value in [("noop", "compiled", 1), ("tests", "passed", 40),
                                ("tests_warm", "ignored", 3), ("edit_core", "workspace", []), ("edit_core", "compiled", 0),
                                ("tests_warm", "compiled", 1), ("edit_desktop", "workspace", ["x", "x"]),
                                ("edit_desktop", "seconds", 0), ("check", "seconds", math.inf)]:
            bad = copy.deepcopy(self.records)
            bad[-1]["steps"][stage][k] = value
            with self.subTest(stage=stage), self.assertRaises(ValueError):
                self.compare(bad)

    def test_cache_comparison_needs_all_local_packages(self):
        samples = self.records[:4]
        for r in samples:
            r.update(schema=2, steps={"clean": dict(seconds=100, compiled=140, workspace=MEMBERS),
                                      "warm_dependencies": dict(seconds=10, compiled=4, workspace=MEMBERS)})
        self.assertEqual(report.cache_comparison(samples, 4)["reduction_pct"], 90)
        for key, value in [("compiled", 1), ("compiled", 4.0), ("workspace", MEMBERS * 2)]:
            bad = copy.deepcopy(samples)
            bad[-1]["steps"]["warm_dependencies"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                report.cache_comparison(bad, 4)
        samples[0]["round"] = True
        with self.assertRaises(ValueError):
            report.cache_comparison(samples, 4)

    def test_registry_and_target_isolation(self):
        with tempfile.TemporaryDirectory() as sample:
            root = Path(sample)
            with patch.dict(os.environ, {"CARGO_INCREMENTAL": "0", "CARGO_REGISTRIES_TEST_TOKEN": "fixture",
                                         "CARGO_TARGET_DIR": "original", "RUSTFLAGS": "example"}):
                env = bench.environment(root / "cargo", root / "target", 2)
            self.assertEqual(env["CARGO_TARGET_DIR"], str(root / "target"))
            self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
            self.assertNotIn("RUSTFLAGS", env)
            self.assertNotIn("CARGO_INCREMENTAL", env)
            self.assertNotIn("CARGO_REGISTRIES_TEST_TOKEN", env)
            with patch.object(bench.subprocess, "run") as run, self.assertRaises(ValueError):
                bench.clear_local_members(root, root / "source", bench.ROOT / "target", env, [])
            run.assert_not_called()
            file = root / "fixture"
            file.write_text("aa:aa", encoding="utf-8")
            with self.assertRaises(ValueError):
                bench.change(file, "aa", "bb")
            with self.assertRaises(ValueError):
                bench.config("random", env, root)
            self.assertEqual(bench.config("stock", env, root), [])
            self.assertIn('profile.dev.package."*".debug=0', bench.config("deps", env, root))

    def test_default_sampling_matches_the_report(self):
        for args, host, expected in [([], "Darwin", 24), ([], "Windows", 20), (["--dependencies"], "Windows", 4)]:
            with patch.object(bench.platform, "system", return_value=host), patch.object(bench.platform, "machine", return_value="arm64"), \
                    patch.object(sys, "argv", ["bench", *args]), patch.object(sys, "stdout", io.StringIO()), \
                    patch.object(bench, "revision", return_value="fixture"), patch.object(bench, "one", return_value={}) as run:
                self.assertEqual(bench.main(), 0)
                self.assertEqual(run.call_count, expected)
                self.assertEqual({v.args[3] for v in run.call_args_list}, {1, 2, 3, 4})
                if args:
                    self.assertEqual({v.args[2] for v in run.call_args_list}, {"stock"})
                if host == "Windows":
                    self.assertNotIn("lld", {v.args[2] for v in run.call_args_list})
        with patch.object(bench.platform, "system", return_value="Windows"), \
                patch.object(sys, "argv", ["bench", "--modes", "stock", "lld"]), \
                patch.object(sys, "stderr", io.StringIO()), patch.object(bench, "one") as run, self.assertRaises(SystemExit):
            bench.main()
        run.assert_not_called()

    def test_published_records_recompute_with_equal_workloads(self):
        folder = bench.ROOT / "docs/verification"
        matrix = report.compare(report.load([folder / "build-samples.jsonl"]), bench.MODES, 4)
        self.assertEqual(matrix["tests"]["tests"], 124)
        self.assertEqual(matrix["steps"]["clean"]["deps"]["reduction_pct"], 8.16)
        cached = report.cache_comparison(report.load([folder / "build-cache-samples.jsonl"]), 4)
        self.assertEqual(cached["reduction_pct"], 91.11)

    def test_lean_matches_measured_dependency_settings(self):
        with patch.object(dev, "run") as runner:
            dev.lean()
        args, kwargs = runner.call_args
        self.assertEqual(list(args[1:5]), bench.config("deps", {}, bench.ROOT))
        self.assertEqual(args[5:], ("build", "--workspace", "--locked", "--offline"))
        self.assertEqual(Path(kwargs["extra"]["CARGO_TARGET_DIR"]), bench.ROOT / "target" / "lean")

    def test_fast_does_not_change_full_gates(self):
        with patch.object(dev, "run") as run:
            dev.fast()
            fast = [c.args for c in run.call_args_list]
            run.reset_mock()
            dev.rust()
            full = [c.args for c in run.call_args_list]
        self.assertTrue(any(c[:2] == ("cargo", "check") and "--all-targets" in c for c in fast))
        self.assertTrue(any("moteshift-core" in c for c in fast))
        self.assertTrue(any(c[:2] == ("cargo", "clippy") for c in full))
        self.assertTrue(any(c[:2] == ("cargo", "test") and "--workspace" in c for c in full))
        self.assertTrue(any("--example" in c for c in full))
        self.assertTrue(any(c[:2] == ("cargo", "doc") for c in full))
        if sys.platform in ("darwin", "win32"):
            self.assertTrue(all(any(mode in c for c in full)
                                for mode in ("--self-test", "--native-test", "--resident-test")))

    def test_ci_reuses_only_public_package_downloads(self):
        workflow = (bench.ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        paths = workflow.split("uses: actions/cache@", 1)[1].split("path: |", 1)[1].split("key:", 1)[0]
        self.assertEqual(paths.split(), ["~/.cargo/registry/index", "~/.cargo/registry/cache"])
        self.assertIn("hashFiles('Cargo.lock', 'rust-toolchain.toml')", workflow)
        self.assertIn("python -B tools/dev.py check", workflow)
        self.assertNotIn("tools/dev.py fast", workflow)
