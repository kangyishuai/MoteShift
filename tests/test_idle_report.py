"""Offline host-only samples. A skipped checkpoint must never become a pass."""

from __future__ import annotations

import copy
from pathlib import Path
import tempfile
import unittest

from tools import idle_report as report


class IdleReport(unittest.TestCase):
    def setUp(self):
        folder = Path(__file__).resolve().parents[1] / "docs/verification"
        self.all_regular = report.load(folder / "idle-regular.jsonl")
        self.all_light = report.load(folder / "idle-light.jsonl")
        self.regular = self.all_regular[:64]
        self.light = self.all_light[:34]

    def test_both_published_traces_cover_eight_hours(self):
        pair = report.compare(self.all_regular, self.all_light, 28800)
        self.assertEqual(pair["regular"]["idle"]["600"]["delta_mib"], 15.1099)
        self.assertEqual(pair["light"]["idle"]["600"]["delta_mib"], 0.5626)
        self.assertEqual(pair["regular"]["idle"]["3600"]["delta_mib"], 15.1255)
        self.assertEqual(pair["regular"]["idle"]["28800"]["delta_mib"], 15.4849)
        self.assertEqual(pair["regular"]["idle"]["28800"]["observed_ms"], 28800001)
        self.assertEqual(pair["light"]["idle"]["3600"]["delta_mib"], 0.8126)
        self.assertEqual(pair["light"]["idle"]["28800"]["delta_mib"], 1.4063)
        self.assertEqual(pair["light"]["idle"]["28800"]["observed_ms"], 28800001)
        for mode, tick, cpu in [("regular", 30099, 0.01302), ("light", 30001, 0.00117)]:
            self.assertEqual(pair[mode]["idle"]["30"]["observed_ms"], tick)
            self.assertEqual(pair[mode]["idle"]["28800"]["single_core_pct"], cpu)

    def test_late_final_sample_cannot_be_used_as_eight_hours(self):
        for trace in (self.all_regular, self.all_light):
            wrong = copy.deepcopy(trace)
            wrong[-1]["idle_ms"] += 1000
            wrong[-1]["elapsed_ms"] += 1000
            with self.assertRaisesRegex(ValueError, "checkpoint"):
                report.trial(wrong, light=trace is self.all_light, seconds=28800)

    def test_published_counters_include_the_same_thirty_closes(self):
        compared = report.compare(self.regular, self.light, 60)
        for mode, level, delta, when, cpu in [
            ("regular", 29.095, 18.7037, 60099, .05201),
            ("light", 7.657, .3281, 60001, .00234)
        ]:
            result = compared[mode]
            self.assertIs(result["host_only"], True)
            self.assertEqual(result["metric"], "physical-footprint")
            self.assertEqual(result["closed"], 30)
            self.assertEqual(result["idle"]["30"]["private_mib"], level)
            self.assertEqual(result["idle"]["30"]["delta_mib"], delta)
            self.assertEqual(result["idle"]["60"]["observed_ms"], when)
            self.assertEqual(result["idle"]["60"]["single_core_pct"], cpu)

    def test_reject_incomplete_or_misleading_pairs(self):
        for regular, light, seconds in [
            (self.light, self.regular, 60),
            (self.regular[1:], self.light, 60),
            (self.regular, self.light[:-1], 60),
            (self.regular, self.light + self.light[-1:], 60),
            (self.regular, self.light, 28800),
            (self.regular, self.light, 30),
            (self.regular, self.light, 1),
        ]:
            with self.assertRaises(ValueError):
                report.compare(regular, light, seconds)
        different = [dict(row, metric="private-commit") for row in self.light]
        with self.assertRaises(ValueError):
            report.compare(self.regular, different, 60)

    def test_reject_false_success_time_changes_and_other_data(self):
        for index, change in [
            (0, {"stage": "open"}), (0, {"idle_ms": 0}),
            (1, {"views_closed": True}), (1, {"views_closed": 2}),
            (4, {"stage": "idle"}), (4, {"elapsed_ms": 0}),
            (3, {"host_only": 1}), (5, {"private_bytes": 0}),
            (5, {"resident_bytes": -1}), (5, {"private_bytes": 1.0}),
            (-3, {"metric": "private-commit"}), (-2, {"idle_ms": 5000}),
            (-1, {"idle_ms": 60000 + 5000}), (-1, {"cpu_us": 1}),
            (-1, {"idle_ms": "60000"}), (-1, {"detail": "unrequested"}),
            (-1, {"elapsed_ms": 2**70}), (-1, {"host_only": False}),
        ]:
            wrong = copy.deepcopy(self.light)
            wrong[index].update(change)
            with self.subTest(index=index, change=change), self.assertRaises(ValueError):
                report.compare(self.regular, wrong, 60)

    def test_skipped_checkpoint_even_when_the_sample_count_matches(self):
        wrong = copy.deepcopy(self.light)
        wrong[-2] = dict(wrong[-1])
        with self.assertRaisesRegex(ValueError, "checkpoint"):
            report.compare(self.regular, wrong, 60)

    def test_rounding_is_separate_from_the_observed_cpu_interval(self):
        rows = copy.deepcopy(self.light)
        # The first reading is 8 ms after the final close. Both recorded
        # clocks move together. The CPU denominator starts at that sample.
        rows[-4]["idle_ms"] += 8
        rows[-4]["elapsed_ms"] += 8
        rows[-1]["cpu_us"] = rows[-4]["cpu_us"] + 59993
        result = report.trial(rows, light=True, seconds=60)
        self.assertEqual(result["idle"]["60"]["single_core_pct"], .1)

    def test_both_clocks_cannot_hide_a_late_sample_or_close_too_soon(self):
        for offset in (1000, 539000):
            moved = copy.deepcopy(self.light)
            moved[-1]["idle_ms"] += offset
            moved[-1]["elapsed_ms"] += offset
            with self.assertRaisesRegex(ValueError, "checkpoint"):
                report.trial(moved, light=True, seconds=60)
        short = copy.deepcopy(self.light)
        short[3]["elapsed_ms"] = short[2]["elapsed_ms"] + 100
        with self.assertRaisesRegex(ValueError, "interval"):
            report.trial(short, light=True, seconds=60)

    def test_all_scheduled_points_including_the_last_are_checked(self):
        full = copy.deepcopy(self.light)
        close = full[-4]["elapsed_ms"]
        for s in (600, 3600, 28800, 86400):
            full.append(dict(full[-1], idle_ms=1000*s, elapsed_ms=close+1000*s))
        report.trial(full, light=True, seconds=86400)
        for field in ("elapsed_ms", "idle_ms"):
            full[-1][field] += 1500
        with self.assertRaisesRegex(ValueError, "checkpoint"):
            report.trial(full, light=True, seconds=86400)

    def test_unexpected_json_and_duplicate_fields(self):
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "sample.jsonl"
            sample.write_text('{"metric":"first","metric":"second"}\n', encoding="utf-8")
            with self.assertRaises(ValueError):
                report.load(sample)
            sample.write_bytes(b" " * (129 * 1024))
            with self.assertRaises(ValueError):
                report.load(sample)
