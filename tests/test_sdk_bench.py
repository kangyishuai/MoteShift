"""All SDK switch measurements operate only on disposable local build trees."""

from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tools import sdk_bench as sdk


class AppleSdkExperiment(unittest.TestCase):
    def setUp(self):
        self.data = json.loads((sdk.bench.ROOT / "docs/verification/build-20261226-sdk.json").read_text(
            encoding="utf-8"), object_pairs_hook=sdk.unique)

    def test_committed_pairs_match_the_public_report(self):
        self.assertEqual(self.data["revision"], "60d436c3311c602652cb0baa6111ba82b2fb4156")
        self.assertEqual(self.data["lock"], "05ce065e4a84bd3ce5485e75784c0a66f2cccbf1ed1621945fa8f4690e7d9ed3")
        self.assertEqual(self.data["deployment"], "14.0")
        self.assertEqual(sdk.summarize(self.data, 4), {"rounds": 4, "mixed_median_s": 45.14354,
                              "consistent_median_s": 0.31076, "reduction_pct": 99.31, "faster_rounds": 4})
        for v in self.data["warmup"].values():
            self.assertEqual(v["compiled"], 164)
        for sample in self.data["pairs"]:
            for phase in ("shell", "python"):
                self.assertEqual(sample[phase]["compiled"], 31 if sample["mode"] == "mixed" else 0)
                members = ["moteshift", "moteshift-desktop", "moteshift-platform"]
                self.assertEqual(sample[phase]["workspace"], members if sample["mode"] == "mixed" else [])

    def test_equal_sums_at_recorded_precision_are_ties(self):
        sample = copy.deepcopy(self.data)
        for pair in sample["pairs"]:
            direct, wrapped = (0.1, 0.2) if pair["mode"] == "mixed" else (0.15, 0.15)
            pair["shell"]["seconds"] = direct
            pair["python"]["seconds"] = wrapped
        result = sdk.summarize(sample, 4)
        self.assertEqual(result["faster_rounds"], 0)
        self.assertEqual(result["reduction_pct"], 0)

    def test_incomplete_swapped_ambiguous_and_invalid_records_are_not_evidence(self):
        failures = (
            lambda d: d["pairs"].pop(),
            lambda d: d["pairs"].reverse(),
            lambda d: d["pairs"][0].update(mode="consistent"),
            lambda d: d["pairs"][0].update(round=True),
            lambda d: d["pairs"][0]["shell"].update(seconds=float("inf")),
            lambda d: d["pairs"][0]["shell"].update(seconds=0),
            lambda d: d["pairs"][0]["python"].update(compiled=-1),
            lambda d: d["pairs"][0]["python"].update(workspace=["unknown"]),
            lambda d: d["pairs"][0]["python"].update(extra="unexpected"),
            lambda d: d["warmup"]["mixed"].update(compiled=4),
            lambda d: d["warmup"]["mixed"].update(workspace=[]),
            lambda d: d["warmup"]["consistent"].update(compiled=163),
            lambda d: d.update(jobs=3),
            lambda d: d.update(host="x86_64-pc-windows-msvc"),
            lambda d: d.update(extra="unexpected"),
        )
        for change in failures:
            data = copy.deepcopy(self.data)
            change(data)
            with self.assertRaises(ValueError):
                sdk.summarize(data, 4)

    def test_measure_changes_only_the_one_variable_in_an_isolated_child(self):
        calls = []
        directories = {}
        metadata = {k: self.data[k] for k in ("rustc", "cargo", "host", "lock")}

        def timed(source, env, flags, action, scope, label):
            mode = label.split()[-2]
            self.assertEqual((flags, action, scope), ([], "build", ["--workspace"]))
            self.assertTrue(source.parent.is_dir())
            self.assertNotEqual(source.parent, sdk.bench.ROOT)
            self.assertEqual(Path(env["CARGO_TARGET_DIR"]), source.parent / "build")
            self.assertEqual(Path(env["CARGO_HOME"]), source.parent / "cargo")
            self.assertEqual((env["CARGO_NET_OFFLINE"], env["CARGO_BUILD_JOBS"]), ("true", "2"))
            self.assertEqual(directories.setdefault(mode, source.parent), source.parent)
            observed = env.copy()
            active = observed.pop("SDKROOT", None)
            self.assertEqual(active, None if label.endswith("mixed shell") else str(root))
            calls.append((label, observed))
            return dict(self.data["warmup"][mode], seconds=1)

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            with patch.dict(os.environ, SDKROOT=str(root), MACOSX_DEPLOYMENT_TARGET="14.0"), \
                    patch.object(sdk.platform, "system", return_value="Darwin"), \
                    patch.object(sdk.platform, "machine", return_value="arm64"), \
                    patch.object(sdk.bench, "revision", return_value=self.data["revision"]), \
                    patch.object(sdk.bench, "fetch", return_value=str(root)), \
                    patch.object(sdk.bench, "checkout", side_effect=lambda _, rev, work: work / "source"), \
                    patch.object(sdk.bench, "copy_registry"), patch.object(sdk, "toolchain", return_value=metadata), \
                    patch.object(sdk.bench, "timed", side_effect=timed):
                result = sdk.measure(self.data["revision"], 4)
                self.assertEqual(os.environ["SDKROOT"], str(root))
        self.assertEqual(len(calls), 18)
        self.assertEqual(len(set(directories.values())), 2)
        self.assertTrue(all(not p.exists() for p in directories.values()))
        for mode in ("mixed", "consistent"):
            environments = [e for name, e in calls if mode in name]
            self.assertEqual(len(environments), 9)
            self.assertTrue(all(e == environments[0] for e in environments))
        self.assertEqual(sdk.summarize(result, 4)["faster_rounds"], 0)

    def test_never_invents_a_missing_sdk_or_switches_a_custom_selection(self):
        with tempfile.TemporaryDirectory() as temp, \
                patch.object(sdk.platform, "system", return_value="Darwin"), \
                patch.object(sdk.platform, "machine", return_value="arm64"), \
                patch.object(sdk.bench, "revision", return_value=self.data["revision"]), \
                patch.object(sdk.bench, "fetch", return_value=str(Path(temp) / "different")), \
                patch.object(sdk.bench, "checkout") as checkout:
            for original in ("", temp):
                with patch.dict(os.environ, SDKROOT=original, MACOSX_DEPLOYMENT_TARGET="14.0"), \
                        self.assertRaises(ValueError):
                    sdk.measure(self.data["revision"], 4)
            checkout.assert_not_called()
