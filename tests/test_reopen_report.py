"""Synthetic clocks and sanitized measurements. Require the 31st close."""

import copy
from pathlib import Path
import unittest

from tools import idle_report as report
from tools import ordinary_report


def fixture(light):
    def measurement(stage, n, ms, idle=None):
        return dict(stage=stage, host_only=True, views_closed=n, elapsed_ms=ms, idle_ms=idle,
                    metric="physical-footprint", cpu_us=ms, private_bytes=5000, resident_bytes=6000)
    rows = [measurement("baseline", 0, 10)]
    windows = []
    for n in range(1, 31):
        end = n * 700
        if n > 1:
            windows.append([(end - 350) * 1000, end * 1000])
        if not light:
            rows.append(measurement("open", n - 1, end - 10))
        rows.append(measurement("closed", n, end, 0))
    rows.append(measurement("idle", 30, 26000, 5000))
    if not light:
        rows.append(measurement("open", 30, 26630))
    rows.append(measurement("closed", 31, 26640, 0))
    windows.append([26040000, 26640000])
    rows.append(dict(stage="reopened", host_only=True, views_closed=31, intervals_us=windows))
    return rows


class ReopenReport(unittest.TestCase):
    def test_ordinary_window_is_counted_while_warm_and_replaced_after_idle(self):
        rows = fixture(False)
        for row in rows[:-1]:
            live = row["stage"] in {"open", "closed"}
            cycle = row["views_closed"] + (row["stage"] == "open")
            row.update(workspace_run=(1 if cycle <= 30 else 2) if live else 0,
                       workspace_private_bytes=4000 if live else 0,
                       workspace_resident_bytes=4200 if live else 0,
                       workspace_cpu_us=row["views_closed"] * 10)
        measured = report.reopen_trial(rows, light=False, seconds=5)
        self.assertEqual(measured["workspace_runs"], 2)
        self.assertEqual(report.trial(rows[:-3], light=False, seconds=5)["workspace_runs"], 1)
        for index, edit in [(0, {"workspace_run": 1}), (1, {"workspace_run": 0}),
                            (4, {"workspace_cpu_us": 0}), (3, {"workspace_private_bytes": 0}),
                            (5, {"workspace_resident_bytes": 6000}), (60, {"workspace_run": 2}),
                            (-4, {"workspace_run": 1}), (-4, {"workspace_private_bytes": 142}),
                            (-4, {"workspace_cpu_us": 25000}), (-3, {"workspace_run": 1}),
                            (-2, {"workspace_cpu_us": False}), (-2, {"other": "unrequested"})]:
            invalid = copy.deepcopy(rows)
            invalid[index].update(edit)
            with self.subTest(index=index, edit=edit), self.assertRaises(ValueError):
                report.reopen_trial(invalid, light=False, seconds=5)
        for index in (0, 1, -2):
            invalid = copy.deepcopy(rows)
            del invalid[index]["workspace_run"]
            with self.assertRaises(ValueError):
                report.reopen_trial(invalid, light=False, seconds=5)

    def test_page_mismatch_reports_the_position_without_echoing_a_log(self):
        line = b"Offline IPC step "
        first = line + b"1\r\n"
        page = first + line + b"2\r\n" + line + b"3\r\n"
        secret = b"fixture marker not for display"
        self.assertEqual(ordinary_report.steps((page + secret + b"\r\n") * 31), 3)
        for trace, expected in [
            (page * 30, "pages=30"),
            (page * 32, "pages=32"),
            (b"", "pages=0"),
            (page * 8 + first + line + b"3\n" + page * 22, "page=9 expected=2 observed=3"),
            (page * 30 + first + line + b"2\r\n", "page=31 first_width=3 width=2"),
            (page * 4 + page + line + b"4\n" + page * 26, "page=5 first_width=3 width=4"),
            (page * 13 + first + line + secret + b"\n", "page=14 expected=2 malformed"),
            (page * 13 + first + secret + line + b"2\n", "page=14 expected=2 malformed"),
            (page * 13 + first + line + b"02\n", "page=14 expected=2 malformed"),
            (page * 13 + first + line + b"1" * 5000, "page=14 expected=2 malformed"),
        ]:
            with self.subTest(reason=expected), self.assertRaises(ValueError) as result:
                ordinary_report.steps(trace)
            self.assertIn(expected, str(result.exception))
            self.assertNotIn(secret.decode(), str(result.exception))

    def test_same_mac_program_accounts_for_all_windows_and_the_cold_start_tradeoff(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification/regular-mac-3fff2c6ad822"
        result = ordinary_report.load(root, 60, 8)
        self.assertEqual(result["metric"], "physical-footprint")
        for pair in range(1, 9):
            before, after = (result["trials"][f"{pair:02d}-{mode}"] for mode in ("single", "regular"))
            self.assertGreater(before["30s_delta_mib"], 10)
            self.assertLess(after["30s_delta_mib"], 0.27)
            self.assertGreater(after["open_median_mib"], before["open_median_mib"])
            self.assertGreater(after["post_idle_ms"], before["post_idle_ms"])
        before, after = (result["medians"][mode] for mode in ("single", "regular"))
        self.assertAlmostEqual(before["30s_delta_mib"], 15.9065)
        self.assertAlmostEqual(after["30s_delta_mib"], 0.21095)
        self.assertAlmostEqual(before["30s_private_mib"] - after["30s_private_mib"], 18.5941)

    def test_eight_hour_mac_pair_is_separate_and_has_a_complete_reopen(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification/regular-mac-3fff2c6ad822-long"
        pair = ordinary_report.load(root, 28800, 1)
        self.assertEqual(pair["metric"], "physical-footprint")
        for mode, delta, duration in (("single", 13.6722, 901.056), ("regular", 0.5313, 1041.742)):
            rows = report.load(root / f"01-{mode}.jsonl")
            trial = report.reopen_trial(rows, light=False, seconds=28800)
            self.assertEqual(list(trial["idle"]), ["5", "30", "60", "600", "3600", "28800"])
            self.assertEqual(trial["reopen"]["total_closes"], 31)
            self.assertEqual(trial["reopen"]["controls"], 29)
            self.assertAlmostEqual(trial["idle"]["28800"]["delta_mib"], delta)
            self.assertAlmostEqual(trial["reopen"]["post_idle_cycle_ms"], duration)
            observed = pair["trials"][f"01-{mode}"]
            self.assertEqual(observed["28800s_delta_mib"], delta)
            expected = ((28800101.998, 832.057, 853.383) if mode == "single"
                        else (28800001.417, 841.432, 845.198))
            self.assertEqual((observed["actual_idle_ms"], observed["burst_p95_ms"],
                              observed["burst_max_ms"]), expected)
            # A missing 8-hour checkpoint cannot be replaced with the
            # preceding 1-hour sample or inferred from a successful reopen.
            shortened = rows[:-4] + rows[-3:]
            self.assertRaises(ValueError, report.reopen_trial, shortened, light=False, seconds=28800)
            self.assertRaises(ValueError, report.reopen_trial, shortened, light=False, seconds=3600)

    def test_fresh_windows_batch_keeps_the_negative_delta_and_all_valid_pairs(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification/regular-windows-3fff2c6ad822"
        result = ordinary_report.load(root, 60, 4)
        self.assertEqual(result["metric"], "private-commit")
        for name, row in result["trials"].items():
            if name.endswith("-regular"):
                self.assertLess(row["30s_delta_mib"], 0.43)
                self.assertLess(row["60s_single_core_pct"], 0.16)
            else:
                self.assertGreater(row["30s_delta_mib"], 10)
        self.assertAlmostEqual(result["trials"]["01-regular"]["30s_delta_mib"], -0.0625)
        before, after = (result["medians"][mode] for mode in ("single", "regular"))
        self.assertAlmostEqual(before["30s_delta_mib"], 37.8594)
        self.assertAlmostEqual(after["30s_delta_mib"], 0.42385)
        self.assertGreater(after["open_median_mib"], before["open_median_mib"])
        self.assertGreater(after["5s_single_core_pct"], after["60s_single_core_pct"])

    def test_recorded_ordinary_pilot_covers_all_pairs_and_counts_active_hosts(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification/regular-pilot"
        result = ordinary_report.load(root, 60, 4)
        self.assertEqual(result["metric"], "physical-footprint")
        for name, row in result["trials"].items():
            self.assertEqual(row["30s_delta_mib"] <= 10, name.endswith("-regular"))
        single, regular = (result["medians"][mode] for mode in ("single", "regular"))
        self.assertAlmostEqual(single["30s_delta_mib"], 15.9223)
        self.assertAlmostEqual(regular["30s_delta_mib"], 0.4219)
        self.assertGreater(regular["open_median_mib"], single["open_median_mib"])
        self.assertGreater(regular["post_idle_ms"], single["post_idle_ms"])

    def test_assembly_measurements_use_the_same_full_hidden_workload(self):
        root = Path(__file__).resolve().parents[1] / "docs" / "verification"
        for flavor in ("original", "assembled"):
            attempts = report.load(root / f"page-{flavor}.jsonl")
            self.assertEqual([r["trial"] for r in attempts], list(range(1, 8)))
            for row in attempts:
                self.assertEqual(set(row), {"trial", "samples"})
                trial = report.reopen_trial(row["samples"], light=False, seconds=30)
                self.assertEqual(trial["metric"], "physical-footprint")
                self.assertEqual(set(trial["idle"]), {"5", "30"})
                self.assertEqual(trial["reopen"]["total_closes"], 31)
                self.assertEqual(trial["reopen"]["controls"], 29)

    def test_two_modes_of_packaged_desktop_keep_the_recorded_clocks(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        for platform, seconds, metric, expected in [
            ("mac", 30, "physical-footprint", [
                (17.266, 0.10530, 674.994, 726.868, 740.8),
                (0.25, 0.00199, 934.196, 1249.151, 933.82),
            ]),
            ("win", 60, "private-commit", [
                (38.8828, 0.0, 1334.918, 1357.489, 1354.197),
                (0.4258, 0.0, 1595.021, 1806.306, 1658.442),
            ]),
        ]:
            paths = [root / f"reopen-{platform}-dfbd50f-{mode}.jsonl" for mode in ("regular", "light")]
            regular, light = map(report.load, paths)
            pair = report.compare_reopens(regular, light, seconds)
            for label, (delta, cpu, median, p95, post) in zip(("regular", "light"), expected):
                item = pair[label]
                self.assertTrue(item["host_only"])
                self.assertEqual((item["metric"], item["closed"]), (metric, 30))
                self.assertEqual(item["idle"]["30"]["delta_mib"], delta)
                self.assertEqual(item["idle"][str(seconds)]["single_core_pct"], cpu)
                trial = item["reopen"]
                self.assertEqual((trial["total_closes"], trial["controls"]), (31, 29))
                self.assertEqual((trial["control_median_ms"], trial["control_p95_ms"],
                                  trial["post_idle_cycle_ms"]), (median, p95, post))
            with self.assertRaises(ValueError):
                report.compare_reopens(regular, light[:-1], seconds)
            with self.assertRaises(ValueError):
                report.compare_reopens(regular, light, seconds + 5)

    def test_full_development_bundle_reports_both_ten_minute_trials(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        pair = report.compare_reopens(report.load(root / "reopen-package-regular.jsonl"),
                                      report.load(root / "reopen-package-light.jsonl"), 600)
        for name, median, p95, p99, idle, final in [
            ("regular", 382.909, 389.463, 391.219, 600098.345, 552.689),
            ("light", 629.179, 669.876, 706.905, 600001.122, 602.575),
        ]:
            result = pair[name]["reopen"]
            self.assertEqual((result["controls"], result["total_closes"]), (29, 31))
            self.assertEqual((result["control_median_ms"], result["control_p95_ms"], result["control_p99_ms"]),
                             (median, p95, p99))
            self.assertEqual((result["actual_idle_ms"], result["post_idle_cycle_ms"]), (idle, final))

    def test_mac_reopen_after_eight_hours_for_each_client_build(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        for revision, expected in [
            ("bd2a530", [
                (13.5478, 13.5315, 13.5628, 13.4690, 0.00976,
                 1384.328, 1932.252, 2082.461, 28800100.214, 1345.959),
                (10.5791, -0.0781, 0.1562, 0.1406, 0.00161,
                 2498.300, 3103.758, 3305.491, 28800001.667, 1783.442),
            ]),
            ("dfbd50f", [
                (14.9071, 17.7035, 11.3285, 11.4223, 0.00474,
                 662.126, 684.866, 693.717, 28800201.078, 824.120),
                (10.2822, 0.0312, 0.4375, 0.4375, 0.00054,
                 933.210, 963.341, 967.367, 28800003.335, 971.655),
            ]),
        ]:
            modes = ("regular", "light")
            traces = [report.load(root / f"reopen-mac-{revision}-long-{m}.jsonl") for m in modes]
            pair = report.compare_reopens(*traces, 28800)
            for mode, trace, numbers in zip(modes, traces, expected):
                with self.subTest(revision=revision, mode=mode):
                    data = pair[mode]
                    self.assertTrue(data["host_only"])
                    self.assertEqual((data["metric"], data["closed"]), ("physical-footprint", 30))
                    idle, final = data["idle"], data["reopen"]
                    self.assertEqual(set(idle), {"5", "30", "60", "600", "3600", "28800"})
                    self.assertEqual((final["controls"], final["total_closes"]), (29, 31))
                    self.assertEqual((data["baseline_mib"], idle["30"]["delta_mib"],
                                      idle["3600"]["delta_mib"], idle["28800"]["delta_mib"],
                                      idle["28800"]["single_core_pct"], final["control_median_ms"],
                                      final["control_p95_ms"], final["control_max_ms"],
                                      final["actual_idle_ms"], final["post_idle_cycle_ms"]), numbers)
                    missing = [r for r in trace if r["stage"] != "idle" or r["idle_ms"] // 1000 != 3600]
                    with self.assertRaises(ValueError):
                        report.reopen_trial(missing, light=mode == "light", seconds=28800)
                    with self.assertRaises(ValueError):
                        report.reopen_trial(trace[:-1], light=mode == "light", seconds=28800)

    def test_published_eight_hour_trials_cover_all_controls_and_one_more_cycle(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        data = report.compare_reopens(report.load(root / "reopen-long-regular.jsonl"),
                                      report.load(root / "reopen-long-light.jsonl"), 28800)
        for name, control, p95, p99, idle, after, delta in [
            ("regular", 387.394, 399.02, 399.357, 28800201.161, 557.733, 15.063),
            ("light", 602.429, 618.073, 631.528, 28800001.452, 595.092, 1.2501),
        ]:
            observed = data[name]
            self.assertEqual(list(observed["idle"]), ["5", "30", "60", "600", "3600", "28800"])
            self.assertEqual(observed["idle"]["28800"]["delta_mib"], delta)
            cycle = observed["reopen"]
            self.assertEqual((cycle["total_closes"], cycle["controls"]), (31, 29))
            self.assertEqual((cycle["control_median_ms"], cycle["control_p95_ms"], cycle["control_p99_ms"]),
                             (control, p95, p99))
            self.assertEqual(cycle["control_p99_ms"], cycle["control_max_ms"])
            self.assertEqual((cycle["actual_idle_ms"], cycle["post_idle_cycle_ms"]), (idle, after))
        for name, tick, change, end, cpu in [
            ("regular", 30196, 18.6724, 28800198, 0.00723),
            ("light", 30002, 0.2031, 28800001, 0.00058),
        ]:
            samples = data[name]["idle"]
            self.assertEqual((samples["30"]["observed_ms"], samples["30"]["delta_mib"]), (tick, change))
            self.assertEqual((samples["28800"]["observed_ms"], samples["28800"]["single_core_pct"]), (end, cpu))

    def test_published_short_trials_have_exactly_one_reopen_each(self):
        root = Path(__file__).resolve().parents[1] / "docs/verification"
        data = report.compare_reopens(report.load(root / "reopen-regular.jsonl"),
                                      report.load(root / "reopen-light.jsonl"), 10)
        for name, control, idle, after in [
            ("regular", 421.339, 10099.452, 468.598), ("light", 646.098, 10001.395, 629.407),
        ]:
            x = data[name]["reopen"]
            self.assertEqual((x["total_closes"], x["controls"]), (31, 29))
            self.assertEqual((x["control_median_ms"], x["actual_idle_ms"], x["post_idle_cycle_ms"]),
                             (control, idle, after))

    def test_one_full_reopen_not_a_repeated_initial_launch(self):
        regular, light = fixture(False), fixture(True)
        results = report.compare_reopens(regular, light, 5)
        for result in results.values():
            self.assertEqual(result["closed"], 30)
            self.assertEqual(result["reopen"], dict(
                controls=29, total_closes=31, control_min_ms=350, control_median_ms=350,
                control_p95_ms=350, control_p99_ms=350, control_max_ms=350,
                actual_idle_ms=5040, post_idle_cycle_ms=600))
        with self.assertRaises(ValueError):
            report.compare(regular, light, 5)
        with self.assertRaises(ValueError):
            report.compare_reopens(light, regular, 5)

    def test_control_percentiles_exclude_startup_and_the_single_post_idle_cycle(self):
        for light in (True, False):
            trace = fixture(light)
            for i, interval in enumerate(trace[-1]["intervals_us"][:-1]):
                interval[0] += i * 1000
            # Controls now span 350..322 ms in descending order.
            values = report.reopen_trial(trace, light=light, seconds=5)["reopen"]
            self.assertEqual([values["control_" + key + "_ms"] for key in ("min", "median", "p95", "p99", "max")],
                             [322, 336, 349, 350, 350])
            self.assertEqual(values["post_idle_cycle_ms"], 600)

    def test_refuse_extra_or_missing_cycle_and_untimed_markers(self):
        for light, n in [(True, 2), (False, 3)]:
            rows = fixture(light)
            prefix = rows[:-n]
            self.assertEqual(report.trial(prefix, light=light, seconds=5)["closed"], 30)
            for invalid in [prefix, rows[:-1], rows[1:], rows[:-2] + rows[-1:],
                            rows[:-1] + rows[-2:], rows + rows[-1:], rows[:-1] + [None]]:
                with self.assertRaises(ValueError):
                    report.reopen_trial(invalid, light=light, seconds=5)
            for field, value in [("stage", "closed"), ("views_closed", 30), ("views_closed", 31.0),
                                 ("host_only", 1), ("detail", "unexpected"),
                                 ("intervals_us", None), ("intervals_us", rows[-1]["intervals_us"][1:])]:
                with self.subTest(field=field, light=light), self.assertRaises(ValueError):
                    report.reopen_trial(rows[:-1] + [{**rows[-1], field: value}], light=light, seconds=5)

    def test_clock_contradictions_or_changed_metric_in_last_cycle(self):
        regular = fixture(False)
        for index, change in [
            (-3, {"idle_ms": 0}), (-3, {"elapsed_ms": 26001}), (-3, {"views_closed": 31}),
            (-2, {"idle_ms": True}), (-2, {"elapsed_ms": 26650}), (-2, {"idle_ms": 50}),
            (-2, {"stage": "idle"}), (-2, {"views_closed": 30}), (-2, {"cpu_us": 10}),
            (-2, {"metric": "private-commit"}), (-2, {"note": "unexpected"}), (-2, {"host_only": False}),
        ]:
            rows = copy.deepcopy(regular)
            rows[index].update(change)
            with self.subTest(index=index, change=change), self.assertRaises(ValueError):
                report.reopen_trial(rows, light=False, seconds=5)
        light = [dict(row, metric="private-commit") for row in fixture(True)[:-1]] + fixture(True)[-1:]
        with self.assertRaises(ValueError):
            report.compare_reopens(regular, light, 5)

    def test_a_close_cannot_predate_its_own_open_even_on_the_first_cycle(self):
        for i in [2, 4, 60]:
            sample = fixture(False)
            sample[i]["idle_ms"] = 100
            with self.subTest(close=i), self.assertRaises(ValueError):
                report.reopen_trial(sample, light=False, seconds=5)

    def test_intervals_must_agree_with_the_observed_closes_and_idle_period(self):
        for i, replacement in [(0, [710000, 1400000]), (0, [1050000, 1405000]),
                               (2, [None, 2800000]), (2, [True, 2800000]), (3, [0]), (4, "none"),
                               (5, [4899999, 4900000]), (-1, [25999999, 26640000]),
                               (-1, [26640000, 26640000]), (-1, [26640001, 26640000]),
                               (-1, [26040000, 26640000, 0]), (-1, [26040000, 2 ** 64])]:
            rows = fixture(False)
            rows[-1]["intervals_us"][i] = replacement
            with self.subTest(i=i, value=replacement), self.assertRaises(ValueError):
                report.reopen_trial(rows, light=False, seconds=5)

    def test_cannot_open_while_previous_close_measurement_is_still_running(self):
        for light in (False, True):
            rows = fixture(light)
            closed = next(r for r in rows if r["stage"] == "closed")
            closed.update(elapsed_ms=1200, idle_ms=500)
            with self.assertRaises(ValueError):
                report.reopen_trial(rows, light=light, seconds=5)

    def test_use_the_actual_requested_final_checkpoint(self):
        for light in (False, True):
            rows = fixture(light)
            index = next(i for i, row in enumerate(rows) if row["stage"] == "idle")
            extra = dict(rows[index], elapsed_ms=31000, idle_ms=10000, cpu_us=31000)
            for row in rows[index + 1:-1]:
                row["elapsed_ms"] += 5000
                row["cpu_us"] += 5000
            rows[-1]["intervals_us"][-1] = [31040000, 31640000]
            rows.insert(index + 1, extra)
            result = report.reopen_trial(rows, light=light, seconds=10)
            self.assertEqual(result["reopen"]["actual_idle_ms"], 10040)
            self.assertEqual(list(result["idle"]), ["5", "10"])
            for tip in [4, 9, 11, 86401, True, 10.0]:
                with self.assertRaises(ValueError):
                    report.reopen_trial(rows, light=light, seconds=tip)

    def test_reopening_a_second_late_cannot_stand_in_for_a_timely_open(self):
        rows = fixture(True)
        rows[-2]["elapsed_ms"] += 1000
        rows[-1]["intervals_us"][-1] = [27000000, 27640000]
        with self.assertRaises(ValueError):
            report.reopen_trial(rows, light=True, seconds=5)
