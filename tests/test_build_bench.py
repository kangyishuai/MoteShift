"""Reject misleading performance comparisons. Never time the production checkout."""

import copy
import hashlib
import math
import io
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import tarfile
from types import SimpleNamespace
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

    def test_faster_rounds_use_the_matching_baseline_and_strict_comparison(self):
        # Only the first (9 < 10) and fourth (79 < 80) improve. Swapping
        # the middle samples would turn a tie into a third win if zipped.
        candidates = [row("deps", i, seconds) for i, seconds in enumerate([9, 12, 16, 79], 1)]
        shuffled = [candidates[i] for i in (0, 2, 1, 3)]
        for order in (candidates, list(reversed(candidates)), shuffled):
            got = self.compare(self.records[:4] + order)
            self.assertEqual(got["steps"]["clean"]["stock"]["faster_rounds"], 0)
            self.assertEqual(got["steps"]["clean"]["deps"]["faster_rounds"], 2)
            self.assertLess(got["steps"]["clean"]["deps"]["reduction_pct"], 0)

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
        varied = copy.deepcopy(samples)
        for record, seconds in zip(varied, (10, 100, 110, 99)):
            record["steps"]["warm_dependencies"]["seconds"] = seconds
        self.assertEqual(report.cache_comparison(varied, 4)["faster_rounds"], 2)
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

    def test_report_defaults_follow_the_measured_host_including_older_records(self):
        for platform, arch, count in (("Windows", "ARM64", 5), ("Darwin", "arm64", 6),
                                      ("Darwin", "x86_64", 5), ("Darwin", None, 6)):
            env = {"os": platform, "host": "aarch64-apple-darwin"}
            if arch is not None:
                env["machine"] = arch
            with patch.object(sys, "argv", ["report", "fixture"]), patch.object(sys, "stdout", io.StringIO()), \
                    patch.object(report, "load", return_value=[env]), \
                    patch.object(report, "compare", return_value={}) as compare:
                self.assertEqual(report.main(), 0)
                self.assertEqual(compare.call_args.args[1], bench.MODES[:count])

    def test_project_toolchain_and_offline_registry_are_consistent_but_isolated(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            local = root / "local/tools"
            (local / "rustup/toolchains").mkdir(parents=True)
            cargo, target, original = root / "new", root / "build", local / "cargo"
            registry = original / "registry"
            for name in ("index", "cache", "src"):
                (registry / name).mkdir(parents=True)
                (registry / name / "crate").write_bytes(b"data")
            (original / "config.toml").write_bytes(b"local")
            (original / "credentials.toml").write_bytes(b"fixture")
            (registry / "unrelated").write_bytes(b"fixture")
            with patch.dict(os.environ, {"CI": "", "PATH": "runner", "CARGO_HOME": "outside",
                                         "RUSTUP_HOME": "external", "MOTESHIFT_BUILD_SOURCE": "not-measured"}), \
                    patch.object(dev, "ROOT", root):
                env = bench.environment(cargo, target, 2, root)
                self.assertEqual(dev.environment()["PATH"], env["PATH"])
                self.assertEqual(dev.environment()["CARGO_HOME"], str(original))
                self.assertEqual(env["CARGO_HOME"], str(cargo))
                self.assertEqual(env["PATH"].split(os.pathsep)[0], str(original / "bin"))
                self.assertEqual(env["RUSTUP_HOME"], str(local / "rustup"))
                self.assertNotIn("MOTESHIFT_BUILD_SOURCE", env)
                bench.copy_registry(root, cargo)
                with self.assertRaisesRegex(ValueError, "fresh temporary"):
                    bench.copy_registry(root, cargo)
                self.assertEqual([x.name for x in cargo.iterdir()], ["registry"])
                self.assertEqual(sorted(x.name for x in (cargo / "registry").iterdir()), ["cache", "index", "src"])
                for name in ("index", "cache", "src"):
                    src = registry / name / "crate"
                    dest = cargo / "registry" / name / "crate"
                    self.assertEqual(dest.read_bytes(), b"data")
                    self.assertFalse(src.samefile(dest))
                with patch.dict(os.environ, {"CI": "true"}):
                    isolated = bench.environment(cargo, target, 2, root)
                    self.assertEqual(isolated["PATH"], "runner")
                    self.assertEqual(isolated["RUSTUP_HOME"], "external")
                    self.assertEqual(dev.environment()["CARGO_HOME"], "outside")

    def test_linked_registry_or_junction_is_rejected_without_touching_the_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "registry/index").mkdir(parents=True)
            for entry in (SimpleNamespace(st_mode=stat.S_IFLNK),
                          SimpleNamespace(st_mode=stat.S_IFDIR, st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT),
                          SimpleNamespace(st_mode=stat.S_IFIFO)):
                # The temporary destination is absent. lstat on the registry or first child is simulated.
                original = Path.lstat

                def inspect(path, *args, **kwargs):
                    if path == root / "registry/index":
                        return entry
                    return original(path, *args, **kwargs)

                with patch.object(bench, "workspace_environment", return_value={"CARGO_HOME": str(root)}), \
                        patch.object(Path, "lstat", inspect), patch.object(bench.shutil, "copy2") as copy_file, \
                        self.assertRaises(ValueError):
                    bench.copy_registry(root, root / "fresh")
                self.assertFalse((root / "fresh").exists())
                self.assertTrue((root / "registry/index").is_dir())
                copy_file.assert_not_called()

    def test_check_and_compile_are_separate_and_repeated_versions_count(self):
        def observed(lines):
            done = subprocess.CompletedProcess([], 0, stdout="\n".join(lines))
            with patch.object(bench.subprocess, "run", return_value=done), patch.object(sys, "stderr", io.StringIO()), \
                    patch.object(bench.time, "perf_counter_ns", side_effect=[0, 1000000000]):
                return bench.timed(Path("."), {}, [], "check", [], "synthetic")

        lines = ["    Checking dep v1.0", "    Checking moteshift-core v0.1.0 (test)",
                 "   Compiling dep v1.0", "    Checking dep v1.0"]
        result = observed(lines)
        self.assertEqual(result, observed(reversed(lines)))
        self.assertEqual((result["checked"], result["compiled"]), (3, 1))
        self.assertEqual((result["checked_workspace"], result["workspace"]), (["moteshift-core"], []))
        self.assertNotEqual(result["check_set"], observed(lines[1:])["check_set"])
        self.assertNotEqual(result["check_set"], observed(["    Checking dep v1.1", *lines[1:]])["check_set"])
        self.assertEqual(observed([])["check_set"], hashlib.sha256(b"[]").hexdigest())

    def test_paired_cache_observations_keep_machine_and_deployment_fixed(self):
        records = report.load([bench.ROOT / "docs/verification/build-cache-samples.jsonl"])
        for sample in records:
            sample.update(schema=5, os="Darwin", deployment="14.0", machine="arm64", node="not-required")
        report.cache_comparison(records, 4)
        for key, value in (("deployment", "13.0"), ("machine", "x86_64"), ("schema", 2), ("os", "Windows")):
            changed = copy.deepcopy(records)
            changed[-1][key] = value
            with self.assertRaises(ValueError):
                report.cache_comparison(changed, 4)
        records[0]["steps"]["clean"]["compiled"] += 1
        with self.assertRaises(ValueError):
            report.cache_comparison(records, 4)

    def test_warm_checks_are_empty_and_first_checks_cover_the_same_packages(self):
        samples = report.load([bench.ROOT / "docs/verification/build-current.jsonl"])
        for row in samples:
            row.update(schema=4, machine="arm64", os="Darwin")
            jobs = row["steps"]["check"]
            stock = row["variant"] == "stock"
            jobs.update(checked=5 if stock else 6, checked_workspace=sorted(set(MEMBERS) - set(jobs["workspace"])),
                        check_set=("1" if stock else "2") * 64)
            row["steps"]["check_warm"].update(checked=0, checked_workspace=[],
                                              check_set=hashlib.sha256(b"[]").hexdigest())
        got = self.compare(samples)["first_check"]
        self.assertEqual(got["stock"]["workspace"], ["moteshift-platform"])
        self.assertEqual(got["deps"]["checked_workspace"], sorted(MEMBERS))
        for stage, key, value in [
            ("check", "checked", 0), ("check", "checked", 4), ("check", "checked", True),
            ("check", "checked_workspace", []), ("check", "checked_workspace", sorted(MEMBERS * 2)),
            ("check", "checked_workspace", sorted(MEMBERS[:2])), ("check", "compiled", 3),
            ("check", "check_set", "3" * 64), ("check", "check_set", "x" * 64),
            ("check_warm", "checked", 1), ("check_warm", "checked_workspace", ["moteshift"]),
            ("check_warm", "check_set", "2" * 64)
        ]:
            changed = copy.deepcopy(samples)
            changed[-1]["steps"][stage][key] = value
            with self.subTest(stage=stage, key=key), self.assertRaises(ValueError):
                self.compare(changed)
        for key, value in (("machine", "x86_64"), ("machine", None), ("machine", "arm 64"), ("schema", 3)):
            changed = copy.deepcopy(samples)
            changed[0][key] = value
            with self.assertRaises(ValueError):
                self.compare(changed)

    def test_editor_build_inputs_follow_the_measured_revision(self):
        def archive(command, **options):
            path = Path(command[command.index("-o") + 1])
            with tarfile.open(path, "w") as tar:
                for name in included:
                    entry = tarfile.TarInfo(name)
                    tar.addfile(entry)

        for present, missing in ((False, False), (True, False), (True, True)):
            included = [bench.EDITOR, "apps/vscode/controller.js", "tests/vscode/host.js"] if present else []
            if present and not missing:
                included.append("tests/vscode/bridge.js")
            with tempfile.TemporaryDirectory() as tmp, patch.object(
                    bench, "fetch", return_value=bench.EDITOR if present else ""), patch.object(
                    bench.subprocess, "run", side_effect=archive) as runner:
                if missing:
                    with self.assertRaisesRegex(ValueError, "incomplete"):
                        bench.checkout(bench.ROOT, "x" * 40, Path(tmp).resolve())
                else:
                    root = bench.checkout(bench.ROOT, "x" * 40, Path(tmp).resolve())
                    self.assertEqual((root / bench.BRIDGE / "bridge.js").is_file(), present)
                self.assertEqual(bench.BRIDGE in runner.call_args.args[0], present)
                self.assertFalse({"local", "outputs", "target"}.intersection(runner.call_args.args[0]))

    def test_test_manifest_counts_names_and_ignored_cases_independent_of_scheduling(self):
        end = "test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out"
        items = ["test first ... ok", "test second ... ok", "test differs ... ignored, condition"]
        one = bench.test_summary("\n".join([*items, end]))
        two = bench.test_summary("\n".join([*reversed(items), end]))
        self.assertEqual(one, two)
        self.assertEqual((one["passed"], one["ignored"]), (2, 1))
        self.assertNotIn("first", str(one))
        self.assertNotEqual(one, bench.test_summary("\n".join([*items, end]).replace("first", "third")))
        for fixture in (end, "\n".join(items), "\n".join([*items[:-1], end]),
                        "\n".join([*items, end.replace("0 filtered", "1 filtered")]),
                        "\n".join([*items, end.replace("0 measured", "1 measured")])):
            with self.assertRaises(ValueError):
                bench.test_summary(fixture)

    def test_editor_comparison_rejects_equal_counts_with_different_cases_or_runtime(self):
        for item in self.records:
            item.update(schema=3, node="v24.0.1", deployment="14.0")
            item["steps"]["clean"]["compiled"] = 164
            for step, members in (("edit_core", MEMBERS[:2] + MEMBERS[-1:]),
                                  ("edit_desktop", MEMBERS[-1:]), ("tests", MEMBERS)):
                item["steps"][step].update(workspace=members, compiled=len(members))
            for key in report.TESTS:
                item["steps"][key]["test_set"] = ("a" if key.startswith("core") else "b") * 64
        self.compare(self.records)
        for step, count in [("clean", 4), ("clean", 165), ("edit_core", 4),
                            ("edit_desktop", 5), ("tests", 0)]:
            changed = copy.deepcopy(self.records)
            changed[-1]["steps"][step]["compiled"] = count
            if not count:
                changed[-1]["steps"][step]["workspace"] = []
            with self.subTest(stage=step, count=count), self.assertRaises(ValueError):
                self.compare(changed)
        for key, value in (("deployment", "default"), ("node", "v24.2.0"), ("schema", 1)):
            changed = copy.deepcopy(self.records)
            changed[-1][key] = value
            with self.assertRaises(ValueError):
                self.compare(changed)
        for key in report.TESTS:
            changed = copy.deepcopy(self.records)
            changed[-1]["steps"][key]["test_set"] = "c" * 64
            with self.assertRaises(ValueError):
                self.compare(changed)

    def test_published_records_recompute_with_equal_workloads(self):
        folder = bench.ROOT / "docs/verification"
        matrix = report.compare(report.load([folder / "build-samples.jsonl"]), bench.MODES, 4)
        self.assertEqual(matrix["tests"]["tests"], 124)
        self.assertEqual(matrix["steps"]["clean"]["deps"]["reduction_pct"], 8.16)
        cached = report.cache_comparison(report.load([folder / "build-cache-samples.jsonl"]), 4)
        self.assertEqual(cached["reduction_pct"], 91.11)

    def test_current_workspace_recomputes_with_the_editor_and_no_exclusions(self):
        samples = report.load([bench.ROOT / "docs/verification/build-current.jsonl"])
        measured = self.compare(samples)
        self.assertEqual(len(samples), 8)
        self.assertEqual(samples[0]["revision"], "badfc5f6d8a75074fed0a0bf30a81fbbe1234de3")
        self.assertEqual(samples[0]["node"], "v24.22.3")
        self.assertEqual(samples[0]["deployment"], "14.0")
        self.assertEqual(measured["tests"], {"tests": 474, "tests_warm": 474, "core_tests_warm": 63})
        self.assertTrue(all(row["steps"][step]["ignored"] == 0 for row in samples for step in report.TESTS))
        self.assertEqual(measured["steps"]["clean"]["deps"]["reduction_pct"], 10.62)
        self.assertEqual(measured["steps"]["tests"]["deps"]["reduction_pct"], 12.87)

    def test_six_profiles_and_dependency_pairs_recompute_on_the_same_client(self):
        folder = bench.ROOT / "docs/verification"
        records = report.load([folder / "build-client.jsonl"])
        cached = report.load([folder / "build-client-cache.jsonl"])
        result = report.compare(records, bench.MODES, 4)
        reuse = report.cache_comparison(cached, 4)
        self.assertEqual(len(records), 24)
        self.assertEqual([(r["round"], r["variant"]) for r in records],
                         [(i, v) for i in range(1, 5) for v in (bench.MODES if i % 2 else reversed(bench.MODES))])
        self.assertEqual(result["tests"], {"tests": 510, "tests_warm": 510, "core_tests_warm": 72})
        self.assertTrue(all(r["steps"][stage]["ignored"] == 0 for r in records for stage in report.TESTS))
        self.assertEqual(result["steps"]["clean"]["deps"]["reduction_pct"], 6.94)
        self.assertEqual(result["steps"]["clean"]["line"]["reduction_pct"], 11.24)
        self.assertEqual(result["steps"]["check_warm"]["line"]["reduction_pct"], -5.88)
        self.assertEqual(reuse["reduction_pct"], 83.96)
        for row in [*records, *cached]:
            self.assertEqual(row["revision"], "6ada9c864ba5e5f3346ea4d59ffda8998663ed8e")
            self.assertEqual(row["steps"]["clean"]["compiled"], 164)
            for k in ("host", "machine", "os", "jobs", "lock", "rustc", "cargo", "deployment", "registry"):
                self.assertEqual(row[k], records[0][k])
        for mode, work in result["first_check"].items():
            expected = (0, 142) if mode in ("deps", "none", "line") else (16, 130)
            self.assertEqual((work["compiled"], work["checked"]), expected)

    def test_client_build_comparisons_keep_platforms_separate_and_pair_by_round(self):
        folder = bench.ROOT / "docs/verification"
        profiles = ("stock", "deps", "line")
        samples = []
        for platform, commit, host, count, builds, checked, clean, edit, wins in (
                ("mac", "f9fcdfd10242a3069b62ed038c286ef8e92ce568", "aarch64-apple-darwin",
                 526, 164, 130, 9.42, -3.19, 1),
                ("windows", "60d436c3311c602652cb0baa6111ba82b2fb4156", "x86_64-pc-windows-msvc",
                 525, 155, 119, 8.92, 11.07, 4)):
            records = report.load([folder / f"build-20261226-{platform}.jsonl"])
            result = report.compare(records, profiles, 4)
            self.assertEqual([(r["round"], r["variant"]) for r in records],
                             [(i, v) for i in range(1, 5) for v in (profiles if i % 2 else reversed(profiles))])
            self.assertEqual(result["tests"], {"tests": count, "tests_warm": count, "core_tests_warm": 74})
            self.assertTrue(all(row["steps"][stage]["ignored"] == 0 for row in records for stage in report.TESTS))
            self.assertEqual(result["steps"]["clean"]["line"]["reduction_pct"], clean)
            self.assertEqual(result["steps"]["clean"]["line"]["faster_rounds"], 4)
            self.assertEqual(result["steps"]["edit_desktop"]["line"]["reduction_pct"], edit)
            self.assertEqual(result["steps"]["edit_desktop"]["line"]["faster_rounds"], wins)
            self.assertEqual(result["steps"]["noop"]["line"]["faster_rounds"], 1 if platform == "mac" else 0)
            for mode, work in result["first_check"].items():
                expected = (16, checked) if mode == "stock" else (0, checked + 12)
                self.assertEqual((work["compiled"], work["checked"]), expected)
            for row in records:
                self.assertEqual((row["revision"], row["host"], row["jobs"]), (commit, host, 2))
                self.assertEqual(row["steps"]["clean"]["compiled"], builds)
                self.assertEqual(row["lock"], "05ce065e4a84bd3ce5485e75784c0a66f2cccbf1ed1621945fa8f4690e7d9ed3")
            samples.append(records)
        with self.assertRaises(ValueError):
            report.compare([*samples[0][:-1], samples[1][-1]], profiles, 4)

    def test_current_desktop_caches_rebuild_all_four_local_packages(self):
        folder = bench.ROOT / "docs/verification"
        for platform, percentage in (("mac", 84.45), ("windows", 82.72)):
            primary = report.load([folder / f"build-20261226-{platform}.jsonl"])[0]
            records = report.load([folder / f"build-20261226-{platform}-cache.jsonl"])
            result = report.cache_comparison(records, 4)
            self.assertEqual(result["reduction_pct"], percentage)
            self.assertEqual(result["faster_rounds"], 4)
            for row in records:
                for k in ("revision", "host", "machine", "os", "jobs", "lock", "rustc", "cargo",
                          "deployment", "registry"):
                    self.assertEqual(row[k], primary[k])
                self.assertEqual(row["steps"]["clean"]["compiled"], primary["steps"]["clean"]["compiled"])
                self.assertEqual(row["steps"]["warm_dependencies"]["compiled"], 4)
            changed = copy.deepcopy(records)
            changed[2]["steps"]["warm_dependencies"]["compiled"] = 0
            with self.assertRaises(ValueError):
                report.cache_comparison(changed, 4)

    def test_build_uses_the_common_environment_without_changing_profiles_or_target(self):
        with patch.object(sys, "argv", ["dev", "build"]), patch.object(sys, "stdout", io.StringIO()), \
                patch.object(dev, "environment", return_value={"SDKROOT": "example-sdk"}) as env, \
                patch.object(dev.subprocess, "run") as run:
            self.assertEqual(dev.main(), 0)
            env.assert_called_once_with()
            run.assert_called_once_with(("cargo", "build", "--locked", "--offline", "--workspace"),
                                        check=True, cwd=dev.ROOT, env={"SDKROOT": "example-sdk"})

    def test_lean_matches_measured_dependency_settings(self):
        with patch.object(dev, "run") as runner:
            dev.lean()
        args, kwargs = runner.call_args
        self.assertEqual(list(args[1:5]), bench.config("deps", {}, bench.ROOT))
        self.assertEqual(args[5:], ("build", "--workspace", "--locked", "--offline"))
        self.assertEqual(Path(kwargs["extra"]["CARGO_TARGET_DIR"]), bench.ROOT / "target" / "lean")

    def test_lean_test_shares_only_lean_artifacts_without_dropping_workspace_tests(self):
        with patch.object(dev, "run") as runner:
            dev.lean()
            dev.lean("test")
            with self.assertRaises(ValueError):
                dev.lean("clean")
        build, test = runner.call_args_list
        self.assertEqual(build.kwargs, test.kwargs)
        self.assertEqual(build.args[:5], test.args[:5])
        self.assertEqual(test.args[5:], ("test", "--workspace", "--locked", "--offline"))

    def test_line_tables_reuse_one_separate_cache_and_match_the_measured_profile(self):
        with patch.object(dev, "run") as calls:
            for action in ("build", "test", "check"):
                dev.lean(action, line_tables_only=True)
            dev.lean("check")
        flags = bench.config("line", {}, bench.ROOT)
        for step, action in zip(calls.call_args_list[:3], ("build", "test", "check")):
            args = list(step.args)
            self.assertEqual(args[1:1+len(flags)], flags)
            scope = ["--workspace"] + (["--all-targets"] if action == "check" else [])
            self.assertEqual(args[1+len(flags):], [action, *scope, "--locked", "--offline"])
            self.assertEqual(Path(step.kwargs["extra"]["CARGO_TARGET_DIR"]), bench.ROOT / "target/lean-lines")
        normal = calls.call_args_list[3]
        self.assertEqual(list(normal.args[1:5]), bench.config("deps", {}, bench.ROOT))
        self.assertEqual(normal.args[5:], ("check", "--workspace", "--all-targets", "--locked", "--offline"))
        self.assertEqual(Path(normal.kwargs["extra"]["CARGO_TARGET_DIR"]), bench.ROOT / "target/lean")

    def test_symbol_flag_cannot_decrease_normal_gate_coverage(self):
        for task in ("check", "pre-push", "rust", "build", "fast", "release-check"):
            with patch.object(sys, "argv", ["dev", task, "--line-tables-only"]), \
                    patch.object(sys, "stderr", io.StringIO()), patch.object(dev, "run") as run, \
                    patch.object(dev, "verify") as verify, patch.object(dev.history, "check") as history, \
                    self.assertRaises(SystemExit) as error:
                dev.main()
            self.assertEqual(error.exception.code, 2)
            run.assert_not_called()
            verify.assert_not_called()
            history.assert_not_called()
        for task, action in (("lean", "build"), ("lean-test", "test"), ("lean-check", "check")):
            with patch.object(sys, "argv", ["dev", task, "--line-tables-only"]), \
                    patch.object(sys, "stdout", io.StringIO()), patch.object(dev, "lean") as lean:
                self.assertEqual(dev.main(), 0)
                lean.assert_called_once_with(action, line_tables_only=True)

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
